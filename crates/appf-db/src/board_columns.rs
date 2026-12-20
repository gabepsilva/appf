use appf_core::collab_edit::{
    set_collab_row_deleted, FIELD_TYPE_CHECKBOX, FIELD_TYPE_MULTI_SELECT, FIELD_TYPE_SINGLE_SELECT,
};
use appf_core::collab_fields::{database_views, DatabaseField, DatabaseView};
use appf_core::collab_view_settings::{
    delete_option, move_board_column, rename_option, OptionPlace,
};
use appf_core::collab_views::{board_groups, BoardGroup, LAYOUT_BOARD};
use appf_core::output::{print_json, print_table, term_safe_line};
use appf_core::{Ctx, Error, Result};
use clap::{ArgGroup, Args, Subcommand};
use serde_json::json;

use crate::book::Meaning;
use crate::open::OpenDatabase;
use crate::rows::rows_of_view;
use crate::tabs::{group_label, open_view, pick_group};
use crate::views::ViewArg;

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("place").required(true).args(["before", "after", "first", "last"])))]
pub struct ColumnSpot {
    #[arg(
        long,
        value_name = "COLUMN",
        allow_hyphen_values = true,
        help = "Put the column just left of this column"
    )]
    pub before: Option<String>,
    #[arg(
        long,
        value_name = "COLUMN",
        allow_hyphen_values = true,
        help = "Put the column just right of this column"
    )]
    pub after: Option<String>,
    #[arg(long, help = "Put the column first")]
    pub first: bool,
    #[arg(long, help = "Put the column last")]
    pub last: bool,
}

#[derive(Debug, Subcommand)]
pub enum ColumnCmd {
    #[command(
        about = "Move a column of one board left or right, as dragging its header does; the options of the \
                 field and the other boards keep their order"
    )]
    Move {
        #[command(flatten)]
        view: ViewArg,
        #[arg(
            allow_hyphen_values = true,
            help = "The column: an option, \"No <field>\", \"Checked\" or \"Unchecked\", or the id of one"
        )]
        column: String,
        #[command(flatten)]
        place: ColumnSpot,
    },
    #[command(
        about = "Give a column of a board a new name, as Rename in the menu of the column does; \
                 the column is an option of a select field, so the option gets the name in every view"
    )]
    Rename {
        #[command(flatten)]
        view: ViewArg,
        #[arg(help = "The column: the name or the id of its option")]
        column: String,
        #[arg(help = "The new name")]
        name: String,
    },
    #[command(
        about = "Delete a column of a board and the rows of its cards, as Delete in the menu of the column does"
    )]
    Rm {
        #[command(flatten)]
        view: ViewArg,
        #[arg(
            help = "The column: an option, \"No <field>\", \"Checked\" or \"Unchecked\", or the id of one"
        )]
        column: String,
        #[arg(
            long,
            help = "Delete it; without this appf only says what it would delete"
        )]
        yes: bool,
    },
}

pub async fn run(ctx: &Ctx, ws: &str, cmd: ColumnCmd) -> Result<()> {
    match cmd {
        ColumnCmd::Move {
            view,
            column,
            place,
        } => move_to(ctx, ws, &view, &column, &place).await,
        ColumnCmd::Rename { view, column, name } => rename(ctx, ws, &view, &column, &name).await,
        ColumnCmd::Rm { view, column, yes } => rm(ctx, ws, &view, &column, yes).await,
    }
}

fn quoted(text: &str) -> String {
    term_safe_line(&format!("{text:?}"))
}

fn is_select(field: &DatabaseField) -> bool {
    matches!(
        field.field_type,
        FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT
    )
}

struct Column {
    field: DatabaseField,
    group: BoardGroup,
    label: String,
}

struct Columns {
    field: DatabaseField,
    groups: Vec<BoardGroup>,
}

impl Columns {
    fn label(&self, group: &BoardGroup) -> String {
        group_label(group, Some(&self.field))
    }

    fn pick(&self, token: &str) -> Result<&BoardGroup> {
        pick_group(&self.groups, Some(&self.field), token)
    }

    fn place(&self, spot: &ColumnSpot) -> Result<OptionPlace> {
        let anchor = |token: &str| self.pick(token).map(|group| group.id.clone());
        Ok(match (&spot.before, &spot.after, spot.first) {
            (Some(token), _, _) => OptionPlace::Before(anchor(token)?),
            (_, Some(token), _) => OptionPlace::After(anchor(token)?),
            (_, _, true) => OptionPlace::First,
            _ => OptionPlace::Last,
        })
    }
}

fn columns_of(open: &OpenDatabase<'_>, view: &DatabaseView) -> Result<Columns> {
    if view.layout != LAYOUT_BOARD {
        return Err(Error::Validation(format!(
            "View {} is not a board. Only a board has columns; give the path or the id of one.",
            quoted(&view.name)
        )));
    }
    let (field_id, groups) = board_groups(&view.groups).ok_or_else(|| {
        Error::Validation(format!(
            "Board {} is not grouped by a field yet. Group it with `appf db view group --by`.",
            quoted(&view.name)
        ))
    })?;
    let field = open
        .fields
        .iter()
        .find(|field| field.id == field_id)
        .cloned()
        .ok_or_else(|| {
            Error::Validation(format!(
                "Board {} is grouped by a field the database no longer has.",
                quoted(&view.name)
            ))
        })?;
    Ok(Columns { field, groups })
}

fn column_of(open: &OpenDatabase<'_>, view: &DatabaseView, token: &str) -> Result<Column> {
    let columns = columns_of(open, view)?;
    let group = columns.pick(token)?.clone();
    Ok(Column {
        label: columns.label(&group),
        field: columns.field,
        group,
    })
}

async fn move_to(ctx: &Ctx, ws: &str, arg: &ViewArg, token: &str, spot: &ColumnSpot) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let columns = columns_of(&open, &view)?;
    let column = columns.pick(token)?;
    let place = columns.place(spot)?;
    let changed = move_board_column(&open.doc, &open.id, &view.id, &column.id, &place)?;
    let bytes = if changed { open.save().await? } else { 0 };
    let after = database_views(&open.doc, &open.id)?;
    let groups = after
        .iter()
        .find(|known| known.id == view.id)
        .and_then(|view| board_groups(&view.groups))
        .map_or_else(Vec::new, |(_, groups)| groups);
    if ctx.json {
        print_json(&json!({
            "view_id": view.id,
            "field_id": columns.field.id,
            "moved": column.id,
            "changed": changed,
            "columns": groups
                .iter()
                .map(|group| json!({
                    "id": group.id, "name": columns.label(group), "visible": group.visible,
                }))
                .collect::<Vec<_>>(),
            "update_bytes": bytes,
        }));
        return Ok(());
    }
    let names: Vec<String> = groups
        .iter()
        .map(|group| {
            let hidden = if group.visible { "" } else { " (hidden)" };
            format!("{}{hidden}", quoted(&columns.label(group)))
        })
        .collect();
    println!(
        "Columns of board {}{}: {}",
        quoted(&view.name),
        if changed { "" } else { " (no change)" },
        names.join(", ")
    );
    Ok(())
}

async fn rename(ctx: &Ctx, ws: &str, arg: &ViewArg, token: &str, name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(Error::Validation(
            "The name of a column must not be empty.".into(),
        ));
    }
    let (open, view) = open_view(ctx, ws, arg).await?;
    let column = column_of(&open, &view, token)?;
    if !is_select(&column.field) || column.group.no_status {
        return Err(Error::Validation(format!(
            "Column {} has no option to rename: only the column of an option of a select or multi select \
             field has a name of its own.",
            quoted(&column.label)
        )));
    }
    rename_option(
        &open.doc,
        &open.id,
        &column.field.id,
        &column.group.id,
        name,
    )?;
    open.save().await?;
    if ctx.json {
        print_json(&json!({
            "view_id": view.id,
            "field_id": column.field.id,
            "option_id": column.group.id,
            "old_name": column.label,
            "name": name,
        }));
    } else {
        println!(
            "Renamed column {} of board {} to {}; the option of field {} has the new name in every view",
            quoted(&column.label),
            quoted(&view.name),
            quoted(name),
            quoted(&column.field.name)
        );
    }
    Ok(())
}

pub fn in_column(group: &BoardGroup, field_type: i64, meaning: &Meaning) -> bool {
    if field_type == FIELD_TYPE_CHECKBOX {
        let checked = matches!(meaning, Meaning::Check(true));
        return if group.id == "Yes" { checked } else { !checked };
    }
    match meaning {
        Meaning::Options(ids) if group.no_status => ids.is_empty(),
        Meaning::Options(ids) => ids.contains(&group.id),
        Meaning::Nothing => group.no_status,
        _ => false,
    }
}

struct Card {
    id: String,
    title: String,
}

async fn cards_of(
    open: &OpenDatabase<'_>,
    view: &DatabaseView,
    column: &Column,
) -> Result<Vec<Card>> {
    let primary = open.fields.iter().find(|field| field.primary);
    let mut wanted = vec![column.field.id.clone()];
    wanted.extend(primary.map(|field| field.id.clone()));
    let (rows, book) = rows_of_view(open.ctx, open.ws, &open.id, &view.id, &wanted).await?;
    let Some(book) = book else {
        return Ok(Vec::new());
    };
    Ok(rows
        .into_iter()
        .filter(|row| {
            let answer = book.answer(&open.id, row, &column.field.id);
            in_column(&column.group, column.field.field_type, &answer.meaning)
        })
        .map(|row| Card {
            title: primary
                .map(|field| book.answer(&open.id, &row, &field.id).text)
                .unwrap_or_default(),
            id: row,
        })
        .collect())
}

async fn rm(ctx: &Ctx, ws: &str, arg: &ViewArg, token: &str, yes: bool) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let column = column_of(&open, &view, token)?;
    let cards = cards_of(&open, &view, &column).await?;
    let takes_option = is_select(&column.field) && !column.group.no_status;
    if !yes {
        return Err(say_what_would_go(ctx, &view, &column, &cards, takes_option));
    }
    if takes_option {
        delete_option(&open.doc, &open.id, &column.field.id, &column.group.id)?;
    }
    for card in &cards {
        set_collab_row_deleted(&open.doc, &card.id, true, &open.id)?;
    }
    open.save().await?;
    if ctx.json {
        print_json(&json!({
            "view_id": view.id,
            "field_id": column.field.id,
            "column": column.group.id,
            "option_deleted": takes_option,
            "deleted_rows": cards.iter().map(|card| &card.id).collect::<Vec<_>>(),
        }));
    } else if takes_option {
        println!(
            "Deleted column {} of board {}, the option of field {} and {} row(s)",
            quoted(&column.label),
            quoted(&view.name),
            quoted(&column.field.name),
            cards.len()
        );
    } else {
        println!(
            "Deleted the {} row(s) of column {} of board {}; the column stays, as it is not an option",
            cards.len(),
            quoted(&column.label),
            quoted(&view.name)
        );
    }
    Ok(())
}

fn say_what_would_go(
    ctx: &Ctx,
    view: &DatabaseView,
    column: &Column,
    cards: &[Card],
    takes_option: bool,
) -> Error {
    if ctx.json {
        print_json(&json!({
            "view_id": view.id,
            "field_id": column.field.id,
            "column": column.group.id,
            "would_delete_option": takes_option,
            "would_delete_rows": cards
                .iter()
                .map(|card| json!({"row_id": card.id, "primary_cell": card.title}))
                .collect::<Vec<_>>(),
        }));
    } else {
        if takes_option {
            println!(
                "Would delete column {} of board {}, the option of field {} in every view, and {} row(s):",
                quoted(&column.label),
                quoted(&view.name),
                quoted(&column.field.name),
                cards.len()
            );
        } else {
            println!(
                "Would delete the {} row(s) of column {} of board {}; the column stays, as it is not an option:",
                cards.len(),
                quoted(&column.label),
                quoted(&view.name)
            );
        }
        let table: Vec<Vec<String>> = cards
            .iter()
            .map(|card| vec![card.id.clone(), term_safe_line(&card.title)])
            .collect();
        print_table(&["ROW", "PRIMARY CELL"], &table);
    }
    Error::Validation(
        "Nothing was deleted. Run it again with --yes to delete the column and these rows.".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(id: &str, no_status: bool) -> BoardGroup {
        BoardGroup {
            id: id.into(),
            visible: true,
            no_status,
        }
    }

    #[test]
    fn a_card_is_in_the_column_of_each_of_its_options() {
        let both = Meaning::Options(vec!["o1".into(), "o2".into()]);
        assert!(in_column(
            &group("o1", false),
            FIELD_TYPE_MULTI_SELECT,
            &both
        ));
        assert!(in_column(
            &group("o2", false),
            FIELD_TYPE_MULTI_SELECT,
            &both
        ));
        assert!(!in_column(
            &group("o3", false),
            FIELD_TYPE_MULTI_SELECT,
            &both
        ));
        assert!(!in_column(
            &group("F", true),
            FIELD_TYPE_MULTI_SELECT,
            &both
        ));
    }

    #[test]
    fn a_card_without_an_option_is_in_the_column_of_rows_without_a_value() {
        let none = Meaning::Options(Vec::new());
        assert!(in_column(
            &group("F", true),
            FIELD_TYPE_SINGLE_SELECT,
            &none
        ));
        assert!(in_column(
            &group("F", true),
            FIELD_TYPE_SINGLE_SELECT,
            &Meaning::Nothing
        ));
        assert!(!in_column(
            &group("o1", false),
            FIELD_TYPE_SINGLE_SELECT,
            &Meaning::Nothing
        ));
    }

    #[test]
    fn an_unticked_or_empty_checkbox_is_in_the_unchecked_column() {
        let yes = group("Yes", false);
        let no = group("No", false);
        assert!(in_column(&yes, FIELD_TYPE_CHECKBOX, &Meaning::Check(true)));
        assert!(!in_column(&no, FIELD_TYPE_CHECKBOX, &Meaning::Check(true)));
        assert!(in_column(&no, FIELD_TYPE_CHECKBOX, &Meaning::Check(false)));
        assert!(in_column(&no, FIELD_TYPE_CHECKBOX, &Meaning::Nothing));
    }
}
