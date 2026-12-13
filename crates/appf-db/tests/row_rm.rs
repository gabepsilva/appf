mod collab_database;
mod printed;

use appf_core::{AppFlowyClient, Ctx};
use httpmock::prelude::*;
use serde_json::json;

use collab_database::*;

async fn mock_rows(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"));
            then.status(200).json_body(ok(json!([
                {"id": "R1", "cells": {"Name": "first", "Count": 1}},
                {"id": "R2", "cells": {"Name": "second", "Count": 2}}
            ])));
        })
        .await;
}

#[tokio::test]
async fn row_rm_without_yes_fails_and_pushes_nothing() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_rows(&server).await;
    mock_collab(&server, &database_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let err = exec(&c, &["row", "rm", DB, "R1", "R2"])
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
    let original = database_collab();
    mock_collab(&server, &original).await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["row", "rm", DB, "R2", "--yes"]).await.unwrap();
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    let database = stored(&original);
    for view in ["V1", "V2"] {
        let view = &database["views"][view];
        assert_eq!(
            view["row_orders"],
            json!([{"id": "R1", "height": 30}, {"id": "R2", "height": 30, "is_deleted": true}])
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
    mock_collab(&server, &database_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let with = exec(&c, &["row", "rm", DB, "R1", "R9", "--yes"])
        .await
        .expect_err("refused");
    assert!(with.to_string().contains("Row R9 was not found"), "{with}");
    let without = exec(&c, &["row", "rm", DB, "R9"])
        .await
        .expect_err("refused");
    assert!(
        without.to_string().contains("Row R9 was not found"),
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
                {"id": "R1", "cells": {
                    "Name": "first", "Count": 1, "Done": false, "Ok": true, "Note": "false",
                    "Empty": {"options": [], "selected_option_ids": []}
                }},
                {"id": "R2", "cells": {
                    "Name": "second", "Count": 2, "Done": false, "Ok": "No",
                    "Steps": {"options": [{"id": "1", "name": "a", "color": "Purple"}], "selected_option_ids": ["1"]}
                }}
            ])));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    let c = Ctx::for_test(client, json, Some(WS.into()));
    exec(&c, &["row", "rm", DB, "R1", "R2"])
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
    assert_eq!(line("R1"), "R1 first Ok: true; Count: 1; Note: false");
    assert_eq!(
        printed::run_again(name, true).json()["would_delete"][1],
        json!({"row_id": "R2", "primary_cell": "second", "other_cells": "Steps: [x] a; Count: 2"})
    );
}
