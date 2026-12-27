use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use appf_core::mention_lookup::Mentions;
use appf_core::output::print_json;
use appf_core::{Ctx, Error, Result};
use clap::{ArgAction, ArgGroup, Args, ValueEnum};
use serde_json::{json, Map as JsonMap, Value};
use yrs::{Array, ArrayRef, Doc, In, Map, MapRef, ReadTxn, Transact};

use crate::actions::{change_data, push_changed, say, Colour, DataChange, Layer, BLOCK_ID_HELP};
use crate::edit::{block_id, parts, Parts};
use crate::modify::{ancestors, block_map, child_list, data_object, type_of, UNCHANGED};
use crate::ops;
use crate::slash::{
    columns_with, refuse_unknown_text_map, resolve_mentions_in, write_spec, BlockSpec, MAX_COLUMNS,
};

const TABLE: &str = "simple_table";
const TOGGLE: &str = "toggle_list";
const COLUMNS: &str = "simple_columns";

const NARROWEST_TABLE_COLUMN: f64 = 120.0;
const NARROWEST_SHARE: f64 = 0.1;
const WHOLE_WIDTH: std::ops::RangeInclusive<f64> = 0.9..=1.01;

pub const TABLE_HELP: &str = "Rows and columns are counted from 0: row 0 is the first row, the header row when that is on.
Settings that are not named stay as they are. --row-color, --column-color and --column-width can be given
once for each row or column, for example --row-color 1=lemon --row-color 2=azure.
The colours are those of `appf doc block-background`; `default` takes the colour away.

  appf doc table General/Notes BLOCK_ID --header-column on --row-color 1=lemon --column-width 0=143";

pub const COLUMNS_HELP: &str =
    "A new column takes an equal share of the width, and the others shrink to make room, as when a block is
dragged beside a column in the desktop app. None gets narrower than 0.1. A block has at most 10 columns.

  appf doc columns General/Notes BLOCK_ID --add '### Friday'
  appf doc columns General/Notes BLOCK_ID --ratios 0.5,0.25,0.25";

fn require_kind(doc: &Doc, id: &str, wanted: &str, what: &str) -> Result<()> {
    let p = parts(doc)?;
    let txn = doc.transact();
    let ty = type_of(&block_map(&p, &txn, id)?, &txn);
    if ty == wanted {
        return Ok(());
    }
    let around = ancestors(&p, &txn, id)
        .into_iter()
        .find(|(_, _, ty)| ty == wanted)
        .map_or_else(String::new, |(_, outer, _)| {
            format!(" It is inside the {what} {outer}: give that id.")
        });
    Err(Error::Validation(format!(
        "Block {id} is a {ty} block, not a {what}.{around} {UNCHANGED}"
    )))
}

fn stored_data(doc: &Doc, id: &str) -> Result<Value> {
    let p = parts(doc)?;
    let txn = doc.transact();
    let block = block_map(&p, &txn, id)?;
    Ok(Value::Object(data_object(&block, &txn, id)?))
}

fn children_of_type(
    p: &Parts,
    txn: &impl ReadTxn,
    parent: &MapRef,
    ty: &str,
) -> Vec<(u32, String, MapRef)> {
    let Some(list) = child_list(p, txn, parent) else {
        return Vec::new();
    };
    list.iter(txn)
        .enumerate()
        .filter_map(|(at, out)| {
            let id = block_id(out)?;
            let block = block_map(p, txn, &id).ok()?;
            (type_of(&block, txn) == ty).then_some((at as u32, id, block))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

impl Switch {
    fn is_on(self) -> bool {
        self == Switch::On
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Numbered<T> {
    pub number: u32,
    pub value: T,
}

impl<T> FromStr for Numbered<T>
where
    T: FromStr,
    T::Err: fmt::Display,
{
    type Err = String;

    fn from_str(raw: &str) -> std::result::Result<Self, Self::Err> {
        let (number, value) = raw
            .split_once('=')
            .ok_or("write NUMBER=VALUE, where 0 is the first")?;
        let number = number
            .trim()
            .parse()
            .map_err(|_| format!("'{number}' is not a number from 0 up; 0 is the first"))?;
        let value = value.parse().map_err(|e: T::Err| e.to_string())?;
        Ok(Self { number, value })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LineColour(Colour);

impl LineColour {
    fn stored(&self) -> Option<Value> {
        self.0
            .swatch()
            .map(|swatch| Value::from(Layer::Background.token(swatch)))
    }
}

impl FromStr for LineColour {
    type Err = String;

    fn from_str(raw: &str) -> std::result::Result<Self, Self::Err> {
        match raw.parse() {
            Ok(colour @ (Colour::Default | Colour::Named(_))) => Ok(Self(colour)),
            _ => Err(format!(
                "'{raw}' is not a colour of a row or a column. Give one of {}",
                crate::actions::colour_names()
            )),
        }
    }
}

impl fmt::Display for LineColour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColumnWidth {
    Default,
    Pixels(f64),
}

impl ColumnWidth {
    fn stored(self) -> Option<Value> {
        match self {
            ColumnWidth::Default => None,
            ColumnWidth::Pixels(width) => Some(ops::width_value(width)),
        }
    }
}

impl FromStr for ColumnWidth {
    type Err = String;

    fn from_str(raw: &str) -> std::result::Result<Self, Self::Err> {
        if raw.trim().eq_ignore_ascii_case("default") {
            return Ok(ColumnWidth::Default);
        }
        match raw.trim().parse::<f64>() {
            Ok(width) if width.is_finite() && width >= NARROWEST_TABLE_COLUMN => {
                Ok(ColumnWidth::Pixels(width))
            }
            _ => Err(format!(
                "'{raw}' is not a width of a column. Give pixels, {NARROWEST_TABLE_COLUMN} or more as in the web app, or `default`"
            )),
        }
    }
}

impl fmt::Display for ColumnWidth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ColumnWidth::Default => f.write_str("the default width"),
            ColumnWidth::Pixels(width) => write!(f, "{} pixels wide", ops::width_value(*width)),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Args)]
pub struct TableSettings {
    #[arg(
        long,
        value_enum,
        value_name = "ON_OFF",
        help = "Show the first row as a header"
    )]
    pub header_row: Option<Switch>,
    #[arg(
        long,
        value_enum,
        value_name = "ON_OFF",
        help = "Show the first column as a header"
    )]
    pub header_column: Option<Switch>,
    #[arg(
        long = "row-color",
        value_name = "ROW=COLOR",
        allow_hyphen_values = true,
        help = "Background of one row. COLOR: default, mauve, lavender, lilac, mallow, camellia, rose, papaya, mango, lemon, olive, grass, jade, azure, iron"
    )]
    pub row_colours: Vec<Numbered<LineColour>>,
    #[arg(
        long = "column-color",
        value_name = "COLUMN=COLOR",
        allow_hyphen_values = true,
        help = "Background of one column, the same colours"
    )]
    pub column_colours: Vec<Numbered<LineColour>>,
    #[arg(
        long = "column-width",
        value_name = "COLUMN=PIXELS",
        allow_hyphen_values = true,
        help = "Width of one column in pixels, 120 or more; decimals are kept. `default` takes the width away"
    )]
    pub column_widths: Vec<Numbered<ColumnWidth>>,
}

fn refuse_repeats<T>(option: &str, list: &[Numbered<T>]) -> Result<()> {
    let mut seen = HashSet::new();
    match list.iter().find(|one| !seen.insert(one.number)) {
        Some(twice) => Err(Error::Validation(format!(
            "{option} names {} twice. Give each one once. {UNCHANGED}",
            twice.number
        ))),
        None => Ok(()),
    }
}

impl TableSettings {
    pub fn check(&self) -> Result<()> {
        if *self == Self::default() {
            return Err(Error::Validation(format!(
                "Say what to set: --header-row, --header-column, --row-color, --column-color or --column-width. {UNCHANGED}"
            )));
        }
        refuse_repeats("--row-color", &self.row_colours)?;
        refuse_repeats("--column-color", &self.column_colours)?;
        refuse_repeats("--column-width", &self.column_widths)
    }

    fn in_words(&self) -> String {
        let switch = |name: &str, switch: Option<Switch>| {
            switch.map(|s| format!("{name} {}", if s.is_on() { "on" } else { "off" }))
        };
        let colour =
            |line: &str, one: &Numbered<LineColour>| format!("{line} {} {}", one.number, one.value);
        switch("header row", self.header_row)
            .into_iter()
            .chain(switch("header column", self.header_column))
            .chain(self.row_colours.iter().map(|one| colour("row", one)))
            .chain(self.column_colours.iter().map(|one| colour("column", one)))
            .chain(
                self.column_widths
                    .iter()
                    .map(|one| format!("column {} {}", one.number, one.value)),
            )
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn table_size(doc: &Doc, id: &str) -> Result<(usize, usize)> {
    let p = parts(doc)?;
    let txn = doc.transact();
    let table = block_map(&p, &txn, id)?;
    let rows = children_of_type(&p, &txn, &table, "simple_table_row");
    let columns = rows.first().map_or(0, |(_, _, row)| {
        children_of_type(&p, &txn, row, "simple_table_cell").len()
    });
    Ok((rows.len(), columns))
}

fn refuse_outside(
    id: &str,
    line: &str,
    count: usize,
    numbers: impl Iterator<Item = u32>,
) -> Result<()> {
    for number in numbers {
        if number as usize >= count {
            return Err(Error::Validation(format!(
                "Table {id} has {count} {line}s, counted from 0, so there is no {line} {number}. {UNCHANGED}"
            )));
        }
    }
    Ok(())
}

fn put_switch(data: &mut JsonMap<String, Value>, key: &str, wanted: Option<Switch>) {
    if let Some(wanted) = wanted {
        let now = data.get(key).and_then(Value::as_bool).unwrap_or(false);
        if now != wanted.is_on() {
            data.insert(key.into(), Value::Bool(wanted.is_on()));
        }
    }
}

fn put_entries(
    data: &mut JsonMap<String, Value>,
    key: &str,
    entries: impl Iterator<Item = (u32, Option<Value>)>,
) {
    let before = data
        .get(key)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut after = before.clone();
    for (number, value) in entries {
        match value {
            Some(value) => after.insert(number.to_string(), value),
            None => after.remove(&number.to_string()),
        };
    }
    if after != before {
        data.insert(key.into(), Value::Object(after));
    }
}

pub fn set_table(doc: &Doc, id: &str, settings: &TableSettings) -> Result<DataChange> {
    settings.check()?;
    require_kind(doc, id, TABLE, "table")?;
    let (rows, columns) = table_size(doc, id)?;
    let row_colours = &settings.row_colours;
    let column_colours = &settings.column_colours;
    let column_widths = &settings.column_widths;
    refuse_outside(id, "row", rows, row_colours.iter().map(|one| one.number))?;
    refuse_outside(
        id,
        "column",
        columns,
        column_colours
            .iter()
            .map(|one| one.number)
            .chain(column_widths.iter().map(|one| one.number)),
    )?;
    change_data(doc, id, &[TABLE], "table settings", |_, data| {
        put_switch(data, "enable_header_row", settings.header_row);
        put_switch(data, "enable_header_column", settings.header_column);
        let colours = |list: &[Numbered<LineColour>]| {
            list.iter()
                .map(|one| (one.number, one.value.stored()))
                .collect::<Vec<_>>()
        };
        put_entries(data, "row_colors", colours(row_colours).into_iter());
        put_entries(data, "column_colors", colours(column_colours).into_iter());
        put_entries(
            data,
            "column_widths",
            column_widths
                .iter()
                .map(|one| (one.number, one.value.stored())),
        );
        Ok(())
    })
}

pub fn fold_toggle(doc: &Doc, id: &str, fold: bool) -> Result<DataChange> {
    require_kind(doc, id, TOGGLE, "toggle list or toggle heading")?;
    change_data(doc, id, &[TOGGLE], "folding", |_, data| {
        let folded = data.get("collapsed").and_then(Value::as_bool) == Some(true);
        if folded != fold {
            data.insert("collapsed".into(), Value::Bool(fold));
        }
        Ok(())
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnsChange {
    pub added: Vec<String>,
    pub columns: Vec<(String, f64)>,
    pub changed: bool,
}

fn check_shares(shares: &[f64], count: usize) -> Result<()> {
    if shares.len() != count {
        return Err(Error::Validation(format!(
            "--ratios has {} share(s) for {count} columns. Give one for each column, from left to right. {UNCHANGED}",
            shares.len()
        )));
    }
    let whole: f64 = shares.iter().sum();
    if !WHOLE_WIDTH.contains(&whole) {
        return Err(Error::Validation(format!(
            "The shares of --ratios add up to {whole:.3}. Together they are the whole width: make them add up to 1, for example 0.5,0.25,0.25. {UNCHANGED}"
        )));
    }
    Ok(())
}

fn none_under_the_narrowest(shares: Vec<f64>) -> Vec<f64> {
    let missing: f64 = shares
        .iter()
        .map(|share| (NARROWEST_SHARE - share).max(0.0))
        .sum();
    if missing == 0.0 {
        return shares;
    }
    let spare: f64 = shares
        .iter()
        .map(|share| (share - NARROWEST_SHARE).max(0.0))
        .sum();
    let kept = (1.0 - missing / spare).clamp(0.0, 1.0);
    shares
        .iter()
        .map(|share| NARROWEST_SHARE + (share - NARROWEST_SHARE).max(0.0) * kept)
        .collect()
}

struct ExistingColumn {
    id: String,
    block: MapRef,
    position: u32,
    data: JsonMap<String, Value>,
}

impl ExistingColumn {
    fn ratio(&self) -> Option<f64> {
        self.data
            .get("ratio")
            .and_then(Value::as_f64)
            .filter(|ratio| *ratio > 0.0)
    }
}

fn existing_columns(doc: &Doc, p: &Parts, id: &str) -> Result<(ArrayRef, Vec<ExistingColumn>)> {
    let txn = doc.transact();
    let holder = block_map(p, &txn, id)?;
    let list = child_list(p, &txn, &holder).ok_or_else(|| {
        Error::Validation(format!(
            "Block {id} has no child list in this document. {UNCHANGED}"
        ))
    })?;
    let columns = children_of_type(p, &txn, &holder, "simple_column")
        .into_iter()
        .map(|(position, id, block)| {
            let data = data_object(&block, &txn, &id)?;
            Ok(ExistingColumn {
                id,
                block,
                position,
                data,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((list, columns))
}

pub fn change_columns(
    doc: &Doc,
    id: &str,
    new_columns: &[BlockSpec],
    at: Option<u32>,
    shares: Option<&[f64]>,
) -> Result<ColumnsChange> {
    require_kind(doc, id, COLUMNS, "columns block")?;
    let p = parts(doc)?;
    refuse_unknown_text_map(doc, &p)?;
    let (list, existing) = existing_columns(doc, &p, id)?;
    let (before, count) = (existing.len(), existing.len() + new_columns.len());
    if !new_columns.is_empty() && count > MAX_COLUMNS as usize {
        return Err(Error::Validation(format!(
            "Block {id} has {before} columns and would get {count}. A columns block takes at most {MAX_COLUMNS}. {UNCHANGED}"
        )));
    }
    let at = at.map_or(before, |at| at as usize);
    if at > before {
        return Err(Error::Validation(format!(
            "Block {id} has {before} columns, so --at takes 0 (the left) to {before} (the right). {UNCHANGED}"
        )));
    }
    if let Some(shares) = shares {
        check_shares(shares, count)?;
    }
    let shrink = before as f64 / count as f64;
    let mut with_room: Vec<f64> = existing
        .iter()
        .map(|column| column.ratio().unwrap_or(1.0 / before as f64) * shrink)
        .collect();
    if !new_columns.is_empty() {
        with_room = none_under_the_narrowest(with_room);
    }
    let share_of = |place: usize, made_room: f64| shares.map_or(made_room, |shares| shares[place]);
    let first_position = match existing.get(at) {
        Some(column) => column.position,
        None => existing.last().map_or(0, |column| column.position + 1),
    };

    let mut columns = Vec::with_capacity(count);
    let mut changed = !new_columns.is_empty();
    let mut txn = doc.transact_mut();
    for (index, column) in existing.into_iter().enumerate() {
        let place = if index < at {
            index
        } else {
            index + new_columns.len()
        };
        let now = column.ratio();
        let share = share_of(place, with_room[index]);
        if now != Some(share) {
            let mut data = column.data;
            data.insert("ratio".into(), json!(share));
            let data = serde_json::to_string(&Value::Object(data))?;
            column.block.insert(&mut txn, "data", data);
            changed = true;
        }
        columns.push((column.id, share));
    }
    let mut added = Vec::with_capacity(new_columns.len());
    for (offset, spec) in new_columns.iter().enumerate() {
        let place = at + offset;
        let share = share_of(place, 1.0 / count as f64);
        let spec = BlockSpec {
            data: json!({ "ratio": share }),
            ..spec.clone()
        };
        let new_id = write_spec(&mut txn, &p, &spec, id)?;
        list.insert(
            &mut txn,
            first_position + offset as u32,
            In::from(new_id.as_str()),
        );
        columns.insert(place, (new_id.clone(), share));
        added.push(new_id);
    }
    txn.commit();
    Ok(ColumnsChange {
        added,
        columns,
        changed,
    })
}

fn share(raw: &str) -> std::result::Result<f64, String> {
    match raw.trim().parse::<f64>() {
        Ok(share) if (NARROWEST_SHARE..=1.0).contains(&share) => Ok(share),
        _ => Err(format!(
            "'{raw}' is not a share of the width. Give a number from {NARROWEST_SHARE} to 1, such as 0.25"
        )),
    }
}

#[derive(Debug, Args)]
pub struct TableArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(
        allow_hyphen_values = true,
        help = "Block id of the table, as `appf doc blocks` shows it"
    )]
    block_id: String,
    #[command(flatten)]
    settings: TableSettings,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("state").required(true).multiple(false).args(["fold", "unfold"])))]
pub struct ToggleArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(allow_hyphen_values = true, help = BLOCK_ID_HELP)]
    block_id: String,
    #[arg(long, help = "Hide the blocks under it")]
    fold: bool,
    #[arg(long, help = "Show the blocks under it")]
    unfold: bool,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args(["add", "ratios"])))]
pub struct ColumnsArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(
        allow_hyphen_values = true,
        help = "Block id of the columns block, as `appf doc blocks` shows it"
    )]
    block_id: String,
    #[arg(
        long,
        value_name = "MARKDOWN",
        allow_hyphen_values = true,
        help = "Add a column with this content, '' for an empty one. Give it once per new column, from left to right"
    )]
    add: Vec<String>,
    #[arg(
        long,
        value_name = "N",
        requires = "add",
        help = "Place of the first new column, 0 is the left. Default: right of the last column"
    )]
    at: Option<u32>,
    #[arg(
        long,
        value_name = "SHARES",
        value_delimiter = ',',
        value_parser = share,
        action = ArgAction::Append,
        allow_negative_numbers = true,
        help = "Share of the width of every column, from left to right, with commas: 0.5,0.25,0.25. With --add, the new columns count too"
    )]
    ratios: Vec<f64>,
    #[arg(long, requires = "add", help = crate::NOTIFY_HELP)]
    notify: bool,
}

pub async fn table(
    ctx: &Ctx,
    path: &str,
    block_id: &str,
    settings: &TableSettings,
) -> Result<Value> {
    settings.check()?;
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let done = set_table(&open.doc, block_id, settings)?;
    let data = stored_data(&open.doc, block_id)?;
    let bytes = push_changed(ctx, &open, done.changed).await?;
    Ok(json!({
        "view_id": open.id, "block_id": block_id, "type": done.ty,
        "data": data, "changed": done.changed, "update_bytes": bytes,
    }))
}

pub async fn toggle(ctx: &Ctx, path: &str, block_id: &str, fold: bool) -> Result<Value> {
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let done = fold_toggle(&open.doc, block_id, fold)?;
    let bytes = push_changed(ctx, &open, done.changed).await?;
    Ok(json!({
        "view_id": open.id, "block_id": block_id, "type": done.ty,
        "collapsed": fold, "changed": done.changed, "update_bytes": bytes,
    }))
}

pub async fn columns(ctx: &Ctx, args: &ColumnsArgs) -> Result<Value> {
    let count = u32::try_from(args.add.len()).unwrap_or(u32::MAX);
    if count > MAX_COLUMNS {
        return Err(Error::Validation(format!(
            "There are {count} --add, and a columns block takes at most {MAX_COLUMNS} columns. {UNCHANGED}"
        )));
    }
    let mut added = columns_with(count, &args.add)?.children;
    let open = ops::OpenDoc::to_change(ctx, &args.path).await?;
    let mut mentions = Mentions::new(ctx, &open.ws, Some(&open.id));
    for column in &mut added {
        resolve_mentions_in(&mut mentions, column).await?;
    }
    let shares = (!args.ratios.is_empty()).then_some(args.ratios.as_slice());
    let done = change_columns(&open.doc, &args.block_id, &added, args.at, shares)?;
    let bytes = push_changed(ctx, &open, done.changed).await?;
    let columns: Vec<Value> = done
        .columns
        .iter()
        .map(|(id, ratio)| json!({"id": id, "ratio": ratio}))
        .collect();
    let mut out = json!({
        "view_id": open.id, "block_id": args.block_id, "type": COLUMNS,
        "added": done.added, "columns": columns, "changed": done.changed,
        "update_bytes": bytes,
    });
    if !done.added.is_empty() {
        ops::mark_row_body_filled(ctx, &open.ws, &args.path).await?;
        if ops::row_id_of(&args.path)?.is_none() {
            if let Some(warning) = mentions
                .tell_the_people_or_warn(Some(&args.block_id), args.notify)
                .await
            {
                out["warning"] = json!(warning);
            }
        }
    }
    Ok(out)
}

fn is_changed(out: &Value) -> bool {
    out["changed"] == json!(true)
}

pub async fn run_table(ctx: &Ctx, args: TableArgs) -> Result<()> {
    let out = table(ctx, &args.path, &args.block_id, &args.settings).await?;
    if ctx.json {
        print_json(&out);
    } else if is_changed(&out) {
        say(format!(
            "Table {}: {}.",
            args.block_id,
            args.settings.in_words()
        ));
    } else {
        say(format!(
            "Table {} has those settings already. {UNCHANGED}",
            args.block_id
        ));
    }
    Ok(())
}

pub async fn run_toggle(ctx: &Ctx, args: ToggleArgs) -> Result<()> {
    let out = toggle(ctx, &args.path, &args.block_id, args.fold).await?;
    let state = if args.fold { "folded" } else { "unfolded" };
    if ctx.json {
        print_json(&out);
    } else if is_changed(&out) {
        say(format!("Toggle {} is now {state}.", args.block_id));
    } else {
        say(format!(
            "Toggle {} is {state} already. {UNCHANGED}",
            args.block_id
        ));
    }
    Ok(())
}

pub async fn run_columns(ctx: &Ctx, args: ColumnsArgs) -> Result<()> {
    let out = columns(ctx, &args).await?;
    if ctx.json {
        print_json(&out);
        return Ok(());
    }
    if !is_changed(&out) {
        say(format!(
            "The columns of block {} have those widths already. {UNCHANGED}",
            args.block_id
        ));
        return Ok(());
    }
    let list = |key: &str| out[key].as_array().cloned().unwrap_or_default();
    let added: Vec<String> = list("added")
        .iter()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect();
    let shares: Vec<String> = list("columns")
        .iter()
        .map(|column| format!("{:.3}", column["ratio"].as_f64().unwrap_or_default()))
        .collect();
    let start = if added.is_empty() {
        String::new()
    } else {
        format!("Added column(s) {}. ", added.join(", "))
    };
    say(format!(
        "{start}Block {} has {} columns, with the shares {}.",
        args.block_id,
        shares.len(),
        shares.join(", ")
    ));
    Ok(())
}
