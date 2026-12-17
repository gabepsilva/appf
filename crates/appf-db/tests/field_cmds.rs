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
