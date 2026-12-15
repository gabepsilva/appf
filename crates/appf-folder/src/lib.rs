mod pages;
mod tree;

use appf_core::{Ctx, Result};
use clap::{Args, Subcommand};

pub use pages::{
    info_lines, page_create, page_delete, page_duplicate, page_info, page_info_value, page_move,
    page_rename, page_restore, page_trash, trash_list,
};
pub use tree::{layout_word, ls, search, space_list, tree};

#[derive(Debug, Subcommand)]
pub enum Cmd {
    #[command(
        about = "List the direct children of a page or space (the workspace root when left out)"
    )]
    Ls {
        #[arg(help = "Space/Page path or view id. Leave out for the workspace root")]
        path: Option<String>,
    },
    #[command(about = "Show a page or space with everything under it, indented")]
    Tree {
        #[arg(help = "Space/Page path or view id. Leave out for the workspace root")]
        path: Option<String>,
        #[arg(
            long,
            value_name = "N",
            help = "Show only this many levels below the start"
        )]
        depth: Option<usize>,
    },
    #[command(about = "Search the text of the pages in the workspace")]
    Search {
        #[arg(allow_hyphen_values = true, help = "What to look for")]
        query: String,
        #[arg(long, default_value_t = 10, help = "Most results to show")]
        limit: u32,
    },
    #[command(subcommand, about = "Create, rename, move, trash or restore a page")]
    Page(PageCmd),
    #[command(subcommand, about = "Look at the spaces of the workspace")]
    Space(SpaceCmd),
    #[command(subcommand, about = "Look at the trash")]
    Trash(TrashCmd),
}

#[derive(Debug, Subcommand)]
pub enum PageCmd {
    #[command(about = "Create a page under a space or page and print its view id")]
    Create(CreateArgs),
    #[command(about = "Show the details of a page")]
    Info {
        #[arg(help = "Space/Page path or view id")]
        path: String,
    },
    #[command(about = "Change the name of a page")]
    Rename {
        #[arg(help = "Space/Page path or view id")]
        path: String,
        #[arg(allow_hyphen_values = true, help = "The new name")]
        new_name: String,
    },
    #[command(about = "Move a page under another space or page")]
    Move {
        #[arg(help = "Space/Page path or view id of the page to move")]
        path: String,
        #[arg(help = "Path or view id of the new parent")]
        new_parent_path: String,
        #[arg(
            long,
            value_name = "VIEW",
            help = "Put the page right after this sibling (path or view id). Without it the page goes first"
        )]
        after: Option<String>,
    },
    #[command(about = "Move a page to the trash")]
    Trash {
        #[arg(help = "Space/Page path or view id")]
        path: String,
    },
    #[command(about = "Take a page out of the trash")]
    Restore {
        #[arg(help = "View id of the trashed page (see `appf trash list`)")]
        view_id: String,
    },
    #[command(about = "Delete one trashed page for good")]
    Delete {
        #[arg(help = "View id of the trashed page (see `appf trash list`)")]
        view_id: String,
        #[arg(long, help = "Confirm that the page is deleted for good")]
        yes: bool,
    },
    #[command(about = "Make a copy of a page next to it")]
    Duplicate {
        #[arg(help = "Space/Page path or view id")]
        path: String,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "Text the server adds to the name of the copy"
        )]
        suffix: Option<String>,
    },
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    #[arg(help = "Path or view id of the space or page to create under")]
    pub parent_path: String,
    #[arg(allow_hyphen_values = true, help = "Name of the new page")]
    pub name: String,
    #[arg(long, value_enum, default_value_t = Layout::Document, help = "Kind of page to create")]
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
    #[command(about = "List the spaces of the workspace")]
    List,
}

#[derive(Debug, Subcommand)]
pub enum TrashCmd {
    #[command(about = "List what is in the trash")]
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
