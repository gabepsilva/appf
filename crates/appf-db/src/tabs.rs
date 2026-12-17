use appf_core::collab_fields::{DatabaseField, DatabaseView};
use appf_core::collab_views::{
    board_groups, can_group_a_board, can_place_on_dates, group_board_by, remove_view, rename_view,
    set_board_flag, set_date_field, set_group_visible, BoardGroup, END_FIELD, HIDE_EMPTY_GROUPS,
    LAYOUT_BOARD, LAYOUT_CALENDAR, LAYOUT_TIMELINE, START_FIELD,
};
use appf_core::ctx::find_view;
use appf_core::output::{database_layout, print_json, print_table, str_field, term_safe_line};
use appf_core::view_create::{add_dashboard_tab, create_database_view, Layout, NewTab, Place};
use appf_core::{Ctx, Error, Method, Result};
use clap::{Subcommand, ValueEnum};
use serde_json::{json, Value};

use crate::block_tabs::BlockTabs;
use crate::cmds::{items, resolve_database};
use crate::held::select_options;
use crate::open::OpenDatabase;
use crate::views::ViewArg;
use crate::DbArg;

const CHECKBOX: i64 = appf_core::collab_edit::FIELD_TYPE_CHECKBOX;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum NewLayout {
    #[value(help = "A table of rows")]
    Grid,
    #[value(help = "Cards in columns, grouped by a field")]
    Board,
    #[value(help = "Rows on the days of a month")]
    Calendar,
    #[value(help = "Rows as bars on a time line")]
    Timeline,
    #[value(help = "Charts and numbers of the rows")]
    Dashboard,
    #[value(help = "One chart of the rows")]
    Chart,
    #[value(help = "A form that adds a row for each answer, with a Responses grid next to it")]
    Form,
    #[value(help = "Rows as a list")]
    List,
    #[value(help = "Rows as cards in a grid")]
    Gallery,
    #[value(help = "Rows as posts")]
    Feed,
}

impl NewLayout {
    fn layout(self) -> Layout {
        match self {
            NewLayout::Grid => Layout::Grid,
            NewLayout::Board => Layout::Board,
            NewLayout::Calendar => Layout::Calendar,
            NewLayout::Timeline => Layout::Timeline,
            NewLayout::Dashboard => Layout::Dashboard,
            NewLayout::Chart => Layout::Chart,
            NewLayout::Form => Layout::Form,
            NewLayout::List => Layout::List,
            NewLayout::Gallery => Layout::Gallery,
            NewLayout::Feed => Layout::Feed,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum ViewCmd {
    #[command(about = "Show the views of a database, in the order of its tabs")]
    List(DbArg),
    #[command(about = "Add a view to a database, as the \"+\" next to its tabs does")]
    Add {
        #[command(flatten)]
        db: DbArg,
        #[arg(long, value_enum, help = "The layout of the new view")]
        layout: NewLayout,
        #[arg(
            long,
            help = "The name of the tab; the name of the layout when left out"
        )]
        name: Option<String>,
    },
    #[command(about = "Give a view a new name")]
    Rename {
        #[command(flatten)]
        view: ViewArg,
        #[arg(help = "The new name")]
        name: String,
    },
    #[command(about = "Copy a view with its settings, filters and sorts; the copy goes before it")]
    Duplicate {
        #[command(flatten)]
        view: ViewArg,
        #[arg(
            long,
            help = "The name of the copy; the name and \" (Copy)\" when left out"
        )]
        name: Option<String>,
    },
    #[command(about = "Move the tab of a view to another place")]
    Move {
        #[command(flatten)]
        view: ViewArg,
        #[arg(
            long,
            required_unless_present = "first",
            help = "PATH or view id of the tab it goes after"
        )]
        after: Option<String>,
        #[arg(long, conflicts_with = "after", help = "Make it the first tab")]
        first: bool,
    },
    #[command(about = "Delete a view; the rows and the other views stay")]
    Rm {
        #[command(flatten)]
        view: ViewArg,
        #[arg(
            long,
            help = "Delete it; without this appf only says what it would delete"
        )]
        yes: bool,
    },
    #[command(about = "Show or change how a board groups its cards")]
    Group {
        #[command(flatten)]
        view: ViewArg,
        #[arg(
            long,
            value_name = "FIELD",
            help = "Group by this select, multi select or checkbox field; every group shows again"
        )]
        by: Option<String>,
        #[arg(
            long,
            value_name = "GROUP",
            help = "Hide a group: an option, \"No <field>\" for cards without a value, \
                    \"Checked\" or \"Unchecked\"; repeat for more"
        )]
        hide: Vec<String>,
        #[arg(
            long,
            value_name = "GROUP",
            help = "Show a hidden group again; repeat for more"
        )]
        show: Vec<String>,
        #[arg(
            long,
            conflicts_with = "show_empty",
            help = "Hide groups without cards"
        )]
        hide_empty: bool,
        #[arg(long, help = "Show groups without cards again")]
        show_empty: bool,
    },
    #[command(about = "Show or change the date field that a calendar or a timeline lays rows on")]
    Dates {
        #[command(flatten)]
        view: ViewArg,
        #[arg(long, help = "A date, created time or last edited time field")]
        field: Option<String>,
        #[arg(
            long,
            value_name = "FIELD",
            help = "The field where a bar of a timeline ends"
        )]
        end: Option<String>,
        #[arg(long, conflicts_with = "end", help = "A timeline without an end field")]
        no_end: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct Tab {
    id: String,
    name: String,
    layout: &'static str,
}

struct Tabs {
    container: Option<String>,
    tabs: Vec<Tab>,
    block: Option<BlockTabs>,
}

fn database_of(node: &Value) -> Option<&str> {
    node.get("extra")?.get("database_id")?.as_str()
}

fn is_container(node: &Value) -> bool {
    node.get("extra")
        .and_then(|extra| extra.get("is_database_container"))
        .and_then(Value::as_bool)
        == Some(true)
}

fn containers_of<'a>(node: &'a Value, database_id: &str, found: &mut Vec<&'a Value>) {
    if is_container(node) && database_of(node) == Some(database_id) {
        found.push(node);
    }
    for child in items(node.get("children").unwrap_or(&Value::Null)) {
        containers_of(child, database_id, found);
    }
}

fn container_in<'a>(
    tree: &'a Value,
    database_id: &str,
    named: &[&str],
) -> Result<Option<&'a Value>> {
    for id in named {
        let Some(node) = find_view(tree, id) else {
            continue;
        };
        if is_container(node) && database_of(node) == Some(database_id) {
            return Ok(Some(node));
        }
        let parent = find_view(tree, str_field(node, "parent_view_id", ""));
        if let Some(parent) =
            parent.filter(|p| is_container(p) && database_of(p) == Some(database_id))
        {
            return Ok(Some(parent));
        }
    }
    let mut found = Vec::new();
    containers_of(tree, database_id, &mut found);
    match found.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one)),
        many => Err(Error::Validation(format!(
            "Database {database_id} has {} pages with tabs: {}. Give the PATH or the view id of one of them.",
            many.len(),
            many.iter()
                .map(|node| format!("{} ({})", term_safe_line(str_field(node, "name", "")), str_field(node, "view_id", "")))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn tabs_in(container: &Value, views: &[DatabaseView]) -> Vec<Tab> {
    items(container.get("children").unwrap_or(&Value::Null))
        .iter()
        .filter_map(|child| {
            let id = str_field(child, "view_id", "");
            let stored = views.iter().find(|view| view.id == id);
            let layout = child
                .get("layout")
                .and_then(Value::as_i64)
                .and_then(database_layout)
                .or_else(|| stored.and_then(layout_word))?;
            Some(Tab {
                id: id.to_string(),
                name: str_field(child, "name", "").to_string(),
                layout,
            })
        })
        .collect()
}

fn block_tab_list(tree: &Value, ids: &[String], views: &[DatabaseView]) -> Vec<Tab> {
    ids.iter()
        .filter_map(|id| {
            let node = find_view(tree, id);
            let stored = views.iter().find(|view| &view.id == id);
            let layout = node
                .and_then(|node| node.get("layout"))
                .and_then(Value::as_i64)
                .and_then(database_layout)
                .or_else(|| stored.and_then(layout_word))?;
            let name = node
                .map(|node| str_field(node, "name", ""))
                .or_else(|| stored.map(|view| view.name.as_str()))
                .unwrap_or_default();
            Some(Tab {
                id: id.clone(),
                name: name.to_string(),
                layout,
            })
        })
        .collect()
}

fn layout_word(view: &DatabaseView) -> Option<&'static str> {
    Layout::from_database_number(view.layout).map(Layout::word)
}

fn loose_tabs(views: &[DatabaseView]) -> Vec<Tab> {
    views
        .iter()
        .filter(|view| !view.is_inline)
        .map(|view| Tab {
            id: view.id.clone(),
            name: view.name.clone(),
            layout: layout_word(view).unwrap_or("view"),
        })
        .collect()
}

async fn tabs_of(open: &OpenDatabase<'_>, named: &[&str]) -> Result<Tabs> {
    let tree = open.ctx.folder_tree(open.ws).await?;
    let mut ids: Vec<&str> = named.to_vec();
    let resolved;
    if let Some(first) = named.first() {
        if let Ok(node) = open.ctx.resolve_path(open.ws, Some(first)).await {
            resolved = str_field(&node, "view_id", "").to_string();
            ids.insert(0, &resolved);
        }
    }
    for id in &ids {
        if let Some(block) = BlockTabs::find(open.ctx, open.ws, &tree, id, &open.id).await? {
            return Ok(Tabs {
                container: Some(block.parent.clone()),
                tabs: block_tab_list(&tree, &block.ids, &open.views),
                block: Some(block),
            });
        }
    }
    Ok(match container_in(&tree, &open.id, &ids)? {
        Some(container) => Tabs {
            container: Some(str_field(container, "view_id", "").to_string()),
            tabs: tabs_in(container, &open.views),
            block: None,
        },
        None => Tabs {
            container: None,
            tabs: loose_tabs(&open.views),
            block: None,
        },
    })
}

fn tabs_are_embedded(open: &OpenDatabase<'_>, tabs: &Tabs) -> bool {
    tabs.block.is_some()
        || open
            .views
            .iter()
            .filter(|view| tabs.tabs.iter().any(|tab| tab.id == view.id))
            .any(|view| view.embedded)
}

fn tab_ids(tabs: &[Tab]) -> Vec<String> {
    tabs.iter().map(|tab| tab.id.clone()).collect()
}

async fn save_block(ctx: &Ctx, ws: &str, tabs: &Tabs, ids: Vec<String>) -> Result<()> {
    match &tabs.block {
        Some(block) => block.save(ctx, ws, &ids).await,
        None => Ok(()),
    }
}

fn no_tabs(database_id: &str) -> Error {
    Error::Validation(format!(
        "Database {database_id} is only inside documents, and appf cannot tell which block you mean. \
         Name a view of that block, as `appf db view list` shows it."
    ))
}

fn quoted(text: &str) -> String {
    term_safe_line(&format!("{text:?}"))
}

async fn open_db<'a>(ctx: &'a Ctx, ws: &'a str, arg: &str) -> Result<OpenDatabase<'a>> {
    let db = resolve_database(ctx, ws, arg).await?;
    OpenDatabase::open(ctx, ws, &db).await
}

async fn list(ctx: &Ctx, ws: &str, arg: &DbArg) -> Result<()> {
    let open = open_db(ctx, ws, &arg.db).await?;
    let tabs = tabs_of(&open, &[arg.db.as_str()]).await?;
    if ctx.json {
        let listed: Vec<Value> = tabs
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                json!({"view_id": tab.id, "name": tab.name, "layout": tab.layout,
                       "order": tabs.container.as_ref().map(|_| index + 1)})
            })
            .collect();
        print_json(&json!({"database_id": open.id, "page_id": tabs.container, "views": listed}));
        return Ok(());
    }
    let rows: Vec<Vec<String>> = tabs
        .tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            let order = match tabs.container {
                Some(_) => (index + 1).to_string(),
                None => "-".to_string(),
            };
            vec![
                order,
                tab.id.clone(),
                tab.layout.to_string(),
                term_safe_line(&tab.name),
            ]
        })
        .collect();
    print_table(&["#", "VIEW ID", "LAYOUT", "NAME"], &rows);
    if tabs.container.is_none() {
        eprintln!(
            "note: this database is only inside documents; name a view of one block to see its tabs in order."
        );
    }
    Ok(())
}

async fn add(
    ctx: &Ctx,
    ws: &str,
    arg: &DbArg,
    layout: NewLayout,
    name: Option<&str>,
) -> Result<()> {
    let open = open_db(ctx, ws, &arg.db).await?;
    let tabs = tabs_of(&open, &[arg.db.as_str()]).await?;
    let container = tabs.container.clone().ok_or_else(|| no_tabs(&open.id))?;
    let layout = layout.layout();
    let name = name.unwrap_or(layout.view_name());
    let view = if layout == Layout::Dashboard {
        let after = tabs
            .tabs
            .last()
            .map_or(container.as_str(), |tab| tab.id.as_str());
        add_dashboard_tab(
            ctx,
            ws,
            &container,
            after,
            &open.id,
            name,
            tabs_are_embedded(&open, &tabs),
        )
        .await?
    } else {
        let tab = NewTab {
            database_id: &open.id,
            parent: &container,
            layout,
            name,
            copy_of: None,
            place: Place::End,
            embedded: tabs_are_embedded(&open, &tabs),
        };
        create_database_view(ctx, ws, &tab).await?
    };
    let mut ids = tab_ids(&tabs.tabs);
    ids.push(view.clone());
    save_block(ctx, ws, &tabs, ids).await?;
    if ctx.json {
        print_json(
            &json!({"view_id": view, "database_id": open.id, "layout": layout.word(), "name": name}),
        );
    } else {
        println!("{view}");
        eprintln!(
            "Added {} view {} to database {}",
            layout.word(),
            quoted(name),
            open.id
        );
    }
    Ok(())
}

async fn open_view<'a>(
    ctx: &'a Ctx,
    ws: &'a str,
    arg: &ViewArg,
) -> Result<(OpenDatabase<'a>, DatabaseView)> {
    let open = open_db(ctx, ws, &arg.view).await?;
    let view = open.view_named(&arg.view).await?.clone();
    Ok((open, view))
}

async fn rename(ctx: &Ctx, ws: &str, arg: &ViewArg, name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(Error::Validation("A view name must not be empty.".into()));
    }
    let (open, view) = open_view(ctx, ws, arg).await?;
    rename_view(&open.doc, &open.id, &view.id, name)?;
    open.save().await?;
    let tree = ctx.folder_tree(ws).await?;
    if find_view(&tree, &view.id).is_some() {
        ctx.send(
            Method::PATCH,
            &format!("/api/workspace/{ws}/page-view/{}", view.id),
            Some(json!({"name": name})),
        )
        .await?;
    }
    if ctx.json {
        print_json(&json!({"view_id": view.id, "name": name}));
    } else {
        println!("Renamed view {} to {}", view.id, quoted(name));
    }
    Ok(())
}

fn copy_name(name: &str) -> String {
    format!("{name} (Copy)")
}

async fn duplicate(ctx: &Ctx, ws: &str, arg: &ViewArg, name: Option<&str>) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let tabs = tabs_of(&open, &[view.id.as_str()]).await?;
    let container = tabs.container.clone().ok_or_else(|| no_tabs(&open.id))?;
    let index = tabs
        .tabs
        .iter()
        .position(|tab| tab.id == view.id)
        .ok_or_else(|| {
            Error::Validation(format!("View {} is not a tab of this database.", view.id))
        })?;
    let layout = Layout::from_database_number(view.layout)
        .filter(|layout| *layout != Layout::Dashboard)
        .ok_or_else(|| {
            Error::Validation(format!(
                "appf does not copy the {} view {}; copy it in the web app.",
                tabs.tabs[index].layout,
                quoted(&tabs.tabs[index].name)
            ))
        })?;
    let name = name.map_or_else(|| copy_name(&tabs.tabs[index].name), str::to_string);
    let place = match &tabs.block {
        Some(_) => Place::Index(folder_index(ctx, ws, &container, &view.id).await?),
        None => Place::Index(index),
    };
    let tab = NewTab {
        database_id: &open.id,
        parent: &container,
        layout,
        name: &name,
        copy_of: Some(&view.id),
        place,
        embedded: tabs_are_embedded(&open, &tabs),
    };
    let copy = create_database_view(ctx, ws, &tab).await?;
    if tabs.block.is_some() {
        let mut ids = tab_ids(&tabs.tabs);
        ids.insert(index, copy.clone());
        save_block(ctx, ws, &tabs, ids).await?;
    } else {
        let before = index.checked_sub(1).map(|at| tabs.tabs[at].id.as_str());
        put_after(ctx, ws, &copy, &container, before).await?;
    }
    if ctx.json {
        print_json(&json!({"view_id": copy, "copy_of": view.id, "name": name}));
    } else {
        println!("{copy}");
        eprintln!("Copied view {} to {}", view.id, quoted(&name));
    }
    Ok(())
}

fn moved(ids: &[String], view: &str, after: Option<&str>) -> Vec<String> {
    let mut ids: Vec<String> = ids.iter().filter(|id| *id != view).cloned().collect();
    let at = after
        .and_then(|after| ids.iter().position(|id| id == after))
        .map_or(0, |at| at + 1);
    ids.insert(at, view.to_string());
    ids
}

async fn folder_index(ctx: &Ctx, ws: &str, parent: &str, view: &str) -> Result<usize> {
    let tree = ctx.folder_tree(ws).await?;
    Ok(find_view(&tree, parent)
        .and_then(|parent| {
            items(parent.get("children").unwrap_or(&Value::Null))
                .iter()
                .position(|child| str_field(child, "view_id", "") == view)
        })
        .unwrap_or(0))
}

async fn put_after(
    ctx: &Ctx,
    ws: &str,
    view: &str,
    container: &str,
    prev: Option<&str>,
) -> Result<()> {
    ctx.send(
        Method::POST,
        &format!("/api/workspace/{ws}/page-view/{view}/move"),
        Some(json!({"new_parent_view_id": container, "prev_view_id": prev})),
    )
    .await?;
    Ok(())
}

async fn move_tab(ctx: &Ctx, ws: &str, arg: &ViewArg, after: Option<&str>) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let tabs = tabs_of(&open, &[view.id.as_str()]).await?;
    let container = tabs.container.clone().ok_or_else(|| no_tabs(&open.id))?;
    let prev = match after {
        Some(after) => {
            let other = open.view_named(after).await?;
            if !tabs.tabs.iter().any(|tab| tab.id == other.id) {
                return Err(Error::Validation(format!(
                    "View {} is not a tab next to view {}.",
                    other.id, view.id
                )));
            }
            if other.id == view.id {
                return Err(Error::Validation("A view cannot go after itself.".into()));
            }
            Some(other.id.clone())
        }
        None => None,
    };
    if tabs.block.is_some() {
        save_block(
            ctx,
            ws,
            &tabs,
            moved(&tab_ids(&tabs.tabs), &view.id, prev.as_deref()),
        )
        .await?;
    } else {
        put_after(ctx, ws, &view.id, &container, prev.as_deref()).await?;
    }
    if ctx.json {
        print_json(&json!({"view_id": view.id, "after": prev}));
    } else {
        match &prev {
            Some(prev) => println!("Moved view {} after view {prev}", view.id),
            None => println!("Moved view {} to the first tab", view.id),
        }
    }
    Ok(())
}

async fn rm(ctx: &Ctx, ws: &str, arg: &ViewArg, yes: bool) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let tabs = tabs_of(&open, &[view.id.as_str()]).await?;
    let label = format!(
        "{} view {} ({})",
        layout_word(&view).unwrap_or("database"),
        quoted(&view.name),
        view.id
    );
    if tabs.tabs.iter().all(|tab| tab.id == view.id) {
        return Err(Error::Validation(format!(
            "The {label} is the only view of this database. Delete the database page with `appf page trash` instead."
        )));
    }
    if !yes {
        if ctx.json {
            print_json(&json!({"would_delete": view.id}));
        } else {
            println!("Would delete the {label}. The rows and the other views stay.");
        }
        return Err(Error::Validation(
            "Nothing was deleted. Run it again with --yes to delete this view.".into(),
        ));
    }
    if remove_view(&open.doc, &open.id, &view.id)? {
        open.save().await?;
    }
    if tabs.block.is_some() {
        let ids = tab_ids(&tabs.tabs)
            .into_iter()
            .filter(|id| *id != view.id)
            .collect();
        save_block(ctx, ws, &tabs, ids).await?;
    }
    let tree = ctx.folder_tree(ws).await?;
    if find_view(&tree, &view.id).is_some() {
        ctx.send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view/{}/move-to-trash", view.id),
            None,
        )
        .await?;
    }
    if ctx.json {
        print_json(&json!({"view_id": view.id, "status": "deleted"}));
    } else {
        println!("Deleted the {label}");
    }
    Ok(())
}

fn group_label(group: &BoardGroup, field: Option<&DatabaseField>) -> String {
    let field_type = field.map_or(-1, |field| field.field_type);
    if group.no_status {
        return format!("No {}", field.map_or("value", |field| field.name.as_str()));
    }
    if field_type == CHECKBOX {
        return match group.id.as_str() {
            "Yes" => "Checked".into(),
            "No" => "Unchecked".into(),
            other => other.into(),
        };
    }
    field
        .and_then(|field| {
            select_options(&field.option)
                .into_iter()
                .find(|option| option.id == group.id)
        })
        .map_or_else(|| group.id.clone(), |option| option.name)
}

fn pick_group<'g>(
    groups: &'g [BoardGroup],
    field: Option<&DatabaseField>,
    token: &str,
) -> Result<&'g BoardGroup> {
    let wanted = token.trim().to_lowercase();
    groups
        .iter()
        .find(|group| group.id == token)
        .or_else(|| {
            groups
                .iter()
                .find(|group| group_label(group, field).to_lowercase() == wanted)
        })
        .ok_or_else(|| {
            let names: Vec<String> = groups
                .iter()
                .map(|group| quoted(&group_label(group, field)))
                .collect();
            Error::Validation(format!(
                "This board has no group {}. Its groups: {}.",
                quoted(token),
                names.join(", ")
            ))
        })
}

fn board_flag(view: &DatabaseView, key: &str) -> bool {
    view.layout_settings
        .get(LAYOUT_BOARD.to_string())
        .and_then(|settings| settings.get(key))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

struct GroupChange<'a> {
    by: Option<&'a str>,
    hide: &'a [String],
    show: &'a [String],
    hide_empty: Option<bool>,
}

impl GroupChange<'_> {
    fn is_empty(&self) -> bool {
        self.by.is_none()
            && self.hide.is_empty()
            && self.show.is_empty()
            && self.hide_empty.is_none()
    }
}

fn change_groups(
    open: &OpenDatabase<'_>,
    view: &DatabaseView,
    change: &GroupChange<'_>,
) -> Result<DatabaseView> {
    let mut groups = view.groups.clone();
    if let Some(token) = change.by {
        let field = open.field(token)?;
        if !can_group_a_board(field.field_type) {
            return Err(Error::Validation(format!(
                "A board is grouped by a select, multi select or checkbox field; {} is none of them.",
                quoted(&field.name)
            )));
        }
        let option_ids: Vec<String> = select_options(&field.option)
            .into_iter()
            .map(|option| option.id)
            .collect();
        group_board_by(&open.doc, &open.id, &view.id, &field.id, &option_ids)?;
        groups = appf_core::collab_fields::database_views(&open.doc, &open.id)?
            .into_iter()
            .find(|found| found.id == view.id)
            .map(|found| found.groups)
            .unwrap_or_default();
    }
    let (field_id, listed) = board_groups(&groups).ok_or_else(|| {
        Error::Validation(format!(
            "Board {} is not grouped by a field yet. Pick one with --by.",
            quoted(&view.name)
        ))
    })?;
    let field = open.fields.iter().find(|field| field.id == field_id);
    for (tokens, visible) in [(change.hide, false), (change.show, true)] {
        for token in tokens {
            let group = pick_group(&listed, field, token)?;
            set_group_visible(&open.doc, &open.id, &view.id, &group.id, visible)?;
        }
    }
    if let Some(hide) = change.hide_empty {
        set_board_flag(&open.doc, &open.id, &view.id, HIDE_EMPTY_GROUPS, hide)?;
    }
    appf_core::collab_fields::database_views(&open.doc, &open.id)?
        .into_iter()
        .find(|found| found.id == view.id)
        .ok_or_else(|| Error::Other(format!("View {} is gone.", view.id)))
}

fn show_groups(ctx: &Ctx, open: &OpenDatabase<'_>, view: &DatabaseView) {
    let Some((field_id, groups)) = board_groups(&view.groups) else {
        if ctx.json {
            print_json(&json!({"view_id": view.id, "field_id": null, "groups": []}));
        } else {
            println!("Board {} is not grouped by a field.", quoted(&view.name));
        }
        return;
    };
    let field = open.fields.iter().find(|field| field.id == field_id);
    let hide_empty = board_flag(view, HIDE_EMPTY_GROUPS);
    if ctx.json {
        let listed: Vec<Value> = groups
            .iter()
            .map(|group| json!({"id": group.id, "name": group_label(group, field), "visible": group.visible}))
            .collect();
        print_json(&json!({"view_id": view.id, "field_id": field_id,
                           "field": field.map(|field| &field.name),
                           "hide_empty_groups": hide_empty, "groups": listed}));
        return;
    }
    println!(
        "Board {} is grouped by {}{}",
        quoted(&view.name),
        field.map_or_else(|| field_id.clone(), |field| quoted(&field.name)),
        if hide_empty {
            "; groups without cards are hidden"
        } else {
            ""
        }
    );
    let rows: Vec<Vec<String>> = groups
        .iter()
        .map(|group| {
            vec![
                group.id.clone(),
                term_safe_line(&group_label(group, field)),
                if group.visible { "shown" } else { "hidden" }.to_string(),
            ]
        })
        .collect();
    print_table(&["ID", "GROUP", ""], &rows);
}

async fn group(ctx: &Ctx, ws: &str, arg: &ViewArg, change: GroupChange<'_>) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    if view.layout != LAYOUT_BOARD {
        return Err(Error::Validation(format!(
            "View {} is not a board. Give the path or the id of a board.",
            quoted(&view.name)
        )));
    }
    if change.is_empty() {
        show_groups(ctx, &open, &view);
        return Ok(());
    }
    let changed = change_groups(&open, &view, &change)?;
    open.save().await?;
    show_groups(ctx, &open, &changed);
    Ok(())
}

fn date_setting(view: &DatabaseView, key: &str) -> Option<String> {
    view.layout_settings
        .get(view.layout.to_string())?
        .get(key)?
        .as_str()
        .map(str::to_string)
}

fn date_field<'f>(open: &'f OpenDatabase<'_>, token: &str) -> Result<&'f DatabaseField> {
    let field = open.field(token)?;
    if !can_place_on_dates(field.field_type) {
        return Err(Error::Validation(format!(
            "{} is not a date, created time or last edited time field.",
            quoted(&field.name)
        )));
    }
    Ok(field)
}

fn show_dates(ctx: &Ctx, open: &OpenDatabase<'_>, view: &DatabaseView) {
    let name_of = |id: Option<String>| {
        id.map(|id| {
            open.fields
                .iter()
                .find(|field| field.id == id)
                .map_or(id, |field| field.name.clone())
        })
    };
    let start = date_setting(view, START_FIELD);
    let end = date_setting(view, END_FIELD);
    if ctx.json {
        let mut shown =
            json!({"view_id": view.id, "field_id": start, "field": name_of(start.clone())});
        if view.layout == LAYOUT_TIMELINE {
            shown["end_field_id"] = json!(end);
            shown["end_field"] = json!(name_of(end.clone()));
        }
        print_json(&shown);
        return;
    }
    let start = name_of(start).map_or_else(|| "no field".to_string(), |name| quoted(&name));
    if view.layout == LAYOUT_TIMELINE {
        let end = name_of(end).map_or_else(|| "no end field".to_string(), |name| quoted(&name));
        println!(
            "Timeline {} starts at {start} and ends at {end}",
            quoted(&view.name)
        );
    } else {
        println!("Calendar {} lays rows on {start}", quoted(&view.name));
    }
}

async fn dates(
    ctx: &Ctx,
    ws: &str,
    arg: &ViewArg,
    field: Option<&str>,
    end: Option<&str>,
    no_end: bool,
) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    if view.layout != LAYOUT_CALENDAR && view.layout != LAYOUT_TIMELINE {
        return Err(Error::Validation(format!(
            "View {} is not a calendar or a timeline.",
            quoted(&view.name)
        )));
    }
    if (end.is_some() || no_end) && view.layout != LAYOUT_TIMELINE {
        return Err(Error::Validation(
            "Only a timeline has an end field.".into(),
        ));
    }
    if field.is_none() && end.is_none() && !no_end {
        show_dates(ctx, &open, &view);
        return Ok(());
    }
    let start = match field {
        Some(token) => Some(date_field(&open, token)?.id.clone()),
        None => date_setting(&view, START_FIELD),
    };
    let end = match end {
        Some(token) => Some(date_field(&open, token)?.id.clone()),
        None => None,
    };
    if end.is_some() && end == start {
        return Err(Error::Validation(
            "The end field must be another field than the start field.".into(),
        ));
    }
    if field.is_some() {
        set_date_field(&open.doc, &open.id, &view.id, START_FIELD, start.as_deref())?;
    }
    if end.is_some() || no_end {
        set_date_field(&open.doc, &open.id, &view.id, END_FIELD, end.as_deref())?;
    }
    open.save().await?;
    let changed = appf_core::collab_fields::database_views(&open.doc, &open.id)?
        .into_iter()
        .find(|found| found.id == view.id)
        .unwrap_or(view);
    show_dates(ctx, &open, &changed);
    Ok(())
}

pub async fn run(ctx: &Ctx, ws: &str, cmd: ViewCmd) -> Result<()> {
    match cmd {
        ViewCmd::List(db) => list(ctx, ws, &db).await,
        ViewCmd::Add { db, layout, name } => add(ctx, ws, &db, layout, name.as_deref()).await,
        ViewCmd::Rename { view, name } => rename(ctx, ws, &view, &name).await,
        ViewCmd::Duplicate { view, name } => duplicate(ctx, ws, &view, name.as_deref()).await,
        ViewCmd::Move { view, after, .. } => move_tab(ctx, ws, &view, after.as_deref()).await,
        ViewCmd::Rm { view, yes } => rm(ctx, ws, &view, yes).await,
        ViewCmd::Group {
            view,
            by,
            hide,
            show,
            hide_empty,
            show_empty,
        } => {
            let change = GroupChange {
                by: by.as_deref(),
                hide: &hide,
                show: &show,
                hide_empty: match (hide_empty, show_empty) {
                    (true, _) => Some(true),
                    (_, true) => Some(false),
                    _ => None,
                },
            };
            group(ctx, ws, &view, change).await
        }
        ViewCmd::Dates {
            view,
            field,
            end,
            no_end,
        } => dates(ctx, ws, &view, field.as_deref(), end.as_deref(), no_end).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DB: &str = "a0000002-0000-4000-8000-000000000002";

    fn node(id: &str, layout: i64, extra: Value, children: Vec<Value>) -> Value {
        json!({"view_id": id, "name": format!("Name {id}"), "layout": layout,
               "parent_view_id": "", "extra": extra, "children": children})
    }

    fn tree() -> Value {
        let tab = |id: &str, layout: i64| {
            let mut tab = node(id, layout, json!({"database_id": DB}), vec![]);
            tab["parent_view_id"] = json!("page");
            tab
        };
        let page = node(
            "page",
            1,
            json!({"database_id": DB, "is_database_container": true}),
            vec![tab("v-grid", 1), tab("v-board", 2), tab("v-form", 9)],
        );
        node("space", 0, json!({"is_space": true}), vec![page])
    }

    fn stored(id: &str, layout: i64, inline: bool) -> DatabaseView {
        DatabaseView {
            id: id.into(),
            name: format!("Stored {id}"),
            layout,
            field_ids: vec![],
            hidden_fields: vec![],
            row_ids: vec![],
            filters: vec![],
            sorts: vec![],
            form_fields: Value::Null,
            groups: vec![],
            layout_settings: Value::Null,
            is_inline: inline,
            embedded: false,
        }
    }

    #[test]
    fn the_page_with_tabs_is_found_from_a_tab_from_itself_and_from_the_database() {
        let tree = tree();
        for named in [&["v-board"][..], &["page"], &[], &["elsewhere"]] {
            let found = container_in(&tree, DB, named)
                .expect("found")
                .expect("a page");
            assert_eq!(str_field(found, "view_id", ""), "page", "{named:?}");
        }
        assert!(container_in(&tree, "other", &[]).expect("none").is_none());
    }

    #[test]
    fn two_pages_with_tabs_of_one_database_need_a_path() {
        let mut tree = tree();
        let copy = tree["children"][0].clone();
        tree["children"].as_array_mut().expect("list").push(copy);
        assert!(container_in(&tree, DB, &[]).is_err());
    }

    #[test]
    fn the_tabs_are_in_folder_order_with_their_layouts() {
        let tree = tree();
        let page = find_view(&tree, "page").expect("page");
        let tabs = tabs_in(page, &[]);
        let listed: Vec<(&str, &str)> = tabs
            .iter()
            .map(|tab| (tab.id.as_str(), tab.layout))
            .collect();
        assert_eq!(
            listed,
            [("v-grid", "grid"), ("v-board", "board"), ("v-form", "form")]
        );
        assert_eq!(tabs[0].name, "Name v-grid");
    }

    #[test]
    fn without_a_page_the_views_of_the_database_are_listed_but_not_the_hidden_one() {
        let tabs = loose_tabs(&[stored("a", 1, false), stored("b", 0, true)]);
        assert_eq!(tabs.len(), 1);
        assert_eq!((tabs[0].id.as_str(), tabs[0].layout), ("a", "board"));
    }

    fn field(field_type: i64) -> DatabaseField {
        DatabaseField {
            id: "F2".into(),
            name: "Status".into(),
            field_type,
            primary: false,
            option: json!({"content": json!({"options": [{"id": "o1", "name": "Open"}]}).to_string()}),
            options_by_type: Value::Null,
        }
    }

    fn group(id: &str, no_status: bool) -> BoardGroup {
        BoardGroup {
            id: id.into(),
            visible: true,
            no_status,
        }
    }

    #[test]
    fn a_group_is_named_as_the_web_app_names_its_column() {
        let select = field(3);
        assert_eq!(group_label(&group("F2", true), Some(&select)), "No Status");
        assert_eq!(group_label(&group("o1", false), Some(&select)), "Open");
        let checkbox = field(CHECKBOX);
        assert_eq!(
            group_label(&group("Yes", false), Some(&checkbox)),
            "Checked"
        );
        assert_eq!(
            group_label(&group("No", false), Some(&checkbox)),
            "Unchecked"
        );
    }

    #[test]
    fn a_group_is_picked_by_its_name_or_its_id() {
        let select = field(3);
        let groups = [group("F2", true), group("o1", false)];
        assert_eq!(
            pick_group(&groups, Some(&select), "no status")
                .expect("by name")
                .id,
            "F2"
        );
        assert_eq!(
            pick_group(&groups, Some(&select), "OPEN")
                .expect("by name")
                .id,
            "o1"
        );
        assert_eq!(
            pick_group(&groups, Some(&select), "o1").expect("by id").id,
            "o1"
        );
        let refused = pick_group(&groups, Some(&select), "Closed").expect_err("unknown");
        assert!(refused.to_string().contains("\"Open\""), "{refused}");
    }

    #[test]
    fn a_moved_tab_goes_after_the_one_named_or_first() {
        let ids: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        assert_eq!(moved(&ids, "c", Some("a")), ["a", "c", "b"]);
        assert_eq!(moved(&ids, "a", Some("c")), ["b", "c", "a"]);
        assert_eq!(moved(&ids, "b", None), ["b", "a", "c"]);
    }

    #[test]
    fn a_copy_is_named_as_in_the_web_app() {
        assert_eq!(copy_name("Board"), "Board (Copy)");
    }
}
