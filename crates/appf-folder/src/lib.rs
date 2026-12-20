mod history;
mod look;
mod pages;
mod settings;
mod space;
mod tree;

use std::path::PathBuf;

use appf_core::view_create::Layout as DatabaseLayout;
use appf_core::{Ctx, Result};
use clap::{ArgGroup, Args, Subcommand};

pub use look::{
    check_emoji, check_web_address, cover_text, cover_value, emoji_at, extra_with_cover,
    favorites_in_sidebar_order, favorites_list, icon_at, icon_text, icon_value, image_cover,
    look_lines, page_cover, page_favorite, page_icon, upload_image, CoverChoice, IconChoice,
    IconColor, RandomKind,
};

pub use history::{page_history, page_restore_version, shown_versions, version_rows};
pub use pages::{
    create_page, created_lines, info_lines, page_create, page_delete, page_duplicate, page_info,
    page_info_value, page_move, page_rename, page_restore, page_restore_all, page_trash,
    trash_list,
};
pub use settings::{
    extra_with, lock_body, page_lock, page_width, parse_width, width_of, width_text, width_value,
    Width, NARROWEST_WIDTH, WIDEST_WIDTH,
};
pub use space::{
    new_space_body, permission_with_access, space_access, space_create, space_delete,
    space_duplicate, space_group, space_look, space_rename, SpaceAccess, SpaceLevel, SpaceLevels,
    SpaceLook,
};
pub use tree::{layout_word, ls, recent_in_viewed_order, recent_list, search, space_list, tree};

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
    #[command(
        subcommand,
        about = "Create, rename, move, trash or restore a page; set its icon, cover and width; lock it; see its versions; add it to the favorites; publish and share it"
    )]
    Page(PageCmd),
    #[command(
        subcommand,
        about = "List, create, duplicate and delete the spaces of the workspace; set the icon, colour and access of one"
    )]
    Space(SpaceCmd),
    #[command(subcommand, about = "Look at the trash")]
    Trash(TrashCmd),
}

#[derive(Debug, Subcommand)]
pub enum PageCmd {
    #[command(
        about = "Create a page first under a space or page, or after --after, as the web app does; print its view id, and for a database the id of its first view and of the database"
    )]
    Create(CreateArgs),
    #[command(about = "Show the details of a page")]
    Info {
        #[arg(help = "Space/Page path or view id")]
        path: String,
    },
    #[command(about = "Change the name of a page, or of a space as `appf space rename` does")]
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
            help = "Put the page right after this page under the new parent: its name among the parent's pages, its full path or its view id. Without it the page goes first"
        )]
        after: Option<String>,
    },
    #[command(about = "Move a page to the trash")]
    Trash {
        #[arg(help = "Space/Page path or view id")]
        path: String,
    },
    #[command(about = "Take a page out of the trash, or everything in it (Restore All)")]
    Restore {
        #[arg(
            required_unless_present = "all",
            conflicts_with = "all",
            help = "View id of the trashed page (see `appf trash list`)"
        )]
        view_id: Option<String>,
        #[arg(long, help = "Take every page out of the trash")]
        all: bool,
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
    #[command(
        about = "Set or remove the icon of a page: an emoji, an icon of the web app's Icon tab, or an image"
    )]
    Icon(IconArgs),
    #[command(about = "Set or remove the cover of a page: a colour, a gradient or an image")]
    Cover(CoverArgs),
    #[command(about = "Add a page to the Favorites of the sidebar")]
    Favorite {
        #[arg(help = "Space/Page path or view id")]
        path: String,
        #[arg(
            long,
            help = "Do not pin it: the web app then shows it under More in the Favorites"
        )]
        unpinned: bool,
    },
    #[command(about = "Take a page out of the Favorites")]
    Unfavorite {
        #[arg(help = "Space/Page path or view id")]
        path: String,
    },
    #[command(about = "List the Favorites in the order the web app shows them")]
    Favorites,
    #[command(
        about = "List the recent pages of the Search window, the last one opened first. The web app adds a page when you open it; appf does not"
    )]
    Recent,
    #[command(
        about = "Lock a document page, as the web app's Lock page does: nobody can change its text until it is unlocked"
    )]
    Lock {
        #[arg(help = "Space/Page path or view id")]
        path: String,
    },
    #[command(about = "Unlock a locked page")]
    Unlock {
        #[arg(help = "Space/Page path or view id")]
        path: String,
    },
    #[command(
        about = "Set how wide the text of a document page is, as the web app's Document width"
    )]
    Width {
        #[arg(help = "Space/Page path or view id")]
        path: String,
        #[arg(
            value_name = "default|full|PX",
            value_parser = parse_width,
            help = "default (952 px), full (the whole window), or a width in pixels from 480 to 1920"
        )]
        width: Width,
    },
    #[command(about = "List the saved versions of a document page, or show one as Markdown")]
    History {
        #[arg(help = "Space/Page path or view id")]
        path: String,
        #[arg(
            long,
            value_name = "VERSION",
            help = "Print this version of the page as Markdown, as `appf doc get` prints the page"
        )]
        show: Option<String>,
    },
    #[command(
        about = "Bring a document page back to a saved version; the text it has now is kept as a new version"
    )]
    RestoreVersion {
        #[arg(help = "Space/Page path or view id")]
        path: String,
        #[arg(help = "Id of the version (see `appf page history`)")]
        version: String,
    },
    #[command(
        about = "Publish a page to the web: anyone who has its public address can read it, without signing in. Publishing again updates the public copy and changes the settings given"
    )]
    Publish(appf_share::PublishArgs),
    #[command(about = "Take a published page off the web")]
    Unpublish {
        #[arg(help = "Space/Page path or view id")]
        path: String,
        #[arg(long, help = "Confirm that the public address stops working")]
        yes: bool,
    },
    #[command(
        about = "List the published pages of the workspace with their public address, or show how one page is published"
    )]
    Published {
        #[arg(help = "Space/Page path or view id. Leave out to list every published page")]
        path: Option<String>,
    },
    #[command(
        subcommand,
        about = "Who can open a page: list, share with people, change or take away their access, copy the link"
    )]
    Share(appf_share::ShareCmd),
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("look").required(true).args(["emoji", "icon", "random", "file", "url", "remove"])))]
pub struct IconArgs {
    #[arg(help = "Space/Page path or view id")]
    pub path: String,
    #[arg(help = "One emoji, such as 😀")]
    pub emoji: Option<String>,
    #[arg(
        long,
        value_name = "GROUP/NAME",
        help = "An icon of the web app's Icon tab, such as artificial_intelligence/ai-chip-spark"
    )]
    pub icon: Option<String>,
    #[arg(
        long,
        value_enum,
        default_value_t = IconColor::Purple,
        requires = "icon",
        help = "Colour of the --icon, one of the web app's twelve"
    )]
    pub color: IconColor,
    #[arg(
        long,
        value_enum,
        num_args = 0..=1,
        default_missing_value = "emoji",
        value_name = "emoji|icon",
        help = "A random emoji, or with `icon` a random icon in a random colour, as the Shuffle button of the icon window does"
    )]
    pub random: Option<RandomKind>,
    #[arg(
        long,
        value_name = "FILE",
        help = "Upload this image and show it as the icon"
    )]
    pub file: Option<PathBuf>,
    #[arg(
        long,
        value_name = "URL",
        help = "Show the image at this web address as the icon"
    )]
    pub url: Option<String>,
    #[arg(long, help = "Remove the icon")]
    pub remove: bool,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("look").required(true).args(["color", "file", "url", "remove"])))]
pub struct CoverArgs {
    #[arg(help = "Space/Page path or view id")]
    pub path: String,
    #[arg(
        value_name = "COLOUR",
        help = "purple, pink, light-pink, orange, yellow, lime, green, aqua, blue, gray, or gradient1 to gradient10"
    )]
    pub color: Option<String>,
    #[arg(
        long,
        value_name = "FILE",
        help = "Upload this image and show it as the cover"
    )]
    pub file: Option<PathBuf>,
    #[arg(
        long,
        value_name = "URL",
        help = "Show the image at this web address as the cover"
    )]
    pub url: Option<String>,
    #[arg(long, help = "Remove the cover")]
    pub remove: bool,
}

impl IconArgs {
    fn choice(&self) -> IconChoice<'_> {
        if let Some(emoji) = &self.emoji {
            IconChoice::Emoji(emoji)
        } else if let Some(icon) = &self.icon {
            IconChoice::Icon(icon, self.color)
        } else if let Some(kind) = self.random {
            IconChoice::Random(kind)
        } else if let Some(file) = &self.file {
            IconChoice::File(file)
        } else if let Some(url) = &self.url {
            IconChoice::Url(url)
        } else {
            IconChoice::Remove
        }
    }
}

impl CoverArgs {
    fn choice(&self) -> CoverChoice<'_> {
        if let Some(color) = &self.color {
            CoverChoice::Color(color)
        } else if let Some(file) = &self.file {
            CoverChoice::File(file)
        } else if let Some(url) = &self.url {
            CoverChoice::Url(url)
        } else {
            CoverChoice::Remove
        }
    }
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    #[arg(help = "Path or view id of the space or page to create under")]
    pub parent_path: String,
    #[arg(allow_hyphen_values = true, help = "Name of the new page")]
    pub name: String,
    #[arg(long, value_enum, default_value_t = Layout::Document, help = "Kind of page to create")]
    pub layout: Layout,
    #[arg(
        long,
        value_name = "PAGE",
        help = "Put the page right after this page under the same parent: its name among the parent's pages, its full path or its view id. Without it the page goes first, as the web app puts a new page"
    )]
    pub after: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Layout {
    Document,
    Grid,
    Board,
    Calendar,
}

impl Layout {
    pub fn of_database(self) -> Option<DatabaseLayout> {
        match self {
            Layout::Document => None,
            Layout::Grid => Some(DatabaseLayout::Grid),
            Layout::Board => Some(DatabaseLayout::Board),
            Layout::Calendar => Some(DatabaseLayout::Calendar),
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum SpaceCmd {
    #[command(about = "List the spaces of the workspace with their icon and colour")]
    List,
    #[command(
        about = "Create a space, as Create new space in the New page window does, and print its view id"
    )]
    Create(SpaceCreateArgs),
    #[command(about = "Change the name of a space, as Manage Space does")]
    Rename {
        #[arg(help = "Name or view id of the space")]
        space: String,
        #[arg(allow_hyphen_values = true, help = "The new name")]
        new_name: String,
    },
    #[command(
        about = "Copy a space with every page in it, as Duplicate Space does; the copy keeps the icon and the access"
    )]
    Duplicate {
        #[arg(help = "Name or view id of the space")]
        space: String,
    },
    #[command(
        about = "Delete a space as the web app's Delete does: the space and every page in it go to the trash, where `appf page restore` takes them out and `appf page delete` deletes them for good"
    )]
    Delete {
        #[arg(help = "Name or view id of the space")]
        space: String,
        #[arg(long, help = "Confirm that the space and its pages go to the trash")]
        yes: bool,
    },
    #[command(
        about = "Make a space public (everyone in the workspace can open it), custom (its members and groups, and everyone else, get the access you choose) or private (only you can), as Space access in Manage Space does"
    )]
    Access {
        #[arg(help = "Name or view id of the space")]
        space: String,
        #[arg(value_enum, help = "The new access")]
        access: SpaceAccess,
        #[command(flatten)]
        levels: LevelArgs,
        #[arg(
            long,
            help = "Confirm that a private space is taken away from everyone else in the workspace, or that full access is given"
        )]
        yes: bool,
    },
    #[command(about = "Set or remove the icon of a space, as its Manage Space window does")]
    Icon(SpaceIconArgs),
    #[command(about = "Set the colour behind the icon of a space")]
    Color {
        #[arg(help = "Name or view id of the space")]
        space: String,
        #[arg(value_enum, help = "One of the web app's twelve icon colours")]
        color: IconColor,
    },
    #[command(
        subcommand,
        about = "The groups that have access to a space with custom access: list, add or change, take away"
    )]
    Group(appf_share::SpaceGroupCmd),
}

#[derive(Debug, Args)]
pub struct SpaceCreateArgs {
    #[arg(allow_hyphen_values = true, help = "Name of the new space")]
    pub name: String,
    #[arg(
        long,
        value_name = "GROUP/NAME",
        help = "An icon of the web app's Icon tab, such as map_travel/airplane. Without it the web app shows the first letter of the name"
    )]
    pub icon: Option<String>,
    #[arg(
        long,
        value_enum,
        requires = "icon",
        help = "Colour behind the icon, one of the web app's twelve; purple when left out"
    )]
    pub color: Option<IconColor>,
    #[arg(
        long,
        conflicts_with = "custom",
        help = "Make the space private: only you can open it. Without it everyone in the workspace can"
    )]
    pub private: bool,
    #[arg(
        long,
        help = "Make the space custom: its members and groups can edit, everyone else can view, unless --members or --others say otherwise"
    )]
    pub custom: bool,
    #[command(flatten)]
    pub levels: LevelArgs,
    #[arg(long, help = "Confirm that full access is given")]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct LevelArgs {
    #[arg(
        long,
        value_enum,
        value_name = "LEVEL",
        help = "What the members of the space can do (Space members, or Workspace members of a public space)"
    )]
    pub members: Option<SpaceLevel>,
    #[arg(
        long,
        value_enum,
        value_name = "LEVEL",
        help = "What everyone else in the workspace can do in a custom space"
    )]
    pub others: Option<SpaceLevel>,
}

impl LevelArgs {
    pub fn levels(&self) -> SpaceLevels {
        SpaceLevels {
            members: self.members,
            others: self.others,
        }
    }
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("look").required(true).args(["icon", "remove"])))]
pub struct SpaceIconArgs {
    #[arg(help = "Name or view id of the space")]
    pub space: String,
    #[arg(
        value_name = "GROUP/NAME",
        help = "An icon of the web app's Icon tab, such as map_travel/airplane"
    )]
    pub icon: Option<String>,
    #[arg(
        long,
        value_enum,
        requires = "icon",
        help = "Colour behind the icon; the space keeps its colour when left out"
    )]
    pub color: Option<IconColor>,
    #[arg(
        long,
        help = "Remove the icon and its colour; the web app shows the first letter of the name"
    )]
    pub remove: bool,
}

impl SpaceIconArgs {
    fn look(&self) -> SpaceLook<'_> {
        match &self.icon {
            Some(icon) => SpaceLook::Icon(icon, self.color),
            None => SpaceLook::Remove,
        }
    }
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
            PageCmd::Create(a) => {
                page_create(ctx, &a.parent_path, &a.name, a.layout, a.after.as_deref()).await
            }
            PageCmd::Info { path } => page_info(ctx, &path).await,
            PageCmd::Rename { path, new_name } => page_rename(ctx, &path, &new_name).await,
            PageCmd::Move {
                path,
                new_parent_path,
                after,
            } => page_move(ctx, &path, &new_parent_path, after.as_deref()).await,
            PageCmd::Trash { path } => page_trash(ctx, &path).await,
            PageCmd::Restore { view_id: None, .. } => page_restore_all(ctx).await,
            PageCmd::Restore {
                view_id: Some(view_id),
                ..
            } => page_restore(ctx, &view_id).await,
            PageCmd::Delete { view_id, yes } => page_delete(ctx, &view_id, yes).await,
            PageCmd::Duplicate { path, suffix } => {
                page_duplicate(ctx, &path, suffix.as_deref()).await
            }
            PageCmd::Icon(a) => page_icon(ctx, &a.path, a.choice()).await,
            PageCmd::Cover(a) => page_cover(ctx, &a.path, a.choice()).await,
            PageCmd::Favorite { path, unpinned } => {
                page_favorite(ctx, &path, true, !unpinned).await
            }
            PageCmd::Unfavorite { path } => page_favorite(ctx, &path, false, false).await,
            PageCmd::Favorites => favorites_list(ctx).await,
            PageCmd::Recent => recent_list(ctx).await,
            PageCmd::Lock { path } => page_lock(ctx, &path, true).await,
            PageCmd::Unlock { path } => page_lock(ctx, &path, false).await,
            PageCmd::Width { path, width } => page_width(ctx, &path, width).await,
            PageCmd::History { path, show } => page_history(ctx, &path, show.as_deref()).await,
            PageCmd::RestoreVersion { path, version } => {
                page_restore_version(ctx, &path, &version).await
            }
            PageCmd::Publish(a) => appf_share::page_publish(ctx, &a.path, a.options()).await,
            PageCmd::Unpublish { path, yes } => appf_share::page_unpublish(ctx, &path, yes).await,
            PageCmd::Published { path } => appf_share::page_published(ctx, path.as_deref()).await,
            PageCmd::Share(cmd) => appf_share::run_share(ctx, cmd).await,
        },
        Cmd::Space(SpaceCmd::List) => space_list(ctx).await,
        Cmd::Space(SpaceCmd::Create(a)) => {
            let access = match (a.private, a.custom) {
                (true, _) => SpaceAccess::Private,
                (_, true) => SpaceAccess::Custom,
                _ => SpaceAccess::Public,
            };
            space_create(
                ctx,
                &a.name,
                a.icon.as_deref(),
                a.color,
                access,
                a.levels.levels(),
                a.yes,
            )
            .await
        }
        Cmd::Space(SpaceCmd::Rename { space, new_name }) => {
            space_rename(ctx, &space, &new_name).await
        }
        Cmd::Space(SpaceCmd::Duplicate { space }) => space_duplicate(ctx, &space).await,
        Cmd::Space(SpaceCmd::Delete { space, yes }) => space_delete(ctx, &space, yes).await,
        Cmd::Space(SpaceCmd::Access {
            space,
            access,
            levels,
            yes,
        }) => space_access(ctx, &space, access, levels.levels(), yes).await,
        Cmd::Space(SpaceCmd::Icon(a)) => space_look(ctx, &a.space, a.look()).await,
        Cmd::Space(SpaceCmd::Color { space, color }) => {
            space_look(ctx, &space, SpaceLook::Color(color)).await
        }
        Cmd::Space(SpaceCmd::Group(cmd)) => space_group(ctx, cmd).await,
        Cmd::Trash(TrashCmd::List) => trash_list(ctx).await,
    }
}
