use appf_core::icon::IconColor;
use appf_doc::callout_icon::{set_callout_icon, CalloutIcon};
use appf_doc::edit::insert_media_block;
use appf_doc::font::{set_font, Font};
use appf_doc::slash::{self, AddArgs, Kind};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::{ArrayPrelim, Doc, In, Map, Transact};

mod common;
use common::*;

const ICON: &str = "interface_essential/text-flow-rows";

fn empty_page() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = root.insert(&mut txn, "document", empty_map());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty_map());
    let page = blocks.insert(&mut txn, "page", empty_map());
    for (key, value) in [
        ("id", "page"),
        ("ty", "page"),
        ("children", "page"),
        ("data", "{}"),
    ] {
        page.insert(&mut txn, key, value);
    }
    let meta = document.insert(&mut txn, "meta", empty_map());
    let children = meta.insert(&mut txn, "children_map", empty_map());
    children.insert(&mut txn, "page", ArrayPrelim::from(Vec::<In>::new()));
    meta.insert(&mut txn, "text_map", empty_map());
    drop(txn);
    doc
}

fn page_with(kind: Kind, text: &str) -> (Doc, String) {
    let doc = empty_page();
    let spec = slash::text_spec(kind, text, false, None).unwrap();
    let (id, _) = slash::insert_tree(&doc, &spec, None).unwrap();
    (doc, id)
}

fn data_of(doc: &Doc, id: &str) -> Value {
    decoded(doc).blocks[id].data.clone()
}

fn runs_of(doc: &Doc, id: &str) -> Value {
    serde_json::to_value(&decoded(doc).text_map[id]).unwrap()
}

fn named(color: &str) -> Value {
    let icon = format!(
        r#"{{"groupName":"interface_essential","iconName":"text-flow-rows","color":"{color}"}}"#
    );
    json!({"icon": icon, "icon_type": "icon", "version": 1})
}

#[test]
fn a_callout_takes_an_icon_of_the_icon_tab_as_the_web_app_stores_it() {
    for (color, code) in [(None, ""), (Some(IconColor::Blue), "0xFF409BF8")] {
        let spec = slash::callout_spec("Note", Some(ICON), color).unwrap();
        assert_eq!(spec.data, named(code));
    }
    let emoji = slash::callout_spec("Note", Some("💡"), None).unwrap();
    assert_eq!(emoji.data, json!({"icon": "💡", "icon_type": "emoji"}));
}

#[test]
fn a_bad_icon_or_a_colour_that_does_not_fit_is_refused() {
    for (icon, color, reason) in [
        ("a/b/c", None, "is not an icon name"),
        ("group/", None, "is not an icon name"),
        ("text-flow-rows", None, "GROUP/NAME"),
        ("💡", Some(IconColor::Blue), "--color goes with"),
    ] {
        let mut args = AddArgs::new(DOC, Kind::Callout);
        args.icon = Some(icon.into());
        args.color = color;
        let refusal = args.validate().unwrap_err().to_string();
        assert!(refusal.contains(reason), "{icon}: {refusal}");
    }
    let mut quote = AddArgs::new(DOC, Kind::Quote);
    quote.color = Some(IconColor::Blue);
    let refusal = quote.validate().unwrap_err().to_string();
    assert!(
        refusal.contains("--color does not go with `quote`"),
        "{refusal}"
    );
}

#[test]
fn the_icon_of_a_callout_changes_and_the_rest_of_its_data_stays() {
    let doc = empty_page();
    let data = json!({"icon": "📌", "icon_type": "emoji", "bgColor": "appflowy_them_color_tint6"});
    let (id, _) = insert_media_block(&doc, "callout", &data, None).unwrap();
    let after = |icon| {
        let changed = set_callout_icon(&doc, &id, icon).unwrap().changed;
        let mut data = data_of(&doc, &id);
        let background = data.as_object_mut().unwrap().remove("bgColor");
        assert_eq!(background, Some(json!("appflowy_them_color_tint6")));
        (changed, data)
    };
    let green = CalloutIcon::Named(ICON, Some(IconColor::Green));
    assert_eq!(after(green), (true, named("0xFF2AC985")));
    assert_eq!(after(green), (false, named("0xFF2AC985")));
    let emoji = json!({"icon": "💡", "icon_type": "emoji", "version": 1});
    assert_eq!(after(CalloutIcon::Emoji("💡")), (true, emoji));
    let removed = json!({"icon": "", "icon_type": "icon", "version": 1});
    assert_eq!(after(CalloutIcon::Removed), (true, removed));
}

#[test]
fn only_a_callout_has_an_icon() {
    let (doc, id) = page_with(Kind::Quote, "Text");
    let before = full_state(&doc);
    for block in [id.as_str(), "nobody", "page"] {
        set_callout_icon(&doc, block, CalloutIcon::Emoji("💡")).unwrap_err();
    }
    assert_eq!(full_state(&doc), before);
}

fn font(name: &str) -> Font {
    name.parse().unwrap()
}

#[test]
fn a_font_goes_on_the_whole_text_or_on_a_part_and_comes_off() {
    let (doc, id) = page_with(Kind::Heading1, "Who **we** are, we");
    let playfair = font("Playfair Display");
    let done = set_font(&doc, &id, &playfair, Some("we")).unwrap();
    assert_eq!(done.spans, 2);
    assert_eq!(
        runs_of(&doc, &id),
        json!([
            {"insert": "Who "},
            {"insert": "we", "attributes": {"bold": true, "font_family": "Playfair Display"}},
            {"insert": " are, "},
            {"insert": "we", "attributes": {"font_family": "Playfair Display"}},
        ])
    );
    set_font(&doc, &id, &playfair, None).unwrap();
    let runs = runs_of(&doc, &id);
    let all = runs.as_array().unwrap();
    assert!(all
        .iter()
        .all(|run| run["attributes"]["font_family"] == "Playfair Display"));
    set_font(&doc, &id, &font("Default"), None).unwrap();
    assert_eq!(
        runs_of(&doc, &id),
        json!([
            {"insert": "Who "},
            {"insert": "we", "attributes": {"bold": true}},
            {"insert": " are, we"},
        ])
    );
}

#[test]
fn a_font_that_cannot_be_set_changes_nothing() {
    let (doc, id) = page_with(Kind::Text, "Words");
    let (picture, _) = insert_media_block(&doc, "image", &json!({"url": "x"}), None).unwrap();
    let (blank, _) = slash::insert_tree(
        &doc,
        &slash::text_spec(Kind::Text, "", false, None).unwrap(),
        None,
    )
    .unwrap();
    let before = full_state(&doc);
    for (block, name, part, reason) in [
        (id.as_str(), "", None, "is not the name of a font"),
        (&id, "Lora; color: red", None, "is not the name of a font"),
        (&id, "Lora", Some("words"), "does not hold 'words'"),
        (&id, "Lora", Some(""), "--match needs some text"),
        (&picture, "Lora", None, "no text to give a font"),
        (&blank, "Lora", None, "no text to give a font"),
        ("nobody", "Lora", None, "nobody"),
    ] {
        let refusal = set_font(&doc, block, &font(name), part)
            .unwrap_err()
            .to_string();
        assert!(refusal.contains(reason), "{block} {name}: {refusal}");
    }
    assert_eq!(full_state(&doc), before);
}

#[tokio::test]
async fn the_commands_send_one_change_and_none_when_nothing_changes() {
    let server = MockServer::start_async().await;
    let (doc, id) = page_with(Kind::Callout, "Note");
    mock_collab_get(&server, &doc).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let icon = CalloutIcon::Named(ICON, None);
    let out = appf_doc::callout_icon::callout_icon(&ctx, DOC, &id, icon)
        .await
        .unwrap();
    assert_eq!(
        (&out["changed"], &out["icon_type"]),
        (&json!(true), &json!("icon"))
    );
    assert_eq!(
        data_of(&apply_pushed(&doc, &bodies.lock().unwrap()[0]), &id),
        named("")
    );
    let out = appf_doc::font::font(&ctx, DOC, &id, &font("Lora"), None)
        .await
        .unwrap();
    assert_eq!((&out["font"], &out["spans"]), (&json!("Lora"), &json!(1)));
    appf_doc::font::font(&ctx, DOC, &id, &font(";"), None)
        .await
        .unwrap_err();
    assert_eq!(bodies.lock().unwrap().len(), 2);
}
