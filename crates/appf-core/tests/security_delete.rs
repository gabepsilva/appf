use appf_core::collab::{decode_document, MAX_SHARED_TYPES};
use appf_core::collab_edit::{
    current_cell_data, fetch_collab_doc, mutate_row_cells, set_collab_row_deleted, CellField,
    StagedCell, FIELD_TYPE_DATE_TIME, FIELD_TYPE_RICH_TEXT,
};
use appf_core::{AppFlowyClient, Error};
use httpmock::prelude::*;
use serde_json::{json, Map as JsonMap, Value};
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Options, Out, ReadTxn,
    StateVector, Transact, TransactionMut,
};

const WS: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
const OBJECT: &str = "11111111-2222-4333-8444-555555555555";
const DEPTH: usize = 50_000;
const NESTED: &str = "holds a nested value where a plain one belongs";
const UNCHANGED: &str = "no changes were written";
const BUILDER_STACK_BYTES: usize = 4 * 1024 * 1024 * 1024;

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

fn state_vector(doc: &Doc) -> StateVector {
    doc.transact().state_vector()
}

fn nest_arrays(txn: &mut TransactionMut, top: ArrayRef, depth: usize) {
    let mut array = top;
    for _ in 0..depth {
        array = array.push_back(txn, ArrayPrelim::default());
    }
}

fn nest_maps(txn: &mut TransactionMut, top: MapRef, depth: usize) {
    let mut map = top;
    for _ in 0..depth {
        map = map.insert(txn, "k", MapPrelim::default());
    }
}

fn put_deep_map(txn: &mut TransactionMut, map: &MapRef, key: &str) {
    let top = map.insert(txn, key, MapPrelim::default());
    nest_maps(txn, top, DEPTH);
}

fn put_deep_array(txn: &mut TransactionMut, map: &MapRef, key: &str) {
    let top = map.insert(txn, key, ArrayPrelim::default());
    nest_arrays(txn, top, DEPTH);
}

fn map_at(map: &MapRef, txn: &impl ReadTxn, key: &str) -> MapRef {
    match map.get(txn, key) {
        Some(Out::YMap(found)) => found,
        other => panic!("no map {key}: {other:?}"),
    }
}

fn entry_kind(out: Out) -> String {
    match out {
        Out::Any(Any::String(text)) => text.to_string(),
        Out::Any(any) => format!("any {any}"),
        Out::YArray(_) => "<array>".into(),
        Out::YMap(_) => "<map>".into(),
        _ => "<other>".into(),
    }
}

fn text_field() -> CellField {
    CellField {
        id: "T".into(),
        name: "Description".into(),
        field_type: FIELD_TYPE_RICH_TEXT,
        content: json!({}),
    }
}

fn date_field() -> CellField {
    CellField {
        id: "T".into(),
        name: "Due".into(),
        field_type: FIELD_TYPE_DATE_TIME,
        content: json!({}),
    }
}

fn staged(field: CellField, data: &str) -> Vec<StagedCell> {
    let mut entries = JsonMap::new();
    entries.insert("data".into(), json!(data));
    vec![StagedCell { field, entries }]
}

struct Row {
    row: MapRef,
    cell: MapRef,
}

fn row_doc(spoil: impl FnOnce(&Row, &mut TransactionMut)) -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let row = root.insert(&mut txn, "data", MapPrelim::default());
        row.insert(&mut txn, "id", "R");
        row.insert(&mut txn, "database_id", "DB");
        row.insert(&mut txn, "last_modified", "100");
        let cells = row.insert(&mut txn, "cells", MapPrelim::default());
        let cell = cells.insert(&mut txn, "T", MapPrelim::default());
        cell.insert(&mut txn, "data", "old");
        cell.insert(&mut txn, "field_type", In::from(Any::from(0i64)));
        cell.insert(&mut txn, "last_modified", "100");
        spoil(&Row { row, cell }, &mut txn);
    }
    doc
}

fn row_value(doc: &Doc, path: &[&str], key: &str) -> String {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let mut map = map_at(&root, &txn, "data");
    for step in path {
        map = map_at(&map, &txn, step);
    }
    map.get(&txn, key).map(entry_kind).unwrap_or_default()
}

fn refused_without_a_write(doc: &Doc, field: CellField) {
    let before = state_vector(doc);
    let err = mutate_row_cells(doc, "DB", &staged(field, "new"), "R").expect_err("refused");
    let message = err.to_string();
    assert!(matches!(err, Error::Validation(_)), "{message}");
    assert!(message.contains(NESTED), "{message}");
    assert!(
        message.contains("Make this change in the AppFlowy app."),
        "{message}"
    );
    assert!(message.contains(UNCHANGED), "{message}");
    assert_eq!(state_vector(doc), before);
}

#[test]
fn cell_update_refuses_a_cell_whose_data_is_a_map_nested_50_000_deep_and_writes_nothing() {
    let doc = row_doc(|row, txn| put_deep_map(txn, &row.cell, "data"));
    refused_without_a_write(&doc, text_field());
    assert_eq!(row_value(&doc, &["cells", "T"], "data"), "<map>");
}

#[test]
fn cell_update_refuses_a_cell_whose_field_type_is_an_array_nested_50_000_deep_and_writes_nothing() {
    let doc = row_doc(|row, txn| put_deep_array(txn, &row.cell, "field_type"));
    refused_without_a_write(&doc, text_field());
    assert_eq!(row_value(&doc, &["cells", "T"], "data"), "old");
}

#[test]
fn cell_update_refuses_a_cell_whose_last_modified_is_a_map_nested_50_000_deep_and_writes_nothing() {
    let doc = row_doc(|row, txn| put_deep_map(txn, &row.cell, "last_modified"));
    refused_without_a_write(&doc, text_field());
    assert_eq!(row_value(&doc, &["cells", "T"], "data"), "old");
}

#[test]
fn cell_update_refuses_a_cell_whose_source_field_type_is_a_map_nested_50_000_deep_and_writes_nothing(
) {
    let doc = row_doc(|row, txn| put_deep_map(txn, &row.cell, "source_field_type"));
    refused_without_a_write(&doc, text_field());
    assert_eq!(row_value(&doc, &["cells", "T"], "data"), "old");
}

#[test]
fn date_update_refuses_a_cell_whose_end_timestamp_is_a_map_nested_50_000_deep_and_writes_nothing() {
    let doc = row_doc(|row, txn| put_deep_map(txn, &row.cell, "end_timestamp"));
    refused_without_a_write(&doc, date_field());
    assert_eq!(row_value(&doc, &["cells", "T"], "data"), "old");
}

#[test]
fn cell_update_refuses_a_row_whose_last_modified_is_a_map_nested_50_000_deep_and_writes_nothing() {
    let doc = row_doc(|row, txn| put_deep_map(txn, &row.row, "last_modified"));
    refused_without_a_write(&doc, text_field());
    assert_eq!(row_value(&doc, &["cells", "T"], "data"), "old");
}

#[test]
fn cell_update_refuses_a_row_whose_cells_are_an_array_nested_50_000_deep_and_writes_nothing() {
    let doc = row_doc(|row, txn| put_deep_array(txn, &row.row, "cells"));
    refused_without_a_write(&doc, text_field());
    assert_eq!(row_value(&doc, &[], "cells"), "<array>");
}

#[test]
fn cell_update_refuses_a_cell_that_is_an_array_nested_50_000_deep_and_writes_nothing() {
    let doc = row_doc(|row, txn| {
        let cells = map_at(&row.row, txn, "cells");
        put_deep_array(txn, &cells, "T");
    });
    refused_without_a_write(&doc, text_field());
    assert_eq!(row_value(&doc, &["cells"], "T"), "<array>");
}

#[test]
fn cell_update_leaves_an_untouched_key_nested_50_000_deep_in_place_and_writes_the_cell() {
    let doc = row_doc(|row, txn| {
        put_deep_map(txn, &row.cell, "extra");
        put_deep_array(txn, &row.row, "other");
    });
    let updated = mutate_row_cells(&doc, "DB", &staged(text_field(), "new"), "R").expect("written");
    assert_eq!(updated, ["Description"]);
    assert_eq!(current_cell_data(&doc, "T").as_deref(), Some("new"));
    assert_eq!(row_value(&doc, &["cells", "T"], "extra"), "<map>");
    assert_eq!(row_value(&doc, &[], "other"), "<array>");
}

#[test]
fn normal_row_cell_update_writes_the_cells_and_the_stamps_as_before() {
    let doc = row_doc(|row, txn| {
        row.cell.insert(txn, "end_timestamp", "5");
        row.cell
            .insert(txn, "source_field_type", In::from(Any::from(3i64)));
    });
    let mut cells = staged(date_field(), "7");
    cells.push(StagedCell {
        field: CellField {
            id: "N".into(),
            name: "Fresh".into(),
            field_type: FIELD_TYPE_RICH_TEXT,
            content: json!({}),
        },
        entries: staged(text_field(), "hi").remove(0).entries,
    });
    let updated = mutate_row_cells(&doc, "DB", &cells, "R").expect("written");
    assert_eq!(updated, ["Due", "Fresh"]);
    assert_eq!(current_cell_data(&doc, "T").as_deref(), Some("7"));
    assert_eq!(current_cell_data(&doc, "N").as_deref(), Some("hi"));
    assert_eq!(row_value(&doc, &["cells", "T"], "end_timestamp"), "");
    assert_eq!(row_value(&doc, &["cells", "T"], "source_field_type"), "");
    assert_eq!(row_value(&doc, &["cells", "T"], "field_type"), "any 2");
    assert_eq!(row_value(&doc, &["cells", "N"], "field_type"), "any 0");
    for stamp in [
        row_value(&doc, &[], "last_modified"),
        row_value(&doc, &["cells", "T"], "last_modified"),
        row_value(&doc, &["cells", "N"], "last_modified"),
        row_value(&doc, &["cells", "N"], "created_at"),
    ] {
        assert!(
            stamp.parse::<i64>().expect("a string of digits") > 100,
            "{stamp}"
        );
    }

    let err = mutate_row_cells(&doc, "OTHER", &staged(text_field(), "x"), "R").expect_err("wrong");
    assert!(err.to_string().contains("belongs to database DB"), "{err}");
}

#[test]
fn normal_row_without_cells_or_with_a_plain_cell_gets_fresh_cell_maps_as_before() {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let row = root.insert(&mut txn, "data", MapPrelim::default());
        row.insert(&mut txn, "cells", "not a map");
    }
    mutate_row_cells(&doc, "DB", &staged(text_field(), "new"), "R").expect("written");
    assert_eq!(current_cell_data(&doc, "T").as_deref(), Some("new"));
    let stamp = row_value(&doc, &[], "last_modified");
    let number = stamp.strip_prefix("any ").expect("a number");
    assert!(number.parse::<i64>().expect("digits") > 100, "{stamp}");

    let doc = row_doc(|row, txn| {
        let cells = map_at(&row.row, txn, "cells");
        cells.insert(txn, "T", "plain");
    });
    mutate_row_cells(&doc, "DB", &staged(text_field(), "new"), "R").expect("written");
    assert_eq!(current_cell_data(&doc, "T").as_deref(), Some("new"));
}

fn row_order(id: &str) -> In {
    In::from(serde_json::from_value::<Any>(json!({"id": id, "height": 60})).expect("an any"))
}

#[test]
fn row_is_marked_deleted_in_a_view_whose_row_orders_hold_shared_types_nested_50_000_deep() {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let orders = {
        let mut txn = doc.transact_mut();
        let database = root.insert(&mut txn, "database", MapPrelim::default());
        let views = database.insert(&mut txn, "views", MapPrelim::default());
        let view = views.insert(&mut txn, "V", MapPrelim::default());
        let orders = view.insert(&mut txn, "row_orders", ArrayPrelim::default());
        let top = orders.push_back(&mut txn, ArrayPrelim::default());
        nest_arrays(&mut txn, top, DEPTH);
        orders.push_back(&mut txn, row_order("R"));
        let top = orders.push_back(&mut txn, MapPrelim::default());
        nest_maps(&mut txn, top, DEPTH);
        orders.push_back(&mut txn, row_order("S"));
        orders
    };
    assert_eq!(
        set_collab_row_deleted(&doc, "R", true, "DB").expect("marked"),
        1
    );
    let txn = doc.transact();
    let kinds: Vec<String> = orders
        .iter(&txn)
        .map(|out| match out {
            Out::Any(any) => serde_json::to_value(&any).expect("json").to_string(),
            other => entry_kind(other),
        })
        .collect();
    assert_eq!(kinds[0], "<array>");
    assert_eq!(kinds[2], "<map>");
    let marked: Value = serde_json::from_str(&kinds[1]).expect("json");
    assert_eq!(marked["id"], json!("R"));
    assert_eq!(marked["is_deleted"], json!(true));
    let other: Value = serde_json::from_str(&kinds[3]).expect("json");
    assert_eq!(other.get("is_deleted"), None);
}

fn document_state_that_deleted(depth: usize, plain_blocks: usize) -> Vec<u8> {
    let source = Doc::with_options(Options {
        skip_gc: true,
        ..Options::default()
    });
    let data = source.get_or_insert_map("data");
    let document = {
        let mut txn = source.transact_mut();
        let document = data.insert(&mut txn, "document", MapPrelim::default());
        document.insert(&mut txn, "page_id", "page");
        let blocks = document.insert(&mut txn, "blocks", MapPrelim::default());
        let page = blocks.insert(&mut txn, "page", MapPrelim::default());
        page.insert(&mut txn, "ty", "page");
        page.insert(&mut txn, "children", "c_page");
        for index in 0..plain_blocks {
            blocks.insert(&mut txn, format!("b{index}"), MapPrelim::default());
        }
        let meta = document.insert(&mut txn, "meta", MapPrelim::default());
        let children_map = meta.insert(&mut txn, "children_map", MapPrelim::default());
        children_map.insert(&mut txn, "c_page", ArrayPrelim::default());
        let top = document.insert(&mut txn, "junk", MapPrelim::default());
        nest_maps(&mut txn, top, depth);
        document
    };
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(BUILDER_STACK_BYTES)
            .spawn_scoped(scope, || {
                document.remove(&mut source.transact_mut(), "junk");
                full_state(&source)
            })
            .expect("thread")
            .join()
            .expect("deleted in the source")
    })
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

async fn fetch(state: &[u8]) -> appf_core::Result<Doc> {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{OBJECT}"));
            then.status(200).json_body(ok(json!({"doc_state": state})));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;
    fetch_collab_doc(&client, WS, OBJECT, 0).await
}

#[tokio::test]
async fn server_state_that_deleted_a_shared_type_nested_50_000_deep_is_read_and_fetched_as_before()
{
    let state = document_state_that_deleted(DEPTH, 0);
    let document = decode_document(&state).expect("decoded");
    assert_eq!(document.page_id, "page");
    assert!(document.blocks.contains_key("page"));
    let doc = fetch(&state).await.expect("fetched");
    let data = doc.get_or_insert_map("data");
    let txn = doc.transact();
    assert!(map_at(&data, &txn, "document").get(&txn, "junk").is_none());
}

fn refused_for_its_shared_types(state: &[u8]) {
    let err = decode_document(state).expect_err("refused");
    let message = err.to_string();
    assert!(message.contains("shared types"), "{message}");
    assert!(message.contains(&MAX_SHARED_TYPES.to_string()), "{message}");
    assert!(
        message.contains("split into smaller pages there"),
        "{message}"
    );
    assert!(message.contains("in the AppFlowy app"), "{message}");
}

#[test]
fn server_state_that_deleted_a_shared_type_nested_1_000_000_deep_is_refused_without_a_crash() {
    refused_for_its_shared_types(&document_state_that_deleted(1_000_000, 0));
}

fn var_uint(mut value: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    while value >= 0x80 {
        bytes.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
    bytes
}

fn document_state_that_overwrote_without_listing_deletions(depth: usize) -> Vec<u8> {
    let source = Doc::with_options(Options {
        skip_gc: true,
        ..Options::default()
    });
    let client = source.client_id();
    let data = source.get_or_insert_map("data");
    let document = {
        let mut txn = source.transact_mut();
        let document = data.insert(&mut txn, "document", MapPrelim::default());
        document.insert(&mut txn, "page_id", "page");
        document.insert(&mut txn, "blocks", MapPrelim::default());
        document.insert(&mut txn, "meta", MapPrelim::default());
        document
    };
    let first_deleted = state_vector(&source).get(&client);
    {
        let mut txn = source.transact_mut();
        let top = document.insert(&mut txn, "junk", MapPrelim::default());
        nest_maps(&mut txn, top, depth);
    }
    let state = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(BUILDER_STACK_BYTES)
            .spawn_scoped(scope, || {
                document.insert(&mut source.transact_mut(), "junk", "plain");
                full_state(&source)
            })
            .expect("thread")
            .join()
            .expect("overwritten in the source")
    });
    let mut deletions = vec![1];
    deletions.extend(var_uint(client.get()));
    deletions.push(1);
    deletions.extend(var_uint(u64::from(first_deleted)));
    deletions.extend(var_uint(depth as u64 + 1));
    assert!(
        state.ends_with(&deletions),
        "the state ends with its one deleted range"
    );
    let mut stripped = state[..state.len() - deletions.len()].to_vec();
    stripped.push(0);
    stripped
}

#[test]
fn server_state_that_overwrote_a_shared_type_nested_1_000_000_deep_and_lists_no_deletions_is_refused_without_a_crash(
) {
    refused_for_its_shared_types(&document_state_that_overwrote_without_listing_deletions(
        1_000_000,
    ));
}

#[test]
fn server_state_that_overwrote_a_shared_type_nested_8_deep_and_lists_no_deletions_is_read_as_before(
) {
    let state = document_state_that_overwrote_without_listing_deletions(8);
    let document = decode_document(&state).expect("decoded");
    assert_eq!(document.page_id, "page");
}

#[test]
fn server_state_that_deleted_a_shared_type_nested_as_deep_as_the_limit_is_read_without_a_crash() {
    let state = document_state_that_deleted(MAX_SHARED_TYPES - 20, 0);
    let document = decode_document(&state).expect("decoded");
    assert_eq!(document.page_id, "page");
}

#[test]
fn server_state_with_as_many_flat_shared_types_as_the_limit_and_deletions_is_read_as_before() {
    let state = document_state_that_deleted(8, MAX_SHARED_TYPES - 20);
    let document = decode_document(&state).expect("decoded");
    assert_eq!(document.blocks.len(), MAX_SHARED_TYPES - 19);
}

#[test]
fn server_state_with_more_flat_shared_types_than_the_limit_is_refused() {
    refused_for_its_shared_types(&document_state_that_deleted(8, MAX_SHARED_TYPES));
}
