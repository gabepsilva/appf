use appf_core::collab_edit::*;
use appf_core::collab_fields::{default_type_option, put_date_and_time_styles, DatabaseField};
use appf_core::output::term_safe_line;
use appf_core::{Error, Result};
use appf_formula::{Column, Content, NumberFormat, Table};
use clap::Args;
use serde_json::{json, Map, Value};

use crate::cmds::resolve_database;
use crate::kinds::{
    choice, display_color, field_type_name, CALCULATIONS, DATE_STYLES, LANGUAGES, ROLLUP_DISPLAYS,
};
use crate::open::{pick, OpenDatabase};
use crate::values::{content_of, formula_source};

#[derive(Debug, Args, Default)]
pub struct SetupArgs {
    #[arg(
        long,
        value_name = "EXPRESSION",
        allow_hyphen_values = true,
        help = "Formula field: what it works out, such as 'prop(\"Price\") * 2'. Fields go by their name"
    )]
    pub formula: Option<String>,
    #[arg(
        long,
        value_name = "NAME",
        help = "Number or formula field: how numbers show, such as number, percent, usd or eur"
    )]
    pub number_format: Option<String>,
    #[arg(
        long,
        value_name = "STYLE",
        help = "Date, created-time or edited-time field: month-day-year, year-month-day, iso, friendly or day-month-year"
    )]
    pub date_format: Option<String>,
    #[arg(
        long,
        value_name = "HOURS",
        value_parser = ["12", "24"],
        help = "Date, created-time or edited-time field: 12 or 24 hours"
    )]
    pub time_format: Option<String>,
    #[arg(
        long,
        value_name = "DB",
        help = "Relation field: the database whose rows it links to"
    )]
    pub relation: Option<String>,
    #[arg(
        long,
        value_name = "LIMIT",
        value_parser = ["one", "none"],
        help = "Relation field: one lets each row link one row only, as Limit: One page of the web app does; \
                none takes the limit away. Links that are there already stay"
    )]
    pub limit: Option<String>,
    #[arg(
        long,
        value_name = "FIELD",
        allow_hyphen_values = true,
        help = "Rollup field: the relation field of this database that it follows"
    )]
    pub through: Option<String>,
    #[arg(
        long,
        value_name = "FIELD",
        allow_hyphen_values = true,
        help = "Rollup field: the field of the related database that it reads"
    )]
    pub target: Option<String>,
    #[arg(
        long,
        value_name = "NAME",
        help = "Rollup field: what it works out, such as count, sum, average, earliest or percent-checked"
    )]
    pub calculate: Option<String>,
    #[arg(
        long = "option",
        value_name = "OPTION",
        allow_hyphen_values = true,
        help = "Rollup field with count-value or percent-value: an option to count; repeat for more"
    )]
    pub options: Vec<String>,
    #[arg(
        long,
        value_name = "FORM",
        value_parser = ["value", "list", "unique"],
        help = "Rollup field: show one value, the list of all values, or the list without repeats"
    )]
    pub show_as: Option<String>,
    #[arg(
        long,
        value_name = "LOOK",
        value_parser = ["number", "bar", "ring"],
        help = "Rollup field that works out a number: show it as a number, a bar or a ring, as \"Show as\" of the web app does"
    )]
    pub display: Option<String>,
    #[arg(
        long,
        value_name = "COLOR",
        help = "Rollup field that works out a number: the color of its bar or ring: default, mauve, lavender, lilac, \
                mallow, camellia, rose, papaya, mango, lemon, olive, grass, jade, azure or iron"
    )]
    pub display_color: Option<String>,
    #[arg(
        long,
        value_name = "NAME",
        help = "Translate field: the language to translate to, such as english or german"
    )]
    pub language: Option<String>,
    #[arg(
        long,
        value_name = "SWITCH",
        value_parser = ["show", "hide"],
        help = "Media field: show or hide the names of the files in its cells"
    )]
    pub file_names: Option<String>,
}

const DATES: &[i64] = &[
    FIELD_TYPE_DATE_TIME,
    FIELD_TYPE_LAST_EDITED_TIME,
    FIELD_TYPE_CREATED_TIME,
];
const ROLLUP: &[i64] = &[FIELD_TYPE_ROLLUP];

impl SetupArgs {
    fn given(&self) -> Vec<(&'static str, &'static [i64])> {
        let all: [(bool, &'static str, &'static [i64]); 15] = [
            (self.formula.is_some(), "--formula", &[FIELD_TYPE_FORMULA]),
            (
                self.number_format.is_some(),
                "--number-format",
                &[FIELD_TYPE_NUMBER, FIELD_TYPE_FORMULA],
            ),
            (self.date_format.is_some(), "--date-format", DATES),
            (self.time_format.is_some(), "--time-format", DATES),
            (
                self.relation.is_some(),
                "--relation",
                &[FIELD_TYPE_RELATION],
            ),
            (self.limit.is_some(), "--limit", &[FIELD_TYPE_RELATION]),
            (self.through.is_some(), "--through", ROLLUP),
            (self.target.is_some(), "--target", ROLLUP),
            (self.calculate.is_some(), "--calculate", ROLLUP),
            (!self.options.is_empty(), "--option", ROLLUP),
            (self.show_as.is_some(), "--show-as", ROLLUP),
            (self.display.is_some(), "--display", ROLLUP),
            (self.display_color.is_some(), "--display-color", ROLLUP),
            (
                self.language.is_some(),
                "--language",
                &[FIELD_TYPE_TRANSLATE],
            ),
            (
                self.file_names.is_some(),
                "--file-names",
                &[FIELD_TYPE_MEDIA],
            ),
        ];
        all.into_iter()
            .filter(|(given, _, _)| *given)
            .map(|(_, name, types)| (name, types))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.given().is_empty()
    }

    fn refuse_those_of_other_types(&self, field_type: i64) -> Result<()> {
        for (name, types) in self.given() {
            if !types.contains(&field_type) {
                let kinds: Vec<String> = types.iter().map(|id| field_type_name(*id)).collect();
                return Err(Error::Validation(format!(
                    "{name} is for a {} field, not for a {} field. Nothing was changed.",
                    kinds.join(" or "),
                    field_type_name(field_type)
                )));
            }
        }
        Ok(())
    }
}

pub const NO_LIMIT: i64 = 0;
pub const ONE_ONLY: i64 = 1;

impl SetupArgs {
    pub fn relation_limit(&self) -> Option<i64> {
        let limit = self.limit.as_deref()?;
        Some(if limit == "one" { ONE_ONLY } else { NO_LIMIT })
    }
}

pub struct Wanted<'a> {
    pub id: &'a str,
    pub field_type: i64,
    pub current: Option<&'a Value>,
}

fn put_styles_given(option: &mut Map<String, Value>, setup: &SetupArgs) -> Result<()> {
    let date_style = setup
        .date_format
        .as_ref()
        .map(|style| choice(&DATE_STYLES, "date format", style))
        .transpose()?;
    let time_style = setup
        .time_format
        .as_ref()
        .map(|hours| i64::from(hours == "24"));
    put_date_and_time_styles(option, date_style, time_style);
    Ok(())
}

fn put_file_names_switch(option: &mut Map<String, Value>, setup: &SetupArgs) {
    if let Some(switch) = &setup.file_names {
        let content = json!({"hide_file_names": switch == "hide"});
        option.insert("content".into(), json!(content.to_string()));
    }
}

pub async fn type_option(
    open: &OpenDatabase<'_>,
    wanted: &Wanted<'_>,
    setup: &SetupArgs,
) -> Result<Value> {
    setup.refuse_those_of_other_types(wanted.field_type)?;
    let mut option = match default_type_option(wanted.field_type) {
        Value::Object(option) => option,
        _ => Map::new(),
    };
    if let Some(Value::Object(current)) = wanted.current {
        option.extend(current.clone());
    }
    if let Some(name) = &setup.number_format {
        let format = NumberFormat::from_name(name).ok_or_else(|| {
            Error::Validation(format!(
                "Unknown number format {name:?}. Use {}.",
                NumberFormat::names().join(", ")
            ))
        })?;
        option.insert("format".into(), json!(format.id()));
    }
    put_styles_given(&mut option, setup)?;
    put_file_names_switch(&mut option, setup);
    if let Some(language) = &setup.language {
        option.insert(
            "language".into(),
            json!(choice(&LANGUAGES, "language", language)?),
        );
    }
    match wanted.field_type {
        FIELD_TYPE_FORMULA => {
            let expression =
                match &setup.formula {
                    Some(source) => stored_formula(&open.fields, wanted.id, source)?,
                    None if wanted.current.is_none() => return Err(Error::Validation(
                        "A formula field needs --formula, such as --formula 'prop(\"Price\") * 2'."
                            .into(),
                    )),
                    None => formula_source(&Value::Object(option.clone())),
                };
            option.insert("expression".into(), json!(expression));
        }
        FIELD_TYPE_RELATION => relation_option(open, setup, &mut option).await?,
        FIELD_TYPE_ROLLUP => rollup_option(open, setup, wanted, &mut option).await?,
        _ => {}
    }
    Ok(Value::Object(option))
}

pub fn stored_formula(fields: &[DatabaseField], own_id: &str, source: &str) -> Result<String> {
    let mut columns: Vec<Column> = fields
        .iter()
        .filter(|field| field.id != own_id)
        .map(|field| Column {
            id: field.id.clone(),
            name: field.name.clone(),
            content: content_of(field),
        })
        .collect();
    let own_name = fields
        .iter()
        .find(|field| field.id == own_id)
        .map_or_else(String::new, |field| field.name.clone());
    let own = |content| Column {
        id: own_id.to_string(),
        name: own_name.clone(),
        content,
    };
    columns.push(own(Content::Formula(String::new())));
    let with_ids = Table::new(columns.clone()).with_ids(source);
    columns.pop();
    columns.push(own(Content::Formula(with_ids.clone())));
    match Table::new(columns).formula(own_id) {
        Some(Err(fault)) => Err(Error::Validation(format!(
            "This formula does not work: {}. Nothing was changed.",
            term_safe_line(&fault.to_string())
        ))),
        _ => Ok(with_ids),
    }
}

const DISPLAY: &str = "__rollup_show_as_type__";
const DISPLAY_COLOR: &str = "__rollup_show_as_color__";
const AS_A_NUMBER: i64 = 0;

fn works_out_a_number(option: &Map<String, Value>) -> bool {
    let stored = |key: &str| option.get(key).and_then(Value::as_f64).map(|n| n as i64);
    let shows_a_list = stored("show_as").unwrap_or(0) != 0;
    let works_out_a_date = matches!(stored("calculation_type"), Some(8..=10));
    !shows_a_list && !works_out_a_date
}

fn put_display(option: &mut Map<String, Value>, setup: &SetupArgs) -> Result<()> {
    let display = setup
        .display
        .as_deref()
        .map(|name| choice(&ROLLUP_DISPLAYS, "display", name))
        .transpose()?;
    let color = setup
        .display_color
        .as_deref()
        .map(display_color)
        .transpose()?;
    if !works_out_a_number(option) {
        if display.is_some_and(|id| id != AS_A_NUMBER) || color.is_some() {
            return Err(Error::Validation(
                "--display bar, --display ring and --display-color are for a rollup that works out a number, not for \
                 one that shows a list or a date. Nothing was changed."
                    .into(),
            ));
        }
        if option.contains_key(DISPLAY) {
            option.insert(DISPLAY.into(), json!(AS_A_NUMBER));
        }
        return Ok(());
    }
    if let Some(id) = display {
        option.insert(DISPLAY.into(), json!(id));
    }
    if let Some(color) = color {
        option.insert(DISPLAY_COLOR.into(), json!(color));
    }
    Ok(())
}

fn text(option: &Map<String, Value>, key: &str) -> String {
    option
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

async fn relation_option(
    open: &OpenDatabase<'_>,
    setup: &SetupArgs,
    option: &mut Map<String, Value>,
) -> Result<()> {
    if let Some(limit) = setup.relation_limit() {
        option.insert("source_limit".into(), json!(limit));
    }
    let Some(related) = &setup.relation else {
        if text(option, "database_id").is_empty() {
            return Err(Error::Validation(
                "A relation field needs --relation with the database whose rows it links to."
                    .into(),
            ));
        }
        return Ok(());
    };
    if option.get("is_two_way") == Some(&json!(true)) {
        return Err(Error::Validation(
            "This is a two-way relation. Make it one-way first with `appf db field set DB FIELD --one-way --yes`, \
             which deletes its field on the other side, then change the database it links to."
                .into(),
        ));
    }
    let id = resolve_database(open.ctx, open.ws, related).await?;
    option.insert("database_id".into(), json!(id));
    Ok(())
}

fn calculation_fits(calculation: i64, field_type: i64) -> bool {
    match calculation {
        0..=4 | 11 | 12 => matches!(field_type, FIELD_TYPE_NUMBER | FIELD_TYPE_FORMULA),
        8..=10 => DATES.contains(&field_type) || field_type == FIELD_TYPE_FORMULA,
        13 | 14 | 19 | 20 => matches!(field_type, FIELD_TYPE_CHECKBOX | FIELD_TYPE_FORMULA),
        18 | 21 => matches!(
            field_type,
            FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT
        ),
        _ => true,
    }
}

async fn rollup_option(
    open: &OpenDatabase<'_>,
    setup: &SetupArgs,
    wanted: &Wanted<'_>,
    option: &mut Map<String, Value>,
) -> Result<()> {
    if wanted.current.is_none() && (setup.through.is_none() || setup.target.is_none()) {
        return Err(Error::Validation(
            "A rollup field needs --through with a relation field, and --target with a field of the related database."
                .into(),
        ));
    }
    if let Some(through) = &setup.through {
        let relation = open.field(through)?;
        if relation.field_type != FIELD_TYPE_RELATION {
            return Err(Error::Validation(format!(
                "Field {:?} is a {} field; --through takes a relation field.",
                relation.name,
                field_type_name(relation.field_type)
            )));
        }
        option.insert("relation_field_id".into(), json!(relation.id));
    }
    let relation_id = text(option, "relation_field_id");
    let related_id = open
        .fields
        .iter()
        .find(|field| field.id == relation_id)
        .and_then(|field| field.option.get("database_id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if related_id.is_empty() {
        return Err(Error::Validation(
            "The relation field of this rollup links to no database.".into(),
        ));
    }
    let related;
    let fields = if related_id == open.id {
        &open.fields
    } else {
        related = OpenDatabase::open(open.ctx, open.ws, &related_id).await?;
        &related.fields
    };
    let target = match &setup.target {
        Some(target) => pick(fields, target)?,
        None => pick(fields, &text(option, "target_field_id"))?,
    };
    if target.field_type == FIELD_TYPE_ROLLUP {
        return Err(Error::Validation(format!(
            "Field {:?} is a rollup itself; a rollup cannot read another rollup.",
            target.name
        )));
    }
    option.insert("target_field_id".into(), json!(target.id));
    if let Some(form) = &setup.show_as {
        let id = match form.as_str() {
            "list" => 1,
            "unique" => 2,
            _ => 0,
        };
        option.insert("show_as".into(), json!(id));
    }
    if let Some(calculation) = &setup.calculate {
        let id = choice(&CALCULATIONS, "calculation", calculation)?;
        option.insert("calculation_type".into(), json!(id));
    }
    let calculation = option
        .get("calculation_type")
        .and_then(Value::as_f64)
        .unwrap_or_default() as i64;
    if !calculation_fits(calculation, target.field_type) {
        return Err(Error::Validation(format!(
            "{} does not work on {:?}, which is a {} field.",
            crate::kinds::choice_name(&CALCULATIONS, calculation),
            target.name,
            field_type_name(target.field_type)
        )));
    }
    if !setup.options.is_empty() {
        let cell_field = crate::values::cell_field(target);
        let ids = setup
            .options
            .iter()
            .map(|name| cell_field.option_id(name).map_err(Error::Validation))
            .collect::<Result<Vec<String>>>()?;
        let stored = match ids.as_slice() {
            [one] => one.clone(),
            many => json!(many).to_string(),
        };
        option.insert("condition_value".into(), json!(stored));
    }
    if crate::rollup::counts_options(calculation) && text(option, "condition_value").is_empty() {
        return Err(Error::Validation(
            "count-value and percent-value need --option with the option to count.".into(),
        ));
    }
    put_display(option, setup)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(setup: SetupArgs) -> Map<String, Value> {
        let mut option = Map::new();
        put_styles_given(&mut option, &setup).expect("stored");
        option
    }

    #[test]
    fn the_file_names_switch_is_stored_as_the_menu_of_the_web_app_stores_it() {
        for (switch, hidden) in [("show", false), ("hide", true)] {
            let mut option = Map::new();
            option.insert("content".into(), json!("{\"files\":[]}"));
            let setup = SetupArgs {
                file_names: Some(switch.into()),
                ..SetupArgs::default()
            };
            put_file_names_switch(&mut option, &setup);
            let content = json!({"hide_file_names": hidden}).to_string();
            assert_eq!(option.get("content"), Some(&json!(content)));
        }
        let mut untouched = Map::new();
        put_file_names_switch(&mut untouched, &SetupArgs::default());
        assert!(untouched.is_empty());
    }

    #[test]
    fn the_file_names_switch_is_for_a_media_field_only() {
        let setup = SetupArgs {
            file_names: Some("show".into()),
            ..SetupArgs::default()
        };
        assert!(!setup.is_empty());
        assert!(setup.refuse_those_of_other_types(FIELD_TYPE_MEDIA).is_ok());
        let fault = setup
            .refuse_those_of_other_types(FIELD_TYPE_RICH_TEXT)
            .expect_err("refused");
        assert!(fault
            .to_string()
            .contains("--file-names is for a media field"));
    }

    fn rollup_shown(
        calculation: i64,
        show_as: i64,
        display: Option<&str>,
        color: Option<&str>,
    ) -> Result<Map<String, Value>> {
        let mut option = Map::new();
        option.insert("calculation_type".into(), json!(calculation));
        option.insert("show_as".into(), json!(show_as));
        option.insert(DISPLAY.into(), json!(1));
        let setup = SetupArgs {
            display: display.map(str::to_string),
            display_color: color.map(str::to_string),
            ..SetupArgs::default()
        };
        put_display(&mut option, &setup).map(|()| option)
    }

    #[test]
    fn the_look_and_color_of_a_rollup_are_stored_as_the_web_app_stores_them() {
        for (look, id) in [("number", 0), ("bar", 1), ("ring", 2)] {
            let option = rollup_shown(21, 0, Some(look), Some("Grass")).expect("stored");
            assert_eq!(option.get("__rollup_show_as_type__"), Some(&json!(id)));
            assert_eq!(
                option.get("__rollup_show_as_color__"),
                Some(&json!("text-color-8"))
            );
        }
        let untouched = rollup_shown(21, 0, None, None).expect("stored");
        assert_eq!(untouched.get(DISPLAY), Some(&json!(1)));
        assert_eq!(untouched.get(DISPLAY_COLOR), None);
        let refused = rollup_shown(21, 0, None, Some("purplish")).expect_err("refused");
        assert!(refused.to_string().contains("azure"));
    }

    #[test]
    fn a_rollup_that_works_out_no_number_takes_no_bar_ring_or_color() {
        for (calculation, show_as) in [(8, 0), (10, 0), (4, 1), (4, 2)] {
            assert!(rollup_shown(calculation, show_as, Some("ring"), None).is_err());
            assert!(rollup_shown(calculation, show_as, None, Some("grass")).is_err());
            let option = rollup_shown(calculation, show_as, None, None).expect("stored");
            assert_eq!(option.get(DISPLAY), Some(&json!(0)));
        }
    }

    #[test]
    fn a_limit_is_for_a_relation_field_only() {
        let with = |limit: &str| SetupArgs {
            limit: Some(limit.into()),
            ..SetupArgs::default()
        };
        assert_eq!(with("one").relation_limit(), Some(1));
        assert_eq!(with("none").relation_limit(), Some(0));
        assert!(with("one")
            .refuse_those_of_other_types(FIELD_TYPE_RELATION)
            .is_ok());
        assert!(with("one")
            .refuse_those_of_other_types(FIELD_TYPE_ROLLUP)
            .is_err());
    }

    #[test]
    fn a_date_format_is_stored_under_the_key_the_web_app_reads() {
        let option = stored(SetupArgs {
            date_format: Some("friendly".into()),
            ..SetupArgs::default()
        });
        assert_eq!(option.get("date_format_v2"), Some(&json!(3)));
        assert_eq!(option.get("date_format"), Some(&json!(3)));
        assert_eq!(option.get("time_format_v2"), None);
    }

    #[test]
    fn a_time_format_is_stored_under_the_key_the_web_app_reads() {
        for (hours, id) in [("24", 1), ("12", 0)] {
            let option = stored(SetupArgs {
                time_format: Some(hours.into()),
                ..SetupArgs::default()
            });
            assert_eq!(option.get("time_format_v2"), Some(&json!(id)));
            assert_eq!(option.get("time_format"), Some(&json!(id)));
            assert_eq!(option.get("date_format_v2"), None);
        }
    }
}
