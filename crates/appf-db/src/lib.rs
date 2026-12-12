//! Database commands: `appf db ...`

mod cells;
mod cmds;

use appf_core::{Ctx, Result};
use clap::{Args, Subcommand};

pub use cells::{cell_value, display_cell, normalize_fields, parse_cell_arg, short};
pub use cmds::resolve_database;

#[derive(Debug, clap::Subcommand)]
pub enum Cmd {
    /// Databases: list, fields, rows
    #[command(subcommand)]
    Db(DbCmd),
}

#[derive(Debug, Subcommand)]
pub enum DbCmd {
    /// List the databases of the workspace with their views
    List,
    /// Show the fields (columns) of a database
    Fields(DbArg),
    /// List the rows of a database with their cells
    Rows(RowsArgs),
    /// Work on one row
    #[command(subcommand)]
    Row(RowCmd),
    /// Work on fields
    #[command(subcommand)]
    Field(FieldCmd),
}

#[derive(Debug, Args)]
pub struct DbArg {
    /// Database id, or PATH / view id of a grid, board or calendar view
    pub db: String,
}

#[derive(Debug, Args)]
pub struct RowsArgs {
    /// Database id, or PATH / view id of a grid, board or calendar view
    pub db: String,
    /// Show at most this many rows
    #[arg(long)]
    pub limit: Option<usize>,
    /// Only rows updated after this time (ISO 8601, for example 2026-12-01T00:00:00Z)
    #[arg(long)]
    pub updated_after: Option<String>,
}

#[derive(Debug, Args)]
pub struct CellArgs {
    /// A cell as 'Field name=value' (or 'field id=value'); repeat for more cells.
    /// Multi select: a,b. Checkbox: true or false. Date: 2026-12-24 or 2026-12-24T10:00:00Z.
    /// Checklist: a,b or a JSON list.
    #[arg(long = "cell", value_name = "FIELD=VALUE")]
    pub cell: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub enum RowCmd {
    /// Show one row with all its cells
    Get {
        /// Database id, or PATH / view id of a grid, board or calendar view
        db: String,
        /// Row id
        row_id: String,
    },
    /// Create a row
    Add {
        /// Database id, or PATH / view id of a grid, board or calendar view
        db: String,
        #[command(flatten)]
        cells: CellArgs,
        /// Read the row's document (Markdown) from this file
        #[arg(long, conflicts_with = "doc")]
        doc_file: Option<std::path::PathBuf>,
        /// The row's document (Markdown) as text
        #[arg(long)]
        doc: Option<String>,
    },
    /// Create or update a row by its upsert key (the server derives the row id from the key)
    Upsert {
        /// Database id, or PATH / view id of a grid, board or calendar view
        db: String,
        /// The upsert key (pre_hash); the same key addresses the same row
        #[arg(long)]
        key: String,
        #[command(flatten)]
        cells: CellArgs,
        /// Read the row's document (Markdown) from this file
        #[arg(long, conflicts_with = "doc")]
        doc_file: Option<std::path::PathBuf>,
        /// The row's document (Markdown) as text
        #[arg(long)]
        doc: Option<String>,
    },
    /// Change cells of an existing row
    Set {
        /// Database id, or PATH / view id of a grid, board or calendar view
        db: String,
        /// Row id
        row_id: String,
        #[command(flatten)]
        cells: CellArgs,
    },
    /// Delete rows (hidden in every view, like the web app does)
    Rm {
        /// Database id, or PATH / view id of a grid, board or calendar view
        db: String,
        /// Row ids
        #[arg(required = true)]
        row_ids: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum FieldCmd {
    /// Add a field (column)
    Add {
        /// Database id, or PATH / view id of a grid, board or calendar view
        db: String,
        /// Name of the new field
        name: String,
        /// Field type: text, number, date, select, multiselect, checkbox, url, checklist (or 0 to 7)
        #[arg(long = "type", default_value = "text")]
        field_type: String,
    },
}

pub async fn run(ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Db(db) => cmds::run(ctx, db).await,
    }
}
