use appf_core::output::{print_json, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{json, Map, Value};

pub const LANGUAGES: &[&str] = &[
    "en", "am-ET", "ar-SA", "ca-ES", "ckb-KU", "cs-CZ", "de-DE", "el-GR", "es-VE", "eu-ES", "fa",
    "fr-CA", "fr-FR", "he", "hin", "hu-HU", "id-ID", "it-IT", "ja-JP", "ko-KR", "pl-PL", "pt-BR",
    "pt-PT", "ru-RU", "sv-SE", "th-TH", "tr-TR", "uk-UA", "ur", "vi", "vi-VN", "zh-CN", "zh-TW",
];

#[derive(Debug, Subcommand)]
pub enum WorkspaceCmd {
    #[command(
        about = "Rename the workspace, as Rename workspace in the workspace menu does. It is the default workspace, or the one -w names"
    )]
    Rename {
        #[arg(allow_hyphen_values = true, help = "The new name")]
        name: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum AccountCmd {
    #[command(
        about = "Change the settings of Settings > Account & App, and the name of the account. Settings left out stay as they are"
    )]
    Set(SetArgs),
}

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("change").required(true).multiple(true)))]
pub struct SetArgs {
    #[arg(
        long,
        group = "change",
        allow_hyphen_values = true,
        help = "The name of the account"
    )]
    name: Option<String>,
    #[arg(long, group = "change", value_enum, help = "Date format")]
    date_format: Option<DateFormat>,
    #[arg(long, group = "change", value_enum, help = "Time format")]
    time_format: Option<TimeFormat>,
    #[arg(long, group = "change", value_enum, help = "The first day of the week")]
    start_week_on: Option<WeekStart>,
    #[arg(
        long,
        group = "change",
        value_name = "CODE",
        help = "The language of the app: en, am-ET, ar-SA, ca-ES, ckb-KU, cs-CZ, de-DE, el-GR, \
                es-VE, eu-ES, fa, fr-CA, fr-FR, he, hin, hu-HU, id-ID, it-IT, ja-JP, ko-KR, pl-PL, \
                pt-BR, pt-PT, ru-RU, sv-SE, th-TH, tr-TR, uk-UA, ur, vi, vi-VN, zh-CN or zh-TW"
    )]
    language: Option<String>,
    #[arg(
        long,
        group = "change",
        value_name = "ZONE",
        help = "The time zone, an IANA name such as Europe/Paris or UTC"
    )]
    timezone: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DateFormat {
    #[value(help = "Month/Day/Year")]
    Mdy,
    #[value(help = "Year/Month/Day")]
    Ymd,
    #[value(help = "Year-Month-Day")]
    Iso,
    #[value(help = "Month Day, Year")]
    Friendly,
    #[value(help = "Day/Month/Year")]
    Dmy,
}

impl DateFormat {
    const ALL: [DateFormat; 5] = [
        DateFormat::Mdy,
        DateFormat::Ymd,
        DateFormat::Iso,
        DateFormat::Friendly,
        DateFormat::Dmy,
    ];

    fn stored(self) -> i64 {
        self as i64
    }

    fn shown(self) -> &'static str {
        match self {
            DateFormat::Mdy => "Month/Day/Year",
            DateFormat::Ymd => "Year/Month/Day",
            DateFormat::Iso => "Year-Month-Day",
            DateFormat::Friendly => "Month Day, Year",
            DateFormat::Dmy => "Day/Month/Year",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TimeFormat {
    #[value(name = "12", help = "12 hour")]
    Twelve,
    #[value(name = "24", help = "24 hour")]
    TwentyFour,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WeekStart {
    Sunday,
    Monday,
}

pub fn date_format_text(stored: Option<i64>) -> &'static str {
    let format = DateFormat::ALL
        .into_iter()
        .find(|format| Some(format.stored()) == stored)
        .unwrap_or(DateFormat::Mdy);
    format.shown()
}

pub fn time_format_text(stored: Option<i64>) -> &'static str {
    if stored == Some(1) {
        "24 hour"
    } else {
        "12 hour"
    }
}

pub fn week_start_text(stored: Option<i64>) -> &'static str {
    if stored == Some(1) {
        "Monday"
    } else {
        "Sunday"
    }
}

pub fn timezone_text(metadata: &Value) -> String {
    match metadata.get("timezone") {
        Some(Value::String(zone)) => zone.clone(),
        Some(Value::Object(zone)) => [zone.get("timezone"), zone.get("default_timezone")]
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|zone| !zone.is_empty())
            .unwrap_or("UTC")
            .to_string(),
        _ => "UTC".to_string(),
    }
}

pub fn check_timezone(zone: &str) -> Result<()> {
    let fits = !zone.is_empty()
        && zone
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '_' | '-' | '+'))
        && !zone.starts_with('/')
        && !zone.ends_with('/');
    if fits {
        Ok(())
    } else {
        Err(Error::Validation(format!(
            "'{zone}' is not a time zone name. Give an IANA name such as Europe/Paris or UTC."
        )))
    }
}

pub fn check_language(code: &str) -> Result<&'static str> {
    LANGUAGES
        .iter()
        .find(|known| known.eq_ignore_ascii_case(code))
        .copied()
        .ok_or_else(|| {
            Error::Validation(format!(
                "'{code}' is not a language of the web app. Give one of: {}.",
                LANGUAGES.join(", ")
            ))
        })
}

pub fn account_update(args: &SetArgs, metadata: &Value) -> Result<Value> {
    let mut changed = Map::new();
    if let Some(format) = args.date_format {
        changed.insert("date_format".into(), json!(format.stored()));
    }
    if let Some(format) = args.time_format {
        let stored = if format == TimeFormat::TwentyFour {
            1
        } else {
            0
        };
        changed.insert("time_format".into(), json!(stored));
    }
    if let Some(day) = args.start_week_on {
        let stored = if day == WeekStart::Monday { 1 } else { 0 };
        changed.insert("start_week_on".into(), json!(stored));
    }
    if let Some(code) = &args.language {
        changed.insert("language".into(), json!(check_language(code)?));
    }
    if let Some(zone) = &args.timezone {
        check_timezone(zone)?;
        let detected = metadata
            .pointer("/timezone/default_timezone")
            .and_then(Value::as_str)
            .unwrap_or("UTC");
        changed.insert(
            "timezone".into(),
            json!({"default_timezone": detected, "timezone": zone}),
        );
    }
    let mut body = Map::new();
    if let Some(name) = &args.name {
        if name.trim().is_empty() {
            return Err(Error::Validation("The name cannot be empty.".into()));
        }
        body.insert("name".into(), json!(name));
    }
    if !changed.is_empty() {
        let mut metadata = metadata.as_object().cloned().unwrap_or_default();
        metadata.extend(changed);
        body.insert("metadata".into(), Value::Object(metadata));
    }
    Ok(Value::Object(body))
}

pub fn account_lines(profile: &Value) -> Vec<String> {
    let metadata = profile.get("metadata").cloned().unwrap_or(Value::Null);
    let number = |key: &str| metadata.get(key).and_then(Value::as_i64);
    let language = metadata
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or("en");
    vec![
        format!(
            "email:         {}",
            term_safe_line(str_field(profile, "email", ""))
        ),
        format!(
            "name:          {}",
            term_safe_line(str_field(profile, "name", ""))
        ),
        format!("date format:   {}", date_format_text(number("date_format"))),
        format!("time format:   {}", time_format_text(number("time_format"))),
        format!(
            "start week on: {}",
            week_start_text(number("start_week_on"))
        ),
        format!("language:      {}", term_safe_line(language)),
        format!(
            "time zone:     {}",
            term_safe_line(&timezone_text(&metadata))
        ),
    ]
}

pub async fn account_show(ctx: &Ctx) -> Result<()> {
    let profile = ctx.get("/api/user/profile", &[]).await?;
    if ctx.json {
        print_json(&profile);
    } else {
        for line in account_lines(&profile) {
            println!("{line}");
        }
    }
    Ok(())
}

pub async fn account_set(ctx: &Ctx, args: &SetArgs) -> Result<()> {
    let profile = ctx.get("/api/user/profile", &[]).await?;
    let metadata = profile.get("metadata").cloned().unwrap_or(json!({}));
    let body = account_update(args, &metadata)?;
    ctx.send(Method::POST, "/api/user/update", Some(body))
        .await?;
    account_show(ctx).await
}

pub async fn workspace_rename(ctx: &Ctx, name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(Error::Validation(
            "The name of a workspace cannot be empty.".into(),
        ));
    }
    let id = ctx.workspace_id().await?;
    ctx.send(
        Method::PATCH,
        "/api/workspace",
        Some(json!({"workspace_id": id, "workspace_name": name})),
    )
    .await?;
    if ctx.json {
        print_json(&json!({"workspace_id": id, "workspace_name": name}));
    } else {
        println!(
            "Renamed workspace {} to {}",
            term_safe_line(&id),
            term_safe_line(name)
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_args(line: &[&str]) -> SetArgs {
        #[derive(clap::Parser)]
        struct Line {
            #[command(subcommand)]
            cmd: AccountCmd,
        }
        let mut args = vec!["account", "set"];
        args.extend_from_slice(line);
        match <Line as clap::Parser>::parse_from(args).cmd {
            AccountCmd::Set(args) => args,
        }
    }

    #[test]
    fn settings_are_stored_with_the_numbers_of_the_web_app_and_other_keys_stay() {
        let metadata = json!({
            "icon_url": "https://example.com/me.png",
            "timezone": {"default_timezone": "America/Toronto", "timezone": null},
            "date_format": 2,
        });
        let body = account_update(
            &set_args(&[
                "--date-format",
                "dmy",
                "--time-format",
                "24",
                "--start-week-on",
                "monday",
                "--language",
                "fr-fr",
                "--timezone",
                "Europe/Paris",
            ]),
            &metadata,
        )
        .unwrap();
        assert_eq!(
            body,
            json!({"metadata": {
                "icon_url": "https://example.com/me.png",
                "timezone": {"default_timezone": "America/Toronto", "timezone": "Europe/Paris"},
                "date_format": 4,
                "time_format": 1,
                "start_week_on": 1,
                "language": "fr-FR",
            }})
        );
    }

    #[test]
    fn the_name_alone_leaves_the_settings_out() {
        let body =
            account_update(&set_args(&["--name", "Ada"]), &json!({"date_format": 1})).unwrap();
        assert_eq!(body, json!({"name": "Ada"}));
        assert!(account_update(&set_args(&["--name", " "]), &json!({})).is_err());
    }

    #[test]
    fn date_formats_read_as_the_menu_of_the_web_app_shows_them() {
        let shown: Vec<_> = (0..5).map(|n| date_format_text(Some(n))).collect();
        assert_eq!(
            shown,
            [
                "Month/Day/Year",
                "Year/Month/Day",
                "Year-Month-Day",
                "Month Day, Year",
                "Day/Month/Year"
            ]
        );
        assert_eq!(time_format_text(Some(1)), "24 hour");
        assert_eq!(week_start_text(None), "Sunday");
    }

    #[test]
    fn an_account_with_no_date_format_reads_as_month_day_year_as_the_web_app_shows_it() {
        assert_eq!(date_format_text(None), "Month/Day/Year");
        assert_eq!(time_format_text(None), "12 hour");
    }

    #[test]
    fn the_time_zone_set_wins_over_the_one_the_browser_found() {
        let zone = |timezone: Value| timezone_text(&json!({"timezone": timezone}));
        assert_eq!(
            zone(json!({"default_timezone": "UTC", "timezone": "Asia/Tokyo"})),
            "Asia/Tokyo"
        );
        assert_eq!(
            zone(json!({"default_timezone": "Europe/Rome", "timezone": null})),
            "Europe/Rome"
        );
        assert_eq!(timezone_text(&json!({})), "UTC");
    }

    #[test]
    fn unknown_languages_and_odd_time_zones_are_refused() {
        assert!(check_language("xx-YY").is_err());
        assert_eq!(check_language("ZH-cn").unwrap(), "zh-CN");
        assert!(check_timezone("Europe/Paris").is_ok());
        assert!(check_timezone("Etc/GMT+5").is_ok());
        assert!(check_timezone("Paris time").is_err());
        assert!(check_timezone("").is_err());
    }
}
