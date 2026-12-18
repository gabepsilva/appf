use appf_core::collab_edit::{self, CellField, DateCell, FIELD_TYPE_DATE_TIME};
use appf_core::ctx::is_uuid;
use appf_core::output::str_field;
use appf_core::reminders::{
    self, check_reminder, local_time_text, notification_time, option_of, rescheduled_time,
    scheduled_at_of, seconds_of_time_text, Event, TimeZone, NO_REMINDER,
};
use appf_core::{Ctx, Error, Result};
use clap::Args;
use serde_json::{json, Map, Value};
use yrs::{Doc, ReadTxn, Transact};

use crate::cells::parse_cell_arg;
use crate::cmds::items;

#[derive(Debug, Args, Default, Clone)]
pub struct ReminderArgs {
    #[arg(
        long = "reminder",
        value_name = "FIELD=WHEN",
        allow_hyphen_values = true,
        help = "A reminder on a date cell, as the date menu of the AppFlowy desktop app sets: \
                'Due=oneDayBefore'; repeat for more date cells. WHEN is one of atTimeOfEvent, \
                fiveMinsBefore, tenMinsBefore, fifteenMinsBefore, thirtyMinsBefore, oneHourBefore, \
                twoHoursBefore (these need a date with a time), onDayOfEvent (9:00 that day), \
                oneDayBefore, twoDaysBefore, oneWeekBefore (9:00 that many days before), or none to \
                remove the reminder. 9:00 is computed as the desktop app computes it: a fixed number \
                of hours from midnight of the day of the date, so across a change to or from summer \
                time between the date and the reminder it is 8:00 or 10:00. The cell gets the clock icon, and the reminder goes into your \
                own reminders, where the desktop app shows it at that time"
    )]
    pub reminder: Vec<String>,
}

#[derive(Clone)]
pub struct AskedReminder {
    pub field: CellField,
    pub option: &'static str,
    pub arg: String,
}

pub fn asked_reminders(fields: &[CellField], args: &ReminderArgs) -> Result<Vec<AskedReminder>> {
    let mut asked: Vec<AskedReminder> = Vec::new();
    for arg in &args.reminder {
        let (key, name) = parse_cell_arg(arg)?;
        let field = collab_edit::field_for(fields, &key)?;
        if field.field_type != FIELD_TYPE_DATE_TIME {
            return Err(Error::Validation(format!(
                "Field {:?} is not a date field, so it cannot have a reminder. Nothing was written.",
                field.name
            )));
        }
        let option = appf_core::mention::reminder_option(name.trim()).map_err(|e| {
            Error::Validation(format!("Field {:?}: {e} Nothing was written.", field.name))
        })?;
        if asked.iter().any(|earlier| earlier.field.id == field.id) {
            return Err(Error::Validation(format!(
                "Field {:?} is given twice with --reminder. Nothing was written.",
                field.name
            )));
        }
        asked.push(AskedReminder {
            field: field.clone(),
            option,
            arg: arg.clone(),
        });
    }
    Ok(asked)
}

pub fn check_asked(field: &CellField, after: &DateCell, option: &str) -> Result<()> {
    if option == NO_REMINDER {
        return Ok(());
    }
    if after.seconds.is_none() {
        return Err(Error::Validation(format!(
            "Field {:?} has no date, so it cannot have a reminder. Give a date too, such as \
             --cell '{}=2026-12-24'. Nothing was written.",
            field.name, field.name
        )));
    }
    check_reminder(option, after.include_time)
        .map(|_| ())
        .map_err(|e| Error::Validation(format!("Field {:?}: {e} Nothing was written.", field.name)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Add { id: String, scheduled_at: i64 },
    Reschedule { id: String, scheduled_at: i64 },
    Remove { id: String, in_your_reminders: bool },
}

#[derive(Clone)]
pub struct DateReminder {
    pub field: CellField,
    pub before: DateCell,
    pub after: DateCell,
    pub asked: Option<&'static str>,
}

impl DateReminder {
    pub fn needs_your_reminders(&self) -> bool {
        let date_changed = self.before.seconds != self.after.seconds
            || self.before.include_time != self.after.include_time;
        let linked = !self.before.reminder_id.is_empty();
        match self.asked {
            Some(NO_REMINDER) => linked,
            Some(_) => true,
            None => linked && date_changed,
        }
    }

    pub fn step(
        &self,
        linked_time: Option<i64>,
        zone: &TimeZone,
        new_id: impl FnOnce() -> String,
    ) -> Option<Step> {
        let linked = &self.before.reminder_id;
        let in_your_reminders = !linked.is_empty() && linked_time.is_some();
        let remove = || {
            (!linked.is_empty()).then(|| Step::Remove {
                id: linked.clone(),
                in_your_reminders,
            })
        };
        match (self.asked, self.after.seconds) {
            (Some(NO_REMINDER), _) | (None, None) => remove(),
            (Some(option), Some(event)) => {
                let event = Event {
                    seconds: event,
                    include_time: self.after.include_time,
                };
                let scheduled_at = notification_time(option, event, zone)?;
                Some(if in_your_reminders {
                    Step::Reschedule {
                        id: linked.clone(),
                        scheduled_at,
                    }
                } else {
                    Step::Add {
                        id: new_id(),
                        scheduled_at,
                    }
                })
            }
            (Some(_), None) => None,
            (None, Some(event)) => {
                let old_event = self.before.seconds?;
                let old_time = linked_time.filter(|_| !linked.is_empty())?;
                let scheduled_at = rescheduled_time(
                    Event {
                        seconds: old_event,
                        include_time: self.before.include_time,
                    },
                    old_time,
                    Event {
                        seconds: event,
                        include_time: self.after.include_time,
                    },
                    zone,
                );
                let unchanged =
                    old_event == event && self.before.include_time == self.after.include_time;
                (!unchanged).then(|| Step::Reschedule {
                    id: linked.clone(),
                    scheduled_at,
                })
            }
        }
    }
}

pub fn date_reminders(
    doc: &Doc,
    staged: &[collab_edit::StagedCell],
    asked: &[AskedReminder],
) -> Vec<DateReminder> {
    let mut found: Vec<DateReminder> = Vec::new();
    let dates = staged
        .iter()
        .filter(|cell| cell.field.field_type == FIELD_TYPE_DATE_TIME)
        .map(|cell| &cell.field)
        .chain(asked.iter().map(|asked| &asked.field));
    for field in dates {
        if found.iter().any(|known| known.field.id == field.id) {
            continue;
        }
        let before = collab_edit::date_cell(doc, &field.id);
        let after = staged
            .iter()
            .rev()
            .find(|cell| cell.field.id == field.id)
            .map_or_else(|| before.clone(), |cell| before.after(&cell.entries));
        let asked = asked
            .iter()
            .find(|asked| asked.field.id == field.id)
            .map(|asked| asked.option);
        found.push(DateReminder {
            field: field.clone(),
            before,
            after,
            asked,
        });
    }
    found
}

pub struct Planned {
    pub field: CellField,
    pub step: Step,
    pub include_time: bool,
    pub unlinked: Option<String>,
}

pub fn links_of(planned: &[Planned]) -> Vec<(String, String)> {
    planned
        .iter()
        .filter_map(|plan| match &plan.step {
            Step::Add { id, .. } => Some((plan.field.id.clone(), id.clone())),
            Step::Remove { .. } => Some((plan.field.id.clone(), String::new())),
            Step::Reschedule { .. } => None,
        })
        .collect()
}

pub struct YourReminders {
    pub awareness_id: String,
    pub doc: Doc,
}

impl YourReminders {
    pub async fn fetch(ctx: &Ctx, ws: &str) -> Result<YourReminders> {
        let awareness_id = reminders::user_awareness_of(&ctx.client, ws).await?;
        let doc = reminders::fetch_reminders(&ctx.client, ws, &awareness_id)
            .await
            .map_err(|e| {
                Error::Other(format!(
                    "appf cannot read your reminders, so it changed nothing: {e}"
                ))
            })?;
        Ok(YourReminders { awareness_id, doc })
    }

    pub fn scheduled_at(&self, id: &str) -> Option<i64> {
        if id.is_empty() {
            return None;
        }
        reminders::find_reminder(&self.doc, id).and_then(|found| scheduled_at_of(&found))
    }

    pub async fn change(
        &self,
        ctx: &Ctx,
        ws: &str,
        change: impl FnOnce(&Doc) -> bool,
    ) -> Result<()> {
        let since = self.doc.transact().state_vector();
        if change(&self.doc) {
            reminders::push_reminders(&ctx.client, ws, &self.awareness_id, &self.doc, &since)
                .await?;
        }
        Ok(())
    }
}

pub fn plan(
    found: &[DateReminder],
    yours: Option<&YourReminders>,
    zone: &TimeZone,
) -> Vec<Planned> {
    found
        .iter()
        .filter_map(|date| {
            let linked = yours.and_then(|yours| yours.scheduled_at(&date.before.reminder_id));
            let step = date.step(linked, zone, reminders::new_reminder_id)?;
            let replaced = &date.before.reminder_id;
            let unlinked = (matches!(step, Step::Add { .. }) && !replaced.is_empty())
                .then(|| replaced.clone());
            Some(Planned {
                field: date.field.clone(),
                step,
                include_time: date.after.include_time,
                unlinked,
            })
        })
        .collect()
}

pub fn changes_before_the_row(planned: &[Planned]) -> bool {
    planned.iter().any(|plan| {
        matches!(
            plan.step,
            Step::Reschedule { .. }
                | Step::Remove {
                    in_your_reminders: true,
                    ..
                }
        )
    })
}

pub async fn write_before_the_row(
    ctx: &Ctx,
    ws: &str,
    yours: &YourReminders,
    planned: &[Planned],
) -> Result<()> {
    let now = collab_edit::now_unix();
    yours
        .change(ctx, ws, |doc| {
            planned
                .iter()
                .fold(false, |changed, plan| match &plan.step {
                    Step::Remove {
                        id,
                        in_your_reminders: true,
                    } => reminders::remove_reminder(doc, id) || changed,
                    Step::Reschedule { id, scheduled_at } => {
                        reminders::reschedule_reminder(
                            doc,
                            id,
                            *scheduled_at,
                            plan.include_time,
                            now,
                        ) || changed
                    }
                    _ => changed,
                })
        })
        .await
}

pub async fn write_after_the_row(
    ctx: &Ctx,
    ws: &str,
    yours: &YourReminders,
    planned: &[Planned],
    row_id: &str,
    view_id: Option<&str>,
) -> Result<()> {
    let now = collab_edit::now_unix();
    yours
        .change(ctx, ws, |doc| {
            planned
                .iter()
                .fold(false, |changed, plan| match &plan.step {
                    Step::Add { id, scheduled_at } => {
                        reminders::add_reminder(
                            doc,
                            &reminders::NewReminder {
                                id,
                                view_id: view_id.unwrap_or_default(),
                                row_id,
                                scheduled_at: *scheduled_at,
                                include_time: plan.include_time,
                                now,
                            },
                        );
                        true
                    }
                    _ => changed,
                })
        })
        .await
}

pub fn finishing_args(planned: &[Planned], asked: &[AskedReminder]) -> Vec<String> {
    asked
        .iter()
        .filter(|asked| {
            planned.iter().any(|plan| {
                plan.field.id == asked.field.id && matches!(plan.step, Step::Add { .. })
            })
        })
        .map(|asked| asked.arg.clone())
        .collect()
}

pub fn adds_a_reminder(planned: &[Planned]) -> bool {
    planned
        .iter()
        .any(|plan| matches!(plan.step, Step::Add { .. }))
}

pub async fn view_for_reminders(ctx: &Ctx, ws: &str, db_arg: &str, db: &str) -> Result<String> {
    let list = ctx
        .get(&format!("/api/workspace/{ws}/database"), &[])
        .await?;
    let views: Vec<String> = items(&list)
        .iter()
        .find(|entry| str_field(entry, "id", "") == db)
        .map(|entry| {
            items(entry.get("views").unwrap_or(&Value::Null))
                .iter()
                .map(|view| str_field(view, "view_id", "").to_string())
                .filter(|id| !id.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let trimmed = db_arg.trim_matches('/');
    if views.iter().any(|view| view == trimmed) {
        return Ok(trimmed.to_string());
    }
    if !is_uuid(trimmed) {
        if let Ok(node) = ctx.resolve_path(ws, Some(db_arg)).await {
            let view = str_field(&node, "view_id", "");
            if views.iter().any(|known| known == view) {
                return Ok(view.to_string());
            }
        }
    }
    views.into_iter().next().ok_or_else(|| {
        Error::Other(format!(
            "Database {db} has no view, and a reminder needs one to open the row from. Nothing was written."
        ))
    })
}

const NOT_YOURS_UNLINKED: &str = "the cell linked a reminder that is not in your reminders; \
     if it is another member's, it stays in their reminders, and the cell no longer links it";

pub fn report(planned: &[Planned], zone: &TimeZone) -> Vec<Value> {
    planned
        .iter()
        .map(|plan| {
            let (change, id, at) = match &plan.step {
                Step::Add { id, scheduled_at } => ("added", id, Some(*scheduled_at)),
                Step::Reschedule { id, scheduled_at } => ("rescheduled", id, Some(*scheduled_at)),
                Step::Remove { id, .. } => ("removed", id, None),
            };
            let mut entry = json!({
                "field": plan.field.name,
                "change": change,
                "reminder_id": id,
                "scheduled_at": at.map(|seconds| local_time_text(seconds, zone)),
            });
            if let Some(unlinked) = &plan.unlinked {
                entry["unlinked_reminder_id"] = json!(unlinked);
                entry["note"] = json!(NOT_YOURS_UNLINKED);
            }
            entry
        })
        .collect()
}

pub fn report_lines(report: &[Value]) -> Vec<String> {
    report
        .iter()
        .flat_map(|entry| {
            let field = str_field(entry, "field", "");
            let change = str_field(entry, "change", "");
            let line = match entry.get("scheduled_at").and_then(Value::as_str) {
                Some(at) => format!("Reminder on {field:?} {change}: {at}"),
                None => format!("Reminder on {field:?} {change}"),
            };
            match entry.get("note").and_then(Value::as_str) {
                Some(note) => vec![line, format!("Reminder on {field:?}: {note}")],
                None => vec![line],
            }
        })
        .collect()
}

pub fn shown_reminder(
    cell: &Map<String, Value>,
    yours: Option<&YourReminders>,
    zone: &TimeZone,
) -> Option<Value> {
    let id = cell
        .get("reminder_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())?;
    let Some(yours) = yours else {
        return Some(json!({
            "id": id,
            "option": null,
            "scheduled_at": null,
            "in_your_reminders": null,
        }));
    };
    let event = cell
        .get("start")
        .and_then(Value::as_str)
        .and_then(seconds_of_time_text)
        .map(|seconds| Event {
            seconds,
            include_time: cell.get("include_time").and_then(Value::as_bool) != Some(false),
        });
    let scheduled = yours.scheduled_at(id);
    let option = match (event, scheduled) {
        (Some(event), Some(scheduled)) => {
            Some(option_of(event, scheduled, zone).unwrap_or("custom"))
        }
        _ => None,
    };
    Some(json!({
        "id": id,
        "option": option,
        "scheduled_at": scheduled.map(|seconds| local_time_text(seconds, zone)),
        "in_your_reminders": scheduled.is_some(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENT: i64 = 1_804_672_800;
    const HOUR: i64 = 3600;

    fn due() -> CellField {
        CellField {
            id: "D".into(),
            name: "Due".into(),
            field_type: FIELD_TYPE_DATE_TIME,
            content: json!({}),
        }
    }

    fn name() -> CellField {
        CellField {
            id: "N".into(),
            name: "Name".into(),
            field_type: collab_edit::FIELD_TYPE_RICH_TEXT,
            content: json!({}),
        }
    }

    fn cell(seconds: Option<i64>, reminder_id: &str) -> DateCell {
        DateCell {
            seconds,
            include_time: true,
            reminder_id: reminder_id.into(),
        }
    }

    fn date(before: DateCell, after: DateCell, asked: Option<&'static str>) -> DateReminder {
        DateReminder {
            field: due(),
            before,
            after,
            asked,
        }
    }

    fn step(reminder: &DateReminder, linked_time: Option<i64>) -> Option<Step> {
        reminder.step(linked_time, &TimeZone::UTC, || "new".to_string())
    }

    fn reminder_args(given: &[&str]) -> ReminderArgs {
        ReminderArgs {
            reminder: given.iter().map(|text| text.to_string()).collect(),
        }
    }

    #[test]
    fn a_reminder_on_a_cell_without_one_is_added_with_a_new_id() {
        let asked = date(
            cell(Some(EVENT), ""),
            cell(Some(EVENT), ""),
            Some("oneHourBefore"),
        );
        assert_eq!(
            step(&asked, None),
            Some(Step::Add {
                id: "new".into(),
                scheduled_at: EVENT - HOUR
            })
        );
    }

    #[test]
    fn a_reminder_on_a_cell_that_links_one_of_yours_moves_that_one() {
        let asked = date(
            cell(Some(EVENT), "r1"),
            cell(Some(EVENT), "r1"),
            Some("atTimeOfEvent"),
        );
        assert_eq!(
            step(&asked, Some(EVENT - HOUR)),
            Some(Step::Reschedule {
                id: "r1".into(),
                scheduled_at: EVENT
            })
        );
    }

    #[test]
    fn a_reminder_on_a_cell_that_links_someone_elses_gets_a_new_one_of_yours() {
        let asked = date(
            cell(Some(EVENT), "theirs"),
            cell(Some(EVENT), "theirs"),
            Some("atTimeOfEvent"),
        );
        assert_eq!(
            step(&asked, None),
            Some(Step::Add {
                id: "new".into(),
                scheduled_at: EVENT
            })
        );
    }

    #[test]
    fn none_unlinks_the_reminder_and_removes_it_only_when_it_is_yours() {
        let none = date(
            cell(Some(EVENT), "r1"),
            cell(Some(EVENT), "r1"),
            Some("none"),
        );
        assert_eq!(
            step(&none, Some(EVENT)),
            Some(Step::Remove {
                id: "r1".into(),
                in_your_reminders: true
            })
        );
        assert_eq!(
            step(&none, None),
            Some(Step::Remove {
                id: "r1".into(),
                in_your_reminders: false
            })
        );
        let nothing = date(cell(Some(EVENT), ""), cell(Some(EVENT), ""), Some("none"));
        assert_eq!(step(&nothing, None), None);
    }

    #[test]
    fn a_new_date_moves_the_reminder_and_keeps_its_option() {
        let later = EVENT + 24 * HOUR;
        let moved = date(cell(Some(EVENT), "r1"), cell(Some(later), "r1"), None);
        assert!(moved.needs_your_reminders());
        assert_eq!(
            step(&moved, Some(EVENT - HOUR)),
            Some(Step::Reschedule {
                id: "r1".into(),
                scheduled_at: later - HOUR
            })
        );
        assert_eq!(step(&moved, None), None);
    }

    #[test]
    fn a_cleared_date_unlinks_and_removes_its_reminder() {
        let cleared = date(cell(Some(EVENT), "r1"), cell(None, "r1"), None);
        assert_eq!(
            step(&cleared, Some(EVENT)),
            Some(Step::Remove {
                id: "r1".into(),
                in_your_reminders: true
            })
        );
    }

    #[test]
    fn an_unchanged_date_or_a_date_without_a_reminder_needs_no_reminders() {
        let same = date(cell(Some(EVENT), "r1"), cell(Some(EVENT), "r1"), None);
        assert!(!same.needs_your_reminders());
        assert_eq!(step(&same, Some(EVENT)), None);
        let plain = date(cell(Some(EVENT), ""), cell(Some(EVENT + HOUR), ""), None);
        assert!(!plain.needs_your_reminders());
    }

    #[test]
    fn a_reminder_needs_a_date_and_a_timed_one_needs_a_time() {
        let no_date = check_asked(&due(), &cell(None, ""), "oneDayBefore").unwrap_err();
        assert!(no_date.to_string().contains("has no date"), "{no_date}");
        let day_alone = DateCell {
            include_time: false,
            ..cell(Some(EVENT), "")
        };
        let untimed = check_asked(&due(), &day_alone, "oneHourBefore").unwrap_err();
        assert!(untimed.to_string().contains("needs a time"), "{untimed}");
        assert!(check_asked(&due(), &day_alone, "oneDayBefore").is_ok());
        assert!(check_asked(&due(), &cell(None, "r1"), "none").is_ok());
    }

    #[test]
    fn reminders_are_given_as_a_date_field_and_a_known_option_once_each() {
        let fields = [name(), due()];
        let asked = asked_reminders(&fields, &reminder_args(&["Due=oneDayBefore"])).unwrap();
        assert_eq!(
            (asked[0].field.id.as_str(), asked[0].option),
            ("D", "oneDayBefore")
        );
        for (given, reason) in [
            (vec!["Name=oneDayBefore"], "not a date field"),
            (vec!["Due=soon"], "not a reminder"),
            (vec!["Due=none", "Due=oneDayBefore"], "given twice"),
            (vec!["oneDayBefore"], "is not a cell"),
        ] {
            let refused = asked_reminders(&fields, &reminder_args(&given))
                .err()
                .unwrap()
                .to_string();
            assert!(refused.contains(reason), "{given:?}: {refused}");
        }
    }

    #[test]
    fn the_cell_links_a_new_reminder_and_unlinks_a_removed_one() {
        let planned = [
            Planned {
                field: due(),
                step: Step::Add {
                    id: "new".into(),
                    scheduled_at: EVENT,
                },
                include_time: true,
                unlinked: None,
            },
            Planned {
                field: name(),
                step: Step::Remove {
                    id: "old".into(),
                    in_your_reminders: true,
                },
                include_time: true,
                unlinked: None,
            },
            Planned {
                field: due(),
                step: Step::Reschedule {
                    id: "r1".into(),
                    scheduled_at: EVENT,
                },
                include_time: true,
                unlinked: None,
            },
        ];
        assert_eq!(
            links_of(&planned),
            [
                ("D".to_string(), "new".to_string()),
                ("N".to_string(), String::new())
            ]
        );
    }

    fn yours(reminders: &[(&str, i64)]) -> YourReminders {
        let doc = Doc::new();
        for (id, scheduled_at) in reminders {
            reminders::add_reminder(
                &doc,
                &reminders::NewReminder {
                    id,
                    view_id: "V",
                    row_id: "R",
                    scheduled_at: *scheduled_at,
                    include_time: true,
                    now: 0,
                },
            );
        }
        YourReminders {
            awareness_id: "A".into(),
            doc,
        }
    }

    #[test]
    fn the_reminder_of_a_cell_is_shown_with_its_option_and_time_or_as_not_yours() {
        let cell = json!({"start": "2027-03-10T10:00:00+00:00", "reminder_id": "r1"});
        let none_of_yours = yours(&[]);
        let shown = shown_reminder(
            cell.as_object().unwrap(),
            Some(&none_of_yours),
            &TimeZone::UTC,
        )
        .unwrap();
        assert_eq!(
            shown,
            json!({"id": "r1", "option": null, "scheduled_at": null, "in_your_reminders": false})
        );
        let one_of_yours = yours(&[("r1", EVENT - HOUR)]);
        let shown = shown_reminder(
            cell.as_object().unwrap(),
            Some(&one_of_yours),
            &TimeZone::UTC,
        )
        .unwrap();
        assert_eq!(
            shown,
            json!({"id": "r1", "option": "oneHourBefore",
                   "scheduled_at": "2027-03-10T09:00:00+00:00", "in_your_reminders": true})
        );
        let empty = json!({"start": "2027-03-10T10:00:00+00:00", "reminder_id": ""});
        assert_eq!(
            shown_reminder(empty.as_object().unwrap(), None, &TimeZone::UTC),
            None
        );
    }

    #[test]
    fn a_reminder_whose_reminders_could_not_be_read_is_shown_as_unknown() {
        let cell = json!({"start": "2027-03-10T10:00:00+00:00", "reminder_id": "r1"});
        let shown = shown_reminder(cell.as_object().unwrap(), None, &TimeZone::UTC).unwrap();
        assert_eq!(
            shown,
            json!({"id": "r1", "option": null, "scheduled_at": null, "in_your_reminders": null})
        );
    }

    #[test]
    fn a_rerun_after_the_reminder_moved_but_the_row_did_not_keeps_the_moved_time() {
        let later = EVENT + 24 * HOUR;
        let rerun = date(cell(Some(EVENT), "r1"), cell(Some(later), "r1"), None);
        assert_eq!(
            step(&rerun, Some(later - HOUR)),
            Some(Step::Reschedule {
                id: "r1".into(),
                scheduled_at: later - HOUR
            })
        );
    }

    #[test]
    fn none_on_a_cell_without_a_reminder_needs_no_reminders() {
        let nothing = date(cell(Some(EVENT), ""), cell(Some(EVENT), ""), Some("none"));
        assert!(!nothing.needs_your_reminders());
        let linked = date(
            cell(Some(EVENT), "r1"),
            cell(Some(EVENT), "r1"),
            Some("none"),
        );
        assert!(linked.needs_your_reminders());
    }

    #[test]
    fn a_reminder_that_replaces_a_link_to_one_not_yours_says_so() {
        let asked = date(
            cell(Some(EVENT), "theirs"),
            cell(Some(EVENT), "theirs"),
            Some("atTimeOfEvent"),
        );
        let planned = plan(&[asked], Some(&yours(&[])), &TimeZone::UTC);
        let report = report(&planned, &TimeZone::UTC);
        assert_eq!(report[0]["change"], "added");
        assert_eq!(report[0]["unlinked_reminder_id"], "theirs");
        let lines = report_lines(&report);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(
            lines[1],
            "Reminder on \"Due\": the cell linked a reminder that is not in your reminders; \
             if it is another member's, it stays in their reminders, and the cell no longer links it"
        );
        let fresh = date(
            cell(Some(EVENT), ""),
            cell(Some(EVENT), ""),
            Some("atTimeOfEvent"),
        );
        let planned = plan(&[fresh], Some(&yours(&[])), &TimeZone::UTC);
        assert_eq!(
            report_lines(&super::report(&planned, &TimeZone::UTC)).len(),
            1
        );
    }

    #[test]
    fn the_report_names_the_field_the_change_and_the_local_time() {
        let planned = [Planned {
            field: due(),
            step: Step::Add {
                id: "new".into(),
                scheduled_at: EVENT - HOUR,
            },
            include_time: true,
            unlinked: None,
        }];
        let report = report(&planned, &TimeZone::UTC);
        assert_eq!(
            report,
            [
                json!({"field": "Due", "change": "added", "reminder_id": "new",
                    "scheduled_at": "2027-03-10T09:00:00+00:00"})
            ]
        );
        assert_eq!(
            report_lines(&report),
            ["Reminder on \"Due\" added: 2027-03-10T09:00:00+00:00"]
        );
    }
}
