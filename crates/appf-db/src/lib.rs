mod about;
mod block_tabs;
mod board_columns;
mod book;
mod cell_keys;
mod cells;
mod cmds;
mod columns;
mod comments;
mod date_reminders;
mod fields;
mod filter;
mod held;
mod kinds;
mod links;
mod open;
mod options;
mod order;
mod retype;
mod rollup;
mod row_actions;
mod row_comments;
mod rows;
mod setup;
mod tabs;
mod template_edit;
mod template_store;
mod templates;
mod two_way;
mod upsert_key;
mod values;
mod view_settings;
mod views;

use appf_core::{Ctx, Result};
use clap::{Args, Subcommand};

pub use cells::{cell_value, display_cell, normalize_fields, parse_cell_arg, short};
pub use cmds::resolve_database;
pub use setup::SetupArgs;
pub use tabs::{NewLayout, ViewCmd};
pub use views::{FilterCmd, FormCmd, SortCmd, ViewArg};

pub(crate) const FIELD_HELP: &str = "Field name (case does not matter) or field id";
pub(crate) const FIELDS_HELP: &str =
    "Field names or field ids; when an id starts with -, put -- before the list";

#[derive(Debug, clap::Subcommand)]
pub enum Cmd {
    #[command(subcommand, about = "Databases: list, fields, rows")]
    Db(DbCmd),
}

#[derive(Debug, Subcommand)]
pub enum DbCmd {
    #[command(about = "List the databases of the workspace with their views")]
    List,
    #[command(about = "Show the fields (columns) of a database, in the order of a view")]
    Fields(DbArg),
    #[command(about = "List the rows of a database with their cells")]
    Rows(RowsArgs),
    #[command(subcommand, about = "Work on one row")]
    Row(RowCmd),
    #[command(subcommand, about = "Work on fields")]
    Field(FieldCmd),
    #[command(subcommand, about = "Work on the filters of a view")]
    Filter(FilterCmd),
    #[command(subcommand, about = "Work on the sorts of a view")]
    Sort(SortCmd),
    #[command(subcommand, about = "Work on the questions of a form")]
    Form(FormCmd),
    #[command(subcommand, about = "Work on the views of a database: its tabs")]
    View(ViewCmd),
    #[command(subcommand, about = "The row templates of a database")]
    Template(templates::TemplateCmd),
}

#[derive(Debug, Args)]
pub struct DbArg {
    #[arg(help = "Database id, or PATH / view id of a database view, such as a grid or a list")]
    pub db: String,
}

#[derive(Debug, Args)]
pub struct RowsArgs {
    #[arg(help = "Database id, or PATH / view id of a database view, such as a grid or a list")]
    pub db: String,
    #[arg(long, help = "Show at most this many rows")]
    pub limit: Option<usize>,
    #[arg(
        long,
        help = "Only rows updated after this time (ISO 8601, for example 2026-12-01T00:00:00Z)"
    )]
    pub updated_after: Option<String>,
    #[arg(
        long,
        value_name = "FILTER",
        help = "Only rows that fit 'FIELD CONDITION VALUE', for example 'Price > 5', 'Status is Done', \
                'Status is New, Confirmed' for any of several options (also 'is any of', 'is not any of'), \
                'Due before 2026-12-24', 'Due is this week', 'Title contains new' or 'Owner is empty'; \
                repeat for more filters"
    )]
    pub filter: Vec<String>,
    #[arg(
        long,
        requires = "filter",
        help = "Keep a row that fits one of the filters; without it a row must fit all of them"
    )]
    pub any: bool,
    #[arg(
        long,
        value_name = "FIELD [desc]",
        allow_hyphen_values = true,
        help = "Sort the rows by this field, for example 'Price' or 'Price desc'; repeat for more fields"
    )]
    pub sort: Vec<String>,
    #[arg(
        long,
        value_name = "TEXT",
        allow_hyphen_values = true,
        help = "Only rows that hold this text in a cell"
    )]
    pub search: Option<String>,
    #[arg(
        long,
        help = "Show the rows as the view DB names shows them: its filters, its sorts and its fields"
    )]
    pub as_view: bool,
}

#[derive(Debug, Args, Default)]
pub struct CellArgs {
    #[arg(
        long = "cell",
        value_name = "FIELD=VALUE",
        allow_hyphen_values = true,
        help = "A cell as 'Field name=value' (or 'field id=value'); repeat for more cells. \
                Multi select: a,b. Checkbox: true or false. Number: 42, -3.5 or 1.5e3. \
                Date: 2026-12-24, or 2026-12-24T10:00:00Z to show the time, or 2026-12-24+08:00 for the midnight that \
                starts the day in that time zone, with no time shown (2026-12-24Z for UTC). \
                Checklist: a,b or a JSON list. Relation: titles or ids of rows. \
                Person: names or email addresses. Media: local files or web addresses of files. Time: 1h30m or 08:30. \
                An empty value clears the cell"
    )]
    pub cell: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub enum RowCmd {
    #[command(about = "Show one row with all its cells")]
    Get {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(help = "Row id")]
        row_id: String,
    },
    #[command(about = "Create a row")]
    Add {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[command(flatten)]
        cells: CellArgs,
        #[command(flatten)]
        reminders: date_reminders::ReminderArgs,
        #[arg(
            long,
            conflicts_with = "doc",
            help = "Read the row's body (Markdown, as `appf doc append` reads it) from this file"
        )]
        doc_file: Option<std::path::PathBuf>,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "The row's body (Markdown, as `appf doc append` reads it) as text"
        )]
        doc: Option<String>,
        #[arg(
            long,
            value_name = "TEMPLATE",
            help = "Start from this row template (name or id), as a template in the menu next to New does: its cells and its page. --cell and --doc go over them"
        )]
        template: Option<String>,
        #[command(flatten)]
        spot: row_actions::SpotArgs,
    },
    #[command(
        about = "Create or update a row by its upsert key (the same key always addresses the same row)"
    )]
    Upsert {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "The upsert key; the same key addresses the same row. appf may add an ending to it, \
                    so another program that sends the plain key reaches a different row"
        )]
        key: String,
        #[arg(
            long,
            help = "Send the key to the server unchanged, as other API clients do. \
                    The web app does not show most rows made this way"
        )]
        raw_key: bool,
        #[command(flatten)]
        cells: CellArgs,
        #[arg(
            long,
            conflicts_with = "doc",
            help = "Replace the whole body of the row with this Markdown file, read as `appf doc append` reads it; an empty file keeps the body"
        )]
        doc_file: Option<std::path::PathBuf>,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "Replace the whole body of the row with this Markdown text, read as `appf doc append` reads it; empty text keeps the body"
        )]
        doc: Option<String>,
    },
    #[command(about = "Change cells of an existing row")]
    Set {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(help = "Row id")]
        row_id: String,
        #[command(flatten)]
        cells: CellArgs,
        #[command(flatten)]
        reminders: date_reminders::ReminderArgs,
    },
    #[command(
        about = "Move a row above or below another row in one view, as dragging it in the web app does"
    )]
    Move(row_actions::MoveArgs),
    #[command(
        about = "Copy a row with its cells, icon, cover and document; the copy goes just below it"
    )]
    Duplicate {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(help = "Row id")]
        row_id: String,
    },
    #[command(
        about = "Add a row to the Favorites of the sidebar, as the star of an open row does, or take it out"
    )]
    Favorite(row_actions::RowFavoriteArgs),
    #[command(about = "Set or remove the icon of a row: an emoji")]
    Icon(row_actions::RowIconArgs),
    #[command(about = "Set or remove the cover of a row: a colour or an image")]
    Cover(row_actions::RowCoverArgs),
    #[command(
        subcommand,
        about = "The comments of a row, as the web app shows them when the row is open"
    )]
    Comment(row_comments::CommentCmd),
    #[command(about = "Delete rows (hidden in every view, like the web app does)")]
    Rm {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(required = true, help = "Row ids")]
        row_ids: Vec<String>,
        #[arg(
            long,
            help = "Really delete; without it the command only says what it would delete"
        )]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum FieldCmd {
    #[command(about = "Add a field (column)")]
    Add {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = "Name of the new field")]
        name: String,
        #[arg(
            long = "type",
            default_value = "text",
            help = "Field type: text, number, date, select, multiselect, checkbox, url, checklist, formula, relation, \
                    rollup, person, media, time, created-time, edited-time, created-by, edited-by, summary or translate"
        )]
        field_type: String,
        #[arg(
            long,
            value_name = "FIELD",
            allow_hyphen_values = true,
            conflicts_with = "after",
            help = "Put the new field just left of this field in every view, as Insert left does"
        )]
        before: Option<String>,
        #[arg(
            long,
            value_name = "FIELD",
            allow_hyphen_values = true,
            help = "Put the new field just right of this field in every view, as Insert right does"
        )]
        after: Option<String>,
        #[command(flatten)]
        setup: Box<SetupArgs>,
        #[command(flatten)]
        two_way: two_way::TwoWayArgs,
    },
    #[command(about = "Delete a field (column) for good, with its settings in every view")]
    Rm {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(
            long,
            help = "Really delete; without it the command only says what it would delete"
        )]
        yes: bool,
    },
    #[command(
        subcommand,
        about = "Work on the options of a select or multi select field"
    )]
    Option(OptionCmd),
    #[command(about = "Give a field (column) a new name")]
    Rename {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(allow_hyphen_values = true, help = "The new name")]
        new_name: String,
    },
    #[command(
        about = "Change the settings of a field: its formula, its formats, what it links to, two-way or one-way"
    )]
    Set {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[command(flatten)]
        setup: Box<SetupArgs>,
        #[command(flatten)]
        two_way: two_way::TwoWayArgs,
        #[arg(
            long,
            conflicts_with = "two_way",
            help = "Relation field: make a two-way relation one-way, as turning off \"Two-way relation\" in the web app \
                    does. This deletes the field on the other side with the links it holds, so it needs --yes"
        )]
        one_way: bool,
        #[arg(
            long,
            requires = "one_way",
            help = "With --one-way: really delete the field on the other side; without it the command only says \
                    what it would delete"
        )]
        yes: bool,
    },
    #[command(about = "Change the type of a field; the cells keep what fits the new type")]
    Type {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(help = "The new type, by the names of `db field add --type`")]
        new_type: String,
        #[command(flatten)]
        setup: Box<SetupArgs>,
    },
    #[command(about = "Hide a field in one view of the database")]
    Hide {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(long, help = "Hide it in every view of the database")]
        all_views: bool,
    },
    #[command(about = "Show a hidden field again in one view of the database")]
    Show {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(long, help = "Show it in every view of the database")]
        all_views: bool,
    },
    #[command(
        about = "Move a field left or right in one view, as dragging its column header does"
    )]
    Move {
        #[arg(
            help = "PATH or view id of a database view; a database id does when the database has one view"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[command(flatten)]
        place: columns::FieldSpot,
    },
    #[command(about = "Set the width of a field's column in one view, as dragging its edge does")]
    Width {
        #[arg(
            help = "PATH or view id of a database view; a database id does when the database has one view"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(help = "The width in pixels, at least 50; a new column is 150")]
        pixels: u32,
    },
    #[command(
        about = "Wrap the text of a field's cells in one view, or not, as \"Wrap text\" does"
    )]
    Wrap {
        #[arg(
            help = "PATH or view id of a database view; a database id does when the database has one view"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(
            value_enum,
            help = "on wraps long text over more lines, off keeps one line"
        )]
        switch: columns::Switch,
    },
    #[command(
        about = "Empty every cell of a field for good, as Clear cells of the column menu does"
    )]
    Clear {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(
            long,
            help = "Really empty the cells; without it the command only says what it would empty"
        )]
        yes: bool,
    },
    #[command(about = "Make a copy of a field, with its settings and cells, next to it")]
    Duplicate {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "Name of the copy; 'NAME (copy)' when left out"
        )]
        name: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum OptionCmd {
    #[command(about = "Add options to a select or multi select field")]
    Add {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(
            required = true,
            allow_hyphen_values = true,
            help = "Names of the new options"
        )]
        names: Vec<String>,
    },
    #[command(about = "List the options of a select or multi select field, in their order")]
    List {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
    },
    #[command(
        about = "Move an option in the list of its field; a board grouped by the field moves its column too"
    )]
    Move {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(
            allow_hyphen_values = true,
            help = "The option: its id, or its name (case does not matter)"
        )]
        option: String,
        #[command(flatten)]
        place: options::OptionSpot,
    },
    #[command(
        about = "Give an option a new name; it keeps its id and colour, so the cells keep it"
    )]
    Rename {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(
            allow_hyphen_values = true,
            help = "The option: its id, or its name (case does not matter)"
        )]
        option: String,
        #[arg(allow_hyphen_values = true, help = "The new name")]
        new_name: String,
    },
    #[command(about = "Give an option another colour")]
    Color {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(
            allow_hyphen_values = true,
            help = "The option: its id, or its name (case does not matter)"
        )]
        option: String,
        #[arg(
            help = "purple, pink, light-pink, orange, yellow, lime, green, aqua, blue, cream, \
                    mint, sky, lilac, pearl, sunset, coral, sapphire, moss, sand or charcoal"
        )]
        color: String,
    },
    #[command(
        about = "Delete options of a field; cells that held one no longer do, and boards lose its column"
    )]
    Rm {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(
            required = true,
            help = "The options: each its id, or its name (case does not matter); \
                    when an id starts with -, put -- before the options and the flags before --"
        )]
        options: Vec<String>,
        #[arg(
            long,
            help = "Really delete; without it the command only says what it would delete"
        )]
        yes: bool,
    },
}

pub async fn run(ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Db(db) => cmds::run(ctx, db).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names_a_field_or_an_option(arg: &clap::Arg) -> bool {
        let by_id = ["field", "fields", "option", "options"].contains(&arg.get_id().as_str());
        let by_value_name = arg.get_value_names().is_some_and(|names| {
            names.iter().any(|name| {
                let name = name.as_str();
                ["FIELD", "OPTION", "GROUP"].contains(&name)
                    || name.starts_with("FIELD ")
                    || name.starts_with("FIELD=")
            })
        });
        let by_help = arg
            .get_help()
            .is_some_and(|help| [FIELD_HELP, FIELDS_HELP].contains(&help.to_string().as_str()));
        by_id || by_value_name || by_help
    }

    fn a_list_at_the_end(arg: &clap::Arg) -> bool {
        arg.is_positional() && matches!(arg.get_action(), clap::ArgAction::Append)
    }

    fn tells_to_put_dashes_before_it(arg: &clap::Arg) -> bool {
        arg.get_help()
            .is_some_and(|help| help.to_string().contains("put -- before"))
    }

    fn refusing_a_dash(command: &clap::Command, path: &str, found: &mut Vec<String>) {
        for arg in command.get_arguments() {
            let taken = if a_list_at_the_end(arg) {
                !arg.is_allow_hyphen_values_set() && tells_to_put_dashes_before_it(arg)
            } else {
                arg.is_allow_hyphen_values_set()
            };
            if names_a_field_or_an_option(arg) && !taken {
                found.push(format!("{path} {}", arg.get_id()));
            }
        }
        for sub in command.get_subcommands() {
            refusing_a_dash(sub, &format!("{path} {}", sub.get_name()), found);
        }
    }

    #[test]
    fn every_field_argument_takes_a_value_that_starts_with_a_dash() {
        let command = Cmd::augment_subcommands(clap::Command::new("appf"));
        let mut found = Vec::new();
        refusing_a_dash(&command, "appf", &mut found);
        assert!(found.is_empty(), "{found:#?}");
    }
}
