mod collab_database;
mod printed;
mod worked_out;

use appf_core::{AppFlowyClient, Ctx};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::{Any, Array, ArrayPrelim, Doc, In, Map, MapPrelim, Out, Transact};

use collab_database::*;

#[tokio::test]
async fn field_rm_without_yes_fails_and_pushes_nothing() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_collab(&server, &database_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let err = exec(&c, &["field", "rm", DB, "Count"])
        .await
        .expect_err("refused");
    assert!(err.to_string().contains("Nothing was deleted"), "{err}");
    assert!(err.to_string().contains("--yes"), "{err}");
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_rm_with_yes_pushes_a_database_without_the_field_in_every_view() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    let original = database_collab();
    mock_collab(&server, &original).await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "rm", DB, "Count", "--yes"])
        .await
        .unwrap();
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    let database = stored(&original);
    assert_eq!(keys(&database["fields"]), ["F1", "F3"]);
    for view in ["V1", "V2"] {
        let view = &database["views"][view];
        assert_eq!(ids(&view["field_orders"], "id"), ["F1", "F3"]);
        assert_eq!(keys(&view["field_settings"]), ["F1", "F3"]);
        assert_eq!(ids(&view["filters"], "id"), ["filter-2"]);
        assert_eq!(ids(&view["sorts"], "id"), ["sort-1"]);
        assert_eq!(ids(&view["row_orders"], "id"), ["R1", "R2"]);
    }
}

#[tokio::test]
async fn field_rm_finds_the_field_by_its_name_in_any_case() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    let original = database_collab();
    mock_collab(&server, &original).await;
    let (_, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "rm", DB, "nOTE", "--yes"])
        .await
        .unwrap();
    apply_pushed(&original, &bodies);
    assert_eq!(keys(&stored(&original)["fields"]), ["F1", "F2"]);
}

#[tokio::test]
async fn field_rm_finds_the_field_by_its_id() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    let original = database_collab();
    mock_collab(&server, &original).await;
    let (_, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "rm", DB, "F3", "--yes"]).await.unwrap();
    apply_pushed(&original, &bodies);
    assert_eq!(keys(&stored(&original)["fields"]), ["F1", "F2"]);
}

#[tokio::test]
async fn field_rm_refuses_the_primary_field_even_with_yes() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_collab(&server, &database_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let err = exec(&c, &["field", "rm", DB, "name", "--yes"])
        .await
        .expect_err("refused");
    assert!(err.to_string().contains("primary field"), "{err}");
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_rm_refuses_a_field_the_stored_database_marks_as_primary() {
    let server = MockServer::start_async().await;
    let mut fields = fields_body();
    fields[0]["is_primary"] = json!(false);
    mock_database(&server, fields).await;
    mock_collab(&server, &database_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let err = exec(&c, &["field", "rm", DB, "Name", "--yes"])
        .await
        .expect_err("refused");
    assert!(err.to_string().contains("primary field"), "{err}");
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_rm_refuses_a_name_no_field_has_and_a_name_two_fields_share() {
    let server = MockServer::start_async().await;
    let mut fields = fields_body();
    fields.as_array_mut().expect("a list").push(json!(
        {"id": "F4", "name": "note", "field_type": "RichText", "field_type_id": 0, "type_option": {}, "is_primary": false}
    ));
    mock_database(&server, fields).await;
    mock_collab(&server, &database_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let unknown = exec(&c, &["field", "rm", DB, "Price", "--yes"])
        .await
        .expect_err("refused");
    assert!(
        unknown.to_string().contains("No field \"Price\""),
        "{unknown}"
    );
    let shared = exec(&c, &["field", "rm", DB, "Note", "--yes"])
        .await
        .expect_err("refused");
    assert!(
        shared.to_string().contains("2 fields are named"),
        "{shared}"
    );
    assert!(shared.to_string().contains("\"F3\", \"F4\""), "{shared}");
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_rename_pushes_the_new_name_and_leaves_the_views_alone() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    let original = database_collab();
    let before = stored(&original);
    mock_collab(&server, &original).await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "rename", DB, "count", "Amount"])
        .await
        .unwrap();
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    let database = stored(&original);
    assert_eq!(database["fields"]["F2"]["name"], "Amount");
    assert!(
        database["fields"]["F2"]["last_modified"]
            .as_i64()
            .expect("a number")
            > 100
    );
    assert_eq!(database["fields"]["F1"], before["fields"]["F1"]);
    assert_eq!(database["fields"]["F3"], before["fields"]["F3"]);
    assert_eq!(database["views"], before["views"]);
}

#[tokio::test]
async fn field_rename_refuses_a_name_another_field_has_and_an_empty_name() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_collab(&server, &database_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let taken = exec(&c, &["field", "rename", DB, "Count", "NOTE"])
        .await
        .expect_err("refused");
    assert!(taken.to_string().contains("already named"), "{taken}");
    assert!(
        taken.to_string().contains("\"Note\" (field id F3)"),
        "{taken}"
    );
    assert!(
        taken
            .to_string()
            .contains("Give another name, or rename that field first."),
        "{taken}"
    );
    let empty = exec(&c, &["field", "rename", DB, "Count", "  "])
        .await
        .expect_err("refused");
    assert!(empty.to_string().contains("must not be empty"), "{empty}");
    let unknown = exec(&c, &["field", "rename", DB, "Price", "Cost"])
        .await
        .expect_err("refused");
    assert!(
        unknown.to_string().contains("No field \"Price\""),
        "{unknown}"
    );
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_rename_to_the_name_the_field_has_pushes_nothing() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_collab(&server, &database_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "rename", DB, "F2", "Count"])
        .await
        .unwrap();
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_rename_may_change_only_the_case_of_the_name() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    let original = database_collab();
    mock_collab(&server, &original).await;
    let (_, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "rename", DB, "Count", "COUNT"])
        .await
        .unwrap();
    apply_pushed(&original, &bodies);
    assert_eq!(stored(&original)["fields"]["F2"]["name"], "COUNT");
}

fn select_fields_body() -> Value {
    json!([
        {"id": "F1", "name": "Name", "field_type": "RichText", "field_type_id": 0, "type_option": {}, "is_primary": true},
        {"id": "F2", "name": "Status", "field_type": "SingleSelect", "field_type_id": 3,
         "type_option": {"content": {"options": [{"id": "o1", "name": "todo", "color": "Purple"}]}}, "is_primary": false},
        {"id": "F3", "name": "Note", "field_type": "RichText", "field_type_id": 0, "type_option": {}, "is_primary": false}
    ])
}

fn select_collab() -> Doc {
    let doc = database_collab();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(database)) = root.get(&txn, "database") else {
            panic!("no database");
        };
        let Some(Out::YMap(fields)) = database.get(&txn, "fields") else {
            panic!("no fields");
        };
        let Some(Out::YMap(field)) = fields.get(&txn, "F2") else {
            panic!("no field");
        };
        field.insert(&mut txn, "name", "Status");
        field.insert(&mut txn, "ty", In::from(Any::from(3i64)));
        let options = field.insert(&mut txn, "type_option", MapPrelim::default());
        let option = options.insert(&mut txn, "3", MapPrelim::default());
        option.insert(
            &mut txn,
            "content",
            r#"{"disable_color":false,"options":[{"id":"o1","name":"todo","color":"Purple"}]}"#,
        );
        let Some(Out::YMap(views)) = database.get(&txn, "views") else {
            panic!("no views");
        };
        let Some(Out::YMap(view)) = views.get(&txn, "V1") else {
            panic!("no view");
        };
        let groups = view.insert(&mut txn, "groups", ArrayPrelim::default());
        let group = groups.push_back(&mut txn, MapPrelim::default());
        group.insert(&mut txn, "field_id", "F2");
        let columns = group.insert(&mut txn, "groups", ArrayPrelim::default());
        for id in ["F2", "o1"] {
            let column = columns.push_back(&mut txn, MapPrelim::default());
            column.insert(&mut txn, "id", id);
            column.insert(&mut txn, "visible", true);
        }
    }
    doc
}

fn option_list(database: &Value) -> Vec<Value> {
    let content = database["fields"]["F2"]["type_option"]["3"]["content"]
        .as_str()
        .expect("text");
    let content: Value = serde_json::from_str(content).expect("json");
    content["options"].as_array().expect("a list").clone()
}

#[tokio::test]
async fn field_option_add_pushes_the_new_options_and_a_board_column_for_each() {
    let server = MockServer::start_async().await;
    mock_database(&server, select_fields_body()).await;
    let original = select_collab();
    let before = stored(&original);
    mock_collab(&server, &original).await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(
        &c,
        &["field", "option", "add", DB, "status", "doing", "done"],
    )
    .await
    .unwrap();
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    let database = stored(&original);
    let options = option_list(&database);
    assert_eq!(options.len(), 3);
    assert_eq!(
        options[0],
        json!({"id": "o1", "name": "todo", "color": "Purple"})
    );
    assert_eq!(options[1]["name"], "doing");
    assert_eq!(options[2]["name"], "done");
    let columns = ids(&database["views"]["V1"]["groups"][0]["groups"], "id");
    assert_eq!(columns.len(), 4);
    assert_eq!(columns[..2], ["F2".to_string(), "o1".to_string()]);
    assert_eq!(columns[2], options[1]["id"].as_str().expect("an id"));
    assert_eq!(columns[3], options[2]["id"].as_str().expect("an id"));
    assert_eq!(database["views"]["V2"], before["views"]["V2"]);
    assert_eq!(database["fields"]["F1"], before["fields"]["F1"]);
    assert_eq!(database["fields"]["F3"], before["fields"]["F3"]);
}

#[tokio::test]
async fn field_option_add_of_an_option_the_field_has_pushes_nothing() {
    let server = MockServer::start_async().await;
    mock_database(&server, select_fields_body()).await;
    mock_collab(&server, &select_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "option", "add", DB, "F2", "todo"])
        .await
        .unwrap();
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_option_add_refuses_a_field_that_is_not_a_select_field() {
    let server = MockServer::start_async().await;
    mock_database(&server, select_fields_body()).await;
    mock_collab(&server, &select_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let err = exec(&c, &["field", "option", "add", DB, "Note", "x"])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not a select"), "{err}");
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn row_add_and_row_upsert_refuse_an_option_the_field_does_not_have_before_any_write() {
    let server = MockServer::start_async().await;
    mock_database(&server, select_fields_body()).await;
    let writes = server
        .mock_async(|when, then| {
            when.path(format!("/api/workspace/{WS}/database/{DB}/row"));
            then.status(200).json_body(ok(json!("row")));
        })
        .await;
    let c = ctx(&server).await;
    let added = exec(&c, &["row", "add", DB, "--cell", "Status=later"])
        .await
        .unwrap_err();
    assert!(
        added.to_string().contains("has no option \"later\""),
        "{added}"
    );
    assert!(
        added.to_string().contains("appf db field option add"),
        "{added}"
    );
    let upserted = exec(
        &c,
        &["row", "upsert", DB, "--key", "k", "--cell", "Status=later"],
    )
    .await
    .unwrap_err();
    assert!(
        upserted.to_string().contains("has no option \"later\""),
        "{upserted}"
    );
    assert_eq!(writes.calls_async().await, 0);
}

const CELLS_STAY: &str =
    "The cells of this field would stay in the stored rows, but no longer show.";
const GROUPING_WOULD_STAY: &str = "1 grouping(s) of a board would still name this field. After deleting, choose another \"Group by\" field for that board in the app.";
const GROUPING_STAYS: &str = "1 grouping(s) of a board still name this field; the web app leaves them too. To fix that, choose another \"Group by\" field for that board in the app.";

async fn field_rm_to_print(json: bool, doc: Doc, args: &[&str]) {
    let server = MockServer::start_async().await;
    mock_database(&server, select_fields_body()).await;
    mock_collab(&server, &doc).await;
    mock_web_update(&server).await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    let c = Ctx::for_test(client, json, Some(WS.into()));
    let mut line = vec!["field", "rm", DB, "F2"];
    line.extend(args);
    assert_eq!(exec(&c, &line).await.is_ok(), args.contains(&"--yes"));
}

#[tokio::test]
async fn field_rm_without_yes_says_what_would_stay() {
    if let Some(json) = printed::json_wanted() {
        field_rm_to_print(json, select_collab(), &[]).await;
        return;
    }
    let name = "field_rm_without_yes_says_what_would_stay";
    let text = printed::run_again(name, false);
    assert!(
        text.stderr.contains(&format!("note: {CELLS_STAY}")),
        "{}",
        text.stderr
    );
    assert!(
        text.stderr
            .contains(&format!("note: {GROUPING_WOULD_STAY}")),
        "{}",
        text.stderr
    );
    assert!(!text.stdout.contains("grouping(s)"), "{}", text.stdout);
    assert!(!text.stdout.contains("stored rows"), "{}", text.stdout);
    let answer = printed::run_again(name, true).json();
    assert_eq!(answer["notes"], json!([CELLS_STAY, GROUPING_WOULD_STAY]));
}

#[tokio::test]
async fn field_rm_with_yes_says_how_to_fix_a_grouping_that_stays() {
    if let Some(json) = printed::json_wanted() {
        field_rm_to_print(json, select_collab(), &["--yes"]).await;
        return;
    }
    let name = "field_rm_with_yes_says_how_to_fix_a_grouping_that_stays";
    let text = printed::run_again(name, false);
    assert!(
        text.stderr.contains(&format!("note: {GROUPING_STAYS}")),
        "{}",
        text.stderr
    );
    assert!(!text.stdout.contains("grouping(s)"), "{}", text.stdout);
    assert_eq!(
        printed::run_again(name, true).json()["notes"],
        json!([GROUPING_STAYS])
    );
}

#[tokio::test]
async fn field_rm_says_nothing_of_groupings_when_no_board_is_grouped_by_the_field() {
    if let Some(json) = printed::json_wanted() {
        field_rm_to_print(json, database_collab(), &[]).await;
        field_rm_to_print(json, database_collab(), &["--yes"]).await;
        return;
    }
    let name = "field_rm_says_nothing_of_groupings_when_no_board_is_grouped_by_the_field";
    let text = printed::run_again(name, false);
    assert!(!text.stderr.contains("grouping"), "{}", text.stderr);
    assert_eq!(text.stderr.matches("note:").count(), 1, "{}", text.stderr);
}

fn with_a_new_field_at_the_end(doc: Doc) -> Doc {
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(database)) = root.get(&txn, "database") else {
            panic!("a database")
        };
        let Some(Out::YMap(fields)) = database.get(&txn, "fields") else {
            panic!("fields")
        };
        put_field(&mut txn, &fields, "F9", "Text", false);
        let Some(Out::YMap(views)) = database.get(&txn, "views") else {
            panic!("views")
        };
        for view in ["V1", "V2"] {
            let Some(Out::YMap(view)) = views.get(&txn, view) else {
                panic!("a view")
            };
            let Some(Out::YArray(orders)) = view.get(&txn, "field_orders") else {
                panic!("orders")
            };
            orders.push_back(&mut txn, plain(json!({"id": "F9"})));
        }
    }
    doc
}

async fn mock_new_text_field(server: &MockServer) -> httpmock::Mock<'_> {
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/database/{DB}/fields"))
                .json_body(json!({"name": "Text", "field_type": 0}));
            then.status(200).json_body(ok(json!("F9")));
        })
        .await
}

#[tokio::test]
async fn a_field_the_server_makes_is_reported_with_the_name_of_its_type() {
    let name = "a_field_the_server_makes_is_reported_with_the_name_of_its_type";
    if let Some(json) = printed::json_wanted() {
        let server = MockServer::start_async().await;
        mock_database(&server, fields_body()).await;
        mock_new_text_field(&server).await;
        let client = AppFlowyClient::new(None, None, server.base_url());
        client.set_access_token(Some("t".into())).await;
        let c = Ctx::for_test(client, json, Some(WS.into()));
        exec(&c, &["field", "add", DB, "Text"]).await.unwrap();
        return;
    }
    let text = printed::run_again(name, false).stdout;
    assert!(text.contains("Added field \"Text\" (text) F9"), "{text}");
    assert!(!text.contains("type 0"), "{text}");
}

#[tokio::test]
async fn a_field_added_before_another_goes_left_of_it_in_every_view() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    let original = with_a_new_field_at_the_end(database_collab());
    mock_collab(&server, &original).await;
    let made = mock_new_text_field(&server).await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "add", DB, "Text", "--before", "note"])
        .await
        .unwrap();
    made.assert_async().await;
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    let database = stored(&original);
    for view in ["V1", "V2"] {
        let orders = &database["views"][view]["field_orders"];
        assert_eq!(ids(orders, "id"), ["F1", "F2", "F9", "F3"]);
    }
}

#[tokio::test]
async fn a_field_added_after_the_primary_field_goes_right_of_it() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    let original = with_a_new_field_at_the_end(database_collab());
    mock_collab(&server, &original).await;
    mock_new_text_field(&server).await;
    let (_, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "add", DB, "Text", "--after", "Name"])
        .await
        .unwrap();
    apply_pushed(&original, &bodies);
    let orders = &stored(&original)["views"]["V1"]["field_orders"];
    assert_eq!(ids(orders, "id"), ["F1", "F9", "F2", "F3"]);
}

#[tokio::test]
async fn a_field_added_before_the_primary_field_goes_left_of_it_as_insert_left_does() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    let original = with_a_new_field_at_the_end(database_collab());
    mock_collab(&server, &original).await;
    mock_new_text_field(&server).await;
    let (_, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "add", DB, "Text", "--before", "Name"])
        .await
        .unwrap();
    apply_pushed(&original, &bodies);
    for view in ["V1", "V2"] {
        let orders = &stored(&original)["views"][view]["field_orders"];
        assert_eq!(ids(orders, "id"), ["F9", "F1", "F2", "F3"]);
    }
}

fn with_the_grid_view(doc: Doc) -> Doc {
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(database)) = root.get(&txn, "database") else {
            panic!("a database")
        };
        let Some(Out::YMap(views)) = database.get(&txn, "views") else {
            panic!("views")
        };
        let view = views.insert(&mut txn, VIEW, MapPrelim::default());
        view.insert(&mut txn, "layout", In::from(Any::from(0i64)));
        let orders = view.insert(&mut txn, "field_orders", ArrayPrelim::default());
        for field in ["F1", "F2", "F3"] {
            orders.push_back(&mut txn, plain(json!({"id": field})));
        }
    }
    doc
}

#[tokio::test]
async fn a_field_moves_left_of_the_primary_field_as_a_drag_in_the_grid_header_does() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    let original = with_the_grid_view(database_collab());
    mock_collab(&server, &original).await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "move", VIEW, "Note", "--before", "Name"])
        .await
        .unwrap();
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    let views = &stored(&original)["views"];
    assert_eq!(ids(&views[VIEW]["field_orders"], "id"), ["F3", "F1", "F2"]);
    assert_eq!(ids(&views["V1"]["field_orders"], "id"), ["F1", "F2", "F3"]);
}

#[tokio::test]
async fn a_field_is_not_added_next_to_a_missing_one() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_collab(&server, &database_collab()).await;
    let made = mock_new_text_field(&server).await;
    let c = ctx(&server).await;
    let missing = exec(&c, &["field", "add", DB, "Text", "--after", "Price"])
        .await
        .expect_err("refused");
    assert!(missing.to_string().contains("No field"), "{missing}");
    assert_eq!(made.calls_async().await, 0);
    let mut line = vec!["appf", "db", "field", "add", DB, "Text"];
    line.extend(["--before", "Note", "--after", "Note"]);
    assert!(<CliLine as clap::Parser>::try_parse_from(line).is_err());
}

#[derive(clap::Parser)]
struct CliLine {
    #[command(subcommand)]
    cmd: appf_db::Cmd,
}

fn row_collab(row: &str, note: Option<&str>) -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let data = root.insert(&mut txn, "data", MapPrelim::default());
        data.insert(&mut txn, "id", row);
        data.insert(&mut txn, "database_id", DB);
        data.insert(&mut txn, "last_modified", In::from(Any::from(100i64)));
        let cells = data.insert(&mut txn, "cells", MapPrelim::default());
        let name = cells.insert(&mut txn, "F1", MapPrelim::default());
        name.insert(&mut txn, "data", row);
        name.insert(&mut txn, "field_type", In::from(Any::from(0i64)));
        if let Some(note) = note {
            let cell = cells.insert(&mut txn, "F3", MapPrelim::default());
            cell.insert(&mut txn, "data", note);
            cell.insert(&mut txn, "field_type", In::from(Any::from(0i64)));
        }
    }
    doc
}

async fn mock_row<'a>(
    server: &'a MockServer,
    row: &str,
    doc: &Doc,
) -> (httpmock::Mock<'a>, Bodies) {
    use yrs::ReadTxn;
    let (read, write) = (row.to_string(), row.to_string());
    let bytes = doc
        .transact()
        .encode_state_as_update_v1(&yrs::StateVector::default());
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{read}"))
                .query_param("collab_type", "4");
            then.status(200)
                .json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
        })
        .await;
    let bodies: Bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let keep = bodies.clone();
    let pushed = server
        .mock_async(move |when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{write}/web-update"))
                .is_true(move |req| {
                    if let Ok(body) = serde_json::from_slice::<Value>(req.body().as_ref()) {
                        keep.lock().expect("lock").push(body);
                    }
                    true
                });
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    (pushed, bodies)
}

fn cells_after(doc: &Doc, bodies: &Bodies) -> Vec<String> {
    let bodies = bodies.lock().expect("lock");
    let pushed: Vec<u8> = bodies[0]["doc_state"]
        .as_array()
        .expect("bytes")
        .iter()
        .map(|b| b.as_u64().expect("a byte") as u8)
        .collect();
    {
        use yrs::updates::decoder::Decode;
        let mut txn = doc.transact_mut();
        txn.apply_update(yrs::Update::decode_v1(&pushed).expect("an update"))
            .expect("applied");
    }
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let row = as_json(root.get(&txn, "data").expect("a row"), &txn);
    keys(&row["cells"])
}

#[tokio::test]
async fn clear_takes_the_cell_of_the_field_out_of_every_row_that_has_one() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_collab(&server, &database_collab()).await;
    let first = row_collab("R1", Some("ripe"));
    let second = row_collab("R2", None);
    let (first_push, first_bodies) = mock_row(&server, "R1", &first).await;
    let (second_push, _) = mock_row(&server, "R2", &second).await;
    let c = ctx(&server).await;
    let refused = exec(&c, &["field", "clear", DB, "Note"])
        .await
        .expect_err("refused");
    assert!(refused.to_string().contains("--yes"), "{refused}");
    assert_eq!(first_push.calls_async().await, 0);
    exec(&c, &["field", "clear", DB, "Note", "--yes"])
        .await
        .unwrap();
    assert_eq!(first_push.calls_async().await, 1);
    assert_eq!(second_push.calls_async().await, 0);
    assert_eq!(cells_after(&first, &first_bodies), ["F1"]);
}

fn three_option_collab() -> Doc {
    let doc = select_collab();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(database)) = root.get(&txn, "database") else {
            panic!("no database");
        };
        let Some(Out::YMap(fields)) = database.get(&txn, "fields") else {
            panic!("no fields");
        };
        let Some(Out::YMap(field)) = fields.get(&txn, "F2") else {
            panic!("no field");
        };
        let Some(Out::YMap(options)) = field.get(&txn, "type_option") else {
            panic!("no type option");
        };
        let Some(Out::YMap(option)) = options.get(&txn, "3") else {
            panic!("no select option");
        };
        option.insert(
            &mut txn,
            "content",
            json!({"disable_color": false, "options": [
                {"id": "o1", "name": "todo", "color": "Purple"},
                {"id": "o2", "name": "doing", "color": "Pink"},
                {"id": "o3", "name": "done", "color": "Green"}]})
            .to_string(),
        );
        let Some(Out::YMap(views)) = database.get(&txn, "views") else {
            panic!("no views");
        };
        let Some(Out::YMap(view)) = views.get(&txn, "V1") else {
            panic!("no view");
        };
        let Some(Out::YArray(groups)) = view.get(&txn, "groups") else {
            panic!("no groups");
        };
        let Some(Out::YMap(group)) = groups.get(&txn, 0) else {
            panic!("no grouping");
        };
        let Some(Out::YArray(columns)) = group.get(&txn, "groups") else {
            panic!("no columns");
        };
        for id in ["o2", "o3"] {
            let column = columns.push_back(&mut txn, MapPrelim::default());
            column.insert(&mut txn, "id", id);
            column.insert(&mut txn, "visible", true);
        }
    }
    doc
}

fn option_ids(database: &Value) -> Vec<String> {
    option_list(database)
        .iter()
        .map(|option| option["id"].as_str().expect("an id").to_string())
        .collect()
}

fn board_columns(database: &Value) -> Vec<String> {
    ids(&database["views"]["V1"]["groups"][0]["groups"], "id")
}

async fn options_server() -> (MockServer, Doc) {
    let server = MockServer::start_async().await;
    mock_database(&server, select_fields_body()).await;
    let original = three_option_collab();
    mock_collab(&server, &original).await;
    for path in [
        format!("/api/workspace/{WS}/collab_list"),
        "/api/user/profile".to_string(),
    ] {
        server
            .mock_async(move |when, then| {
                when.path(path);
                then.status(200).json_body(ok(json!({})));
            })
            .await;
    }
    (server, original)
}

#[tokio::test]
async fn field_option_move_puts_the_option_and_its_board_column_before_another() {
    let (server, original) = options_server().await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(
        &c,
        &[
            "field", "option", "move", DB, "Status", "DONE", "--before", "todo",
        ],
    )
    .await
    .unwrap();
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    let database = stored(&original);
    assert_eq!(option_ids(&database), ["o3", "o1", "o2"]);
    assert_eq!(board_columns(&database), ["F2", "o3", "o1", "o2"]);
}

#[tokio::test]
async fn field_option_move_last_puts_the_column_after_the_other_columns_of_options() {
    let (server, original) = options_server().await;
    let (_, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "option", "move", DB, "F2", "o1", "--last"])
        .await
        .unwrap();
    apply_pushed(&original, &bodies);
    let database = stored(&original);
    assert_eq!(option_ids(&database), ["o2", "o3", "o1"]);
    assert_eq!(board_columns(&database), ["F2", "o2", "o3", "o1"]);
}

#[tokio::test]
async fn field_option_move_after_another_option_named_by_its_id() {
    let (server, original) = options_server().await;
    let (_, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(
        &c,
        &["field", "option", "move", DB, "F2", "o1", "--after", "o2"],
    )
    .await
    .unwrap();
    apply_pushed(&original, &bodies);
    let database = stored(&original);
    assert_eq!(option_ids(&database), ["o2", "o1", "o3"]);
    assert_eq!(board_columns(&database), ["F2", "o2", "o1", "o3"]);
}

#[tokio::test]
async fn field_option_move_needs_exactly_one_place() {
    for extra in [
        &[][..],
        &["--first", "--last"][..],
        &["--before", "o2", "--first"][..],
    ] {
        let mut line = vec!["appf", "db", "field", "option", "move", DB, "F2", "o1"];
        line.extend(extra);
        assert!(
            <CliLine as clap::Parser>::try_parse_from(line).is_err(),
            "{extra:?}"
        );
    }
}

#[tokio::test]
async fn field_option_move_to_where_it_is_pushes_nothing() {
    let (server, _) = options_server().await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(
        &c,
        &["field", "option", "move", DB, "F2", "todo", "--first"],
    )
    .await
    .unwrap();
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_option_rename_keeps_the_id_and_colour_of_the_option() {
    let (server, original) = options_server().await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(
        &c,
        &[
            "field",
            "option",
            "rename",
            DB,
            "Status",
            "o2",
            "In progress",
        ],
    )
    .await
    .unwrap();
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    let options = option_list(&stored(&original));
    assert_eq!(
        options[1],
        json!({"id": "o2", "name": "In progress", "color": "Pink"})
    );
}

#[tokio::test]
async fn field_option_rename_refuses_a_name_another_option_has_and_pushes_nothing() {
    let (server, _) = options_server().await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let err = exec(
        &c,
        &["field", "option", "rename", DB, "Status", "todo", "Done"],
    )
    .await
    .unwrap_err();
    assert!(
        err.to_string().contains("already has an option named"),
        "{err}"
    );
    assert!(err.to_string().contains("o3"), "{err}");
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_option_color_stores_the_name_the_web_app_uses() {
    for (given, stored_as) in [("light-pink", "LightPink"), ("Charcoal", "Charcoal")] {
        let (server, original) = options_server().await;
        let (_, bodies) = mock_web_update(&server).await;
        let c = ctx(&server).await;
        exec(
            &c,
            &["field", "option", "color", DB, "Status", "todo", given],
        )
        .await
        .unwrap();
        apply_pushed(&original, &bodies);
        assert_eq!(option_list(&stored(&original))[0]["color"], stored_as);
    }
}

#[tokio::test]
async fn field_option_color_refuses_an_unknown_colour_and_lists_the_known_ones() {
    let (server, _) = options_server().await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let err = exec(
        &c,
        &["field", "option", "color", DB, "Status", "todo", "teal"],
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("Unknown colour"), "{err}");
    assert!(err.to_string().contains("light-pink"), "{err}");
    assert!(err.to_string().contains("charcoal"), "{err}");
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_option_rm_without_yes_deletes_nothing() {
    let (server, _) = options_server().await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let err = exec(&c, &["field", "option", "rm", DB, "Status", "doing"])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Nothing was deleted"), "{err}");
    assert!(err.to_string().contains("--yes"), "{err}");
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_option_rm_with_yes_deletes_the_options_and_their_board_columns_at_once() {
    let (server, original) = options_server().await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(
        &c,
        &[
            "field", "option", "rm", DB, "Status", "doing", "o3", "--yes",
        ],
    )
    .await
    .unwrap();
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    let database = stored(&original);
    assert_eq!(option_ids(&database), ["o1"]);
    assert_eq!(board_columns(&database), ["F2", "o1"]);
}

#[tokio::test]
async fn field_option_rm_of_an_unknown_option_deletes_nothing() {
    let (server, _) = options_server().await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let err = exec(
        &c,
        &[
            "field", "option", "rm", DB, "Status", "doing", "gone", "--yes",
        ],
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("has no option \"gone\""), "{err}");
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn field_option_list_reads_and_pushes_nothing() {
    let (server, _) = options_server().await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "option", "list", DB, "Status"])
        .await
        .unwrap();
    let err = exec(&c, &["field", "option", "list", DB, "Note"])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not a select"), "{err}");
    assert_eq!(update.calls_async().await, 0);
}

const DASH_ID: &str = "-a1B2c";

fn with_a_dash_field(doc: Doc) -> Doc {
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(database)) = root.get(&txn, "database") else {
            panic!("a database")
        };
        let Some(Out::YMap(fields)) = database.get(&txn, "fields") else {
            panic!("fields")
        };
        put_field(&mut txn, &fields, DASH_ID, "Done", false);
        let Some(Out::YMap(views)) = database.get(&txn, "views") else {
            panic!("views")
        };
        let all: Vec<String> = views.keys(&txn).map(str::to_string).collect();
        for view in all {
            let Some(Out::YMap(view)) = views.get(&txn, &view) else {
                panic!("a view")
            };
            let Some(Out::YArray(orders)) = view.get(&txn, "field_orders") else {
                panic!("orders")
            };
            orders.push_back(&mut txn, plain(json!({"id": DASH_ID})));
        }
    }
    doc
}

fn fields_with_a_dash_field() -> Value {
    let mut fields = fields_body();
    fields.as_array_mut().expect("a list").push(json!(
        {"id": DASH_ID, "name": "Done", "field_type": "RichText", "field_type_id": 0, "type_option": {}, "is_primary": false}
    ));
    fields
}

#[tokio::test]
async fn a_field_id_that_starts_with_a_dash_is_taken_as_the_field() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_with_a_dash_field()).await;
    let original = with_a_dash_field(database_collab());
    mock_collab(&server, &original).await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "rm", DB, DASH_ID, "--yes"])
        .await
        .unwrap();
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    assert_eq!(keys(&stored(&original)["fields"]), ["F1", "F2", "F3"]);
}

#[tokio::test]
async fn db_field_move_takes_a_dash_id_after_before() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_with_a_dash_field()).await;
    let original = with_a_dash_field(with_the_grid_view(database_collab()));
    mock_collab(&server, &original).await;
    let (_, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["field", "move", VIEW, "Count", "--before", DASH_ID])
        .await
        .unwrap();
    apply_pushed(&original, &bodies);
    let views = &stored(&original)["views"];
    assert_eq!(
        ids(&views[VIEW]["field_orders"], "id"),
        ["F1", "F3", "F2", DASH_ID]
    );
}

fn ordered_as(doc: Doc, view: &str, order: &[&str], inline: bool) -> Doc {
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(database)) = root.get(&txn, "database") else {
            panic!("a database")
        };
        let Some(Out::YMap(views)) = database.get(&txn, "views") else {
            panic!("views")
        };
        let view = match views.get(&txn, view) {
            Some(Out::YMap(view)) => view,
            _ => views.insert(&mut txn, view, MapPrelim::default()),
        };
        let orders = view.insert(&mut txn, "field_orders", ArrayPrelim::default());
        for field in order {
            orders.push_back(&mut txn, plain(json!({"id": field})));
        }
        if inline {
            view.insert(&mut txn, "is_inline", true);
        }
    }
    doc
}

fn fields_as_the_server_mixes_them() -> Value {
    let listed = fields_body();
    json!([listed[1], listed[2], listed[0]])
}

fn two_views_and_a_grid() -> Doc {
    let doc = ordered_as(database_collab(), "V1", &["F3", "F2"], true);
    let doc = ordered_as(doc, "V2", &["F2", "F1", "F3"], false);
    ordered_as(doc, VIEW, &["F3", "F1", "F2"], false)
}

async fn fields_to_print(json: bool, arg: &str) {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_as_the_server_mixes_them()).await;
    mock_collab(&server, &two_views_and_a_grid()).await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    let c = Ctx::for_test(client, json, Some(WS.into()));
    exec(&c, &["fields", arg]).await.unwrap();
}

fn listed_ids(printed: &printed::Printed) -> Vec<String> {
    let start = printed.stdout.find('[').expect("a JSON list");
    let end = printed.stdout.rfind(']').expect("a JSON list");
    let list: Value = serde_json::from_str(&printed.stdout[start..=end]).expect("json");
    ids(&list, "id")
}

fn ids_in_table(printed: &printed::Printed) -> Vec<String> {
    printed
        .stdout
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|first| ["F1", "F2", "F3"].contains(first))
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn db_fields_lists_the_fields_in_the_order_of_the_view_primary_first() {
    if let Some(json) = printed::json_wanted() {
        fields_to_print(json, DB).await;
        return;
    }
    let name = "db_fields_lists_the_fields_in_the_order_of_the_view_primary_first";
    assert_eq!(
        listed_ids(&printed::run_again(name, true)),
        ["F1", "F3", "F2"]
    );
    assert_eq!(
        ids_in_table(&printed::run_again(name, false)),
        ["F1", "F3", "F2"]
    );
}

#[tokio::test]
async fn db_fields_of_a_database_whose_views_cannot_be_read_lists_the_fields_as_the_server_sends_them(
) {
    if printed::json_wanted().is_some() {
        let server = MockServer::start_async().await;
        mock_database(&server, fields_as_the_server_mixes_them()).await;
        exec(&ctx(&server).await, &["fields", DB]).await.unwrap();
        return;
    }
    let name =
        "db_fields_of_a_database_whose_views_cannot_be_read_lists_the_fields_as_the_server_sends_them";
    assert_eq!(
        listed_ids(&printed::run_again(name, true)),
        ["F2", "F3", "F1"]
    );
}

fn two_fields_of_one_name() -> Value {
    let mut listed = fields_as_the_server_mixes_them();
    listed[1]["name"] = json!("Count");
    listed
}

#[tokio::test]
async fn db_fields_lists_two_fields_of_one_name_as_the_server_sends_them_when_the_views_cannot_be_read(
) {
    if printed::json_wanted().is_some() {
        let server = MockServer::start_async().await;
        mock_database(&server, two_fields_of_one_name()).await;
        exec(&ctx(&server).await, &["fields", DB]).await.unwrap();
        return;
    }
    let name =
        "db_fields_lists_two_fields_of_one_name_as_the_server_sends_them_when_the_views_cannot_be_read";
    assert_eq!(
        listed_ids(&printed::run_again(name, true)),
        ["F2", "F3", "F1"]
    );
}

#[tokio::test]
async fn a_row_is_not_added_under_a_name_two_fields_share_when_the_views_cannot_be_read() {
    let server = MockServer::start_async().await;
    mock_database(&server, two_fields_of_one_name()).await;
    let c = ctx(&server).await;
    let err = exec(&c, &["row", "add", DB, "--cell", "Count=1"])
        .await
        .expect_err("refused");
    assert!(err.to_string().ends_with("Nothing was written."), "{err}");
}

#[tokio::test]
async fn db_fields_of_a_view_path_follows_that_views_order() {
    if let Some(json) = printed::json_wanted() {
        fields_to_print(json, VIEW).await;
        return;
    }
    let name = "db_fields_of_a_view_path_follows_that_views_order";
    assert_eq!(
        listed_ids(&printed::run_again(name, true)),
        ["F3", "F1", "F2"]
    );
}

#[tokio::test]
async fn field_set_lists_the_fields_in_the_order_of_the_view_when_no_field_has_the_name() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_as_the_server_mixes_them()).await;
    mock_collab(&server, &two_views_and_a_grid()).await;
    let c = ctx(&server).await;
    for (database, listed) in [
        (DB, "\"Name\", \"Note\", \"Count\""),
        (VIEW, "\"Note\", \"Name\", \"Count\""),
    ] {
        for setting in [
            &["--date-format", "friendly"][..],
            &["--two-way"],
            &["--one-way"],
        ] {
            let args = [&["field", "set", database, "Nope"], setting].concat();
            let err = exec(&c, &args).await.expect_err("refused").to_string();
            assert!(
                err.contains(&format!("No field \"Nope\" (fields: {listed}).")),
                "{args:?}: {err}"
            );
        }
    }
}

#[tokio::test]
async fn every_field_command_lists_the_fields_in_the_order_of_the_view_when_no_field_has_the_name()
{
    let server = MockServer::start_async().await;
    mock_database(&server, fields_as_the_server_mixes_them()).await;
    mock_collab(&server, &two_views_and_a_grid()).await;
    let c = ctx(&server).await;
    for (database, listed) in [
        (DB, "\"Name\", \"Note\", \"Count\""),
        (VIEW, "\"Note\", \"Name\", \"Count\""),
    ] {
        for (command, rest) in [
            ("rename", &["Other"][..]),
            ("rm", &["--yes"]),
            ("type", &["number"]),
            ("hide", &[]),
            ("show", &[]),
            ("move", &["--before", "Name"]),
            ("width", &["200"]),
            ("wrap", &["on"]),
            ("clear", &["--yes"]),
            ("duplicate", &[]),
            ("option", &[]),
        ] {
            let of_one_view = ["move", "width", "wrap"].contains(&command);
            if of_one_view && database == DB {
                continue;
            }
            let args = match command {
                "option" => vec!["field", command, "list", database, "Nope"],
                _ => [&["field", command, database, "Nope"], rest].concat(),
            };
            let err = exec(&c, &args).await.expect_err("refused").to_string();
            assert!(
                err.contains(&format!("No field \"Nope\" (fields: {listed}).")),
                "{args:?}: {err}"
            );
        }
    }
}

#[tokio::test]
async fn a_sort_a_filter_and_a_grouping_list_the_fields_in_the_order_of_the_view() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_as_the_server_mixes_them()).await;
    mock_collab(&server, &two_views_and_a_grid()).await;
    let c = ctx(&server).await;
    for args in [
        &["sort", "add", VIEW, "Nope"][..],
        &["filter", "add", VIEW, "Nope is 1"],
        &["view", "group", VIEW, "--by", "Nope"],
    ] {
        let err = exec(&c, args).await.expect_err("refused").to_string();
        assert!(
            err.contains("(fields: \"Note\", \"Name\", \"Count\")"),
            "{args:?}: {err}"
        );
    }
}

fn with_field_types(doc: Doc, types: &[(&str, i64)]) -> Doc {
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(database)) = root.get(&txn, "database") else {
            panic!("a database")
        };
        let Some(Out::YMap(fields)) = database.get(&txn, "fields") else {
            panic!("fields")
        };
        for (field, ty) in types {
            let Some(Out::YMap(field)) = fields.get(&txn, field) else {
                panic!("a field")
            };
            field.insert(&mut txn, "ty", In::from(Any::from(*ty)));
        }
    }
    doc
}

async fn hidden_after(by: &str, hide: &str) -> Result<Vec<String>, String> {
    let server = MockServer::start_async().await;
    let original = with_field_types(two_views_and_a_grid(), &[("F1", 0), ("F2", 1), ("F3", 0)]);
    mock_database(&server, fields_body()).await;
    mock_collab(&server, &original).await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let args = ["view", "group", VIEW, "--by", by, "--hide", hide];
    if let Err(refused) = exec(&c, &args).await {
        assert_eq!(update.calls_async().await, 0);
        return Err(refused.to_string());
    }
    apply_pushed(&original, &bodies);
    let setting = &stored(&original)["views"][VIEW]["groups"][0];
    let hidden = setting["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .filter(|group| group["visible"] == json!(false))
        .map(|group| group["id"].as_str().unwrap_or_default().to_string())
        .collect();
    Ok(hidden)
}

#[tokio::test]
async fn a_number_range_is_found_with_a_plain_hyphen() {
    for name in ["10-20", "10-<20", "10 - 20", "10\u{2013}<20"] {
        assert_eq!(
            hidden_after("Count", name).await.expect(name),
            ["number_interval_10_20"],
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_number_range_that_the_view_does_not_have_is_refused() {
    for name in ["Nmber 5", "10-21", "Maybe"] {
        let err = hidden_after("Count", name).await.expect_err(name);
        assert!(err.contains("This view has no group"), "{err}");
        assert!(err.contains(name), "{err}");
    }
}

#[tokio::test]
async fn a_text_may_be_hidden_before_a_row_has_it() {
    assert_eq!(hidden_after("Note", "Later").await.unwrap(), ["Later"]);
}
