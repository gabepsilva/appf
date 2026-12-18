use std::collections::HashMap;
use std::sync::Arc;

pub use jiff::tz::TimeZone;
use jiff::Timestamp;
use reqwest::Method;
use serde_json::Value;
use uuid::Uuid;
use yrs::{Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Out, Transact};

use crate::client::AppFlowyClient;
use crate::collab_edit::{fetch_collab_doc, push_web_update};
use crate::error::{Error, Result};
use crate::mention::{reminder_option, TIMED_REMINDERS};

pub const COLLAB_TYPE_USER_AWARENESS: i64 = 5;
pub const REMINDER_TITLE: &str = "Reminder";
pub const REMINDER_MESSAGE: &str = "Remember to check this before you forget!";
pub const NO_REMINDER: &str = "none";
const OBJECT_TYPE_DOCUMENT: i64 = 1;
const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const REMINDER_ID_LENGTH: usize = 21;
const REMINDER_ID_ALPHABET: &[u8; 64] =
    b"_-0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const FIXED_UUID_BYTES: [usize; 2] = [6, 8];

#[derive(Clone, Copy)]
enum Anchor {
    Event,
    StartOfDay,
}

fn schedule_rule(option: &str) -> Option<(Anchor, i64)> {
    Some(match option {
        "atTimeOfEvent" => (Anchor::Event, 0),
        "fiveMinsBefore" => (Anchor::Event, -5 * MINUTE),
        "tenMinsBefore" => (Anchor::Event, -10 * MINUTE),
        "fifteenMinsBefore" => (Anchor::Event, -15 * MINUTE),
        "thirtyMinsBefore" => (Anchor::Event, -30 * MINUTE),
        "oneHourBefore" => (Anchor::Event, -HOUR),
        "twoHoursBefore" => (Anchor::Event, -2 * HOUR),
        "onDayOfEvent" => (Anchor::StartOfDay, 9 * HOUR),
        "oneDayBefore" => (Anchor::StartOfDay, -15 * HOUR),
        "twoDaysBefore" => (Anchor::StartOfDay, -(DAY + 15 * HOUR)),
        "oneWeekBefore" => (Anchor::StartOfDay, -(6 * DAY + 15 * HOUR)),
        _ => return None,
    })
}

fn option_from_minutes(minutes: i64) -> Option<&'static str> {
    Some(match minutes {
        0 => "atTimeOfEvent",
        5 => "fiveMinsBefore",
        10 => "tenMinsBefore",
        15 => "fifteenMinsBefore",
        30 => "thirtyMinsBefore",
        60 => "oneHourBefore",
        120 => "twoHoursBefore",
        -540 => "onDayOfEvent",
        900 => "oneDayBefore",
        2340 => "twoDaysBefore",
        9540 => "oneWeekBefore",
        _ => return None,
    })
}

fn start_of_local_day(seconds: i64, zone: &TimeZone) -> Option<i64> {
    let zoned = Timestamp::from_second(seconds).ok()?.to_zoned(zone.clone());
    Some(zoned.start_of_day().ok()?.timestamp().as_second())
}

fn start_of_day_of_a_date(seconds: i64, zone: &TimeZone) -> Option<i64> {
    let day = Timestamp::from_second(seconds)
        .ok()?
        .to_zoned(TimeZone::UTC)
        .date();
    Some(day.to_zoned(zone.clone()).ok()?.timestamp().as_second())
}

fn start_of_day(event: Event, zone: &TimeZone) -> Option<i64> {
    if event.include_time {
        start_of_local_day(event.seconds, zone)
    } else {
        start_of_day_of_a_date(event.seconds, zone)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub seconds: i64,
    pub include_time: bool,
}

pub fn local_zone() -> TimeZone {
    TimeZone::system()
}

pub fn notification_time(option: &str, event: Event, zone: &TimeZone) -> Option<i64> {
    let (anchor, shift) = schedule_rule(option)?;
    let from = match anchor {
        Anchor::Event => event.seconds,
        Anchor::StartOfDay => start_of_day(event, zone)?,
    };
    Some(from + shift)
}

pub fn option_of(event: Event, scheduled: i64, zone: &TimeZone) -> Option<&'static str> {
    option_from_minutes((event.seconds - scheduled) / MINUTE).or_else(|| {
        let day = start_of_day(event, zone)?;
        option_from_minutes((day - scheduled) / MINUTE)
    })
}

pub fn rescheduled_time(
    old_event: Event,
    old_scheduled: i64,
    new_event: Event,
    zone: &TimeZone,
) -> i64 {
    match option_of(old_event, old_scheduled, zone) {
        Some(option) => notification_time(option, new_event, zone),
        None if option_of(new_event, old_scheduled, zone).is_some() => Some(old_scheduled),
        None => None,
    }
    .unwrap_or(new_event.seconds - (old_event.seconds - old_scheduled))
}

pub fn check_reminder(name: &str, include_time: bool) -> std::result::Result<&'static str, String> {
    let option = reminder_option(name)?;
    if TIMED_REMINDERS.contains(&option) && !include_time {
        return Err(format!(
            "The reminder {option} needs a time: give the date with a time, such as 2026-12-24T09:00."
        ));
    }
    Ok(option)
}

pub fn user_awareness_id(user_uuid: &str, workspace_id: &str) -> Result<String> {
    let user = Uuid::parse_str(user_uuid).map_err(|_| {
        Error::Other(format!(
            "The server gave the account the id {user_uuid:?}, which is not a UUID."
        ))
    })?;
    let name = format!("user_awareness:{workspace_id}");
    Ok(Uuid::new_v5(&user, name.as_bytes()).to_string())
}

pub fn new_reminder_id() -> String {
    let random: Vec<u8> = (0..2)
        .flat_map(|_| {
            let id = Uuid::new_v4();
            id.as_bytes()
                .iter()
                .enumerate()
                .filter(|(at, _)| !FIXED_UUID_BYTES.contains(at))
                .map(|(_, byte)| *byte)
                .collect::<Vec<u8>>()
        })
        .collect();
    random
        .iter()
        .take(REMINDER_ID_LENGTH)
        .map(|byte| REMINDER_ID_ALPHABET[usize::from(byte & 63)] as char)
        .collect()
}

pub struct NewReminder<'a> {
    pub id: &'a str,
    pub view_id: &'a str,
    pub row_id: &'a str,
    pub scheduled_at: i64,
    pub include_time: bool,
    pub now: i64,
}

fn text(value: &str) -> Any {
    Any::String(Arc::from(value))
}

fn meta_of(entries: HashMap<String, Any>) -> In {
    In::Any(Any::Map(Arc::new(entries)))
}

fn record(reminder: &NewReminder) -> MapPrelim {
    let meta = HashMap::from([
        (
            "include_time".to_string(),
            text(&reminder.include_time.to_string()),
        ),
        ("row_id".to_string(), text(reminder.row_id)),
        (
            "created_at".to_string(),
            text(&(reminder.now * 1000).to_string()),
        ),
    ]);
    MapPrelim::from_iter([
        ("id", In::Any(text(reminder.id))),
        ("object_id", In::Any(text(reminder.view_id))),
        ("scheduled_at", In::Any(Any::from(reminder.scheduled_at))),
        (
            "is_ack",
            In::Any(Any::Bool(reminder.scheduled_at < reminder.now)),
        ),
        ("is_read", In::Any(Any::Bool(false))),
        ("ty", In::Any(Any::from(OBJECT_TYPE_DOCUMENT))),
        ("title", In::Any(text(REMINDER_TITLE))),
        ("message", In::Any(text(REMINDER_MESSAGE))),
        ("meta", meta_of(meta)),
    ])
}

fn reminders_list(root: &MapRef, txn: &impl yrs::ReadTxn) -> Option<ArrayRef> {
    let Some(Out::YMap(awareness)) = root.get(txn, "user_awareness") else {
        return None;
    };
    match awareness.get(txn, "reminders") {
        Some(Out::YArray(list)) => Some(list),
        _ => None,
    }
}

fn reminders_list_to_change(root: &MapRef, txn: &mut yrs::TransactionMut) -> ArrayRef {
    let awareness: MapRef = match root.get(txn, "user_awareness") {
        Some(Out::YMap(map)) => map,
        _ => root.insert(
            txn,
            "user_awareness",
            MapPrelim::from_iter(Vec::<(&str, In)>::new()),
        ),
    };
    match awareness.get(txn, "reminders") {
        Some(Out::YArray(list)) => list,
        _ => awareness.insert(txn, "reminders", ArrayPrelim::default()),
    }
}

fn json_of(out: &Out, txn: &impl yrs::ReadTxn) -> Value {
    use yrs::types::ToJson;
    serde_json::to_value(out.to_json(txn)).unwrap_or(Value::Null)
}

fn index_of(list: &ArrayRef, txn: &impl yrs::ReadTxn, id: &str) -> Option<u32> {
    list.iter(txn)
        .position(|out| json_of(&out, txn).get("id").and_then(Value::as_str) == Some(id))
        .and_then(|at| u32::try_from(at).ok())
}

pub fn all_reminders(doc: &Doc) -> Vec<Value> {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    reminders_list(&root, &txn)
        .map(|list| list.iter(&txn).map(|out| json_of(&out, &txn)).collect())
        .unwrap_or_default()
}

pub fn find_reminder(doc: &Doc, id: &str) -> Option<Value> {
    all_reminders(doc)
        .into_iter()
        .find(|reminder| reminder.get("id").and_then(Value::as_str) == Some(id))
}

pub fn add_reminder(doc: &Doc, reminder: &NewReminder) {
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let list = reminders_list_to_change(&root, &mut txn);
    list.push_back(&mut txn, record(reminder));
}

pub fn remove_reminder(doc: &Doc, id: &str) -> bool {
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let Some(list) = reminders_list(&root, &txn) else {
        return false;
    };
    match index_of(&list, &txn, id) {
        Some(at) => {
            list.remove(&mut txn, at);
            true
        }
        None => false,
    }
}

pub fn reschedule_reminder(
    doc: &Doc,
    id: &str,
    scheduled_at: i64,
    include_time: bool,
    now: i64,
) -> bool {
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let Some(list) = reminders_list(&root, &txn) else {
        return false;
    };
    let Some(at) = index_of(&list, &txn, id) else {
        return false;
    };
    let Some(Out::YMap(map)) = list.get(&txn, at) else {
        return false;
    };
    let mut meta: HashMap<String, Any> = match map.get(&txn, "meta") {
        Some(Out::Any(Any::Map(entries))) => (*entries).clone(),
        _ => HashMap::new(),
    };
    meta.insert("include_time".into(), text(&include_time.to_string()));
    map.insert(&mut txn, "scheduled_at", Any::from(scheduled_at));
    map.insert(&mut txn, "is_ack", Any::Bool(scheduled_at < now));
    map.insert(&mut txn, "meta", meta_of(meta));
    true
}

pub fn scheduled_at_of(reminder: &Value) -> Option<i64> {
    let value = reminder.get("scheduled_at")?;
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|seconds| seconds as i64))
}

pub fn local_time_text(seconds: i64, zone: &TimeZone) -> String {
    Timestamp::from_second(seconds)
        .map(|when| {
            when.to_zoned(zone.clone())
                .strftime("%Y-%m-%dT%H:%M:%S%:z")
                .to_string()
        })
        .unwrap_or_else(|_| seconds.to_string())
}

pub fn seconds_of_time_text(text: &str) -> Option<i64> {
    text.parse::<Timestamp>().ok().map(|when| when.as_second())
}

pub async fn user_awareness_of(client: &AppFlowyClient, workspace_id: &str) -> Result<String> {
    let profile = client
        .request(Method::GET, "/api/user/profile", None, None)
        .await?;
    let uuid = profile
        .get("uuid")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Other("The server did not give the id of the account.".into()))?;
    user_awareness_id(uuid, workspace_id)
}

pub async fn fetch_reminders(
    client: &AppFlowyClient,
    workspace_id: &str,
    awareness_id: &str,
) -> Result<Doc> {
    fetch_collab_doc(
        client,
        workspace_id,
        awareness_id,
        COLLAB_TYPE_USER_AWARENESS,
    )
    .await
}

pub async fn push_reminders(
    client: &AppFlowyClient,
    workspace_id: &str,
    awareness_id: &str,
    doc: &Doc,
    since: &yrs::StateVector,
) -> Result<usize> {
    push_web_update(
        client,
        workspace_id,
        awareness_id,
        COLLAB_TYPE_USER_AWARENESS,
        doc,
        since,
    )
    .await
}
