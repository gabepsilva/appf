//! Folder tree commands: ls, tree, search, page, space, trash.

mod pages;
mod tree;

use appf_core::{Ctx, Result};
use clap::{Args, Subcommand};

pub use pages::{
    page_create, page_delete, page_duplicate, page_info, page_move, page_rename, page_restore,
    page_trash, trash_list,
};
pub use tree::{layout_word, ls, search, space_list, tree};

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// List the direct children of a page or space (the workspace root when left out).
    Ls {
        /// Space/Page path or view id. Leave out for the workspace root.
        path: Option<String>,
    },
    /// Show a page or space with everything under it, indented.
    Tree {
        /// Space/Page path or view id. Leave out for the workspace root.
        path: Option<String>,
        /// Show only this many levels below the start.
        #[arg(long, value_name = "N")]
        depth: Option<usize>,
    },
    /// Search the text of the pages in the workspace.
    Search {
        /// What to look for.
        query: String,
        /// Most results to show.
        #[arg(long, default_value_t = 10)]
        limit: u32,
    },
    /// Create, rename, move, trash or restore a page.
    #[command(subcommand)]
    Page(PageCmd),
    /// Look at the spaces of the workspace.
    #[command(subcommand)]
    Space(SpaceCmd),
    /// Look at the trash.
    #[command(subcommand)]
    Trash(TrashCmd),
}

#[derive(Debug, Subcommand)]
pub enum PageCmd {
    /// Create a page under a space or page and print its view id.
    Create(CreateArgs),
    /// Show the details of a page.
    Info {
        /// Space/Page path or view id.
        path: String,
    },
    /// Change the name of a page.
    Rename {
        /// Space/Page path or view id.
        path: String,
        /// The new name.
        new_name: String,
    },
    /// Move a page under another space or page.
    Move {
        /// Space/Page path or view id of the page to move.
        path: String,
        /// Path or view id of the new parent.
        new_parent_path: String,
        /// Put the page right after this sibling (path or view id). Without it the page goes first.
        #[arg(long, value_name = "VIEW")]
        after: Option<String>,
    },
    /// Move a page to the trash.
    Trash {
        /// Space/Page path or view id.
        path: String,
    },
    /// Take a page out of the trash.
    Restore {
        /// View id of the trashed page (see `appf trash list`).
        view_id: String,
    },
    /// Delete one trashed page for good.
    Delete {
        /// View id of the trashed page (see `appf trash list`).
        view_id: String,
        /// Confirm that the page is deleted for good.
        #[arg(long)]
        yes: bool,
    },
    /// Make a copy of a page next to it.
    Duplicate {
        /// Space/Page path or view id.
        path: String,
        /// Text the server adds to the name of the copy.
        #[arg(long)]
        suffix: Option<String>,
    },
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Path or view id of the space or page to create under.
    pub parent_path: String,
    /// Name of the new page.
    pub name: String,
    /// Kind of page to create.
    #[arg(long, value_enum, default_value_t = Layout::Document)]
    pub layout: Layout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Layout {
    Document,
    Grid,
    Board,
    Calendar,
}

impl Layout {
    pub fn number(self) -> i64 {
        match self {
            Layout::Document => 0,
            Layout::Grid => 1,
            Layout::Board => 2,
            Layout::Calendar => 3,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum SpaceCmd {
    /// List the spaces of the workspace.
    List,
}

#[derive(Debug, Subcommand)]
pub enum TrashCmd {
    /// List what is in the trash.
    List,
}

pub async fn run(ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Ls { path } => ls(ctx, path.as_deref()).await,
        Cmd::Tree { path, depth } => tree(ctx, path.as_deref(), depth).await,
        Cmd::Search { query, limit } => search(ctx, &query, limit).await,
        Cmd::Page(p) => match p {
            PageCmd::Create(a) => page_create(ctx, &a.parent_path, &a.name, a.layout).await,
            PageCmd::Info { path } => page_info(ctx, &path).await,
            PageCmd::Rename { path, new_name } => page_rename(ctx, &path, &new_name).await,
            PageCmd::Move {
                path,
                new_parent_path,
                after,
            } => page_move(ctx, &path, &new_parent_path, after.as_deref()).await,
            PageCmd::Trash { path } => page_trash(ctx, &path).await,
            PageCmd::Restore { view_id } => page_restore(ctx, &view_id).await,
            PageCmd::Delete { view_id, yes } => page_delete(ctx, &view_id, yes).await,
            PageCmd::Duplicate { path, suffix } => {
                page_duplicate(ctx, &path, suffix.as_deref()).await
            }
        },
        Cmd::Space(SpaceCmd::List) => space_list(ctx).await,
        Cmd::Trash(TrashCmd::List) => trash_list(ctx).await,
    }
}
