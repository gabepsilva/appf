use appf_core::ctx::find_view;
use appf_core::delta::DeltaOp;
use appf_core::mention::{date_value, fill_person_place, is_uuid};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub email: String,
}

pub fn find_person<'p>(people: &'p [Person], wanted: &str) -> Result<&'p Person> {
    let wanted = wanted.trim();
    if let Some(person) = people
        .iter()
        .find(|person| person.id.eq_ignore_ascii_case(wanted))
    {
        return Ok(person);
    }
    if let Some(person) = people
        .iter()
        .find(|person| person.email.eq_ignore_ascii_case(wanted))
    {
        return Ok(person);
    }
    let named: Vec<&Person> = people
        .iter()
        .filter(|person| person.name.trim().eq_ignore_ascii_case(wanted))
        .collect();
    match named.as_slice() {
        [person] => Ok(person),
        [] => Err(Error::Validation(format!(
            "No member of this workspace is '{wanted}'. Write the id, the email or the name of a member after `person:`."
        ))),
        _ => Err(Error::Validation(format!(
            "More than one member is named '{wanted}'. Write the email or the id after `person:`."
        ))),
    }
}

pub fn people_of(answer: &Value) -> Vec<Person> {
    let text = |person: &Value, key: &str| {
        person
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    answer
        .get("persons")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|person| Person {
            id: text(person, "person_id"),
            name: text(person, "name"),
            email: text(person, "email"),
        })
        .filter(|person| !person.id.is_empty())
        .collect()
}

fn mention_mut(op: &mut DeltaOp) -> Option<&mut Value> {
    op.attributes.as_mut()?.get_mut("mention")
}

fn mention_text<'v>(mention: &'v Value, key: &str) -> &'v str {
    mention.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub struct Mentions<'c> {
    ctx: &'c Ctx,
    ws: String,
    page_id: Option<String>,
    people: Option<Vec<Person>>,
    pub mentioned: Vec<Person>,
}

impl<'c> Mentions<'c> {
    pub fn new(ctx: &'c Ctx, ws: &str, page_id: Option<&str>) -> Self {
        Mentions {
            ctx,
            ws: ws.to_string(),
            page_id: page_id.map(str::to_string),
            people: None,
            mentioned: Vec::new(),
        }
    }

    async fn people(&mut self) -> Result<&[Person]> {
        if self.people.is_none() {
            let answer = self
                .ctx
                .get(
                    &format!("/api/workspace/{}/mentionable-person", self.ws),
                    &[],
                )
                .await?;
            self.people = Some(people_of(&answer));
        }
        Ok(self.people.as_deref().unwrap_or_default())
    }

    pub async fn resolve(&mut self, ops: &mut [DeltaOp], block_id: Option<&str>) -> Result<()> {
        for op in ops.iter_mut() {
            let Some(mention) = mention_mut(op) else {
                continue;
            };
            match mention_text(mention, "type") {
                "page" => {
                    let page = mention_text(mention, "page_id").to_string();
                    if !is_uuid(&page) {
                        mention["page_id"] =
                            json!(self.ctx.resolve_view_id(&self.ws, &page).await?);
                    }
                }
                "person" => {
                    let wanted = mention_text(mention, "person_id").to_string();
                    let person = find_person(self.people().await?, &wanted)?.clone();
                    mention["person_id"] = json!(person.id);
                    mention["person_name"] = json!(person.name);
                    if let Some(page) = &self.page_id {
                        fill_person_place(mention, page, block_id);
                    }
                    if !self.mentioned.contains(&person) {
                        self.mentioned.push(person);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub async fn resolve_blocks(&mut self, blocks: &mut [Value]) -> Result<()> {
        for block in blocks.iter_mut() {
            if let Some(delta) = block.pointer_mut("/data/delta") {
                let mut ops: Vec<DeltaOp> = serde_json::from_value(delta.take())?;
                self.resolve(&mut ops, None).await?;
                *delta = serde_json::to_value(ops)?;
            }
            if let Some(children) = block.get_mut("children").and_then(Value::as_array_mut) {
                Box::pin(self.resolve_blocks(children)).await?;
            }
        }
        Ok(())
    }

    pub fn forget_people_in(&mut self, old: &[DeltaOp]) {
        let known: Vec<&str> = old
            .iter()
            .filter_map(|op| op.attributes.as_ref()?.get("mention"))
            .filter(|mention| mention_text(mention, "type") == "person")
            .map(|mention| mention_text(mention, "person_id"))
            .collect();
        self.mentioned
            .retain(|person| !known.iter().any(|id| id.eq_ignore_ascii_case(&person.id)));
    }

    pub async fn tell_the_people(&self, block_id: Option<&str>, notify: bool) -> Result<()> {
        let Some(page) = &self.page_id else {
            return Ok(());
        };
        if self.mentioned.is_empty() {
            return Ok(());
        }
        let profile = self.ctx.get("/api/user/profile", &[]).await?;
        let me = profile
            .get("uuid")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let others: Vec<&Person> = self
            .mentioned
            .iter()
            .filter(|person| !person.id.eq_ignore_ascii_case(me))
            .collect();
        if others.is_empty() {
            return Ok(());
        }
        let tree = self.ctx.folder_tree(&self.ws).await?;
        let view = find_view(&tree, page);
        let view_name = view
            .and_then(|view| view.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let view_layout = view.and_then(|view| view.get("layout")).cloned();
        for person in others {
            self.ctx
                .send(
                    Method::PUT,
                    &format!("/api/workspace/{}/page-view/{page}/page-mention", self.ws),
                    Some(json!({
                        "person_id": person.id,
                        "block_id": block_id,
                        "require_notification": notify,
                        "view_name": view_name,
                        "view_layout": view_layout,
                        "is_row_document": false,
                    })),
                )
                .await?;
        }
        Ok(())
    }
}

fn same_date(a: &str, b: &str) -> bool {
    match (date_value(a), date_value(b)) {
        (Ok((a, _)), Ok((b, _))) => a == b,
        _ => a == b,
    }
}

pub fn keep_reminder_ids(old: &[DeltaOp], new: &mut [DeltaOp]) {
    let mut reminders: Vec<(String, String)> = old
        .iter()
        .filter_map(|op| op.attributes.as_ref()?.get("mention"))
        .filter(|mention| mention_text(mention, "type") == "date")
        .filter(|mention| !mention_text(mention, "reminder_id").is_empty())
        .map(|mention| {
            (
                mention_text(mention, "date").to_string(),
                mention_text(mention, "reminder_id").to_string(),
            )
        })
        .collect();
    for op in new.iter_mut() {
        let Some(mention) = mention_mut(op) else {
            continue;
        };
        if mention_text(mention, "type") != "date" {
            continue;
        }
        let date = mention_text(mention, "date").to_string();
        let Some(at) = reminders.iter().position(|(old, _)| same_date(old, &date)) else {
            continue;
        };
        let (_, id) = reminders.remove(at);
        mention["reminder_id"] = json!(id);
        if mention_text(mention, "reminder_option").is_empty() {
            mention["reminder_option"] = json!("none");
        }
    }
}

pub fn with_block_of_people(ops: &[DeltaOp], block_id: &str) -> Vec<DeltaOp> {
    let mut ops = ops.to_vec();
    for op in ops.iter_mut() {
        if let Some(mention) = mention_mut(op) {
            let is_person = mention_text(mention, "type") == "person";
            if is_person && mention_text(mention, "block_id").is_empty() {
                mention["block_id"] = json!(block_id);
            }
        }
    }
    ops
}
