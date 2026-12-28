use appf_core::collab_edit::FIELD_TYPE_NUMBER;
use appf_core::collab_fields::{DatabaseField, DatabaseView};
use appf_core::collab_view_settings::change_layout_settings;
use appf_core::collab_views::{
    board_groups, can_group_a_board, can_group_a_view, can_place_on_dates, clear_view_grouping,
    group_board_by, group_view_by, has_fixed_groups, number_group_label, remove_view, rename_view,
    set_board_flag, set_date_field, set_date_groups, set_group_visible, set_view_group_visible,
    set_view_hide_empty, BoardGroup, END_FIELD, GROUPED_LAYOUTS, HIDE_EMPTY_GROUPS, LAYOUT_BOARD,
    LAYOUT_CALENDAR, LAYOUT_TIMELINE, START_FIELD,
};
use appf_core::collab_views::{number_groups_of, set_number_groups, NumberGroupChange};
use appf_core::ctx::find_view;
use appf_core::number_groups::{NumberGroups, NumberRange, EXACT_VALUES};
use appf_core::output::{database_layout, print_json, print_table, str_field, term_safe_line};
use appf_core::view_create::{add_dashboard_tab, create_database_view, Layout, NewTab, Place};
use appf_core::{Ctx, Error, Method, Result};
use clap::{Subcommand, ValueEnum};
use serde_json::{json, Value};

use crate::block_tabs::BlockTabs;
use crate::book::Meaning;
use crate::cmds::{items, resolve_database};
use crate::columns::in_view_order;
use crate::held::select_options;
use crate::open::OpenDatabase;
use crate::view_settings::{
    board_flag_changes, color_option, group_calculation, option_color, shown_calculation,
    split_color, CalendarShow, FieldLists, Shift, TimelineChange, WeekStart, Zoom,
    COLLAPSE_HIDDEN_GROUPS, SHOW_COLOR_COLUMNS,
};
use crate::views::ViewArg;
use crate::{DbArg, FIELD_HELP};

const FULL_ACCESS: i64 = 50;
const CHECKBOX: i64 = appf_core::collab_edit::FIELD_TYPE_CHECKBOX;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DateGroups {
    Relative,
    Day,
    Week,
    Month,
    Year,
}

impl DateGroups {
    fn condition(self) -> i64 {
        match self {
            DateGroups::Relative => 0,
            DateGroups::Day => 1,
            DateGroups::Week => 2,
            DateGroups::Month => 3,
            DateGroups::Year => 4,
        }
    }

    fn named(condition: i64) -> &'static str {
        match condition {
            1 => "day",
            2 => "week",
            3 => "month",
            4 => "year",
            _ => "relative",
        }
    }
}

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
    pub fn layout(self) -> Layout {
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
    #[command(
        about = "Show or change how a view groups its rows: the columns of a board, or the groups of a grid, list, gallery or timeline"
    )]
    Group {
        #[command(flatten)]
        view: ViewArg,
        #[arg(
            long,
            value_name = "FIELD",
            allow_hyphen_values = true,
            help = "Group by this field: a board by a select, multi select or checkbox field; a grid, list, \
                    gallery or timeline also by a text, number, URL, date, relation or person field. Every group shows"
        )]
        by: Option<String>,
        #[arg(
            long,
            conflicts_with = "by",
            help = "Take the grouping away (None in Group by); not for a board, which is always grouped"
        )]
        none: bool,
        #[arg(
            long,
            value_enum,
            value_name = "CONDITION",
            help = "How a grouping by a date field groups the rows (Group condition)"
        )]
        date_groups: Option<DateGroups>,
        #[arg(
            long,
            num_args = 3,
            value_names = ["START", "END", "INTERVAL"],
            allow_hyphen_values = true,
            conflicts_with = "exact_values",
            help = "Group a number field in ranges: Start, End and Interval of Group numbers by > Range"
        )]
        range: Option<Vec<String>>,
        #[arg(
            long,
            help = "Group a number field by each value (Group numbers by > Exact value)"
        )]
        exact_values: bool,
        #[arg(
            long,
            conflicts_with = "ascending",
            help = "Sort the groups of a number field from the highest down (Sort groups)"
        )]
        descending: bool,
        #[arg(long, help = "Sort the groups of a number field from the lowest up")]
        ascending: bool,
        #[arg(
            long,
            value_name = "GROUP",
            allow_hyphen_values = true,
            help = "Hide a group: an option, \"No <field>\" for rows without a value, \
                    \"Checked\" or \"Unchecked\", or the value of a text field; repeat for more"
        )]
        hide: Vec<String>,
        #[arg(
            long,
            value_name = "GROUP",
            allow_hyphen_values = true,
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
        #[arg(
            long,
            conflicts_with = "no_color_columns",
            help = "Colour each column with the colour of its option"
        )]
        color_columns: bool,
        #[arg(long, help = "Columns without colours again")]
        no_color_columns: bool,
        #[arg(
            long,
            value_name = "GROUP=COLOR",
            help = "Give the option of a column a colour: purple, pink, light-pink, orange, yellow, \
                    lime, green, aqua, blue or cream; repeat for more"
        )]
        color: Vec<String>,
        #[arg(
            long,
            conflicts_with = "expand_hidden",
            help = "Fold the section of hidden groups to a narrow strip"
        )]
        collapse_hidden: bool,
        #[arg(long, help = "Open the section of hidden groups again")]
        expand_hidden: bool,
        #[arg(
            long,
            value_name = "CALCULATION",
            help = "What the head of each column shows: count (the cards), or a calculation such as \
                    sum or count-unique of the field --of names"
        )]
        calculate: Option<String>,
        #[arg(
            long,
            value_name = "FIELD",
            allow_hyphen_values = true,
            requires = "calculate",
            help = "The field the calculation reads"
        )]
        of: Option<String>,
    },
    #[command(
        subcommand,
        about = "Rename or delete a column of a board, as the menu of a column does"
    )]
    Column(crate::board_columns::ColumnCmd),
    #[command(
        about = "Turn a view into another layout, as Settings > Layout does; rows, filters and sorts stay"
    )]
    Layout {
        #[command(flatten)]
        view: ViewArg,
        #[arg(value_enum, help = "The new layout")]
        layout: NewLayout,
    },
    #[command(about = "Show or change how a calendar shows its rows")]
    Calendar {
        #[command(flatten)]
        view: ViewArg,
        #[arg(long, value_enum, help = "The first day of each week")]
        week_starts: Option<WeekStart>,
        #[arg(
            long,
            value_name = "RANGE",
            value_parser = CalendarShow::parse,
            help = "month, week, day, or a number of days from 1 to 8"
        )]
        show: Option<CalendarShow>,
    },
    #[command(
        about = "Show the fields of a view in its order: shown or hidden, width, wrap and the calculation at the foot of a grid"
    )]
    Fields(ViewArg),
    #[command(
        about = "Set what the foot of a grid shows under a field, as its Calculate menu does"
    )]
    Calc {
        #[command(flatten)]
        view: ViewArg,
        #[arg(allow_hyphen_values = true, help = FIELD_HELP)]
        field: String,
        #[arg(
            help = "count, count-empty, count-filled; for a number also sum, average, min, max, median; \
                    for a checkbox count-checked, count-unchecked; for a checklist count-completed, \
                    count-uncompleted; none takes the calculation away"
        )]
        calculation: String,
    },
    #[command(about = "Show or change the settings of a timeline")]
    Timeline {
        #[command(flatten)]
        view: ViewArg,
        #[arg(long, value_enum, help = "The time one column stands for")]
        zoom: Option<Zoom>,
        #[arg(long, value_enum, help = "The first day of each week")]
        week_starts: Option<WeekStart>,
        #[arg(
            long,
            conflicts_with = "hide_table",
            help = "Show the table next to the bars"
        )]
        show_table: bool,
        #[arg(long, help = "Hide the table next to the bars")]
        hide_table: bool,
        #[arg(
            long,
            value_name = "FIELD",
            allow_hyphen_values = true,
            conflicts_with = "no_table_fields",
            help = "A field the table shows after the name; repeat for more. The list replaces the one before"
        )]
        table_field: Vec<String>,
        #[arg(long, help = "The table shows only the name")]
        no_table_fields: bool,
        #[arg(
            long,
            value_name = "FIELD",
            allow_hyphen_values = true,
            conflicts_with = "no_progress",
            help = "A number field that fills each bar, as a percent"
        )]
        progress: Option<String>,
        #[arg(long, help = "Bars without progress")]
        no_progress: bool,
        #[arg(
            long,
            value_name = "FIELD",
            allow_hyphen_values = true,
            conflicts_with = "no_dependencies",
            help = "A relation field to rows of this database that draws the dependencies"
        )]
        dependencies: Option<String>,
        #[arg(long, help = "No dependencies")]
        no_dependencies: bool,
        #[arg(
            long,
            conflicts_with_all = ["dependencies", "no_dependencies"],
            help = "Make the two-way relation fields \"Blocked by\" and \"Blocking\" and draw the dependencies with them, as Set up dependencies does; a pair made before is used again"
        )]
        set_up_dependencies: bool,
        #[arg(long, value_enum, help = "What the dependency field lists")]
        field_lists: Option<FieldLists>,
        #[arg(
            long,
            value_enum,
            help = "What happens to the rows that depend on a row that moves"
        )]
        shift: Option<Shift>,
        #[arg(
            long,
            conflicts_with = "count_weekends",
            help = "Shifted rows skip Saturdays and Sundays"
        )]
        avoid_weekends: bool,
        #[arg(long, help = "Shifted rows may land on weekends")]
        count_weekends: bool,
    },
    #[command(about = "Show or change the date field that a calendar or a timeline lays rows on")]
    Dates {
        #[command(flatten)]
        view: ViewArg,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "A date, created time or last edited time field"
        )]
        field: Option<String>,
        #[arg(
            long,
            value_name = "FIELD",
            allow_hyphen_values = true,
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
            let layout = stored.and_then(layout_word).or_else(|| {
                child
                    .get("layout")
                    .and_then(Value::as_i64)
                    .and_then(database_layout)
            })?;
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

async fn tabs_of(open: &OpenDatabase<'_>, named: &[&str], to_change: bool) -> Result<Tabs> {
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
        let found = BlockTabs::find(open.ctx, open.ws, &tree, id, &open.id, to_change).await?;
        if let Some(block) = found {
            let tree = open.ctx.folder_tree(open.ws).await?;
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
    let tabs = tabs_of(&open, &[arg.db.as_str()], false).await?;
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
    let tabs = tabs_of(&open, &[arg.db.as_str()], true).await?;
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

pub(crate) async fn open_view<'a>(
    ctx: &'a Ctx,
    ws: &'a str,
    arg: &ViewArg,
) -> Result<(OpenDatabase<'a>, DatabaseView)> {
    let mut open = open_db(ctx, ws, &arg.view).await?;
    let view = open.view_named(&arg.view).await?.clone();
    open.fields = in_view_order(&open.fields, &view)
        .into_iter()
        .cloned()
        .collect();
    Ok((open, view))
}

async fn open_one_tab<'a>(
    ctx: &'a Ctx,
    ws: &'a str,
    arg: &ViewArg,
) -> Result<(OpenDatabase<'a>, DatabaseView)> {
    let open = open_db(ctx, ws, &arg.view).await?;
    let view = open.one_tab_named(&arg.view).await?.clone();
    Ok((open, view))
}

async fn rename(ctx: &Ctx, ws: &str, arg: &ViewArg, name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(Error::Validation("A view name must not be empty.".into()));
    }
    let (open, view) = open_one_tab(ctx, ws, arg).await?;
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

async fn has_full_access(ctx: &Ctx, ws: &str, page: &str) -> Result<bool> {
    let tree = ctx.folder_tree(ws).await?;
    Ok(find_view(&tree, page)
        .and_then(|node| node.get("access_level")?.as_i64())
        .is_none_or(|level| level >= FULL_ACCESS))
}

fn no_copy_allowed(why: Error) -> Error {
    if !why.is_refused() {
        return why;
    }
    Error::Other(
        "Your access to this database does not allow you to copy its views. No copy was made. \
         A person with full access can copy the view, or give you full access."
            .into(),
    )
}

async fn duplicate(ctx: &Ctx, ws: &str, arg: &ViewArg, name: Option<&str>) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let tabs = tabs_of(&open, &[view.id.as_str()], true).await?;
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
    let before = index.checked_sub(1).map(|at| tabs.tabs[at].id.as_str());
    if tabs.block.is_none() && !has_full_access(ctx, ws, &container).await? {
        put_after(ctx, ws, &view.id, &container, before)
            .await
            .map_err(no_copy_allowed)?;
    }
    let copy = create_database_view(ctx, ws, &tab)
        .await
        .map_err(no_copy_allowed)?;
    if tabs.block.is_some() {
        let mut ids = tab_ids(&tabs.tabs);
        ids.insert(index, copy.clone());
        save_block(ctx, ws, &tabs, ids).await?;
    } else {
        put_after(ctx, ws, &copy, &container, before)
            .await
            .map_err(|e| {
                Error::Other(format!(
                    "The copy {copy} was made, but it could not be put beside view {}: {e}",
                    view.id
                ))
            })?;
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
    let tabs = tabs_of(&open, &[view.id.as_str()], true).await?;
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
    let (open, view) = open_one_tab(ctx, ws, arg).await?;
    let tabs = tabs_of(&open, &[view.id.as_str()], true).await?;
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

pub(crate) fn group_label(group: &BoardGroup, field: Option<&DatabaseField>) -> String {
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
    if field_type == FIELD_TYPE_NUMBER {
        if let Some(label) = number_group_label(&group.id) {
            return label;
        }
    }
    field
        .and_then(|field| {
            select_options(&field.option)
                .into_iter()
                .find(|option| option.id == group.id)
        })
        .map_or_else(|| group.id.clone(), |option| option.name)
}

pub(crate) fn pick_group<'g>(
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
                "This view has no group {}. Its groups: {}.",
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
    none: bool,
    date_groups: Option<DateGroups>,
    numbers: NumberGroupChange,
    hide: &'a [String],
    show: &'a [String],
    hide_empty: Option<bool>,
    color_columns: Option<bool>,
    colors: &'a [String],
    collapse_hidden: Option<bool>,
    calculate: Option<&'a str>,
    of: Option<&'a str>,
}

impl GroupChange<'_> {
    fn board_only(&self) -> Option<&'static str> {
        if self.color_columns.is_some() || !self.colors.is_empty() {
            Some("Colours of columns")
        } else if self.collapse_hidden.is_some() {
            Some("The section of hidden groups")
        } else if self.calculate.is_some() {
            Some("A calculation at the head of each column")
        } else {
            None
        }
    }

    fn is_empty(&self) -> bool {
        self.by.is_none()
            && !self.none
            && self.date_groups.is_none()
            && self.numbers == NumberGroupChange::default()
            && self.hide.is_empty()
            && self.show.is_empty()
            && self.hide_empty.is_none()
            && self.color_columns.is_none()
            && self.colors.is_empty()
            && self.collapse_hidden.is_none()
            && self.calculate.is_none()
    }
}

fn either(on: bool, off: bool) -> Option<bool> {
    match (on, off) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
}

fn color_groups(
    open: &OpenDatabase<'_>,
    field: Option<&DatabaseField>,
    listed: &[BoardGroup],
    colors: &[String],
) -> Result<()> {
    for text in colors {
        let (token, color) = split_color(text)?;
        let group = pick_group(listed, field, token)?;
        let field = field
            .filter(|field| !group.no_status && field.field_type != CHECKBOX)
            .ok_or_else(|| {
                Error::Validation(format!(
                    "The column {} has no option to colour.",
                    quoted(&group_label(group, field))
                ))
            })?;
        color_option(open, field, &group.id, color)?;
    }
    Ok(())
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
    let needs_groups =
        !change.hide.is_empty() || !change.show.is_empty() || !change.colors.is_empty();
    if needs_groups {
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
        color_groups(open, field, &listed, change.colors)?;
    }
    if let Some(hide) = change.hide_empty {
        set_board_flag(&open.doc, &open.id, &view.id, HIDE_EMPTY_GROUPS, hide)?;
    }
    let calculation = match change.calculate {
        Some(calculate) => Some(group_calculation(open, calculate, change.of)?),
        None => None,
    };
    let flags = board_flag_changes(change.color_columns, change.collapse_hidden, calculation);
    if !flags.is_empty() {
        change_layout_settings(&open.doc, &open.id, &view.id, LAYOUT_BOARD, &flags)?;
    }
    appf_core::collab_fields::database_views(&open.doc, &open.id)?
        .into_iter()
        .find(|found| found.id == view.id)
        .ok_or_else(|| Error::Other(format!("View {} is gone.", view.id)))
}

fn show_groups(ctx: &Ctx, open: &OpenDatabase<'_>, view: &DatabaseView) -> Result<()> {
    let fields = appf_core::collab_fields::database_fields(&open.doc, &open.id)?;
    let grouping = board_groups(&view.groups);
    let field = grouping
        .as_ref()
        .and_then(|(field_id, _)| fields.iter().find(|field| &field.id == field_id));
    let groups = grouping
        .as_ref()
        .map_or(&[][..], |(_, groups)| groups.as_slice());
    let hide_empty = board_flag(view, HIDE_EMPTY_GROUPS);
    let color_columns = board_flag(view, SHOW_COLOR_COLUMNS);
    let collapse_hidden = view
        .layout_settings
        .get(LAYOUT_BOARD.to_string())
        .and_then(|settings| settings.get(COLLAPSE_HIDDEN_GROUPS))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let calculation = shown_calculation(open, view);
    let color_of = |group: &BoardGroup| {
        field
            .filter(|_| !group.no_status)
            .and_then(|field| option_color(field, &group.id))
    };
    if ctx.json {
        let listed: Vec<Value> = groups
            .iter()
            .map(|group| {
                json!({"id": group.id, "name": group_label(group, field), "visible": group.visible,
                                "color": color_of(group)})
            })
            .collect();
        print_json(&json!({"view_id": view.id,
                           "field_id": grouping.as_ref().map(|(field_id, _)| field_id),
                           "field": field.map(|field| &field.name),
                           "hide_empty_groups": hide_empty, "color_columns": color_columns,
                           "collapse_hidden_groups": collapse_hidden,
                           "calculation": calculation, "groups": listed}));
        return Ok(());
    }
    let Some((field_id, _)) = &grouping else {
        println!("Board {} is not grouped by a field.", quoted(&view.name));
        return Ok(());
    };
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
    println!(
        "Columns are {}coloured; the hidden groups are {}; each column shows {}",
        if color_columns { "" } else { "not " },
        if collapse_hidden { "folded" } else { "open" },
        match calculation["of"].as_str() {
            Some(of) => format!(
                "{} of {}",
                calculation["calculate"].as_str().unwrap_or_default(),
                quoted(of)
            ),
            None => "the count of its cards".to_string(),
        }
    );
    let rows: Vec<Vec<String>> = groups
        .iter()
        .map(|group| {
            vec![
                group.id.clone(),
                term_safe_line(&group_label(group, field)),
                if group.visible { "shown" } else { "hidden" }.to_string(),
                color_of(group).unwrap_or_default(),
            ]
        })
        .collect();
    print_table(&["ID", "GROUP", "", "COLOR"], &rows);
    Ok(())
}

async fn group(ctx: &Ctx, ws: &str, arg: &ViewArg, change: GroupChange<'_>) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    if GROUPED_LAYOUTS.contains(&view.layout) {
        return group_rows(ctx, open, view, change).await;
    }
    if view.layout != LAYOUT_BOARD {
        return Err(Error::Validation(format!(
            "View {} is not a board, a grid, a list, a gallery or a timeline. Give the path or the id of one.",
            quoted(&view.name)
        )));
    }
    if change.none {
        return Err(Error::Validation(
            "A board is always grouped. Group it by another field with --by.".into(),
        ));
    }
    if change.date_groups.is_some() || change.numbers != NumberGroupChange::default() {
        return Err(Error::Validation(
            "A board is grouped by a select, multi select or checkbox field, never by a date or a number."
                .into(),
        ));
    }
    if change.is_empty() {
        return show_groups(ctx, &open, &view);
    }
    let changed = change_groups(&open, &view, &change)?;
    open.save().await?;
    show_groups(ctx, &open, &changed)
}

async fn group_rows(
    ctx: &Ctx,
    open: OpenDatabase<'_>,
    view: DatabaseView,
    change: GroupChange<'_>,
) -> Result<()> {
    if let Some(what) = change.board_only() {
        return Err(Error::Validation(format!(
            "{what} belongs to a board only; {} is a {}.",
            quoted(&view.name),
            layout_word(&view).unwrap_or("view")
        )));
    }
    if change.is_empty() {
        return show_row_groups(ctx, &open, &view);
    }
    let values = if change.numbers.exact {
        exact_values(&open, &view, &change).await?
    } else {
        Vec::new()
    };
    let changed = change_row_groups(&open, &view, &change, &values)?;
    open.save().await?;
    show_row_groups(ctx, &open, &changed)
}

fn view_again(open: &OpenDatabase<'_>, view_id: &str) -> Result<DatabaseView> {
    appf_core::collab_fields::database_views(&open.doc, &open.id)?
        .into_iter()
        .find(|found| found.id == view_id)
        .ok_or_else(|| Error::Other(format!("View {view_id} is gone.")))
}

fn groups_are_number_ranges(view: &DatabaseView, field: &DatabaseField) -> bool {
    let content = view
        .groups
        .first()
        .and_then(|setting| setting.get("content"))
        .and_then(Value::as_str);
    field.field_type == FIELD_TYPE_NUMBER && number_groups_of(content).mode != EXACT_VALUES
}

fn as_typed_on_a_keyboard(range: &str) -> String {
    range
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '<')
        .map(|c| if c == '\u{2013}' { '-' } else { c })
        .flat_map(char::to_lowercase)
        .collect()
}

fn range_named<'g>(groups: &'g [BoardGroup], token: &str) -> Option<&'g BoardGroup> {
    let wanted = as_typed_on_a_keyboard(token);
    let mut found = groups.iter().filter(|group| {
        number_group_label(&group.id).is_some_and(|label| as_typed_on_a_keyboard(&label) == wanted)
    });
    let group = found.next()?;
    found.next().is_none().then_some(group)
}

fn pick_row_group(
    view: &DatabaseView,
    groups: &[BoardGroup],
    field: Option<&DatabaseField>,
    token: &str,
) -> Result<String> {
    let ranges = field.is_some_and(|field| groups_are_number_ranges(view, field));
    let takes_any_name = !ranges && field.is_some_and(|field| !has_fixed_groups(field.field_type));
    let group = match pick_group(groups, field, token) {
        Err(err) if ranges => range_named(groups, token).ok_or(err),
        found => found,
    };
    match group {
        Ok(group) => Ok(group.id.clone()),
        Err(_) if takes_any_name => Ok(token.to_string()),
        Err(err) => Err(err),
    }
}

async fn exact_values(
    open: &OpenDatabase<'_>,
    view: &DatabaseView,
    change: &GroupChange<'_>,
) -> Result<Vec<f64>> {
    let field_id = match change.by {
        Some(token) => open.field(token)?.id.clone(),
        None => match board_groups(&view.groups) {
            Some((field_id, _)) => field_id,
            None => return Ok(Vec::new()),
        },
    };
    let wanted = [field_id.clone()];
    let (rows, book) =
        crate::rows::rows_of_view(open.ctx, open.ws, &open.id, &view.id, &wanted).await?;
    let Some(book) = book else {
        return Ok(Vec::new());
    };
    Ok(rows
        .iter()
        .filter_map(|row| match book.answer(&open.id, row, &field_id).meaning {
            Meaning::Number(value) => Some(value),
            _ => None,
        })
        .collect())
}

fn change_row_groups(
    open: &OpenDatabase<'_>,
    view: &DatabaseView,
    change: &GroupChange<'_>,
    values: &[f64],
) -> Result<DatabaseView> {
    if change.none {
        clear_view_grouping(&open.doc, &open.id, &view.id)?;
    }
    if let Some(token) = change.by {
        let field = open.field(token)?;
        if !can_group_a_view(field.field_type) {
            return Err(Error::Validation(format!(
                "A {} is grouped by a text, number, URL, checkbox, select, multi select, date, relation, \
                 person, created by or last edited by field; {} is none of them.",
                layout_word(view).unwrap_or("view"),
                quoted(&field.name)
            )));
        }
        let grouped_by = board_groups(&view.groups).map(|(field_id, _)| field_id);
        if grouped_by.as_deref() != Some(field.id.as_str()) {
            let option_ids: Vec<String> = select_options(&field.option)
                .into_iter()
                .map(|option| option.id)
                .collect();
            group_view_by(&open.doc, &open.id, &view.id, &field.id, &option_ids)?;
        }
    }
    if let Some(groups) = change.date_groups {
        set_date_groups(&open.doc, &open.id, &view.id, groups.condition())?;
    }
    if change.numbers != NumberGroupChange::default() {
        set_number_groups(&open.doc, &open.id, &view.id, &change.numbers, values)?;
    }
    if !change.hide.is_empty() || !change.show.is_empty() {
        let now = view_again(open, &view.id)?;
        let (field_id, listed) = board_groups(&now.groups).ok_or_else(|| {
            Error::Validation(format!(
                "View {} is not grouped by a field yet. Pick one with --by.",
                quoted(&view.name)
            ))
        })?;
        let field = open.fields.iter().find(|field| field.id == field_id);
        for (tokens, visible) in [(change.hide, false), (change.show, true)] {
            for token in tokens {
                let id = pick_row_group(&now, &listed, field, token)?;
                set_view_group_visible(&open.doc, &open.id, &view.id, &id, visible)?;
            }
        }
    }
    if let Some(hide) = change.hide_empty {
        set_view_hide_empty(&open.doc, &open.id, &view.id, hide)?;
    }
    view_again(open, &view.id)
}

fn hides_empty_rows(view: &DatabaseView) -> bool {
    view.layout_settings
        .get(view.layout.to_string())
        .and_then(|settings| settings.get(HIDE_EMPTY_GROUPS))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

fn date_condition(view: &DatabaseView) -> Option<i64> {
    let content = view.groups.first()?.get("content")?.as_str()?;
    let content: Value = serde_json::from_str(content).ok()?;
    content.get("condition")?.as_i64()
}

fn show_row_groups(ctx: &Ctx, open: &OpenDatabase<'_>, view: &DatabaseView) -> Result<()> {
    let fields = appf_core::collab_fields::database_fields(&open.doc, &open.id)?;
    let grouping = board_groups(&view.groups);
    let field = grouping
        .as_ref()
        .and_then(|(field_id, _)| fields.iter().find(|field| &field.id == field_id));
    let groups = grouping
        .as_ref()
        .map_or(&[][..], |(_, groups)| groups.as_slice());
    let hide_empty = hides_empty_rows(view);
    let dates = field
        .filter(|field| field.field_type == appf_core::collab_edit::FIELD_TYPE_DATE_TIME)
        .map(|_| DateGroups::named(date_condition(view).unwrap_or(0)));
    let numbers = field
        .filter(|field| field.field_type == appf_core::collab_edit::FIELD_TYPE_NUMBER)
        .map(|_| {
            number_groups_of(
                view.groups
                    .first()
                    .and_then(|setting| setting.get("content"))
                    .and_then(Value::as_str),
            )
        });
    let kind = layout_word(view).unwrap_or("view");
    if ctx.json {
        let listed: Vec<Value> = groups
            .iter()
            .map(|group| {
                json!({"id": group.id, "name": group_label(group, field), "visible": group.visible})
            })
            .collect();
        print_json(&json!({"view_id": view.id, "layout": kind,
                           "field_id": grouping.as_ref().map(|(field_id, _)| field_id),
                           "field": field.map(|field| &field.name),
                           "hide_empty_groups": hide_empty, "date_groups": dates,
                           "number_groups": numbers.as_ref().map(number_groups_json),
                           "groups": listed}));
        return Ok(());
    }
    let Some((field_id, _)) = &grouping else {
        println!("The {kind} {} is not grouped.", quoted(&view.name));
        return Ok(());
    };
    println!(
        "The {kind} {} is grouped by {}{}{}",
        quoted(&view.name),
        field.map_or_else(|| field_id.clone(), |field| quoted(&field.name)),
        dates
            .map(|dates| format!(" (by {dates})"))
            .or_else(|| numbers.as_ref().map(number_groups_text))
            .unwrap_or_default(),
        if hide_empty {
            "; groups without rows are hidden"
        } else {
            ""
        }
    );
    let rows: Vec<Vec<String>> = groups
        .iter()
        .map(|group| {
            vec![
                term_safe_line(&group.id),
                term_safe_line(&group_label(group, field)),
                if group.visible { "shown" } else { "hidden" }.to_string(),
            ]
        })
        .collect();
    print_table(&["ID", "GROUP", ""], &rows);
    Ok(())
}

fn number_groups_json(groups: &NumberGroups) -> Value {
    let order = if groups.descending {
        "descending"
    } else {
        "ascending"
    };
    if groups.mode == EXACT_VALUES {
        return json!({"by": "exact value", "order": order});
    }
    json!({"by": "range", "start": groups.range.start, "end": groups.range.end,
           "interval": groups.range.interval, "order": order})
}

fn number_groups_text(groups: &NumberGroups) -> String {
    let order = if groups.descending {
        ", descending"
    } else {
        ""
    };
    if groups.mode == EXACT_VALUES {
        return format!(" (by exact value{order})");
    }
    format!(
        " (in ranges of {} from {} to {}{order})",
        groups.range.interval, groups.range.start, groups.range.end
    )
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

fn optional_field(field: Option<&str>, none: bool) -> Option<Option<&str>> {
    match (field, none) {
        (Some(field), _) => Some(Some(field)),
        (None, true) => Some(None),
        (None, false) => None,
    }
}

pub async fn run(ctx: &Ctx, ws: &str, cmd: ViewCmd) -> Result<()> {
    match cmd {
        ViewCmd::List(db) => list(ctx, ws, &db).await,
        ViewCmd::Add { db, layout, name } => add(ctx, ws, &db, layout, name.as_deref()).await,
        ViewCmd::Rename { view, name } => rename(ctx, ws, &view, &name).await,
        ViewCmd::Duplicate { view, name } => duplicate(ctx, ws, &view, name.as_deref()).await,
        ViewCmd::Move { view, after, .. } => move_tab(ctx, ws, &view, after.as_deref()).await,
        ViewCmd::Rm { view, yes } => rm(ctx, ws, &view, yes).await,
        ViewCmd::Column(cmd) => crate::board_columns::run(ctx, ws, cmd).await,
        ViewCmd::Group {
            view,
            by,
            none,
            date_groups,
            range,
            exact_values,
            descending,
            ascending,
            hide,
            show,
            hide_empty,
            show_empty,
            color_columns,
            no_color_columns,
            color,
            collapse_hidden,
            expand_hidden,
            calculate,
            of,
        } => {
            let change = GroupChange {
                by: by.as_deref(),
                none,
                date_groups,
                numbers: NumberGroupChange {
                    range: match range.as_deref() {
                        Some([start, end, interval]) => {
                            Some(NumberRange::new(start, end, interval)?)
                        }
                        _ => None,
                    },
                    exact: exact_values,
                    descending: either(descending, ascending),
                },
                hide: &hide,
                show: &show,
                hide_empty: either(hide_empty, show_empty),
                color_columns: either(color_columns, no_color_columns),
                colors: &color,
                collapse_hidden: either(collapse_hidden, expand_hidden),
                calculate: calculate.as_deref(),
                of: of.as_deref(),
            };
            group(ctx, ws, &view, change).await
        }
        ViewCmd::Layout { view, layout } => {
            let (open, found) = open_view(ctx, ws, &view).await?;
            crate::view_settings::layout(ctx, open, found, layout.layout()).await
        }
        ViewCmd::Fields(view) => crate::columns::fields(ctx, ws, &view.view).await,
        ViewCmd::Calc {
            view,
            field,
            calculation,
        } => crate::columns::calc(ctx, ws, &view.view, &field, &calculation).await,
        ViewCmd::Calendar {
            view,
            week_starts,
            show,
        } => {
            let (open, found) = open_view(ctx, ws, &view).await?;
            crate::view_settings::calendar(ctx, open, found, week_starts, show).await
        }
        ViewCmd::Timeline {
            view,
            zoom,
            week_starts,
            show_table,
            hide_table,
            table_field,
            no_table_fields,
            progress,
            no_progress,
            dependencies,
            no_dependencies,
            set_up_dependencies,
            field_lists,
            shift,
            avoid_weekends,
            count_weekends,
        } => {
            let change = TimelineChange {
                week_starts,
                zoom,
                show_table: either(show_table, hide_table),
                table_fields: (no_table_fields || !table_field.is_empty())
                    .then_some(table_field.as_slice()),
                progress: optional_field(progress.as_deref(), no_progress),
                dependencies: optional_field(dependencies.as_deref(), no_dependencies),
                set_up_dependencies,
                field_lists,
                shift,
                avoid_weekends: either(avoid_weekends, count_weekends),
            };
            let (open, found) = open_view(ctx, ws, &view).await?;
            crate::view_settings::timeline(ctx, open, found, change).await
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
            field_settings: Value::Null,
            calculations: vec![],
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
    fn a_tab_shows_the_layout_of_its_view_when_the_folder_still_has_the_old_one() {
        let tree = tree();
        let page = find_view(&tree, "page").expect("page");
        let tabs = tabs_in(page, &[stored("v-grid", 2, false)]);
        assert_eq!(tabs[0].layout, "calendar");
        assert_eq!(tabs[1].layout, "board");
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
