use std::future::Future;

use crate::collab_database::*;
use crate::printed;
use appf_core::{AppFlowyClient, Ctx};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::{Any, Array, ArrayPrelim, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact};

const CHEAP: &str = "a0000010-0000-4000-8000-000000000010";
const DEAR: &str = "a0000011-0000-4000-8000-000000000011";
const FORM: &str = "a0000012-0000-4000-8000-000000000012";

fn number(value: i64) -> In {
    In::from(Any::from(value))
}

fn fields() -> Value {
    let state =
        json!({"disable_color": false, "options": [{"id": "o1", "name": "new", "color": "Pink"}]});
    json!([
        {"id": "F1", "name": "Name", "field_type_id": 0, "type_option": {}, "is_primary": true},
        {"id": "F2", "name": "Price", "field_type_id": 1, "type_option": {"format": 1}, "is_primary": false},
        {"id": "F3", "name": "Twice", "field_type_id": 19,
         "type_option": {"expression": "prop(\"F2\") * 2", "format": 1}, "is_primary": false},
        {"id": "F4", "name": "State", "field_type_id": 3,
         "type_option": {"content": state.to_string()}, "is_primary": false},
        {"id": "F5", "name": "Loop", "field_type_id": 19,
         "type_option": {"expression": "prop(\"F5\")"}, "is_primary": false}
    ])
}

fn database() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let database = root.insert(&mut txn, "database", MapPrelim::default());
        let stored = database.insert(&mut txn, "fields", MapPrelim::default());
        for field in fields().as_array().expect("a list") {
            let text = |key: &str| field[key].as_str().expect(key).to_string();
            let id = text("id");
            let field_type = field["field_type_id"].as_i64().expect("a type");
            put_field(
                &mut txn,
                &stored,
                &id,
                &text("name"),
                field["is_primary"] == true,
            );
            let map = stored.get(&txn, &id).expect("the field");
            let map = map.cast::<yrs::MapRef>().expect("a map");
            map.insert(&mut txn, "ty", number(field_type));
            let options = map.insert(&mut txn, "type_option", MapPrelim::default());
            let option = options.insert(&mut txn, field_type.to_string(), MapPrelim::default());
            for (key, value) in field["type_option"].as_object().expect("a map") {
                option.insert(&mut txn, key.as_str(), plain(value.clone()));
            }
        }
        let views = database.insert(&mut txn, "views", MapPrelim::default());
        for (id, layout) in [(VIEW, 0), (FORM, 7)] {
            let view = views.insert(&mut txn, id, MapPrelim::default());
            view.insert(&mut txn, "name", "Grid");
            view.insert(&mut txn, "layout", number(layout));
            let orders = view.insert(&mut txn, "field_orders", ArrayPrelim::default());
            for field in ["F1", "F2", "F3", "F4", "F5"] {
                orders.push_back(&mut txn, plain(json!({"id": field})));
            }
            if id == FORM {
                let hidden = json!({"F2": {"visibility": 2}, "F5": {"visibility": 2}});
                view.insert(&mut txn, "field_settings", plain(hidden));
            }
            let rows = view.insert(&mut txn, "row_orders", ArrayPrelim::default());
            for row in [CHEAP, DEAR] {
                rows.push_back(&mut txn, plain(json!({"id": row, "height": 60})));
            }
        }
    }
    doc
}

fn encoded_row(id: &str, name: &str, price: &str) -> Value {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let row = root.insert(&mut txn, "data", MapPrelim::default());
        row.insert(&mut txn, "id", id);
        row.insert(&mut txn, "database_id", DB);
        let cells = row.insert(&mut txn, "cells", MapPrelim::default());
        for (field, field_type, data) in [("F1", 0, name), ("F2", 1, price), ("F4", 0, "new")] {
            let cell = cells.insert(&mut txn, field, MapPrelim::default());
            cell.insert(&mut txn, "data", data);
            cell.insert(&mut txn, "field_type", number(field_type));
        }
    }
    let state = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    let mut bytes = 0u64.to_le_bytes().to_vec();
    bytes.extend((state.len() as u64).to_le_bytes());
    bytes.extend(state);
    bytes.extend([0, 0, 0, 0]);
    json!({"Success": {"encode_collab_v1": bytes}})
}

async fn mock_rows(server: &MockServer) -> Doc {
    let doc = database();
    mock_collab(server, &doc).await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database"));
            then.status(200).json_body(ok(json!([{"id": DB, "views": [
                {"view_id": VIEW, "name": "Grid", "layout": 1},
                {"view_id": FORM, "name": "Form", "layout": 7}
            ]}])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/fields"));
            then.status(200).json_body(ok(fields()));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"));
            then.status(200)
                .json_body(ok(json!([{"id": CHEAP}, {"id": DEAR}])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/collab_list"));
            then.status(200).json_body(ok(json!({
                CHEAP: encoded_row(CHEAP, "Cheap", "1.25"),
                DEAR: encoded_row(DEAR, "Dear", "900"),
            })));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/user/profile");
            then.status(200).json_body(ok(json!({"metadata": {}})));
        })
        .await;
    let detail = |id: &str, name: &str, price: &str| json!({"id": id, "cells": {"Name": name, "Price": price, "Twice": "", "State": null, "Loop": ""}});
    for (ids, rows) in [
        (CHEAP.to_string(), json!([detail(CHEAP, "Cheap", "$1.25")])),
        (DEAR.to_string(), json!([detail(DEAR, "Dear", "$900.00")])),
        (
            format!("{DEAR},{CHEAP}"),
            json!([
                detail(CHEAP, "Cheap", "$1.25"),
                detail(DEAR, "Dear", "$900.00")
            ]),
        ),
    ] {
        server
            .mock_async(move |when, then| {
                when.method(GET)
                    .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"))
                    .query_param("ids", ids);
                then.status(200).json_body(ok(rows));
            })
            .await;
    }
    doc
}

async fn printing(server: &MockServer, json: bool) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, json, Some(WS.into()))
}

async fn print(json: bool, args: &[&str]) {
    let server = MockServer::start_async().await;
    mock_rows(&server).await;
    exec(&printing(&server, json).await, args)
        .await
        .expect("printed");
}

async fn refused(args: &[&str]) -> String {
    let server = MockServer::start_async().await;
    mock_rows(&server).await;
    let err = exec(&ctx(&server).await, args).await;
    err.expect_err("refused").to_string()
}

async fn printed_by(
    test: &str,
    show: impl Fn(bool) -> std::pin::Pin<Box<dyn Future<Output = ()>>>,
    check: impl Fn(printed::Printed, printed::Printed),
) {
    if let Some(json) = printed::json_wanted() {
        show(json).await;
        return;
    }
    let name = &format!("worked_out::{test}");
    check(
        printed::run_again(name, false),
        printed::run_again(name, true),
    );
}

#[tokio::test]
async fn rows_show_formulas_converted_cells_and_faults() {
    printed_by(
        "rows_show_formulas_converted_cells_and_faults",
        |json| Box::pin(print(json, &["rows", DB, "--filter", "Twice > 100"])),
        |text, json| {
            assert!(text.stdout.contains("1 row(s)"), "{}", text.stdout);
            assert!(text.stdout.contains("$1,800"), "{}", text.stdout);
            assert!(text.stdout.contains("error: "), "{}", text.stdout);
            let row = json.json();
            assert_eq!(row["id"], DEAR);
            assert_eq!(row["cells"]["Twice"], "$1,800");
            assert_eq!(row["cells"]["State"], "new");
            let fault = row["cell_errors"]["Loop"].as_str().expect("a fault");
            assert!(fault.contains("its own value"), "{fault}");
        },
    )
    .await;
}

#[tokio::test]
async fn rows_come_in_the_order_of_the_sort() {
    printed_by(
        "rows_come_in_the_order_of_the_sort",
        |json| Box::pin(print(json, &["rows", DB, "--sort", "Price desc"])),
        |text, _| {
            let place = |name: &str| text.stdout.find(name).expect(name);
            assert!(place("Dear") < place("Cheap"), "{}", text.stdout);
        },
    )
    .await;
}

#[tokio::test]
async fn a_view_shows_no_hidden_field() {
    printed_by(
        "a_view_shows_no_hidden_field",
        |json| Box::pin(print(json, &["rows", FORM, "--as-view", "--limit", "1"])),
        |text, json| {
            assert!(!text.stdout.contains("Price"), "{}", text.stdout);
            let row = json.json();
            assert_eq!(row["cells"]["Twice"], "$2.5");
            assert!(row["cells"].get("Price").is_none(), "{row}");
            assert!(row.get("cell_errors").is_none(), "{row}");
        },
    )
    .await;
}

#[tokio::test]
async fn one_row_shows_its_formula() {
    printed_by(
        "one_row_shows_its_formula",
        |json| Box::pin(print(json, &["row", "get", DB, CHEAP])),
        |text, json| {
            assert!(text.stdout.contains("$2.5"), "{}", text.stdout);
            assert_eq!(json.json()["cells"]["Twice"], "$2.5");
        },
    )
    .await;
}

#[tokio::test]
async fn one_row_lists_its_fields_in_the_order_of_the_view() {
    printed_by(
        "one_row_lists_its_fields_in_the_order_of_the_view",
        |json| Box::pin(print(json, &["row", "get", DB, CHEAP])),
        |text, _| {
            let names: Vec<&str> = text
                .stdout
                .lines()
                .skip_while(|line| !line.starts_with("FIELD"))
                .skip(1)
                .filter_map(|line| line.split_whitespace().next())
                .take(5)
                .collect();
            assert_eq!(
                names,
                ["Name", "Price", "Twice", "State", "Loop"],
                "{}",
                text.stdout
            );
        },
    )
    .await;
}

#[tokio::test]
async fn a_currency_number_cell_reads_as_the_web_app_writes_it_without_trailing_zeros() {
    printed_by(
        "a_currency_number_cell_reads_as_the_web_app_writes_it_without_trailing_zeros",
        |json| Box::pin(print(json, &["rows", DB, "--filter", "Price > 100"])),
        |text, json| {
            assert!(text.stdout.contains("$900 "), "{}", text.stdout);
            assert!(!text.stdout.contains("$900.00"), "{}", text.stdout);
            assert_eq!(json.json()["cells"]["Price"], "$900");
        },
    )
    .await;
}

#[tokio::test]
async fn a_number_cell_and_a_formula_of_the_same_format_read_alike_in_json() {
    printed_by(
        "a_number_cell_and_a_formula_of_the_same_format_read_alike_in_json",
        |json| Box::pin(print(json, &["row", "get", DB, DEAR])),
        |text, json| {
            assert!(text.stdout.contains("$900"), "{}", text.stdout);
            assert!(!text.stdout.contains("$900.00"), "{}", text.stdout);
            let cells = json.json()["cells"].clone();
            assert_eq!(
                (&cells["Price"], &cells["Twice"]),
                (&json!("$900"), &json!("$1,800"))
            );
        },
    )
    .await;
}

#[tokio::test]
async fn fields_show_a_formula_with_the_names_of_its_fields() {
    printed_by(
        "fields_show_a_formula_with_the_names_of_its_fields",
        |json| Box::pin(print(json, &["fields", DB])),
        |text, _| {
            let formula = "prop(\"Price\") * 2 (usd)";
            assert!(text.stdout.contains(formula), "{}", text.stdout);
        },
    )
    .await;
}

#[tokio::test]
async fn a_filter_and_a_sort_are_saved_in_the_view() {
    let server = MockServer::start_async().await;
    let doc = mock_rows(&server).await;
    let (_, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let view = |doc: &Doc| stored(doc)["views"][VIEW].clone();

    exec(&c, &["filter", "add", VIEW, "Twice > 5"])
        .await
        .expect("added");
    apply_pushed(&doc, &bodies);
    let filter = view(&doc)["filters"][0].clone();
    assert_eq!(filter["field_id"], "F3");
    assert_eq!(
        (&filter["condition"], &filter["content"]),
        (&json!(2), &json!("5"))
    );
    assert_eq!(
        (&filter["ty"], &filter["rollup_target_type"]),
        (&json!(19), &json!(1))
    );

    exec(&c, &["sort", "add", VIEW, "Price desc"])
        .await
        .expect("added");
    apply_pushed(&doc, &bodies);
    assert_eq!(view(&doc)["sorts"][0]["field_id"], "F2");
    assert_eq!(view(&doc)["sorts"][0]["condition"], 1);
}

#[tokio::test]
async fn a_question_is_made_required_in_the_form_only() {
    let server = MockServer::start_async().await;
    let doc = mock_rows(&server).await;
    let (_, bodies) = mock_web_update(&server).await;
    exec(&ctx(&server).await, &["form", "require", FORM, "Price"])
        .await
        .expect("required");
    apply_pushed(&doc, &bodies);
    let views = stored(&doc)["views"].clone();
    assert_eq!(views[FORM]["form_field_settings"]["F2"]["required"], true);
    assert!(views[VIEW].get("form_field_settings").is_none());
    let grid = refused(&["form", "require", VIEW, "Price"]).await;
    assert!(grid.contains("is not a form"), "{grid}");
}

#[tokio::test]
async fn what_a_view_or_a_field_cannot_hold_is_refused() {
    for (args, part) in [
        (
            &["filter", "add", VIEW, "State is old"][..],
            "no option \"old\"",
        ),
        (&["filter", "rm", VIEW, "nope"], "has no filter"),
        (&["sort", "rm", VIEW, "Price"], "is not sorted by"),
        (&["field", "type", DB, "Name", "number"], "primary field"),
        (&["field", "hide", VIEW, "Name"], "always shows"),
        (
            &["field", "set", DB, "Twice", "--formula", "prop(\"Twice\")"],
            "its own value",
        ),
        (
            &["field", "set", DB, "Price", "--formula", "1"],
            "--formula",
        ),
        (&["rows", DB, "--filter", "Price contains 1"], "Use one of"),
        (&["rows", DB, "--sort", "Colour"], "fields: \"Name\""),
    ] {
        let told = refused(args).await;
        assert!(told.contains(part), "{args:?}: {told}");
    }
}

#[tokio::test]
async fn a_changed_formula_is_stored_by_field_id() {
    let server = MockServer::start_async().await;
    let doc = mock_rows(&server).await;
    let (_, bodies) = mock_web_update(&server).await;
    let args = [
        "field",
        "set",
        DB,
        "Twice",
        "--formula",
        "prop(\"Price\") * 3",
    ];
    exec(&ctx(&server).await, &args).await.expect("changed");
    apply_pushed(&doc, &bodies);
    let option = stored(&doc)["fields"]["F3"]["type_option"]["19"].clone();
    assert_eq!(option["expression"], "prop(\"F2\") * 3");
    assert_eq!(option["format"], 1);
}
