mod cells;
mod cmds;
mod upsert_key;

use appf_core::{Ctx, Result};
use clap::{Args, Subcommand};

pub use cells::{cell_value, display_cell, normalize_fields, parse_cell_arg, short};
pub use cmds::resolve_database;

#[derive(Debug, clap::Subcommand)]
pub enum Cmd {
    #[command(subcommand, about = "Databases: list, fields, rows")]
    Db(DbCmd),
}

#[derive(Debug, Subcommand)]
pub enum DbCmd {
    #[command(about = "List the databases of the workspace with their views")]
    List,
    #[command(about = "Show the fields (columns) of a database")]
    Fields(DbArg),
    #[command(about = "List the rows of a database with their cells")]
    Rows(RowsArgs),
    #[command(subcommand, about = "Work on one row")]
    Row(RowCmd),
    #[command(subcommand, about = "Work on fields")]
    Field(FieldCmd),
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
}

#[derive(Debug, Args)]
pub struct CellArgs {
    #[arg(
        long = "cell",
        value_name = "FIELD=VALUE",
        allow_hyphen_values = true,
        help = "A cell as 'Field name=value' (or 'field id=value'); repeat for more cells. \
                Multi select: a,b. Checkbox: true or false. Number: 42, -3.5 or 1.5e3. \
                Date: 2026-12-24, or 2026-12-24T10:00:00Z to show the time. \
                Checklist: a,b or a JSON list. An empty value clears the cell"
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
        #[arg(
            long,
            conflicts_with = "doc",
            help = "Read the row's document (Markdown) from this file"
        )]
        doc_file: Option<std::path::PathBuf>,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "The row's document (Markdown) as text"
        )]
        doc: Option<String>,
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
            help = "Read the row's document (Markdown) from this file"
        )]
        doc_file: Option<std::path::PathBuf>,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "The row's document (Markdown) as text"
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
    },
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
            help = "Field type: text, number, date, select, multiselect, checkbox, url, checklist (or 0 to 7)"
        )]
        field_type: String,
    },
    #[command(about = "Delete a field (column) for good, with its settings in every view")]
    Rm {
        #[arg(
            help = "Database id, or PATH / view id of a database view, such as a grid or a list"
        )]
        db: String,
        #[arg(help = "Field name (case does not matter) or field id")]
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
        #[arg(help = "Field name (case does not matter) or field id")]
        field: String,
        #[arg(allow_hyphen_values = true, help = "The new name")]
        new_name: String,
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
        #[arg(help = "Field name (case does not matter) or field id")]
        field: String,
        #[arg(
            required = true,
            allow_hyphen_values = true,
            help = "Names of the new options"
        )]
        names: Vec<String>,
    },
}

pub async fn run(ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Db(db) => cmds::run(ctx, db).await,
    }
}
