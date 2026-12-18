use appf_core::collab_edit::{
    FIELD_TYPE_CHECKBOX, FIELD_TYPE_DATE_TIME, FIELD_TYPE_NUMBER, FIELD_TYPE_RELATION,
};
use appf_core::collab_fields::{
    add_database_field, change_type_option, database_fields, database_views,
    put_date_and_time_styles, set_field_visibility, DatabaseField, DatabaseView, TypeOptionChange,
    HIDDEN,
};
use appf_core::collab_view_settings::{
    change_layout, change_layout_settings, clear_view_groups, number, plain_map, set_option_color,
};
use appf_core::collab_views::{
    board_groups, can_group_a_board, can_place_on_dates, group_board_by, LAYOUT_BOARD,
    LAYOUT_CALENDAR, LAYOUT_TIMELINE, START_FIELD,
};
use appf_core::output::{print_json, term_safe_line};
use appf_core::view_create::Layout;
use appf_core::{Ctx, Error, Result};
use clap::ValueEnum;
use serde_json::{json, Map, Value};
use yrs::Any;

use crate::held::select_options;
use crate::kinds::{choice, choice_name, CALCULATIONS};
use crate::open::OpenDatabase;
use crate::two_way::{is_two_way, two_way_option};
use crate::values::{number_in, text_in};

pub const SHOW_COLOR_COLUMNS: &str = "show_color_columns";
pub const COLLAPSE_HIDDEN_GROUPS: &str = "collapse_hidden_groups";
const GROUP_CALCULATION: &str = "group_calculation";
const COUNT: i64 = 5;
const NEW_DATE_FIELD: &str = "Date";
const FIRST_DAY: &str = "first_day_of_week_v2";
const OLD_FIRST_DAY: &str = "first_day_of_week";
const MODE: &str = "layout_ty";
const DAY_COUNT: &str = "day_count";
const OLD_DAY_COUNT: &str = "number_of_days";

pub const OPTION_COLORS: [(&str, &str); 20] = [
    ("purple", "Purple"),
    ("pink", "Pink"),
    ("light-pink", "LightPink"),
    ("orange", "Orange"),
    ("yellow", "Yellow"),
    ("lime", "Lime"),
    ("green", "Green"),
    ("aqua", "Aqua"),
    ("blue", "Blue"),
    ("cream", "Cream"),
    ("mint", "Mint"),
    ("sky", "Sky"),
    ("lilac", "Lilac"),
    ("pearl", "Pearl"),
    ("sunset", "Sunset"),
    ("coral", "Coral"),
    ("sapphire", "Sapphire"),
    ("moss", "Moss"),
    ("sand", "Sand"),
    ("charcoal", "Charcoal"),
];

pub const COLUMN_COLORS: &[(&str, &str)] = OPTION_COLORS.split_at(10).0;

const ZOOMS: [(i64, &str); 7] = [
    (0, "hours"),
    (1, "day"),
    (2, "week"),
    (3, "bi-week"),
    (4, "month"),
    (5, "quarter"),
    (6, "year"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WeekStart {
    Sunday,
    Monday,
}

impl WeekStart {
    fn number(self) -> i64 {
        match self {
            WeekStart::Sunday => 0,
            WeekStart::Monday => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Zoom {
    Hours,
    Day,
    Week,
    BiWeek,
    Month,
    Quarter,
    Year,
}

impl Zoom {
    fn number(self) -> i64 {
        self as i64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FieldLists {
    #[value(help = "The rows this row waits for")]
    BlockedBy,
    #[value(help = "The rows that wait for this row")]
    Blocking,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Shift {
    #[value(help = "Move a row that depends on a moved row only as far as it must")]
    OverlapOnly,
    #[value(help = "Move it by the same distance, so the gap stays")]
    KeepGap,
    #[value(help = "Never move it")]
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarShow(Option<i64>);

impl CalendarShow {
    pub fn parse(text: &str) -> std::result::Result<CalendarShow, String> {
        match text.trim().to_lowercase().as_str() {
            "month" => Ok(CalendarShow(None)),
            "week" => Ok(CalendarShow(Some(7))),
            "day" => Ok(CalendarShow(Some(1))),
            other => match other.parse::<i64>() {
                Ok(days @ 1..=8) => Ok(CalendarShow(Some(days))),
                _ => Err("use month, week, day, or a number of days from 1 to 8".into()),
            },
        }
    }

    fn changes(self) -> Vec<(&'static str, Option<Any>)> {
        match self.0 {
            None => vec![
                (MODE, Some(number(0))),
                (DAY_COUNT, None),
                (OLD_DAY_COUNT, None),
            ],
            Some(days) => vec![
                (MODE, Some(number(if days == 1 { 2 } else { 1 }))),
                (DAY_COUNT, Some(number(days))),
            ],
        }
    }
}

fn shown_range(settings: &Value) -> String {
    let count = |key: &str| number_in(settings, key).filter(|n| (1..=8).contains(n));
    match number_in(settings, MODE) {
        Some(2) => "day".into(),
        Some(1) => match count(DAY_COUNT)
            .or_else(|| count(OLD_DAY_COUNT))
            .unwrap_or(7)
        {
            7 => "week".into(),
            1 => "day".into(),
            days => format!("{days} days"),
        },
        _ => "month".into(),
    }
}

fn quoted(text: &str) -> String {
    term_safe_line(&format!("{text:?}"))
}

fn settings_of(view: &DatabaseView, layout: i64) -> Value {
    view.layout_settings
        .get(layout.to_string())
        .cloned()
        .unwrap_or(Value::Null)
}

fn field_name(open: &OpenDatabase<'_>, id: &str) -> Option<String> {
    (!id.is_empty()).then(|| {
        open.fields
            .iter()
            .find(|field| field.id == id)
            .map_or_else(|| id.to_string(), |field| field.name.clone())
    })
}

fn week_start(settings: &Value) -> Option<&'static str> {
    let day = number_in(settings, FIRST_DAY).or_else(|| number_in(settings, OLD_FIRST_DAY))?;
    Some(match day {
        0 => "sunday",
        1 => "monday",
        2 => "tuesday",
        3 => "wednesday",
        4 => "thursday",
        5 => "friday",
        6 => "saturday",
        _ => return None,
    })
}

pub(crate) fn reread(open: &OpenDatabase<'_>, view_id: &str) -> Result<DatabaseView> {
    database_views(&open.doc, &open.id)?
        .into_iter()
        .find(|found| found.id == view_id)
        .ok_or_else(|| Error::Other(format!("View {view_id} is gone.")))
}

fn refused_layout(layout: Layout) -> bool {
    matches!(layout, Layout::Form | Layout::Chart | Layout::Dashboard)
}

fn valid_date_field(view: &DatabaseView, fields: &[DatabaseField], layout: i64) -> Option<String> {
    let configured = text_in(&settings_of(view, layout), START_FIELD).to_string();
    let in_view = |id: &str| view.field_ids.iter().any(|known| known == id);
    let of_type = |id: &str, ok: &dyn Fn(i64) -> bool| {
        fields
            .iter()
            .any(|field| field.id == id && ok(field.field_type))
    };
    if in_view(&configured) && of_type(&configured, &can_place_on_dates) {
        return Some(configured);
    }
    view.field_ids
        .iter()
        .find(|id| of_type(id, &|kind| kind == FIELD_TYPE_DATE_TIME))
        .cloned()
}

fn has_board_group(view: &DatabaseView, fields: &[DatabaseField]) -> bool {
    board_groups(&view.groups).is_some_and(|(field_id, _)| {
        fields
            .iter()
            .any(|field| field.id == field_id && can_group_a_board(field.field_type))
    })
}

fn first_groupable<'f>(
    view: &DatabaseView,
    fields: &'f [DatabaseField],
) -> Option<&'f DatabaseField> {
    view.field_ids.iter().find_map(|id| {
        fields
            .iter()
            .find(|field| &field.id == id && can_group_a_board(field.field_type))
    })
}

fn add_date_field(open: &OpenDatabase<'_>) -> Result<String> {
    let mut option = Map::from_iter([("include_time".to_string(), json!(true))]);
    put_date_and_time_styles(&mut option, Some(3), Some(1));
    let option = Value::Object(option);
    add_database_field(
        &open.doc,
        &open.id,
        NEW_DATE_FIELD,
        FIELD_TYPE_DATE_TIME,
        &option,
    )
}

pub async fn layout(
    ctx: &Ctx,
    open: OpenDatabase<'_>,
    view: DatabaseView,
    to: Layout,
) -> Result<()> {
    if refused_layout(to) {
        return Err(Error::Validation(format!(
            "appf does not turn a view into a {}. Add one with `appf db view add --layout {}`.",
            to.word(),
            to.word()
        )));
    }
    let from = Layout::from_database_number(view.layout);
    if let Some(from) = from.filter(|from| refused_layout(*from)) {
        return Err(Error::Validation(format!(
            "appf does not change the layout of a {} view.",
            from.word()
        )));
    }
    let number = to.number_in_database();
    let mut added_field = false;
    let mut date_field = None;
    if (number == LAYOUT_CALENDAR || number == LAYOUT_TIMELINE) && view.layout != number {
        date_field = valid_date_field(&view, &open.fields, number);
        if date_field.is_none() {
            date_field = Some(add_date_field(&open)?);
            added_field = true;
        }
    }
    let board_ready = has_board_group(&view, &open.fields);
    let changed = change_layout(&open.doc, &open.id, &view.id, number, date_field.as_deref())?;
    let mut grouped_by = None;
    if changed && number == LAYOUT_BOARD && !board_ready {
        if let Some(field) = first_groupable(&view, &open.fields) {
            let options: Vec<String> = select_options(&field.option)
                .into_iter()
                .map(|option| option.id)
                .collect();
            group_board_by(&open.doc, &open.id, &view.id, &field.id, &options)?;
            grouped_by = Some(field.name.clone());
        } else {
            clear_view_groups(&open.doc, &open.id, &view.id)?;
        }
    }
    if changed {
        open.save().await?;
    }
    if ctx.json {
        print_json(
            &json!({"view_id": view.id, "layout": to.word(), "changed": changed,
                           "date_field": date_field.as_deref().map(|id| field_name(&open, id).unwrap_or_else(|| NEW_DATE_FIELD.to_string())),
                           "added_date_field": added_field, "grouped_by": grouped_by}),
        );
        return Ok(());
    }
    if !changed {
        println!("View {} is a {} already.", quoted(&view.name), to.word());
        return Ok(());
    }
    println!("View {} is a {} now.", quoted(&view.name), to.word());
    if added_field {
        eprintln!(
            "Added the date field {} for it, as the web app does.",
            quoted(NEW_DATE_FIELD)
        );
    }
    if let Some(name) = grouped_by {
        eprintln!("The board is grouped by {}.", quoted(&name));
    } else if number == LAYOUT_BOARD && !board_ready {
        eprintln!(
            "note: no select, multi select or checkbox field to group by. Pick one with `appf db view group --by`."
        );
    }
    Ok(())
}

fn need_layout(view: &DatabaseView, layout: i64, what: &str) -> Result<()> {
    if view.layout != layout {
        return Err(Error::Validation(format!(
            "View {} is not {what}.",
            quoted(&view.name)
        )));
    }
    Ok(())
}

fn show_calendar(ctx: &Ctx, open: &OpenDatabase<'_>, view: &DatabaseView) {
    let settings = settings_of(view, LAYOUT_CALENDAR);
    let field = field_name(open, text_in(&settings, START_FIELD));
    let shows = shown_range(&settings);
    let starts = week_start(&settings);
    if ctx.json {
        print_json(
            &json!({"view_id": view.id, "field": field, "shows": shows, "week_starts": starts}),
        );
        return;
    }
    println!("Calendar {}", quoted(&view.name));
    println!(
        "  dates from:   {}",
        field.map_or_else(|| "no field".into(), |name| quoted(&name))
    );
    println!("  shows:        {shows}");
    println!(
        "  weeks start:  {}",
        starts.unwrap_or("as each person's setting says")
    );
}

pub async fn calendar(
    ctx: &Ctx,
    open: OpenDatabase<'_>,
    view: DatabaseView,
    week_starts: Option<WeekStart>,
    show: Option<CalendarShow>,
) -> Result<()> {
    need_layout(&view, LAYOUT_CALENDAR, "a calendar")?;
    if week_starts.is_none() && show.is_none() {
        show_calendar(ctx, &open, &view);
        return Ok(());
    }
    let mut changes = show.map(CalendarShow::changes).unwrap_or_default();
    if let Some(day) = week_starts {
        changes.push((FIRST_DAY, Some(number(day.number()))));
    }
    change_layout_settings(&open.doc, &open.id, &view.id, LAYOUT_CALENDAR, &changes)?;
    open.save().await?;
    show_calendar(ctx, &open, &reread(&open, &view.id)?);
    Ok(())
}

#[derive(Debug, Default)]
pub struct TimelineChange<'a> {
    pub week_starts: Option<WeekStart>,
    pub zoom: Option<Zoom>,
    pub show_table: Option<bool>,
    pub table_fields: Option<&'a [String]>,
    pub progress: Option<Option<&'a str>>,
    pub dependencies: Option<Option<&'a str>>,
    pub set_up_dependencies: bool,
    pub field_lists: Option<FieldLists>,
    pub shift: Option<Shift>,
    pub avoid_weekends: Option<bool>,
}

impl TimelineChange<'_> {
    fn is_empty(&self) -> bool {
        self.week_starts.is_none()
            && self.zoom.is_none()
            && self.show_table.is_none()
            && self.table_fields.is_none()
            && self.progress.is_none()
            && self.dependencies.is_none()
            && !self.set_up_dependencies
            && self.field_lists.is_none()
            && self.shift.is_none()
            && self.avoid_weekends.is_none()
    }
}

fn field_of_kind<'f>(
    open: &'f OpenDatabase<'_>,
    token: &str,
    fits: impl Fn(&DatabaseField) -> bool,
    what: &str,
) -> Result<&'f DatabaseField> {
    let field = open.field(token)?;
    if !fits(field) {
        return Err(Error::Validation(format!(
            "{} is not {what}.",
            quoted(&field.name)
        )));
    }
    Ok(field)
}

fn table_field_ids(
    open: &OpenDatabase<'_>,
    view: &DatabaseView,
    tokens: &[String],
) -> Result<Vec<String>> {
    let mut chosen = Vec::new();
    for token in tokens {
        let field = field_of_kind(
            open,
            token,
            |field| !field.primary,
            "a field the table can add",
        )?;
        chosen.push(field.id.clone());
    }
    Ok(view
        .field_ids
        .iter()
        .filter(|id| chosen.contains(id))
        .cloned()
        .collect())
}

fn timeline_changes(
    open: &OpenDatabase<'_>,
    view: &DatabaseView,
    change: &TimelineChange<'_>,
) -> Result<Vec<(&'static str, Option<Any>)>> {
    let mut changes = Vec::new();
    if let Some(zoom) = change.zoom {
        changes.push((MODE, Some(number(zoom.number()))));
    }
    if let Some(day) = change.week_starts {
        changes.push((FIRST_DAY, Some(number(day.number()))));
    }
    if let Some(show) = change.show_table {
        changes.push(("show_table", Some(Any::Bool(show))));
    }
    if let Some(tokens) = change.table_fields {
        let ids = table_field_ids(open, view, tokens)?;
        let value = (!ids.is_empty())
            .then(|| Any::Array(ids.into_iter().map(Any::from).collect::<Vec<_>>().into()));
        changes.push(("table_field_ids", value));
    }
    if let Some(progress) = change.progress {
        let id = match progress {
            Some(token) => Some(
                field_of_kind(
                    open,
                    token,
                    |field| field.field_type == FIELD_TYPE_NUMBER,
                    "a number field",
                )?
                .id
                .clone(),
            ),
            None => None,
        };
        changes.push(("progress_field_id", id.map(Any::from)));
    }
    if let Some(dependencies) = change.dependencies {
        let id = match dependencies {
            Some(token) => Some(
                field_of_kind(
                    open,
                    token,
                    |field| {
                        field.field_type == FIELD_TYPE_RELATION
                            && text_in(&field.option, "database_id") == open.id
                    },
                    "a relation field that links rows of this database",
                )?
                .id
                .clone(),
            ),
            None => None,
        };
        changes.push(("dependency_field_id", id.map(Any::from)));
    }
    if let Some(lists) = change.field_lists {
        changes.push(("dependency_direction", Some(number(lists as i64))));
    }
    if let Some(shift) = change.shift {
        changes.push(("dependency_shift_ty", Some(number(shift as i64))));
    }
    if let Some(avoid) = change.avoid_weekends {
        changes.push(("avoid_weekends", Some(Any::Bool(avoid))));
    }
    Ok(changes)
}

fn word_of<T: ValueEnum>(value: Option<i64>, all: &[T], default: usize) -> String {
    let index = value
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n < all.len())
        .unwrap_or(default);
    all[index]
        .to_possible_value()
        .map_or_else(String::new, |value| value.get_name().to_string())
}

fn show_timeline(ctx: &Ctx, open: &OpenDatabase<'_>, view: &DatabaseView) {
    let settings = settings_of(view, LAYOUT_TIMELINE);
    let number_of = |key: &str| number_in(&settings, key);
    let flag = |key: &str, default: bool| {
        settings
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(default)
    };
    let name = |key: &str| field_name(open, text_in(&settings, key));
    let table: Vec<String> = settings
        .get("table_field_ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|id| field_name(open, id.as_str()?))
        .collect();
    let zoom = choice_name(
        &ZOOMS,
        number_of(MODE).filter(|n| (0..=6).contains(n)).unwrap_or(4),
    );
    let shown = json!({
        "view_id": view.id,
        "field": name(START_FIELD),
        "end_field": name("end_field_id"),
        "zoom": zoom,
        "week_starts": week_start(&settings),
        "show_table": flag("show_table", true),
        "table_fields": table,
        "progress_field": name("progress_field_id"),
        "dependency_field": name("dependency_field_id"),
        "field_lists": word_of(number_of("dependency_direction"), FieldLists::value_variants(), 0),
        "shift": word_of(number_of("dependency_shift_ty"), Shift::value_variants(), 0),
        "avoid_weekends": flag("avoid_weekends", false),
    });
    if ctx.json {
        print_json(&shown);
        return;
    }
    let text = |key: &str| match &shown[key] {
        Value::String(text) => quoted(text),
        Value::Null => "none".into(),
        other => other.to_string(),
    };
    println!("Timeline {}", quoted(&view.name));
    println!(
        "  dates from:     {} to {}",
        text("field"),
        text("end_field")
    );
    println!("  zoom:           {zoom}");
    println!(
        "  weeks start:    {}",
        week_start(&settings).unwrap_or("as each person's setting says")
    );
    println!(
        "  table:          {}",
        if flag("show_table", true) {
            "shown"
        } else {
            "hidden"
        }
    );
    println!(
        "  table fields:   {}",
        if table.is_empty() {
            "none".to_string()
        } else {
            table
                .iter()
                .map(|name| quoted(name))
                .collect::<Vec<_>>()
                .join(", ")
        }
    );
    println!("  progress:       {}", text("progress_field"));
    println!("  dependencies:   {}", text("dependency_field"));
    println!(
        "  field lists:    {}",
        shown["field_lists"].as_str().unwrap_or_default()
    );
    println!(
        "  shift:          {}",
        shown["shift"].as_str().unwrap_or_default()
    );
    println!("  avoid weekends: {}", flag("avoid_weekends", false));
}

pub const BLOCKED_BY: &str = "Blocked by";
pub const BLOCKING: &str = "Blocking";

#[derive(Debug, PartialEq, Eq)]
pub enum DependencyPair {
    AlreadySetUp(String),
    Reuse {
        blocked_by: String,
        blocking: String,
    },
    Create,
}

pub fn dependency_pair(
    fields: &[DatabaseField],
    database_id: &str,
    dependency_field_id: &str,
) -> DependencyPair {
    let exists = |id: &str| !id.is_empty() && fields.iter().any(|field| field.id == id);
    if exists(dependency_field_id) {
        return DependencyPair::AlreadySetUp(dependency_field_id.to_string());
    }
    let pairs: Vec<(&DatabaseField, &str)> = fields
        .iter()
        .filter(|field| {
            field.field_type == FIELD_TYPE_RELATION
                && text_in(&field.option, "database_id") == database_id
                && is_two_way(field)
        })
        .map(|field| (field, text_in(&field.option, "reciprocal_field_id")))
        .filter(|(_, other_side)| exists(other_side))
        .collect();
    pairs
        .iter()
        .find(|(field, _)| field.name == BLOCKED_BY)
        .or_else(|| pairs.first())
        .map_or(DependencyPair::Create, |(field, other_side)| {
            DependencyPair::Reuse {
                blocked_by: field.id.clone(),
                blocking: other_side.to_string(),
            }
        })
}

fn make_dependency_fields(open: &OpenDatabase<'_>) -> Result<(String, String)> {
    let db = open.id.as_str();
    let blocked_by = add_database_field(
        &open.doc,
        db,
        BLOCKED_BY,
        FIELD_TYPE_RELATION,
        &two_way_option(db, None),
    )?;
    let blocking = add_database_field(
        &open.doc,
        db,
        BLOCKING,
        FIELD_TYPE_RELATION,
        &two_way_option(db, Some(&blocked_by)),
    )?;
    change_type_option(
        &open.doc,
        db,
        &blocked_by,
        &TypeOptionChange {
            field_type: FIELD_TYPE_RELATION,
            set: &json!({"reciprocal_field_id": blocking}),
            remove: &[],
            becomes_the_type: false,
        },
    )?;
    Ok((blocked_by, blocking))
}

fn set_up_dependencies(
    open: &OpenDatabase<'_>,
    view: &DatabaseView,
    keep_field_lists: bool,
) -> Result<Vec<(&'static str, Option<Any>)>> {
    let settings = settings_of(view, LAYOUT_TIMELINE);
    let (blocked_by, blocking) = match dependency_pair(
        &open.fields,
        &open.id,
        text_in(&settings, "dependency_field_id"),
    ) {
        DependencyPair::AlreadySetUp(id) => {
            eprintln!(
                "Note: the dependencies are already set up with {}; nothing was added.",
                field_name(open, &id).map_or_else(|| id.clone(), |name| quoted(&name))
            );
            return Ok(Vec::new());
        }
        DependencyPair::Reuse {
            blocked_by,
            blocking,
        } => (blocked_by, blocking),
        DependencyPair::Create => make_dependency_fields(open)?,
    };
    let db = open.id.as_str();
    for field in [&blocked_by, &blocking] {
        set_field_visibility(&open.doc, db, field, std::slice::from_ref(&view.id), HIDDEN)?;
    }
    let mut table: Vec<String> = settings
        .get("table_field_ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|id| Some(id.as_str()?.to_string()))
        .filter(|id| *id != blocked_by && *id != blocking)
        .collect();
    table.extend([blocked_by.clone(), blocking]);
    let mut changes = vec![
        ("dependency_field_id", Some(Any::from(blocked_by))),
        (
            "table_field_ids",
            Some(Any::Array(
                table.into_iter().map(Any::from).collect::<Vec<_>>().into(),
            )),
        ),
    ];
    if !keep_field_lists {
        changes.push((
            "dependency_direction",
            Some(number(FieldLists::BlockedBy as i64)),
        ));
    }
    Ok(changes)
}

pub async fn timeline(
    ctx: &Ctx,
    mut open: OpenDatabase<'_>,
    view: DatabaseView,
    change: TimelineChange<'_>,
) -> Result<()> {
    need_layout(&view, LAYOUT_TIMELINE, "a timeline")?;
    if change.is_empty() {
        show_timeline(ctx, &open, &view);
        return Ok(());
    }
    let mut changes = timeline_changes(&open, &view, &change)?;
    if change.set_up_dependencies {
        changes.extend(set_up_dependencies(
            &open,
            &view,
            change.field_lists.is_some(),
        )?);
        open.fields = database_fields(&open.doc, &open.id)?;
    }
    if changes.is_empty() {
        show_timeline(ctx, &open, &view);
        return Ok(());
    }
    change_layout_settings(&open.doc, &open.id, &view.id, LAYOUT_TIMELINE, &changes)?;
    open.save().await?;
    show_timeline(ctx, &open, &reread(&open, &view.id)?);
    Ok(())
}

fn calculations_for(field_type: i64) -> &'static [i64] {
    const SOME: &[i64] = &[17, 6, 7, 15, 16];
    match field_type {
        0 | 3 | 4 | 7 => SOME,
        1 => &[17, 6, 7, 15, 16, 4, 0, 3, 1, 2, 11],
        2 => &[17, 6, 7, 15, 16, 8, 9, 10],
        FIELD_TYPE_CHECKBOX => &[17, 13, 14, 19, 20],
        6 => &[17],
        8 | 9 => &[17, 8, 9, 10],
        _ => &[],
    }
}

pub fn group_calculation(
    open: &OpenDatabase<'_>,
    calculate: &str,
    of: Option<&str>,
) -> Result<Any> {
    let kind = choice(&CALCULATIONS, "calculation", calculate)?;
    if kind == COUNT {
        if of.is_some() {
            return Err(Error::Validation(
                "count counts the cards of a column; leave out --of.".into(),
            ));
        }
        return Ok(plain_map(&[
            ("type", number(COUNT)),
            ("field_id", Any::from("")),
        ]));
    }
    let token = of.ok_or_else(|| {
        Error::Validation(format!("Name the field that {calculate} reads with --of."))
    })?;
    let field = open.field(token)?;
    let offered = calculations_for(field.field_type);
    if !offered.contains(&kind) {
        let names: Vec<String> = offered
            .iter()
            .map(|id| choice_name(&CALCULATIONS, *id))
            .collect();
        return Err(Error::Validation(format!(
            "A column does not calculate {calculate} of {}. It can: {}.",
            quoted(&field.name),
            if names.is_empty() {
                "nothing".to_string()
            } else {
                names.join(", ")
            }
        )));
    }
    Ok(plain_map(&[
        ("type", number(kind)),
        ("field_id", Any::from(field.id.as_str())),
    ]))
}

pub fn shown_calculation(open: &OpenDatabase<'_>, view: &DatabaseView) -> Value {
    let stored = &settings_of(view, LAYOUT_BOARD)[GROUP_CALCULATION];
    let kind = number_in(stored, "type").unwrap_or(COUNT);
    let field = field_name(open, text_in(stored, "field_id"));
    if kind == COUNT || field.is_none() {
        return json!({"calculate": "count", "of": null});
    }
    json!({"calculate": choice_name(&CALCULATIONS, kind), "of": field})
}

pub fn board_flag_changes(
    color_columns: Option<bool>,
    collapse_hidden: Option<bool>,
    calculation: Option<Any>,
) -> Vec<(&'static str, Option<Any>)> {
    let mut changes = Vec::new();
    if let Some(color) = color_columns {
        changes.push((SHOW_COLOR_COLUMNS, Some(Any::Bool(color))));
    }
    if let Some(collapse) = collapse_hidden {
        changes.push((COLLAPSE_HIDDEN_GROUPS, Some(Any::Bool(collapse))));
    }
    if let Some(calculation) = calculation {
        changes.push((GROUP_CALCULATION, Some(calculation)));
    }
    changes
}

pub fn color_word(color: &str) -> Result<&'static str> {
    color_among(COLUMN_COLORS, color)
}

pub fn option_color_word(color: &str) -> Result<&'static str> {
    color_among(&OPTION_COLORS, color)
}

fn color_among(colors: &[(&str, &'static str)], color: &str) -> Result<&'static str> {
    let wanted = color.trim().to_lowercase().replace(['_', ' '], "-");
    colors
        .iter()
        .find(|(word, stored)| *word == wanted || stored.to_lowercase() == wanted)
        .map(|(_, stored)| *stored)
        .ok_or_else(|| {
            let words: Vec<&str> = colors.iter().map(|(word, _)| *word).collect();
            Error::Validation(format!(
                "Unknown colour {}. Use {}.",
                quoted(color),
                words.join(", ")
            ))
        })
}

pub fn split_color(text: &str) -> Result<(&str, &'static str)> {
    let (group, color) = text.rsplit_once('=').ok_or_else(|| {
        Error::Validation(format!(
            "Give a colour as GROUP=COLOR, such as Done=green; found {}.",
            quoted(text)
        ))
    })?;
    Ok((group, color_word(color)?))
}

pub fn color_option(
    open: &OpenDatabase<'_>,
    field: &DatabaseField,
    option_id: &str,
    color: &str,
) -> Result<()> {
    set_option_color(&open.doc, &open.id, &field.id, option_id, color)
}

pub fn option_color(field: &DatabaseField, option_id: &str) -> Option<String> {
    let content = field.option.get("content")?.as_str()?;
    let parsed: Value = serde_json::from_str(content).ok()?;
    parsed
        .get("options")?
        .as_array()?
        .iter()
        .find(|option| option.get("id").and_then(Value::as_str) == Some(option_id))?
        .get("color")?
        .as_str()
        .map(color_shown)
}

pub fn color_shown(stored: &str) -> String {
    OPTION_COLORS
        .iter()
        .find(|(_, known)| *known == stored)
        .map_or_else(|| stored.to_string(), |(word, _)| (*word).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relation(id: &str, name: &str, option: Value) -> DatabaseField {
        DatabaseField {
            id: id.into(),
            name: name.into(),
            field_type: FIELD_TYPE_RELATION,
            primary: false,
            option,
            options_by_type: json!({}),
        }
    }

    fn pair_of_db_1() -> Vec<DatabaseField> {
        vec![
            relation("f1", BLOCKED_BY, two_way_option("db-1", Some("f2"))),
            relation("f2", BLOCKING, two_way_option("db-1", Some("f1"))),
        ]
    }

    #[test]
    fn dependencies_set_up_before_are_kept_and_no_field_is_added() {
        assert_eq!(
            dependency_pair(&pair_of_db_1(), "db-1", "f1"),
            DependencyPair::AlreadySetUp("f1".into())
        );
    }

    #[test]
    fn a_two_way_pair_of_the_database_is_reused_when_no_dependency_field_is_chosen() {
        let mut fields = vec![relation(
            "other",
            "Elsewhere",
            two_way_option("db-2", Some("x")),
        )];
        fields.extend(pair_of_db_1().into_iter().rev());
        assert_eq!(
            dependency_pair(&fields, "db-1", ""),
            DependencyPair::Reuse {
                blocked_by: "f1".into(),
                blocking: "f2".into()
            }
        );
        assert_eq!(
            dependency_pair(&fields, "db-1", "deleted"),
            DependencyPair::Reuse {
                blocked_by: "f1".into(),
                blocking: "f2".into()
            }
        );
    }

    #[test]
    fn the_pair_is_made_when_the_database_has_no_two_way_relation_to_itself() {
        let one_way = relation(
            "f1",
            BLOCKED_BY,
            json!({"database_id": "db-1", "is_two_way": false}),
        );
        let other_side_gone = relation("f2", BLOCKED_BY, two_way_option("db-1", Some("gone")));
        assert_eq!(
            dependency_pair(&[one_way, other_side_gone], "db-1", ""),
            DependencyPair::Create
        );
        assert_eq!(dependency_pair(&[], "db-1", ""), DependencyPair::Create);
    }

    #[test]
    fn a_calendar_shows_a_month_a_week_a_day_or_some_days() {
        assert_eq!(CalendarShow::parse("Month"), Ok(CalendarShow(None)));
        assert_eq!(CalendarShow::parse("week"), Ok(CalendarShow(Some(7))));
        assert_eq!(CalendarShow::parse("day"), Ok(CalendarShow(Some(1))));
        assert_eq!(CalendarShow::parse("3"), Ok(CalendarShow(Some(3))));
        assert!(CalendarShow::parse("9").is_err());
        assert!(CalendarShow::parse("year").is_err());
    }

    #[test]
    fn a_range_of_days_is_stored_as_the_week_mode_and_one_day_as_the_day_mode() {
        let keys = |show: CalendarShow| -> Vec<(&str, Option<Any>)> { show.changes() };
        assert_eq!(
            keys(CalendarShow(Some(3))),
            [(MODE, Some(number(1))), (DAY_COUNT, Some(number(3)))]
        );
        assert_eq!(
            keys(CalendarShow(Some(1))),
            [(MODE, Some(number(2))), (DAY_COUNT, Some(number(1)))]
        );
        assert_eq!(
            keys(CalendarShow(None)),
            [
                (MODE, Some(number(0))),
                (DAY_COUNT, None),
                (OLD_DAY_COUNT, None)
            ]
        );
    }

    #[test]
    fn the_stored_mode_is_read_back_as_the_words_of_the_option() {
        assert_eq!(shown_range(&json!({})), "month");
        assert_eq!(shown_range(&json!({"layout_ty": 1.0})), "week");
        assert_eq!(
            shown_range(&json!({"layout_ty": 1, "day_count": 4})),
            "4 days"
        );
        assert_eq!(
            shown_range(&json!({"layout_ty": 1, "number_of_days": 5})),
            "5 days"
        );
        assert_eq!(shown_range(&json!({"layout_ty": 2})), "day");
    }

    #[test]
    fn the_week_start_falls_back_to_the_older_key() {
        assert_eq!(
            week_start(&json!({"first_day_of_week_v2": 1.0})),
            Some("monday")
        );
        assert_eq!(week_start(&json!({"first_day_of_week": 0})), Some("sunday"));
        assert_eq!(week_start(&json!({})), None);
    }

    #[test]
    fn a_column_colour_is_one_of_the_ten_the_column_menu_offers() {
        assert_eq!(split_color("Done=green").expect("green"), ("Done", "Green"));
        assert_eq!(
            split_color("a=b=light pink").expect("pink"),
            ("a=b", "LightPink")
        );
        assert!(split_color("Done=Charcoal").is_err());
        assert!(split_color("Done").is_err());
    }

    #[test]
    fn an_option_colour_is_one_of_the_twenty_the_option_menu_offers() {
        assert_eq!(option_color_word("charcoal").expect("charcoal"), "Charcoal");
        assert_eq!(option_color_word("Light_Pink").expect("pink"), "LightPink");
        assert_eq!(option_color_word("LightPink").expect("pink"), "LightPink");
        let refused = option_color_word("teal").unwrap_err().to_string();
        assert!(refused.contains("purple, pink, light-pink"), "{refused}");
        assert!(refused.contains("sand, charcoal"), "{refused}");
        assert_eq!(color_shown("Sapphire"), "sapphire");
        assert_eq!(color_shown("Unheard"), "Unheard");
    }

    #[test]
    fn a_column_calculates_only_what_its_field_type_offers() {
        assert!(calculations_for(1).contains(&4));
        assert!(!calculations_for(0).contains(&4));
        assert!(calculations_for(FIELD_TYPE_CHECKBOX).contains(&13));
        assert!(calculations_for(10).is_empty());
    }

    #[test]
    fn the_enum_words_match_the_stored_numbers() {
        assert_eq!(Zoom::BiWeek.number(), 3);
        assert_eq!(choice_name(&ZOOMS, Zoom::Year.number()), "year");
        assert_eq!(
            word_of(Some(1), FieldLists::value_variants(), 0),
            "blocking"
        );
        assert_eq!(word_of(Some(1), Shift::value_variants(), 0), "keep-gap");
        assert_eq!(word_of(None, Shift::value_variants(), 0), "overlap-only");
    }
}
