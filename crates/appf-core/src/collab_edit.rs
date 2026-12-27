use reqwest::Method;
use serde_json::{json, Map as JsonMap, Value};
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, StateVector,
    Transact,
};

use crate::b64::base64_decode;
use crate::client::{path_segment, AppFlowyClient};
use crate::collab::{doc_from_state, on_decode_thread, plain_string, refuse_nested_value};
use crate::error::{Error, Result};
use crate::view_create::is_retry_later;

pub const COLLAB_TYPE_DATABASE: i64 = 1;
pub const COLLAB_TYPE_DATABASE_ROW: i64 = 4;

pub const FIELD_TYPE_RICH_TEXT: i64 = 0;
pub const FIELD_TYPE_NUMBER: i64 = 1;
pub const FIELD_TYPE_DATE_TIME: i64 = 2;
pub const FIELD_TYPE_SINGLE_SELECT: i64 = 3;
pub const FIELD_TYPE_MULTI_SELECT: i64 = 4;
pub const FIELD_TYPE_CHECKBOX: i64 = 5;
pub const FIELD_TYPE_URL: i64 = 6;
pub const FIELD_TYPE_CHECKLIST: i64 = 7;
pub const FIELD_TYPE_LAST_EDITED_TIME: i64 = 8;
pub const FIELD_TYPE_CREATED_TIME: i64 = 9;
pub const FIELD_TYPE_RELATION: i64 = 10;
pub const FIELD_TYPE_SUMMARY: i64 = 11;
pub const FIELD_TYPE_TRANSLATE: i64 = 12;
pub const FIELD_TYPE_TIME: i64 = 13;
pub const FIELD_TYPE_MEDIA: i64 = 14;
pub const FIELD_TYPE_PERSON: i64 = 15;
pub const FIELD_TYPE_ROLLUP: i64 = 16;
pub const FIELD_TYPE_CREATED_BY: i64 = 17;
pub const FIELD_TYPE_LAST_EDITED_BY: i64 = 18;
pub const FIELD_TYPE_FORMULA: i64 = 19;
pub const READ_ONLY_FIELD_TYPES: [i64; 6] = [
    FIELD_TYPE_LAST_EDITED_TIME,
    FIELD_TYPE_CREATED_TIME,
    FIELD_TYPE_ROLLUP,
    FIELD_TYPE_CREATED_BY,
    FIELD_TYPE_LAST_EDITED_BY,
    FIELD_TYPE_FORMULA,
];

pub fn decode_doc_state(data: &Value) -> Result<Vec<u8>> {
    fn bytes_from(value: &Value) -> Option<Option<Vec<u8>>> {
        match value {
            Value::String(s) => Some(base64_decode(s)),
            Value::Array(items) if !items.is_empty() => Some(
                items
                    .iter()
                    .map(|item| item.as_u64().and_then(|n| u8::try_from(n).ok()))
                    .collect(),
            ),
            _ => None,
        }
    }
    let Value::Object(map) = data else {
        return Err(Error::Other(
            "collab response carried no doc_state (not an object)".into(),
        ));
    };
    if let Some(bytes) = map.get("doc_state").and_then(bytes_from) {
        return bytes.ok_or_else(|| {
            Error::Other("collab response doc_state is not a usable byte payload".into())
        });
    }
    for wrapper in ["encode_collab", "encoded_collab"] {
        if let Some(bytes) = map.get(wrapper).and_then(bytes_from) {
            return bytes.ok_or_else(|| {
                Error::Other(format!(
                    "collab response {wrapper} is not a usable byte payload"
                ))
            });
        }
    }
    Err(Error::Other("collab response carried no doc_state".into()))
}

pub async fn fetch_collab_doc(
    client: &AppFlowyClient,
    workspace_id: &str,
    object_id: &str,
    collab_type: i64,
) -> Result<Doc> {
    let path = format!(
        "/api/workspace/v1/{}/collab/{}",
        path_segment(workspace_id)?,
        path_segment(object_id)?
    );
    let params = [("collab_type", collab_type.to_string())];
    let data = client
        .request(Method::GET, &path, Some(&params), None)
        .await?;
    let bytes = decode_doc_state(&data)?;
    client.remember_collab_version(object_id, collab_version_of(&data));
    drop(data);
    let whose = format!(" for collab {object_id}");
    on_decode_thread(|| doc_from_state(&bytes, &whose))
}

pub async fn push_web_update(
    client: &AppFlowyClient,
    workspace_id: &str,
    object_id: &str,
    collab_type: i64,
    doc: &Doc,
    since: &StateVector,
) -> Result<usize> {
    let path = format!(
        "/api/workspace/v1/{}/collab/{}/web-update",
        path_segment(workspace_id)?,
        path_segment(object_id)?
    );
    let version = client.collab_version(object_id);
    let mut update = doc.transact().encode_state_as_update_v1(since);
    let mut waits = FENCE_RETRY_WAITS.iter();
    loop {
        let body = web_update_body(&update, collab_type, version.as_deref())?;
        let error = match client
            .request_content(Method::POST, &path, &body, "application/json")
            .await
        {
            Ok(_) => return Ok(update.len()),
            Err(error) if is_retry_later(&error) => error,
            Err(error) => return Err(error),
        };
        let Some(wait) = waits.next() else {
            return Err(changed_at_the_same_time(object_id, &error));
        };
        tokio::time::sleep(*wait).await;
        let fresh = fetch_collab_doc(client, workspace_id, object_id, collab_type).await?;
        if client.collab_version(object_id) != version {
            return Err(changed_at_the_same_time(object_id, &error));
        }
        let fresh_state = fresh.transact().state_vector();
        update = doc.transact().encode_state_as_update_v1(&fresh_state);
        if is_empty_update(&update) {
            return Ok(0);
        }
    }
}

const FENCE_RETRY_WAITS: [std::time::Duration; 3] = [
    std::time::Duration::from_millis(100),
    std::time::Duration::from_millis(200),
    std::time::Duration::from_millis(400),
];

fn is_empty_update(update: &[u8]) -> bool {
    use yrs::updates::decoder::Decode;
    yrs::Update::decode_v1(update).is_ok_and(|decoded| decoded.is_empty())
}

fn changed_at_the_same_time(object_id: &str, error: &Error) -> Error {
    Error::Other(format!(
        "Someone else changed {object_id} at the same time, and the server did not take this change. \
         Nothing was written; run the command again. The server said: {error}"
    ))
}

pub fn collab_version_of(data: &Value) -> Option<&str> {
    data.get("collab_version")
        .and_then(Value::as_str)
        .filter(|version| !version.is_empty())
}

#[derive(serde::Serialize)]
struct WebUpdate<'a> {
    collab_type: i64,
    doc_state: &'a [u8],
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<&'a str>,
}

fn web_update_body(
    update: &[u8],
    collab_type: i64,
    version: Option<&str>,
) -> serde_json::Result<Vec<u8>> {
    serde_json::to_vec(&WebUpdate {
        collab_type,
        doc_state: update,
        version,
    })
}

#[derive(Clone)]
pub struct CellField {
    pub id: String,
    pub name: String,
    pub field_type: i64,
    pub content: Value,
}

impl CellField {
    fn options(&self) -> Vec<Value> {
        let content = match &self.content {
            Value::String(raw) => serde_json::from_str(raw).unwrap_or_else(|_| json!({})),
            other => other.clone(),
        };
        content
            .get("options")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub fn option_id(&self, value: &str) -> std::result::Result<String, String> {
        let options = self.options();
        for opt in &options {
            let id = opt.get("id").and_then(Value::as_str);
            let name = opt.get("name").and_then(Value::as_str);
            if id == Some(value) || name == Some(value) {
                return Ok(id.unwrap_or_default().to_string());
            }
        }
        let names: Vec<String> = options
            .iter()
            .filter_map(|opt| opt.get("name").and_then(Value::as_str).map(str::to_string))
            .collect();
        Err(format!(
            "field '{}' has no option {value:?} (available: {})",
            self.name,
            names.join(", ")
        ))
    }
}

pub fn field_for<'a>(fields: &'a [CellField], key: &str) -> Result<&'a CellField> {
    let trimmed = key.trim();
    let by_id = fields.iter().find(|field| key == field.id);
    if let Some(field) = by_id.or_else(|| fields.iter().find(|f| trimmed == f.name.trim())) {
        return Ok(field);
    }
    let names: Vec<String> = fields
        .iter()
        .map(|field| format!("{:?}", field.name))
        .collect();
    Err(Error::Validation(format!(
        "No field {key:?} (fields: {}).",
        names.join(", ")
    )))
}

pub fn parse_fields(data: &Value) -> Vec<CellField> {
    let items = data.as_array().cloned().unwrap_or_default();
    let mut fields = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        let field_type = item
            .get("field_type")
            .or_else(|| item.get("field_type_id"))
            .and_then(Value::as_i64)
            .unwrap_or(FIELD_TYPE_RICH_TEXT);
        let content = item
            .get("type_option_data")
            .and_then(|tod| tod.get("content").cloned())
            .unwrap_or_else(|| json!({}));
        fields.push(CellField {
            id: id.to_string(),
            name: name.to_string(),
            field_type,
            content,
        });
    }
    fields
}

pub struct StagedCell {
    pub field: CellField,
    pub entries: JsonMap<String, Value>,
}

fn scalar_to_string(value: &Value) -> std::result::Result<String, String> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        Value::Null => Ok(String::new()),
        other => Err(format!("expected a string/number/bool value, got {other}")),
    }
}

fn value_as_names(value: &Value) -> std::result::Result<Vec<String>, String> {
    match value {
        Value::String(s) => Ok(vec![s.clone()]),
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => items.iter().map(scalar_to_string).collect(),
        other => Err(format!(
            "expected an option name or a list of option names, got {other}"
        )),
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month + 9).rem_euclid(12);
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_u32(s: &str, lo: u32, hi: u32) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: u32 = s.parse().ok()?;
    (lo..=hi).contains(&value).then_some(value)
}

fn zone_of_a_day(text: &str) -> Option<(&str, i64)> {
    let text = text.trim();
    if text.contains(['T', ' ']) {
        return None;
    }
    if let Some(day) = text.strip_suffix('Z') {
        return Some((day, 0));
    }
    let (day, zone) = text.split_at_checked(text.len().checked_sub("+00:00".len())?)?;
    let sign = match zone.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let (hours, minutes) = zone.get(1..)?.split_once(':')?;
    let hours = i64::from(parse_u32(hours, 0, 23)?);
    let minutes = i64::from(parse_u32(minutes, 0, 59)?);
    Some((day, sign * (hours * 3600 + minutes * 60)))
}

pub fn parse_iso_timestamp(s: &str) -> Option<i64> {
    if let Some((day, offset)) = zone_of_a_day(s) {
        let midnight = parse_iso_timestamp(day).filter(|_| zone_of_a_day(day).is_none())?;
        return Some(midnight - offset);
    }
    let s = s.trim();
    let (date_part, time_part) = match s.find(['T', ' ']) {
        Some(idx) => (&s[..idx], Some(&s[idx + 1..])),
        None => (s, None),
    };
    let mut date = date_part.split('-');
    let year: i64 = date.next()?.parse().ok()?;
    let month = parse_u32(date.next()?, 1, 12)? as i64;
    let day = parse_u32(date.next()?, 1, 31)? as i64;
    date.next().is_none().then_some(())?;
    jiff::civil::Date::new(
        i16::try_from(year).ok()?,
        i8::try_from(month).ok()?,
        i8::try_from(day).ok()?,
    )
    .ok()?;

    let (mut hour, mut minute, mut second, mut offset_secs) = (0i64, 0i64, 0i64, 0i64);
    if let Some(time_part) = time_part {
        let time_part = time_part.trim();
        let offset_idx = time_part
            .char_indices()
            .skip(1)
            .find(|(_, ch)| *ch == '+' || *ch == '-')
            .map(|(idx, _)| idx);
        let (hms, offset) = if let Some(zone) = time_part.strip_suffix('Z') {
            (zone, 0i64)
        } else if let Some(idx) = offset_idx {
            let sign = if time_part.as_bytes()[idx] == b'-' {
                -1
            } else {
                1
            };
            let (oh, om) = time_part[idx + 1..]
                .split_once(':')
                .unwrap_or((&time_part[idx + 1..], "0"));
            let oh = parse_u32(oh, 0, 23)?;
            let om = parse_u32(om, 0, 59)?;
            (
                &time_part[..idx],
                sign * ((oh as i64) * 3600 + (om as i64) * 60),
            )
        } else {
            (time_part, 0)
        };
        offset_secs = offset;
        let hms = hms.split('.').next().unwrap_or(hms);
        let mut parts = hms.split(':');
        hour = parse_u32(parts.next()?, 0, 23)? as i64;
        minute = parts.next().map_or(Some(0), |m| parse_u32(m, 0, 59))? as i64;
        second = parts.next().map_or(Some(0), |s| parse_u32(s, 0, 60))? as i64;
        parts.next().is_none().then_some(())?;
    }
    Some(
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
            - offset_secs,
    )
}

fn unix_seconds(value: &Value) -> std::result::Result<i64, String> {
    match value {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .ok_or_else(|| format!("not a unix timestamp: {n}")),
        Value::String(s) => {
            parse_iso_timestamp(s).ok_or_else(|| format!("not an ISO 8601 date/datetime: {s:?}"))
        }
        other => Err(format!("not a date value: {other}")),
    }
}

fn names_a_time_of_day(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| text.trim().contains(['T', ' ']))
}

const NOON: i64 = 12 * 3600;

fn names_a_moment(value: &Value) -> bool {
    names_a_time_of_day(value)
        || value
            .as_str()
            .is_none_or(|text| zone_of_a_day(text).is_some())
}

fn date_cell_seconds(value: &Value, include_time: bool) -> std::result::Result<i64, String> {
    let secs = unix_seconds(value)?;
    let day_alone = !include_time && !names_a_moment(value);
    Ok(if day_alone { secs + NOON } else { secs })
}

fn is_blank(value: &Value) -> bool {
    value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty())
}

fn cleared_date() -> JsonMap<String, Value> {
    JsonMap::from_iter([
        ("data".to_string(), json!("")),
        ("include_time".to_string(), json!(false)),
        ("is_range".to_string(), json!(false)),
    ])
}

pub(crate) fn new_short_id() -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-";
    uuid::Uuid::new_v4()
        .simple()
        .to_string()
        .bytes()
        .take(6)
        .map(|b| CHARS[(b % 64) as usize] as char)
        .collect()
}

fn encode_checklist(value: &Value, current: Option<&str>) -> std::result::Result<String, String> {
    let current: Value = current
        .filter(|raw| !raw.trim().is_empty())
        .map(|raw| serde_json::from_str(raw).unwrap_or_else(|_| json!({})))
        .unwrap_or_else(|| json!({}));
    let mut options: Vec<Value> = current
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut selected: Vec<Value> = current
        .get("selected_option_ids")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    fn name_of(opt: &Value) -> &str {
        opt.get("name").and_then(Value::as_str).unwrap_or("")
    }
    fn id_of(opt: &Value) -> &str {
        opt.get("id").and_then(Value::as_str).unwrap_or("")
    }
    let describe = |options: &[Value]| {
        options
            .iter()
            .map(|opt| format!("{:?}", name_of(opt)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let new_task = |name: &str| json!({"id": new_short_id(), "name": name, "color": "Purple"});
    let only_task = |name: &str,
                     change: &str,
                     options: &[Value]|
     -> std::result::Result<usize, String> {
        let matches: Vec<usize> = options
            .iter()
            .enumerate()
            .filter(|(_, opt)| name_of(opt) == name)
            .map(|(idx, _)| idx)
            .collect();
        match matches.as_slice() {
            [idx] => Ok(*idx),
            [] => Err(format!(
                "no checklist task {name:?} (tasks: {})",
                describe(options)
            )),
            many => Err(format!(
                "{} checklist tasks are named {name:?}, so {change:?} by name cannot tell them apart; \
                 give the whole checklist as a list in order instead, such as \
                 [{{\"name\":{name:?},\"done\":true}},{{\"name\":{name:?},\"done\":false}}]",
                many.len()
            )),
        }
    };

    match value {
        Value::Object(map) => {
            let known = ["add", "remove", "check", "uncheck"];
            if !known.iter().any(|key| map.contains_key(*key)) {
                return Err(
                    "checklist edits need one of {add, remove, check, uncheck: [task names]}"
                        .to_string(),
                );
            }
            for name in value_as_names(map.get("add").unwrap_or(&Value::Null))? {
                options.push(new_task(&name));
            }
            for name in value_as_names(map.get("remove").unwrap_or(&Value::Null))? {
                let removed = options.remove(only_task(&name, "remove", &options)?);
                let removed_id = id_of(&removed);
                selected.retain(|sel| sel.as_str() != Some(removed_id));
            }
            for name in value_as_names(map.get("check").unwrap_or(&Value::Null))? {
                let id = id_of(&options[only_task(&name, "check", &options)?]).to_string();
                if !selected.iter().any(|sel| sel.as_str() == Some(&id)) {
                    selected.push(json!(id));
                }
            }
            for name in value_as_names(map.get("uncheck").unwrap_or(&Value::Null))? {
                let id = id_of(&options[only_task(&name, "uncheck", &options)?]).to_string();
                selected.retain(|sel| sel.as_str() != Some(id.as_str()));
            }
        }
        Value::Array(items) => {
            let mut kept: Vec<Value> = Vec::with_capacity(items.len());
            let mut done: Vec<Value> = Vec::new();
            for item in items {
                let (name, is_done) = match item {
                    Value::String(name) => (name.clone(), false),
                    Value::Object(_) => {
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .ok_or_else(|| {
                                format!("checklist item {item} has no name")
                            })?
                            .to_string();
                        let is_done = item
                            .get("done")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        (name, is_done)
                    }
                    other => return Err(format!("checklist item must be a name or an object, got {other}")),
                };
                let opt = match options.iter().position(|opt| name_of(opt) == name.as_str()) {
                    Some(idx) => options.remove(idx),
                    None => new_task(&name),
                };
                if is_done {
                    done.push(json!(id_of(&opt)));
                }
                kept.push(opt);
            }
            options = kept;
            selected = done;
        }
        other => {
            return Err(format!(
                "checklist value must be a task list or a {{check, uncheck, add, remove}} dict, got {other}"
            ))
        }
    }
    serde_json::to_string(&json!({
        "options": options,
        "selected_option_ids": selected,
    }))
    .map_err(|e| e.to_string())
}

pub fn encode_cell(
    field: &CellField,
    value: &Value,
    current: Option<&str>,
) -> std::result::Result<JsonMap<String, Value>, String> {
    let field_err = |message: String| format!("Field {:?}: {message}", field.name);
    if READ_ONLY_FIELD_TYPES.contains(&field.field_type) {
        return Err(field_err(format!(
            "field type {} is computed and cannot be set",
            field.field_type
        )));
    }
    let data_cell = |data: std::result::Result<String, String>| -> std::result::Result<JsonMap<String, Value>, String> {
        let mut entries = JsonMap::new();
        entries.insert("data".to_string(), json!(data.map_err(field_err)?));
        Ok(entries)
    };
    match field.field_type {
        FIELD_TYPE_RICH_TEXT | FIELD_TYPE_NUMBER | FIELD_TYPE_URL => {
            if value.is_null() {
                data_cell(Ok(String::new()))
            } else {
                data_cell(scalar_to_string(value))
            }
        }
        FIELD_TYPE_SINGLE_SELECT => {
            let name = scalar_to_string(value).map_err(field_err)?;
            if name.is_empty() {
                data_cell(Ok(String::new()))
            } else {
                data_cell(field.option_id(&name))
            }
        }
        FIELD_TYPE_MULTI_SELECT => {
            let names = value_as_names(value).map_err(field_err)?;
            let mut ids = Vec::with_capacity(names.len());
            for name in &names {
                ids.push(field.option_id(name).map_err(field_err)?);
            }
            data_cell(Ok(ids.join(",")))
        }
        FIELD_TYPE_CHECKBOX => {
            let truthy = *value == Value::Bool(true)
                || value
                    .as_str()
                    .is_some_and(|s| ["yes", "true", "1"].contains(&s.to_lowercase().as_str()))
                || value.as_i64() == Some(1);
            data_cell(Ok(if truthy { "Yes" } else { "No" }.to_string()))
        }
        FIELD_TYPE_CHECKLIST => data_cell(encode_checklist(value, current)),
        FIELD_TYPE_TIME => data_cell(scalar_to_string(value)),
        FIELD_TYPE_PERSON => data_cell(value_as_names(value).map(|ids| json!(ids).to_string())),
        FIELD_TYPE_RELATION => {
            let ids = value_as_names(value).map_err(field_err)?;
            Ok(JsonMap::from_iter([("data".to_string(), json!(ids))]))
        }
        FIELD_TYPE_MEDIA => {
            let files: Vec<String> = value
                .as_array()
                .ok_or_else(|| field_err(format!("expected a list of files, got {value}")))?
                .iter()
                .map(Value::to_string)
                .collect();
            Ok(JsonMap::from_iter([("data".to_string(), json!(files))]))
        }
        FIELD_TYPE_DATE_TIME if is_blank(value) => Ok(cleared_date()),
        FIELD_TYPE_DATE_TIME => {
            let (start, end, include_time) = match value {
                Value::Object(map) => {
                    let start = map.get("start").cloned().ok_or_else(|| {
                        field_err("a date object needs a 'start' value".to_string())
                    })?;
                    let end = map.get("end").cloned().filter(|v| !v.is_null());
                    let include_time = map
                        .get("include_time")
                        .and_then(Value::as_bool)
                        .unwrap_or_else(|| {
                            names_a_time_of_day(&start)
                                || end.as_ref().is_some_and(names_a_time_of_day)
                        });
                    (start, end, include_time)
                }
                other => (other.clone(), None, names_a_time_of_day(other)),
            };
            let mut entries = JsonMap::new();
            entries.insert(
                "data".to_string(),
                json!(date_cell_seconds(&start, include_time)
                    .map_err(field_err)?
                    .to_string()),
            );
            entries.insert("include_time".to_string(), json!(include_time));
            entries.insert("is_range".to_string(), json!(end.is_some()));
            if let Some(end) = end {
                entries.insert(
                    "end_timestamp".to_string(),
                    json!(date_cell_seconds(&end, include_time)
                        .map_err(field_err)?
                        .to_string()),
                );
            }
            Ok(entries)
        }
        FIELD_TYPE_SUMMARY | FIELD_TYPE_TRANSLATE => Err(field_err(
            "the AI fills this cell, and appf cannot set it".to_string(),
        )),
        other => Err(field_err(format!(
            "field type {other} is not supported yet"
        ))),
    }
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

#[derive(Clone, Copy)]
pub(crate) enum Stamp {
    Text(i64),
    Number(i64),
}

impl Stamp {
    pub(crate) fn like(current: Option<&Out>) -> Stamp {
        match current {
            Some(Out::Any(Any::String(_))) => Stamp::Text(now_unix()),
            _ => Stamp::Number(now_unix()),
        }
    }

    pub(crate) fn any(self) -> Any {
        match self {
            Stamp::Text(secs) => Any::String(secs.to_string().into()),
            Stamp::Number(secs) => Any::from(secs),
        }
    }
}

pub(crate) fn expect_map(out: Out, what: &str) -> Result<MapRef> {
    match out {
        Out::YMap(map) => Ok(map),
        other => Err(Error::Other(format!(
            "collab path {what} is not a map (found {other:?})"
        ))),
    }
}

pub(crate) fn value_to_in(value: &Value) -> Result<In> {
    let any: Any = serde_json::from_value(value.clone())
        .map_err(|e| Error::Other(format!("cell value not representable in the collab: {e}")))?;
    Ok(In::from(any))
}

fn holds_a_list(field_type: i64) -> bool {
    matches!(field_type, FIELD_TYPE_RELATION | FIELD_TYPE_MEDIA)
}

fn cell_entry_to_in(value: &Value) -> Result<In> {
    match value {
        Value::Array(items) => {
            let items = items.iter().map(value_to_in).collect::<Result<Vec<In>>>()?;
            Ok(In::from(ArrayPrelim::from(items)))
        }
        other => value_to_in(other),
    }
}

fn refuse_nested_cell(
    cells: &MapRef,
    txn: &impl ReadTxn,
    staged: &StagedCell,
    row_id: &str,
) -> Result<()> {
    let field = &staged.field;
    let cell = match cells.get(txn, &field.id) {
        Some(Out::YMap(cell)) => cell,
        Some(other) => {
            let what = format!("The {} cell of row {row_id}", field.name);
            return refuse_nested_value(&other, txn, &what);
        }
        None => return Ok(()),
    };
    let end_is_removed =
        field.field_type == FIELD_TYPE_DATE_TIME && !staged.entries.contains_key("end_timestamp");
    let written = staged
        .entries
        .keys()
        .map(String::as_str)
        .chain(end_is_removed.then_some("end_timestamp"))
        .chain(["field_type", "source_field_type", "last_modified"]);
    for key in written {
        if let Some(value) = cell.get(txn, key) {
            if key == "data" && holds_a_list(field.field_type) && matches!(value, Out::YArray(_)) {
                continue;
            }
            let what = format!("The {key} entry of the {} cell of row {row_id}", field.name);
            refuse_nested_value(&value, txn, &what)?;
        }
    }
    Ok(())
}

pub fn mutate_row_cells(
    doc: &Doc,
    database_id: &str,
    staged: &[StagedCell],
    row_id: &str,
) -> Result<Vec<String>> {
    let root = doc.get_or_insert_map("data");
    let stamp;
    let row;
    {
        let txn = doc.transact();
        row = expect_map(
            root.get(&txn, "data").ok_or_else(|| {
                Error::Validation(format!(
                    "Database row {row_id} has no row data in its collab."
                ))
            })?,
            "root/data",
        )?;
        if let Some(database_of_row) = row.get(&txn, "database_id") {
            let database_of_row = plain_string(database_of_row);
            if database_of_row != database_id {
                return Err(Error::Validation(format!(
                    "Database row {row_id} belongs to database {database_of_row}."
                )));
            }
        }
        stamp = Stamp::like(row.get(&txn, "last_modified").as_ref());
        if let Some(value) = row.get(&txn, "last_modified") {
            let what = format!("The last_modified entry of row {row_id}");
            refuse_nested_value(&value, &txn, &what)?;
        }
        match row.get(&txn, "cells") {
            Some(Out::YMap(cells)) => {
                for staged in staged {
                    refuse_nested_cell(&cells, &txn, staged, row_id)?;
                }
            }
            Some(other) => {
                let what = format!("The cells entry of row {row_id}");
                refuse_nested_value(&other, &txn, &what)?;
            }
            None => {}
        }
    }

    let mut txn = doc.transact_mut();
    let cells: MapRef = match row.get(&txn, "cells") {
        Some(Out::YMap(map)) => map,
        _ => row.insert(
            &mut txn,
            "cells",
            MapPrelim::from_iter(Vec::<(&str, In)>::new()),
        ),
    };

    let mut updated = Vec::with_capacity(staged.len());
    for staged in staged {
        let field = &staged.field;
        updated.push(field.name.clone());
        let existing = match cells.get(&txn, &field.id) {
            Some(Out::YMap(map)) => Some(map),
            _ => None,
        };
        match existing {
            None => {
                let mut entries: Vec<(&str, In)> = staged
                    .entries
                    .iter()
                    .map(|(key, value)| cell_entry_to_in(value).map(|input| (key.as_str(), input)))
                    .collect::<Result<_>>()?;
                entries.push(("field_type", In::from(Any::from(field.field_type))));
                entries.push(("created_at", In::from(stamp.any())));
                entries.push(("last_modified", In::from(stamp.any())));
                cells.insert(&mut txn, field.id.as_str(), MapPrelim::from_iter(entries));
            }
            Some(cell) => {
                for (key, value) in &staged.entries {
                    cell.insert(&mut txn, key.as_str(), cell_entry_to_in(value)?);
                }
                if field.field_type == FIELD_TYPE_DATE_TIME
                    && !staged.entries.contains_key("end_timestamp")
                {
                    cell.remove(&mut txn, "end_timestamp");
                }
                cell.insert(
                    &mut txn,
                    "field_type",
                    In::from(Any::from(field.field_type)),
                );
                cell.remove(&mut txn, "source_field_type");
                cell.insert(&mut txn, "last_modified", In::from(stamp.any()));
            }
        }
    }
    row.insert(&mut txn, "last_modified", In::from(stamp.any()));
    txn.commit();
    Ok(updated)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DateCell {
    pub seconds: Option<i64>,
    pub include_time: bool,
    pub reminder_id: String,
}

impl DateCell {
    pub fn after(&self, entries: &JsonMap<String, Value>) -> DateCell {
        let seconds = match entries.get("data") {
            Some(data) => seconds_in(data),
            None => self.seconds,
        };
        DateCell {
            seconds,
            include_time: entries
                .get("include_time")
                .and_then(Value::as_bool)
                .unwrap_or(self.include_time),
            reminder_id: entries
                .get("reminder_id")
                .and_then(Value::as_str)
                .map_or_else(|| self.reminder_id.clone(), str::to_string),
        }
    }
}

fn seconds_in(value: &Value) -> Option<i64> {
    match value {
        Value::String(text) => text.trim().parse().ok(),
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|seconds| seconds as i64)),
        _ => None,
    }
}

fn row_cells_map(doc: &Doc) -> Option<MapRef> {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let Some(Out::YMap(row)) = root.get(&txn, "data") else {
        return None;
    };
    match row.get(&txn, "cells") {
        Some(Out::YMap(cells)) => Some(cells),
        _ => None,
    }
}

pub fn date_cell(doc: &Doc, field_id: &str) -> DateCell {
    let Some(cells) = row_cells_map(doc) else {
        return DateCell::default();
    };
    let txn = doc.transact();
    let Some(Out::YMap(cell)) = cells.get(&txn, field_id) else {
        return DateCell::default();
    };
    let entry = |key: &str| match cell.get(&txn, key) {
        Some(Out::Any(any)) => serde_json::to_value(&any).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    DateCell {
        seconds: seconds_in(&entry("data")),
        include_time: entry("include_time").as_bool().unwrap_or(false),
        reminder_id: entry("reminder_id")
            .as_str()
            .unwrap_or_default()
            .to_string(),
    }
}

pub fn link_reminders(doc: &Doc, row_id: &str, links: &[(String, String)]) -> Result<()> {
    if links.is_empty() {
        return Ok(());
    }
    let row = crate::collab_fields::row_map(doc, row_id)?;
    let cells = row_cells_map(doc).ok_or_else(|| {
        Error::Validation(format!("Database row {row_id} has no cells in its collab."))
    })?;
    let stamp = Stamp::like(row.get(&doc.transact(), "last_modified").as_ref());
    let mut txn = doc.transact_mut();
    for (field_id, reminder_id) in links {
        let Some(Out::YMap(cell)) = cells.get(&txn, field_id) else {
            return Err(Error::Validation(format!(
                "Database row {row_id} has no cell {field_id} to put a reminder on."
            )));
        };
        cell.insert(&mut txn, "reminder_id", reminder_id.as_str());
        cell.insert(&mut txn, "last_modified", In::from(stamp.any()));
    }
    row.insert(&mut txn, "last_modified", In::from(stamp.any()));
    Ok(())
}

pub fn current_cell_data(doc: &Doc, field_id: &str) -> Option<String> {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let row = match root.get(&txn, "data") {
        Some(Out::YMap(map)) => map,
        _ => return None,
    };
    let cells = match row.get(&txn, "cells") {
        Some(Out::YMap(map)) => map,
        _ => return None,
    };
    match cells.get(&txn, field_id) {
        Some(Out::YMap(cell)) => match cell.get(&txn, "data") {
            Some(Out::Any(any)) => Some(plain_string(Out::Any(any))),
            _ => None,
        },
        _ => None,
    }
}

pub fn set_collab_row_deleted(
    doc: &Doc,
    row_id: &str,
    deleted: bool,
    database_id: &str,
) -> Result<usize> {
    let root = doc.get_or_insert_map("data");
    let row_order_arrays: Vec<ArrayRef>;
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        row_order_arrays = view_maps(&database, &txn, database_id)?
            .iter()
            .filter_map(|view| match view.get(&txn, "row_orders") {
                Some(Out::YArray(array)) => Some(array),
                _ => None,
            })
            .collect();
    }

    let mut txn = doc.transact_mut();
    let mut touched = 0usize;
    for orders in &row_order_arrays {
        let matches: Vec<(u32, Value)> = orders
            .iter(&txn)
            .enumerate()
            .filter_map(|(index, out)| {
                let Out::Any(Any::Map(entry)) = out else {
                    return None;
                };
                if !matches!(entry.get("id"), Some(Any::String(id)) if id.as_ref() == row_id) {
                    return None;
                }
                let entry = serde_json::to_value(Any::Map(entry)).ok()?;
                Some((index as u32, entry))
            })
            .collect();
        for (index, mut entry) in matches {
            let was_deleted = entry
                .get("is_deleted")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            touched += 1;
            if was_deleted == deleted {
                continue;
            }
            if deleted {
                entry
                    .as_object_mut()
                    .map(|map| map.insert("is_deleted".to_string(), json!(true)));
            } else {
                entry.as_object_mut().map(|map| map.remove("is_deleted"));
            }
            let replacement: Any = serde_json::from_value(entry)
                .map_err(|e| Error::Other(format!("row_orders entry not encodable: {e}")))?;
            orders.remove(&mut txn, index);
            orders.insert(&mut txn, index, In::from(replacement));
        }
    }
    txn.commit();
    if touched == 0 {
        return Err(Error::Validation(format!(
            "Row {row_id} is not in any view of database {database_id}."
        )));
    }
    Ok(touched)
}

pub(crate) fn database_map(root: &MapRef, txn: &impl ReadTxn, database_id: &str) -> Result<MapRef> {
    expect_map(
        root.get(txn, "database").ok_or_else(|| {
            Error::Other(format!(
                "Database collab {database_id} has no data/database map."
            ))
        })?,
        "root/database",
    )
}

pub(crate) fn view_maps(
    database: &MapRef,
    txn: &impl ReadTxn,
    database_id: &str,
) -> Result<Vec<MapRef>> {
    let views = expect_map(
        database.get(txn, "views").ok_or_else(|| {
            Error::Other(format!(
                "Database collab {database_id} has no database/views map."
            ))
        })?,
        "database/views",
    )?;
    Ok(views
        .iter(txn)
        .filter_map(|(_, out)| match out {
            Out::YMap(view) => Some(view),
            _ => None,
        })
        .collect())
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RowInViews {
    pub views: usize,
    pub shown: usize,
    pub hidden: usize,
}

pub fn row_in_views(doc: &Doc, row_id: &str, database_id: &str) -> Result<RowInViews> {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let database = database_map(&root, &txn, database_id)?;
    let mut state = RowInViews::default();
    for view in view_maps(&database, &txn, database_id)? {
        state.views += 1;
        let Some(Out::YArray(orders)) = view.get(&txn, "row_orders") else {
            continue;
        };
        let mut shown = false;
        let mut hidden = false;
        for out in orders.iter(&txn) {
            let Out::Any(Any::Map(entry)) = out else {
                continue;
            };
            if !matches!(entry.get("id"), Some(Any::String(id)) if id.as_ref() == row_id) {
                continue;
            }
            if matches!(entry.get("is_deleted"), Some(Any::Bool(true))) {
                hidden = true;
            } else {
                shown = true;
            }
        }
        if shown {
            state.shown += 1;
        } else if hidden {
            state.hidden += 1;
        }
    }
    Ok(state)
}

pub(crate) fn field_of_database(
    database: &MapRef,
    txn: &impl ReadTxn,
    database_id: &str,
    field_id: &str,
) -> Result<(MapRef, MapRef)> {
    let fields = expect_map(
        database.get(txn, "fields").ok_or_else(|| {
            Error::Other(format!(
                "Database collab {database_id} has no database/fields map."
            ))
        })?,
        "database/fields",
    )?;
    match fields.get(txn, field_id) {
        Some(Out::YMap(field)) => Ok((fields, field)),
        Some(_) => Err(Error::Validation(format!(
            "Field {field_id} of database {database_id} is not stored as a field (no changes were written)."
        ))),
        None => Err(Error::Validation(format!(
            "Database {database_id} has no field {field_id}."
        ))),
    }
}

pub(crate) fn refuse_deep_field(field: &MapRef, txn: &impl ReadTxn, field_id: &str) -> Result<()> {
    for (key, value) in field.iter(txn) {
        match (key, &value) {
            ("type_option", Out::YMap(options)) => {
                for (type_key, option) in options.iter(txn) {
                    let what = format!("The type option {type_key} of field {field_id}");
                    refuse_nested_value(&option, txn, &what)?;
                }
            }
            _ => {
                let what = format!("The {key} entry of field {field_id}");
                refuse_nested_value(&value, txn, &what)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn names_field(out: &Out, txn: &impl ReadTxn, key: &str, field_id: &str) -> bool {
    match out {
        Out::Any(Any::Map(entry)) => {
            matches!(entry.get(key), Some(Any::String(id)) if id.as_ref() == field_id)
        }
        Out::YMap(entry) => {
            matches!(entry.get(txn, key), Some(Out::Any(Any::String(id))) if id.as_ref() == field_id)
        }
        _ => false,
    }
}

pub(crate) fn entries_of_field(
    array: &ArrayRef,
    txn: &impl ReadTxn,
    key: &str,
    field_id: &str,
    what: &str,
) -> Result<Vec<u32>> {
    let mut found = Vec::new();
    for (index, out) in array.iter(txn).enumerate() {
        if names_field(&out, txn, key, field_id) {
            refuse_nested_value(&out, txn, what)?;
            let index = u32::try_from(index).map_err(|_| {
                Error::Other(format!(
                    "{what} sits too far down its list (no changes were written)."
                ))
            })?;
            found.push(index);
        }
    }
    Ok(found)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct FieldRemoval {
    pub views: usize,
    pub field_orders: usize,
    pub field_settings: usize,
    pub filters: usize,
    pub sorts: usize,
    pub groups_left: usize,
}

pub fn delete_database_field(doc: &Doc, database_id: &str, field_id: &str) -> Result<FieldRemoval> {
    let root = doc.get_or_insert_map("data");
    let fields;
    let mut cuts: Vec<(ArrayRef, Vec<u32>)> = Vec::new();
    let mut settings_with_field: Vec<MapRef> = Vec::new();
    let mut removal = FieldRemoval::default();
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        let (all_fields, field) = field_of_database(&database, &txn, database_id, field_id)?;
        fields = all_fields;
        if matches!(
            field.get(&txn, "is_primary"),
            Some(Out::Any(Any::Bool(true)))
        ) {
            return Err(Error::Validation(format!(
                "Field {field_id} is the primary field of database {database_id} and cannot be deleted."
            )));
        }
        refuse_deep_field(&field, &txn, field_id)?;
        for view in view_maps(&database, &txn, database_id)? {
            removal.views += 1;
            if let Some(Out::YArray(orders)) = view.get(&txn, "field_orders") {
                let what = format!("A field order of field {field_id}");
                let cut = entries_of_field(&orders, &txn, "id", field_id, &what)?;
                removal.field_orders += cut.len();
                cuts.push((orders, cut));
            }
            if let Some(Out::YArray(filters)) = view.get(&txn, "filters") {
                let what = format!("A filter on field {field_id}");
                let cut = entries_of_field(&filters, &txn, "field_id", field_id, &what)?;
                removal.filters += cut.len();
                cuts.push((filters, cut));
            }
            if let Some(Out::YArray(sorts)) = view.get(&txn, "sorts") {
                let what = format!("A sort on field {field_id}");
                let cut = entries_of_field(&sorts, &txn, "field_id", field_id, &what)?;
                removal.sorts += cut.len();
                cuts.push((sorts, cut));
            }
            if let Some(Out::YArray(groups)) = view.get(&txn, "groups") {
                removal.groups_left += groups
                    .iter(&txn)
                    .filter(|out| names_field(out, &txn, "field_id", field_id))
                    .count();
            }
            if let Some(Out::YMap(settings)) = view.get(&txn, "field_settings") {
                if let Some(setting) = settings.get(&txn, field_id) {
                    let what = format!("The view settings of field {field_id}");
                    refuse_nested_value(&setting, &txn, &what)?;
                    removal.field_settings += 1;
                    settings_with_field.push(settings);
                }
            }
        }
    }

    let mut txn = doc.transact_mut();
    for (array, cut) in &cuts {
        for index in cut.iter().rev() {
            array.remove(&mut txn, *index);
        }
    }
    for settings in &settings_with_field {
        settings.remove(&mut txn, field_id);
    }
    fields.remove(&mut txn, field_id);
    txn.commit();
    Ok(removal)
}

pub fn rename_database_field(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    new_name: &str,
) -> Result<()> {
    let root = doc.get_or_insert_map("data");
    let field;
    let stamp;
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        field = field_of_database(&database, &txn, database_id, field_id)?.1;
        for key in ["name", "last_modified"] {
            if let Some(value) = field.get(&txn, key) {
                let what = format!("The {key} entry of field {field_id}");
                refuse_nested_value(&value, &txn, &what)?;
            }
        }
        stamp = Stamp::like(field.get(&txn, "last_modified").as_ref());
    }
    let mut txn = doc.transact_mut();
    field.insert(&mut txn, "last_modified", In::from(stamp.any()));
    field.insert(&mut txn, "name", In::from(new_name));
    txn.commit();
    Ok(())
}

const DASHBOARD_SETTINGS_KEY: &str = "9";

pub fn seed_dashboard(doc: &Doc, database_id: &str, view_id: &str) -> Result<()> {
    let root = doc.get_or_insert_map("data");
    let view = {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        let views = database.get(&txn, "views");
        match views {
            Some(Out::YMap(views)) => views.get(&txn, view_id),
            _ => None,
        }
    };
    let Some(Out::YMap(view)) = view else {
        return Err(Error::Other(format!(
            "Database {database_id} has no view {view_id}."
        )));
    };
    let mut txn = doc.transact_mut();
    let settings: MapRef = view.get_or_init(&mut txn, "layout_settings");
    let dashboard: MapRef = settings.get_or_init(&mut txn, DASHBOARD_SETTINGS_KEY);
    for key in ["rows", "global_filters"] {
        if !dashboard.contains_key(&txn, key) {
            dashboard.insert(&mut txn, key, Any::Array(Vec::new().into()));
        }
    }
    Ok(())
}

const OPTION_COLORS: [&str; 9] = [
    "Purple",
    "Pink",
    "LightPink",
    "Orange",
    "Yellow",
    "Lime",
    "Green",
    "Aqua",
    "Blue",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedOption {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct OptionsAdded {
    pub added: Vec<AddedOption>,
    pub existing: Vec<String>,
    pub board_columns: usize,
}

fn least_used_color(options: &[Value]) -> &'static str {
    let used = |color: &str| {
        options
            .iter()
            .filter(|opt| opt.get("color").and_then(Value::as_str) == Some(color))
            .count()
    };
    OPTION_COLORS
        .iter()
        .copied()
        .min_by_key(|color| used(color))
        .unwrap_or("Purple")
}

pub fn with_select_options(mut options: Vec<Value>, names: &[String]) -> Vec<Value> {
    for name in names {
        let is_known = options
            .iter()
            .any(|option| option.get("name").and_then(Value::as_str) == Some(name));
        if !is_known {
            let color = least_used_color(&options);
            options.push(json!({"id": new_short_id(), "name": name, "color": color}));
        }
    }
    options
}

pub(crate) fn stored_number(out: Option<Out>) -> Option<i64> {
    match out {
        Some(Out::Any(any @ Any::Number(_))) => serde_json::to_value(&any).ok()?.as_i64(),
        Some(Out::Any(Any::String(text))) => text.parse().ok(),
        _ => None,
    }
}

pub(crate) fn not_as_expected(what: &str) -> Error {
    Error::Validation(format!(
        "{what} is not stored the way appf expects (no changes were written)."
    ))
}

pub fn add_select_options(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    names: &[String],
) -> Result<OptionsAdded> {
    let root = doc.get_or_insert_map("data");
    let field;
    let type_key;
    let type_options;
    let option_map;
    let mut content;
    let mut options;
    let mut columns: Vec<ArrayRef> = Vec::new();
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        field = field_of_database(&database, &txn, database_id, field_id)?.1;
        let field_type = stored_number(field.get(&txn, "ty"));
        if !matches!(
            field_type,
            Some(FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT)
        ) {
            return Err(Error::Validation(format!(
                "Field {field_id} is not a select or multi select field, so it has no options."
            )));
        }
        type_key = field_type.unwrap_or(FIELD_TYPE_SINGLE_SELECT).to_string();
        type_options = match field.get(&txn, "type_option") {
            Some(Out::YMap(map)) => Some(map),
            None => None,
            Some(_) => {
                return Err(not_as_expected(&format!(
                    "The type option of field {field_id}"
                )))
            }
        };
        option_map = match type_options
            .as_ref()
            .and_then(|map| map.get(&txn, &type_key))
        {
            Some(Out::YMap(map)) => Some(map),
            None => None,
            Some(_) => {
                return Err(not_as_expected(&format!(
                    "The type option of field {field_id}"
                )))
            }
        };
        content = match option_map.as_ref().and_then(|map| map.get(&txn, "content")) {
            Some(Out::Any(Any::String(raw))) => serde_json::from_str::<Value>(&raw)
                .ok()
                .filter(Value::is_object)
                .ok_or_else(|| not_as_expected(&format!("The option list of field {field_id}")))?,
            None => json!({"disable_color": false, "options": []}),
            Some(other) => {
                let what = format!("The option list of field {field_id}");
                refuse_nested_value(&other, &txn, &what)?;
                return Err(not_as_expected(&what));
            }
        };
        options = match content.get("options") {
            Some(Value::Array(list)) => list.clone(),
            None => Vec::new(),
            Some(_) => {
                return Err(not_as_expected(&format!(
                    "The option list of field {field_id}"
                )))
            }
        };
        for view in view_maps(&database, &txn, database_id)? {
            let Some(Out::YArray(groups)) = view.get(&txn, "groups") else {
                continue;
            };
            let grouping = groups.iter(&txn).find_map(|out| match out {
                Out::YMap(group)
                    if names_field(&Out::YMap(group.clone()), &txn, "field_id", field_id) =>
                {
                    Some(group)
                }
                _ => None,
            });
            if let Some(Out::YArray(list)) = grouping.and_then(|group| group.get(&txn, "groups")) {
                columns.push(list);
            }
        }
    }

    let mut result = OptionsAdded::default();
    for name in names {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Validation(
                "An option name must not be empty.".into(),
            ));
        }
        let known = options
            .iter()
            .any(|opt| opt.get("name").and_then(Value::as_str) == Some(name));
        if known {
            if !result.existing.iter().any(|seen| seen == name) {
                result.existing.push(name.to_string());
            }
            continue;
        }
        let mut id = new_short_id();
        while options
            .iter()
            .any(|opt| opt.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            id = new_short_id();
        }
        let color = least_used_color(&options);
        options.push(json!({"id": id, "name": name, "color": color}));
        result.added.push(AddedOption {
            id,
            name: name.to_string(),
            color: color.to_string(),
        });
    }
    if result.added.is_empty() {
        return Ok(result);
    }
    if let Some(object) = content.as_object_mut() {
        object.insert("options".into(), Value::Array(options));
    }
    let raw = content.to_string();

    let mut txn = doc.transact_mut();
    let type_options = match type_options {
        Some(map) => map,
        None => field.insert(&mut txn, "type_option", MapPrelim::default()),
    };
    let option_map = match option_map {
        Some(map) => map,
        None => type_options.insert(&mut txn, type_key.as_str(), MapPrelim::default()),
    };
    option_map.insert(&mut txn, "content", raw);
    for list in &columns {
        for option in &result.added {
            let column = list.push_back(&mut txn, MapPrelim::default());
            column.insert(&mut txn, "id", option.id.as_str());
            column.insert(&mut txn, "visible", true);
            result.board_columns += 1;
        }
    }
    txn.commit();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use yrs::updates::decoder::Decode;
    use yrs::Update;

    use super::*;

    #[test]
    fn web_update_body_is_the_json_object_with_every_byte_as_a_number() {
        let update: Vec<u8> = (0..=255).collect();
        let as_value = json!({
            "doc_state": update.iter().map(|b| json!(*b)).collect::<Vec<_>>(),
            "collab_type": COLLAB_TYPE_DATABASE,
        });
        let body = web_update_body(&update, COLLAB_TYPE_DATABASE, None).unwrap();
        assert_eq!(body, serde_json::to_vec(&as_value).unwrap());
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), as_value);
    }

    #[test]
    fn web_update_body_names_the_version_of_a_restored_collab() {
        let body =
            web_update_body(&[1, 2], 0, Some("01a28486-1700-7e40-9b96-76b8d3d6847b")).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"collab_type": 0, "doc_state": [1, 2], "version": "01a28486-1700-7e40-9b96-76b8d3d6847b"})
        );
    }

    #[test]
    fn the_collab_version_is_read_only_when_the_server_sends_one() {
        assert_eq!(
            collab_version_of(&json!({"collab_version": "v1"})),
            Some("v1")
        );
        assert_eq!(collab_version_of(&json!({"collab_version": null})), None);
        assert_eq!(collab_version_of(&json!({"version": 0})), None);
    }

    fn field(id: &str, name: &str, field_type: i64, content: Value) -> CellField {
        CellField {
            id: id.to_string(),
            name: name.to_string(),
            field_type,
            content,
        }
    }

    fn status_field() -> CellField {
        field(
            "S",
            "Status",
            FIELD_TYPE_SINGLE_SELECT,
            json!({"options": [{"id": "b", "name": "Backlog"}, {"id": "d", "name": "Doing"}]}),
        )
    }

    fn multi_field() -> CellField {
        field(
            "K",
            "Kategori ",
            FIELD_TYPE_MULTI_SELECT,
            json!({"options": [{"id": "t", "name": "theme"}, {"id": "f", "name": "features"}]}),
        )
    }

    fn empty_map() -> MapPrelim {
        MapPrelim::from_iter(Vec::<(&str, In)>::new())
    }

    fn any_json(value: Value) -> In {
        In::from(serde_json::from_value::<Any>(value).unwrap())
    }

    fn clone_doc(doc: &Doc) -> Doc {
        let bytes = doc
            .transact()
            .encode_state_as_update_v1(&StateVector::default());
        let clone = Doc::new();
        clone
            .transact_mut()
            .apply_update(Update::decode_v1(&bytes).unwrap())
            .unwrap();
        clone
    }

    fn out_json(out: &Out) -> Value {
        match out {
            Out::Any(any) => serde_json::to_value(any).unwrap(),
            other => json!(format!("{other:?}")),
        }
    }

    fn read_cell(doc: &Doc, cell_id: &str) -> serde_json::Map<String, Value> {
        let root = doc.get_or_insert_map("data");
        let txn = doc.transact();
        let Some(Out::YMap(row)) = root.get(&txn, "data") else {
            panic!("no row map");
        };
        let Some(Out::YMap(cells)) = row.get(&txn, "cells") else {
            panic!("no cells map");
        };
        let Some(Out::YMap(cell)) = cells.get(&txn, cell_id) else {
            panic!("no cell {cell_id}");
        };
        cell.iter(&txn)
            .map(|(key, out)| (key.to_string(), out_json(&out)))
            .collect()
    }

    fn read_row_key(doc: &Doc, key: &str) -> Value {
        let root = doc.get_or_insert_map("data");
        let txn = doc.transact();
        let Some(Out::YMap(row)) = root.get(&txn, "data") else {
            panic!("no row map");
        };
        out_json(&row.get(&txn, key).expect("row key"))
    }

    fn row_orders_json(doc: &Doc) -> Vec<Value> {
        let root = doc.get_or_insert_map("data");
        let txn = doc.transact();
        let Some(Out::YMap(database)) = root.get(&txn, "database") else {
            panic!("no database map");
        };
        let Some(Out::YMap(views)) = database.get(&txn, "views") else {
            panic!("no views map");
        };
        views
            .iter(&txn)
            .map(|(_, out)| {
                let Out::YMap(view) = out else {
                    panic!("view is not a map");
                };
                let Some(Out::YArray(orders)) = view.get(&txn, "row_orders") else {
                    panic!("no row_orders");
                };
                Value::Array(orders.iter(&txn).map(|out| out_json(&out)).collect())
            })
            .collect()
    }

    fn row_doc() -> Doc {
        let doc = Doc::new();
        {
            let root = doc.get_or_insert_map("data");
            let mut txn = doc.transact_mut();
            let row = root.insert(&mut txn, "data", empty_map());
            row.insert(&mut txn, "id", In::from("R"));
            row.insert(&mut txn, "database_id", In::from("DB"));
            row.insert(&mut txn, "last_modified", In::from("100"));
            let cells = row.insert(&mut txn, "cells", empty_map());
            cells.insert(
                &mut txn,
                "S",
                MapPrelim::from([
                    ("data", In::from("b")),
                    ("field_type", any_json(json!(3))),
                    ("last_modified", In::from("100")),
                    ("source_field_type", any_json(json!(0))),
                ]),
            );
            txn.commit();
        }
        doc
    }

    fn db_doc() -> Doc {
        let doc = Doc::new();
        {
            let root = doc.get_or_insert_map("data");
            let mut txn = doc.transact_mut();
            let database = root.insert(&mut txn, "database", empty_map());
            let views = database.insert(&mut txn, "views", empty_map());
            for view_id in ["v1", "v2"] {
                let view = views.insert(&mut txn, view_id, empty_map());
                view.insert(
                    &mut txn,
                    "row_orders",
                    yrs::ArrayPrelim::from([
                        any_json(json!({"id": "A", "height": 36.0})),
                        any_json(json!({"id": "R", "height": 30.0})),
                    ]),
                );
            }
            txn.commit();
        }
        doc
    }

    #[test]
    fn select_by_name_and_unknown_option() {
        assert_eq!(
            encode_cell(&status_field(), &json!("Doing"), None).unwrap()["data"],
            json!("d")
        );
        assert_eq!(
            encode_cell(&multi_field(), &json!(["theme", "features"]), None).unwrap()["data"],
            json!("t,f")
        );
        let err = encode_cell(&status_field(), &json!("Nope"), None).unwrap_err();
        assert!(err.contains("Backlog"), "{err}");
    }

    #[test]
    fn checkbox_and_readonly() {
        let done = field("X", "Done", FIELD_TYPE_CHECKBOX, json!({}));
        assert_eq!(
            encode_cell(&done, &json!(true), None).unwrap()["data"],
            json!("Yes")
        );
        assert_eq!(
            encode_cell(&done, &json!("no"), None).unwrap()["data"],
            json!("No")
        );
        let computed = field("M", "Last modified", 8, json!({}));
        assert!(encode_cell(&computed, &json!("x"), None).is_err());
    }

    #[test]
    fn date_range() {
        let due = field("D", "Due Date", FIELD_TYPE_DATE_TIME, json!({}));
        let cell = encode_cell(
            &due,
            &json!({"start": "2026-10-01", "end": "2026-10-03"}),
            None,
        )
        .unwrap();
        assert_eq!(cell["data"], json!("1790856000"));
        assert_eq!(cell["end_timestamp"], json!("1791028800"));
        assert_eq!(cell["is_range"], json!(true));
        assert_eq!(cell["include_time"], json!(false));
    }

    #[test]
    fn a_date_shows_its_time_only_when_the_value_has_one() {
        let due = field("D", "Due", FIELD_TYPE_DATE_TIME, json!({}));
        for (value, shown) in [
            (json!("2026-12-24"), false),
            (json!(" 2026-12-24 "), false),
            (json!("2026-12-24T10:00:00"), true),
            (json!("2026-12-24 10:00"), true),
            (json!("2026-12-24T00:00:00Z"), true),
            (json!({"start": "2026-12-24"}), false),
            (json!({"start": "2026-12-24T10:00:00"}), true),
            (
                json!({"start": "2026-12-24", "end": "2026-12-25T10:00"}),
                true,
            ),
            (
                json!({"start": "2026-12-24T10:00", "include_time": false}),
                false,
            ),
            (json!({"start": "2026-12-24", "include_time": true}), true),
        ] {
            let cell = encode_cell(&due, &value, None).unwrap();
            assert_eq!(cell["include_time"], json!(shown), "{value}");
        }
    }

    #[test]
    fn a_date_without_a_time_is_stored_at_noon_utc_so_it_keeps_its_day_in_other_zones() {
        let due = field("D", "Due", FIELD_TYPE_DATE_TIME, json!({}));
        let noon = json!("1798113600");
        for value in [json!("2026-12-24"), json!({"start": "2026-12-24"})] {
            assert_eq!(
                encode_cell(&due, &value, None).unwrap()["data"],
                noon,
                "{value}"
            );
        }
        for (value, stored) in [
            (json!("2026-12-24T00:00:00Z"), "1798070400"),
            (
                json!({"start": "2026-12-24", "include_time": true}),
                "1798070400",
            ),
            (json!(1_798_070_400_i64), "1798070400"),
        ] {
            assert_eq!(
                encode_cell(&due, &value, None).unwrap()["data"],
                json!(stored),
                "{value}"
            );
        }
    }

    #[test]
    fn a_date_with_a_zone_and_no_time_is_the_midnight_of_that_zone_and_shows_no_time() {
        let due = field("D", "Due", FIELD_TYPE_DATE_TIME, json!({}));
        for (value, stored) in [
            ("2025-04-06Z", 1_743_897_600_i64),
            ("2025-04-06+00:00", 1_743_897_600),
            ("2025-04-06+08:00", 1_743_868_800),
            (" 2025-04-06-05:30 ", 1_743_917_400),
        ] {
            for given in [json!(value), json!({"start": value})] {
                let cell = encode_cell(&due, &given, None).unwrap();
                assert_eq!(cell["data"], json!(stored.to_string()), "{given}");
                assert_eq!(cell["include_time"], json!(false), "{given}");
            }
        }
        let range = json!({"start": "2025-04-06+08:00", "end": "2025-04-07+08:00"});
        let cell = encode_cell(&due, &range, None).unwrap();
        assert_eq!(cell["end_timestamp"], json!("1743955200"));
        assert_eq!(cell["include_time"], json!(false));
    }

    #[test]
    fn a_date_with_a_zone_that_is_none_is_refused() {
        let due = field("D", "Due", FIELD_TYPE_DATE_TIME, json!({}));
        for value in [
            "2025-04-06+8",
            "2025-04-06+25:00",
            "2025-04-06+08:60",
            "2025-04-06ZZ",
            "2025-04-06+08:00Z",
            "2025-04-06+08:00+08:00",
            "Z",
            "é+08:00",
            "１２３４５",
        ] {
            assert!(encode_cell(&due, &json!(value), None).is_err(), "{value}");
        }
    }

    #[test]
    fn an_empty_date_clears_the_cell() {
        let due = field("D", "Due", FIELD_TYPE_DATE_TIME, json!({}));
        for value in [json!(""), json!("  "), json!(null)] {
            let cell = encode_cell(&due, &value, None).unwrap();
            assert_eq!(
                Value::Object(cell),
                json!({"data": "", "include_time": false, "is_range": false})
            );
        }
        assert!(encode_cell(&due, &json!({"start": ""}), None).is_err());
        assert!(encode_cell(&due, &json!("soon"), None).is_err());
    }

    #[test]
    fn checklist_toggle_keeps_ids_and_rejects_unknown() {
        let tasks = field("C", "Tasks", FIELD_TYPE_CHECKLIST, json!({}));
        let current = json!({
            "options": [{"id": "a1", "name": "one", "color": "Purple"},
                        {"id": "b2", "name": "two", "color": "Purple"}],
            "selected_option_ids": ["a1"],
        })
        .to_string();
        let entries = encode_cell(
            &tasks,
            &json!({"check": ["two"], "uncheck": ["one"]}),
            Some(&current),
        )
        .unwrap();
        let out: Value = serde_json::from_str(entries["data"].as_str().unwrap()).unwrap();
        let ids: Vec<&str> = out["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["a1", "b2"]);
        assert_eq!(out["selected_option_ids"], json!(["b2"]));
        let err = encode_cell(&tasks, &json!({"check": ["three"]}), Some(&current)).unwrap_err();
        assert!(err.contains("three"), "{err}");
    }

    #[test]
    fn checklist_replace_generates_ids() {
        let tasks = field("C", "Tasks", FIELD_TYPE_CHECKLIST, json!({}));
        let entries =
            encode_cell(&tasks, &json!(["x", {"name": "y", "done": true}]), None).unwrap();
        let out: Value = serde_json::from_str(entries["data"].as_str().unwrap()).unwrap();
        let options = out["options"].as_array().unwrap();
        assert!(options.iter().all(|o| o["id"].as_str().unwrap().len() == 6));
        assert_eq!(out["selected_option_ids"], json!([options[1]["id"]]));
    }

    fn checklist_of(entries: &JsonMap<String, Value>) -> (Vec<(String, String)>, Value) {
        let out: Value = serde_json::from_str(entries["data"].as_str().unwrap()).unwrap();
        let tasks = out["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| {
                (
                    o["id"].as_str().unwrap().to_string(),
                    o["name"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        (tasks, out["selected_option_ids"].clone())
    }

    fn two_tasks_named_x() -> String {
        json!({
            "options": [{"id": "a1", "name": "x", "color": "Purple"},
                        {"id": "b2", "name": "y", "color": "Purple"},
                        {"id": "c3", "name": "x", "color": "Purple"}],
            "selected_option_ids": ["c3"],
        })
        .to_string()
    }

    #[test]
    fn a_checklist_list_keeps_two_tasks_of_the_same_name() {
        let tasks = field("C", "Tasks", FIELD_TYPE_CHECKLIST, json!({}));
        let entries = encode_cell(&tasks, &json!(["x", "x"]), None).unwrap();
        let (options, selected) = checklist_of(&entries);
        assert_eq!(options.len(), 2);
        assert_ne!(options[0].0, options[1].0);
        assert_eq!(selected, json!([]));

        let entries =
            encode_cell(&tasks, &json!(["x", {"name": "x", "done": true}]), None).unwrap();
        let (options, selected) = checklist_of(&entries);
        assert_eq!(options.len(), 2);
        assert_eq!(selected, json!([options[1].0]));
    }

    #[test]
    fn a_rewritten_checklist_keeps_the_ids_of_tasks_of_the_same_name_in_order() {
        let tasks = field("C", "Tasks", FIELD_TYPE_CHECKLIST, json!({}));
        let current = two_tasks_named_x();
        let entries = encode_cell(
            &tasks,
            &json!([{"name": "x", "done": true}, "x", "x", "y"]),
            Some(&current),
        )
        .unwrap();
        let (options, selected) = checklist_of(&entries);
        let ids: Vec<&str> = options.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(&ids[..2], ["a1", "c3"]);
        assert!(!["a1", "b2", "c3"].contains(&ids[2]));
        assert_eq!(ids[3], "b2");
        assert_eq!(selected, json!(["a1"]));
    }

    #[test]
    fn checklist_add_appends_a_task_even_when_the_name_is_there() {
        let tasks = field("C", "Tasks", FIELD_TYPE_CHECKLIST, json!({}));
        let current = two_tasks_named_x();
        let entries = encode_cell(&tasks, &json!({"add": ["y"]}), Some(&current)).unwrap();
        let (options, selected) = checklist_of(&entries);
        let names: Vec<&str> = options.iter().map(|(_, name)| name.as_str()).collect();
        assert_eq!(names, ["x", "y", "x", "y"]);
        assert!(!["a1", "b2", "c3"].contains(&options[3].0.as_str()));
        assert_eq!(selected, json!(["c3"]));
    }

    #[test]
    fn checklist_check_of_a_name_two_tasks_share_is_refused_and_says_so() {
        let tasks = field("C", "Tasks", FIELD_TYPE_CHECKLIST, json!({}));
        let current = two_tasks_named_x();
        for change in [
            json!({"check": ["x"]}),
            json!({"uncheck": ["x"]}),
            json!({"remove": ["x"]}),
        ] {
            let err = encode_cell(&tasks, &change, Some(&current)).unwrap_err();
            assert!(err.contains("2 checklist tasks are named \"x\""), "{err}");
            assert!(err.contains("list"), "{err}");
        }
        let entries = encode_cell(&tasks, &json!({"check": ["y"]}), Some(&current)).unwrap();
        let (_, selected) = checklist_of(&entries);
        assert_eq!(selected, json!(["c3", "b2"]));
    }

    #[test]
    fn single_select_rejects_non_scalar_instead_of_clearing() {
        let err = encode_cell(&status_field(), &json!({"id": "b"}), None).unwrap_err();
        assert!(err.contains("expected a string/number/bool value"), "{err}");
        let err = encode_cell(&status_field(), &json!(["Doing"]), None).unwrap_err();
        assert!(err.contains("expected a string/number/bool value"), "{err}");
        assert_eq!(
            encode_cell(&status_field(), &json!(null), None).unwrap()["data"],
            json!("")
        );
    }

    #[test]
    fn iso_timestamp_parse() {
        assert_eq!(parse_iso_timestamp("2026-10-01"), Some(1_790_812_800));
        assert_eq!(
            parse_iso_timestamp("2026-10-01T00:00:00Z"),
            Some(1_790_812_800)
        );
        assert_eq!(
            parse_iso_timestamp("2026-10-01T08:00:00+08:00"),
            Some(1_790_812_800)
        );
        assert_eq!(parse_iso_timestamp("2026-10-01 02:30"), Some(1_790_821_800));
        assert_eq!(parse_iso_timestamp("not a date"), None);
        assert_eq!(parse_iso_timestamp("2026/10/01"), None);
        assert_eq!(parse_iso_timestamp("2026-13-01"), None);
        assert_eq!(parse_iso_timestamp("2026-10-01T"), None);
        assert_eq!(parse_iso_timestamp("2026-10-01T "), None);
        assert_eq!(parse_iso_timestamp("2026-10-01T１2:00"), None);
        assert_eq!(parse_iso_timestamp("2026-10-01T１2:00+05:00"), None);
        assert_eq!(parse_iso_timestamp("2026-10-01T　"), None);
        assert_eq!(
            parse_iso_timestamp("2026-10-01T02:30-05:00"),
            Some(1_790_839_800)
        );
    }

    #[test]
    fn mutate_cells_edits_existing_and_adds_cells() {
        let base = row_doc();
        let doc = clone_doc(&base);
        let staged = vec![
            StagedCell {
                field: status_field(),
                entries: encode_cell(&status_field(), &json!("Doing"), None).unwrap(),
            },
            StagedCell {
                field: field("T", "Description", FIELD_TYPE_RICH_TEXT, json!({})),
                entries: encode_cell(
                    &field("T", "Description", FIELD_TYPE_RICH_TEXT, json!({})),
                    &json!("hi"),
                    None,
                )
                .unwrap(),
            },
        ];
        let since = doc.transact().state_vector();
        let updated = mutate_row_cells(&doc, "DB", &staged, "R").unwrap();
        assert_eq!(updated, ["Status", "Description"]);

        let diff = doc.transact().encode_state_as_update_v1(&since);
        assert!(!diff.is_empty());
        base.transact_mut()
            .apply_update(Update::decode_v1(&diff).unwrap())
            .unwrap();

        let status = read_cell(&base, "S");
        assert_eq!(status["data"], json!("d"));
        assert!(!status.contains_key("source_field_type"));
        let description = read_cell(&base, "T");
        assert_eq!(description["data"], json!("hi"));
        assert_eq!(description["field_type"], json!(0));
        assert!(description.contains_key("created_at"));
        let modified = read_row_key(&base, "last_modified");
        assert!(
            modified.is_string() && modified != json!("100"),
            "{modified}"
        );
    }

    fn client_ids_in(update_bytes: &[u8]) -> Vec<u64> {
        Update::decode_v1(update_bytes)
            .unwrap()
            .state_vector()
            .iter()
            .map(|(client, _)| client.get())
            .collect()
    }

    #[test]
    fn an_edit_sent_to_the_server_carries_only_client_ids_that_fit_in_32_bits() {
        for _ in 0..40 {
            let server_copy = row_doc();
            let server_state = server_copy
                .transact()
                .encode_state_as_update_v1(&StateVector::default());
            let before = server_copy.transact().state_vector();
            let doc = doc_from_state(&server_state, "").unwrap();
            let staged = vec![StagedCell {
                field: status_field(),
                entries: encode_cell(&status_field(), &json!("Doing"), None).unwrap(),
            }];
            mutate_row_cells(&doc, "DB", &staged, "R").unwrap();
            let sent = doc.transact().encode_diff_v1(&before);
            let clients = client_ids_in(&sent);
            assert!(!clients.is_empty());
            for client in clients {
                assert!(
                    client <= u64::from(u32::MAX),
                    "client id {client} does not fit in 32 bits"
                );
            }
        }
    }

    #[test]
    fn a_client_id_above_32_bits_from_the_server_is_read_as_its_low_32_bits() {
        let wide = (1u64 << 40) + 7;
        let source = Doc::with_client_id(wide);
        {
            let root = source.get_or_insert_map("data");
            let mut txn = source.transact_mut();
            root.insert(&mut txn, "k", In::from("v"));
            txn.commit();
        }
        let state = source
            .transact()
            .encode_state_as_update_v1(&StateVector::default());
        let doc = doc_from_state(&state, "").unwrap();
        let known: Vec<u64> = doc
            .transact()
            .state_vector()
            .iter()
            .map(|(client, _)| client.get())
            .collect();
        assert_eq!(known, vec![7]);
    }

    #[test]
    fn mutate_rejects_a_foreign_database() {
        let doc = row_doc();
        let staged = vec![StagedCell {
            field: status_field(),
            entries: encode_cell(&status_field(), &json!("Doing"), None).unwrap(),
        }];
        let err = mutate_row_cells(&doc, "OTHER", &staged, "R").unwrap_err();
        assert!(matches!(err, Error::Validation(_)), "{err:?}");
    }

    #[test]
    fn delete_and_restore_row_in_every_view() {
        let base = db_doc();
        let doc = clone_doc(&base);

        let since = doc.transact().state_vector();
        assert_eq!(set_collab_row_deleted(&doc, "R", true, "DB").unwrap(), 2);
        let diff = doc.transact().encode_state_as_update_v1(&since);
        base.transact_mut()
            .apply_update(Update::decode_v1(&diff).unwrap())
            .unwrap();
        for orders in row_orders_json(&base) {
            assert_eq!(
                orders,
                json!([
                    {"id": "A", "height": 36},
                    {"id": "R", "height": 30, "is_deleted": true},
                ])
            );
        }

        let since = doc.transact().state_vector();
        assert_eq!(set_collab_row_deleted(&doc, "R", false, "DB").unwrap(), 2);
        let diff = doc.transact().encode_state_as_update_v1(&since);
        base.transact_mut()
            .apply_update(Update::decode_v1(&diff).unwrap())
            .unwrap();
        for orders in row_orders_json(&base) {
            assert_eq!(
                orders,
                json!([{"id": "A", "height": 36}, {"id": "R", "height": 30}])
            );
        }

        let err = set_collab_row_deleted(&doc, "missing", true, "DB").unwrap_err();
        assert!(matches!(err, Error::Validation(_)), "{err:?}");
    }

    #[test]
    fn delete_row_skips_entries_whose_id_is_not_that_text_and_leaves_them_as_they_were() {
        let doc = Doc::new();
        {
            let root = doc.get_or_insert_map("data");
            let mut txn = doc.transact_mut();
            let database = root.insert(&mut txn, "database", empty_map());
            let views = database.insert(&mut txn, "views", empty_map());
            views.insert(&mut txn, "not a view", In::from("R"));
            let no_orders = views.insert(&mut txn, "v0", empty_map());
            no_orders.insert(&mut txn, "row_orders", In::from("R"));
            let view = views.insert(&mut txn, "v1", empty_map());
            view.insert(
                &mut txn,
                "row_orders",
                yrs::ArrayPrelim::from([
                    In::from("R"),
                    any_json(json!({"id": 7, "height": 36.0})),
                    any_json(json!({"height": 36.0, "name": "R"})),
                    any_json(json!({"id": "R", "height": 30.0})),
                    any_json(json!({"id": "RR", "height": 30.0})),
                ]),
            );
            txn.commit();
        }
        assert_eq!(set_collab_row_deleted(&doc, "R", true, "DB").unwrap(), 1);
        let root = doc.get_or_insert_map("data");
        let txn = doc.transact();
        let database = database_map(&root, &txn, "DB").unwrap();
        let views = view_maps(&database, &txn, "DB").unwrap();
        let orders: Vec<Value> = views
            .iter()
            .filter_map(|view| match view.get(&txn, "row_orders") {
                Some(Out::YArray(orders)) => Some(orders),
                _ => None,
            })
            .flat_map(|orders| {
                orders
                    .iter(&txn)
                    .map(|out| out_json(&out))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(
            orders,
            [
                json!("R"),
                json!({"id": 7, "height": 36}),
                json!({"height": 36, "name": "R"}),
                json!({"id": "R", "height": 30, "is_deleted": true}),
                json!({"id": "RR", "height": 30}),
            ]
        );
    }

    #[test]
    fn delete_row_names_the_map_a_database_collab_lacks() {
        let doc = Doc::new();
        let root = doc.get_or_insert_map("data");
        let err = set_collab_row_deleted(&doc, "R", true, "DB").unwrap_err();
        assert_eq!(
            err.to_string(),
            "Database collab DB has no data/database map."
        );
        root.insert(&mut doc.transact_mut(), "database", empty_map());
        let err = set_collab_row_deleted(&doc, "R", true, "DB").unwrap_err();
        assert_eq!(
            err.to_string(),
            "Database collab DB has no database/views map."
        );
    }
}
