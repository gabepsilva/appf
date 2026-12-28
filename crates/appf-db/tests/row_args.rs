mod collab_database;
mod printed;

use appf_core::{AppFlowyClient, Ctx};
use httpmock::prelude::*;
use serde_json::{json, Value};

use collab_database::*;

const R1: &str = "a0000011-0000-4000-8000-000000000011";
const R2: &str = "a0000012-0000-4000-8000-000000000012";
const R9: &str = "a0000019-0000-4000-8000-000000000019";

fn grid() -> yrs::Doc {
    database_collab_of_rows([R1, R2])
}

async fn mock_rows(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"));
            then.status(200).json_body(ok(json!([
                {"id": R1, "cells": {"Name": "first", "Count": 1}},
                {"id": R2, "cells": {"Name": "second", "Count": 2}}
            ])));
        })
        .await;
}

#[tokio::test]
async fn row_rm_without_yes_fails_and_pushes_nothing() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_rows(&server).await;
    mock_collab(&server, &grid()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let err = exec(&c, &["row", "rm", DB, R1, R2])
        .await
        .expect_err("refused");
    assert!(err.to_string().contains("Nothing was deleted"), "{err}");
    assert!(err.to_string().contains("--yes"), "{err}");
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn row_rm_with_yes_marks_the_row_deleted_in_every_view() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_rows(&server).await;
    let original = grid();
    mock_collab(&server, &original).await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["row", "rm", DB, R2, "--yes"]).await.unwrap();
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    let database = stored(&original);
    for view in ["V1", "V2"] {
        let view = &database["views"][view];
        assert_eq!(
            view["row_orders"],
            json!([{"id": R1, "height": 30}, {"id": R2, "height": 30, "is_deleted": true}])
        );
        assert_eq!(ids(&view["field_orders"], "id"), ["F1", "F2", "F3"]);
        assert_eq!(keys(&view["field_settings"]), ["F1", "F2", "F3"]);
    }
    assert_eq!(keys(&database["fields"]), ["F1", "F2", "F3"]);
}

#[tokio::test]
async fn row_rm_of_a_row_the_database_does_not_have_fails_with_and_without_yes() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_rows(&server).await;
    mock_collab(&server, &grid()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let with = exec(&c, &["row", "rm", DB, R1, R9, "--yes"])
        .await
        .expect_err("refused");
    assert!(
        with.to_string()
            .contains(&format!("Row {R9} was not found")),
        "{with}"
    );
    let without = exec(&c, &["row", "rm", DB, R9]).await.expect_err("refused");
    assert!(
        without
            .to_string()
            .contains(&format!("Row {R9} was not found")),
        "{without}"
    );
    assert_eq!(update.calls_async().await, 0);
}

async fn refused_rm_to_print(json: bool) {
    let server = MockServer::start_async().await;
    let mut fields = fields_body();
    fields.as_array_mut().expect("fields").splice(
        1..1,
        [
            json!({"id": "F4", "name": "Done", "field_type": "Checkbox", "field_type_id": 5, "type_option": {}}),
            json!({"id": "F5", "name": "Ok", "field_type": "Checkbox", "field_type_id": 5, "type_option": {}}),
            json!({"id": "F6", "name": "Empty", "field_type": "Checklist", "field_type_id": 7, "type_option": {}}),
            json!({"id": "F7", "name": "Steps", "field_type": "Checklist", "field_type_id": 7, "type_option": {}}),
        ],
    );
    mock_database(&server, fields).await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/database/{DB}/row/detail"));
            then.status(200).json_body(ok(json!([
                {"id": R1, "cells": {
                    "Name": "first", "Count": 1, "Done": false, "Ok": true, "Note": "false",
                    "Empty": {"options": [], "selected_option_ids": []}
                }},
                {"id": R2, "cells": {
                    "Name": "second", "Count": 2, "Done": false, "Ok": "No",
                    "Steps": {"options": [{"id": "1", "name": "a", "color": "Purple"}], "selected_option_ids": ["1"]}
                }}
            ])));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    let c = Ctx::for_test(client, json, Some(WS.into()));
    exec(&c, &["row", "rm", DB, R1, R2])
        .await
        .expect_err("refused");
}

#[tokio::test]
async fn row_rm_without_yes_shows_the_primary_cell_and_other_filled_cells() {
    if let Some(json) = printed::json_wanted() {
        refused_rm_to_print(json).await;
        return;
    }
    let name = "row_rm_without_yes_shows_the_primary_cell_and_other_filled_cells";
    let printed::Printed {
        stdout: text,
        stderr,
    } = printed::run_again(name, false);
    assert!(!stderr.contains("note:"), "{stderr}");
    let line = |start: &str| {
        let line = text
            .lines()
            .find(|line| line.starts_with(start))
            .expect("a line");
        line.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    assert_eq!(line("ROW"), "ROW Name OTHER CELLS");
    assert_eq!(
        line(R1),
        format!("{R1} first Ok: true; Count: 1; Note: false")
    );
    assert_eq!(
        printed::run_again(name, true).json()["would_delete"][1],
        json!({"row_id": R2, "primary_cell": "second", "other_cells": "Steps: [x] a; Count: 2"})
    );
}

const ROW: &str = "a0000007-0000-4000-8000-000000000007";

fn fields_as_the_server_sends_them() -> Value {
    let mut fields = fields_body();
    fields.as_array_mut().expect("fields").rotate_left(2);
    fields
}

async fn mock_grid(server: &MockServer) {
    mock_database(server, fields_as_the_server_sends_them()).await;
    mock_collab(server, &database_collab()).await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"));
            then.status(200)
                .json_body(ok(json!([{"id": ROW, "cells": {"Name": "x"}}])));
        })
        .await;
}

#[tokio::test]
async fn an_unknown_field_of_a_cell_lists_the_fields_in_the_order_of_the_view() {
    let server = MockServer::start_async().await;
    mock_grid(&server).await;
    let c = ctx(&server).await;
    for args in [
        &["row", "add", DB, "--cell", "Nope=1"][..],
        &["row", "set", DB, ROW, "--cell", "Nope=1"],
        &["row", "upsert", DB, "--key", "k1", "--cell", "Nope=1"],
        &["field", "option", "add", DB, "Nope", "red"],
    ] {
        let err = exec(&c, args).await.expect_err("refused").to_string();
        assert!(
            err.contains("No field \"Nope\" (fields: \"Name\", \"Count\", \"Note\")."),
            "{args:?}: {err}"
        );
    }
}

#[tokio::test]
async fn a_row_given_by_its_title_is_refused_in_the_words_of_appf_and_nothing_is_asked_of_the_server(
) {
    let server = MockServer::start_async().await;
    let any = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(200)
                .json_body(json!({"code": 1018, "message": "invalid character"}));
        })
        .await;
    let c = ctx(&server).await;
    for args in [
        &["row", "get", "Notes/Grid", "First"][..],
        &["row", "set", "Notes/Grid", "First", "--cell", "Name=x"],
        &["row", "rm", "Notes/Grid", ROW, "First", "--yes"],
        &["row", "duplicate", "Notes/Grid", "First"],
        &["row", "icon", "Notes/Grid", "First", "🚀"],
        &["row", "favorite", "Notes/Grid", "First"],
        &["row", "comment", "list", "Notes/Grid", "First"],
        &["row", "comment", "add", "Notes/Grid", "First", "x"],
        &["row", "comment", "reply", "Notes/Grid", "First", ROW, "x"],
        &["row", "comment", "delete", "Notes/Grid", "First", ROW],
        &[
            "row",
            "add",
            "Notes/Grid",
            "--cell",
            "Name=x",
            "--before",
            "First",
        ],
        &[
            "row",
            "add",
            "Notes/Grid",
            "--cell",
            "Name=x",
            "--after",
            "First",
        ],
    ] {
        let err = exec(&c, args).await.expect_err("refused").to_string();
        assert!(
            err.contains("'First' is not a row id. A row is named by its id, not by its title"),
            "{args:?}: {err}"
        );
        assert!(
            err.contains("`appf db rows Notes/Grid` lists the ids"),
            "{args:?}: {err}"
        );
    }
    assert_eq!(any.calls_async().await, 0);
}
