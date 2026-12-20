mod collab_database;
mod printed;

use appf_core::{AppFlowyClient, Ctx};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::{
    Any, Array, ArrayPrelim, Doc, In, Map, MapPrelim, MapRef, Out, Transact, TransactionMut,
};

use collab_database::*;

#[derive(clap::Parser)]
struct CliLine {
    #[command(subcommand)]
    _cmd: appf_db::Cmd,
}

fn map_at(map: &MapRef, txn: &TransactionMut, key: &str) -> MapRef {
    match map.get(txn, key) {
        Some(Out::YMap(found)) => found,
        _ => panic!("no map {key}"),
    }
}

fn set_type(txn: &mut TransactionMut, fields: &MapRef, id: &str, kind: i64, entries: Value) {
    let field = map_at(fields, txn, id);
    field.insert(txn, "ty", In::from(Any::from(kind)));
    let options = map_at(&field, txn, "type_option");
    let option = options.insert(txn, kind.to_string(), MapPrelim::default());
    for (key, value) in entries.as_object().expect("entries") {
        option.insert(txn, key.as_str(), plain(value.clone()));
    }
}

fn board() -> Doc {
    let doc = database_collab();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let database = map_at(&root, &txn, "database");
        let fields = map_at(&database, &txn, "fields");
        let content = json!({"disable_color": false, "options": [
            {"id": "o1", "name": "Prioritized", "color": "Purple"},
            {"id": "o2", "name": "Validated", "color": "Pink"},
            {"id": "o3", "name": "Researching", "color": "Green"}]});
        let select = json!({"content": content.to_string()});
        set_type(&mut txn, &fields, "F2", 3, select);
        let views = map_at(&database, &txn, "views");
        for (id, name) in [("V1", "By stage"), ("V2", "Other board")] {
            let view = map_at(&views, &txn, id);
            view.insert(&mut txn, "id", id);
            view.insert(&mut txn, "name", name);
            view.insert(&mut txn, "layout", In::from(Any::from(1i64)));
            let groups = view.insert(&mut txn, "groups", ArrayPrelim::default());
            let setting = groups.push_back(&mut txn, MapPrelim::default());
            setting.insert(&mut txn, "id", "g:1");
            setting.insert(&mut txn, "field_id", "F2");
            let columns = setting.insert(&mut txn, "groups", ArrayPrelim::default());
            for column in ["F2", "o1", "o2", "o3"] {
                let entry = columns.push_back(&mut txn, MapPrelim::default());
                entry.insert(&mut txn, "id", column);
                entry.insert(&mut txn, "visible", column != "F2");
            }
        }
    }
    doc
}

async fn server_with(doc: &Doc) -> MockServer {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_collab(&server, doc).await;
    server
}

fn columns(database: &Value, view: &str) -> Vec<String> {
    ids(&database["views"][view]["groups"][0]["groups"], "id")
}

async fn named_view(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database"));
            then.status(200).json_body(ok(json!([
                {"id": DB, "views": [{"view_id": "V1", "name": "By stage", "layout": 1}]}
            ])));
        })
        .await;
}

async fn board_server(doc: &Doc) -> MockServer {
    let server = MockServer::start_async().await;
    named_view(&server).await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(json!({
                "view_id": WS, "name": "Workspace", "children": [
                    {"view_id": "V1", "name": "Board", "layout": 2, "children": [],
                     "extra": {"database_id": DB}}
                ]
            })));
        })
        .await;
    mock_collab(&server, doc).await;
    server
}

#[tokio::test]
async fn a_column_moves_in_one_board_and_the_options_and_other_boards_keep_their_order() {
    for (column, place, wanted) in [
        ("Researching", &["--first"][..], ["o3", "F2", "o1", "o2"]),
        ("o1", &["--last"][..], ["F2", "o2", "o3", "o1"]),
        (
            "researching",
            &["--before", "Prioritized"][..],
            ["F2", "o3", "o1", "o2"],
        ),
        (
            "Prioritized",
            &["--after", "o2"][..],
            ["F2", "o2", "o1", "o3"],
        ),
        ("No Count", &["--last"][..], ["o1", "o2", "o3", "F2"]),
    ] {
        let original = board();
        let before = stored(&original);
        let server = board_server(&original).await;
        let (update, bodies) = mock_web_update(&server).await;
        let c = ctx(&server).await;
        let mut line = vec!["view", "column", "move", "Board", column];
        line.extend(place);
        exec(&c, &line).await.expect("moved");
        assert_eq!(update.calls_async().await, 1);
        apply_pushed(&original, &bodies);
        let after = stored(&original);
        assert_eq!(columns(&after, "V1"), wanted, "{column} {place:?}");
        assert_eq!(columns(&after, "V2"), columns(&before, "V2"));
        assert_eq!(after["fields"], before["fields"]);
        assert_eq!(keys(&after["views"]), ["V1", "V2"]);
        let hidden = &after["views"]["V1"]["groups"][0]["groups"];
        let is_hidden = hidden
            .as_array()
            .expect("columns")
            .iter()
            .all(|entry| (entry["visible"] == json!(false)) == (entry["id"] == json!("F2")));
        assert!(is_hidden, "{hidden}");
    }
}

#[tokio::test]
async fn a_column_move_that_changes_nothing_or_is_refused_pushes_nothing() {
    let original = board();
    let server = board_server(&original).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let go = |line: &'static [&'static str]| {
        let mut all = vec!["view", "column", "move", "Board"];
        all.extend(line);
        let c = &c;
        async move { exec(c, &all).await }
    };
    go(&["Researching", "--last"]).await.expect("no change");
    for (line, because) in [
        (&["Missing", "--first"][..], "no group \"Missing\""),
        (&["o1", "--before", "Missing"][..], "no group \"Missing\""),
        (&["o1", "--after", "Prioritized"][..], "next to itself"),
    ] {
        let refused = go(line).await.expect_err("refused").to_string();
        assert!(refused.contains(because), "{refused}");
    }
    assert_eq!(update.calls_async().await, 0);
}

#[test]
fn a_column_move_needs_exactly_one_place() {
    for place in [
        &[][..],
        &["--first", "--last"],
        &["--before", "a", "--last"],
    ] {
        let mut line = vec!["appf", "db", "view", "column", "move", "Board", "o1"];
        line.extend(place);
        assert!(
            <CliLine as clap::Parser>::try_parse_from(line).is_err(),
            "{place:?}"
        );
    }
}

fn two_way_in_one_database() -> Doc {
    let doc = database_collab();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let database = map_at(&root, &txn, "database");
        let fields = map_at(&database, &txn, "fields");
        for (field, other) in [("F2", "F3"), ("F3", "F2")] {
            let option = json!({
                "database_id": DB, "is_two_way": true, "reciprocal_field_id": other,
                "source_limit": 0, "target_limit": 0,
            });
            set_type(&mut txn, &fields, field, 10, option);
        }
    }
    doc
}

#[tokio::test]
async fn a_limit_is_stored_on_the_field_and_told_to_the_field_on_the_other_side() {
    for (limit, number) in [("one", 1), ("none", 0)] {
        let original = two_way_in_one_database();
        let server = server_with(&original).await;
        let (update, bodies) = mock_web_update(&server).await;
        let c = ctx(&server).await;
        exec(&c, &["field", "set", DB, "Count", "--limit", limit])
            .await
            .expect("set");
        assert_eq!(update.calls_async().await, 1);
        apply_pushed(&original, &bodies);
        let fields = &stored(&original)["fields"];
        let limits = |field: &str| {
            let option = &fields[field]["type_option"]["10"];
            (
                option["source_limit"].clone(),
                option["target_limit"].clone(),
            )
        };
        assert_eq!(limits("F2"), (json!(number), json!(0)), "{limit}");
        assert_eq!(limits("F3"), (json!(0), json!(number)), "{limit}");
    }
}

#[tokio::test]
async fn a_limit_on_a_field_that_is_no_relation_is_refused_and_pushes_nothing() {
    let server = server_with(&database_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let refused = exec(&c, &["field", "set", DB, "Note", "--limit", "one"])
        .await
        .expect_err("refused")
        .to_string();
    assert!(
        refused.contains("--limit is for a relation field"),
        "{refused}"
    );
    assert_eq!(update.calls_async().await, 0);
}

async fn to_print(doc: Doc, json: bool, line: &[&str]) {
    let server = board_server(&doc).await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    let c = Ctx::for_test(client, json, Some(WS.into()));
    let _ = mock_web_update(&server).await;
    exec(&c, line).await.expect("done");
}

#[tokio::test]
async fn a_column_move_prints_the_new_order() {
    let line = ["view", "column", "move", "Board", "Researching", "--first"];
    if let Some(json) = printed::json_wanted() {
        return to_print(board(), json, &line).await;
    }
    let test = "a_column_move_prints_the_new_order";
    let text = printed::run_again(test, false);
    let wanted = "Columns of board \"By stage\": \"Researching\", \"No Count\" (hidden), \"Prioritized\", \"Validated\"";
    assert!(
        text.stdout.contains(wanted),
        "{}{}",
        text.stdout,
        text.stderr
    );
    let told = printed::run_again(test, true).json();
    assert_eq!(told["changed"], json!(true));
    assert_eq!(told["moved"], json!("o3"));
    assert_eq!(
        told["columns"][1],
        json!({"id": "F2", "name": "No Count", "visible": false})
    );
}

fn with_an_empty_filter() -> Doc {
    let doc = board();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let database = map_at(&root, &txn, "database");
        let views = map_at(&database, &txn, "views");
        let view = map_at(&views, &txn, "V1");
        let filters = view.insert(&mut txn, "filters", ArrayPrelim::default());
        for (id, content) in [("empty", ""), ("set", "o1,o2")] {
            let filter = filters.push_back(&mut txn, MapPrelim::default());
            filter.insert(&mut txn, "id", id);
            filter.insert(&mut txn, "field_id", "F2");
            filter.insert(&mut txn, "ty", In::from(Any::from(3i64)));
            filter.insert(&mut txn, "condition", In::from(Any::from(0i64)));
            filter.insert(&mut txn, "content", content);
        }
    }
    doc
}

#[tokio::test]
async fn a_filter_without_an_option_is_listed_as_one_that_does_nothing() {
    if let Some(json) = printed::json_wanted() {
        return to_print(with_an_empty_filter(), json, &["filter", "list", "Board"]).await;
    }
    let text = printed::run_again(
        "a_filter_without_an_option_is_listed_as_one_that_does_nothing",
        false,
    )
    .stdout;
    assert!(
        text.contains("Count is (no option: has no effect)"),
        "{text}"
    );
    assert!(text.contains("Count is Prioritized, Validated"), "{text}");
}
