use appf_core::{AppFlowyClient, Ctx};
use appf_folder::{
    check_emoji, check_web_address, cover_text, cover_value, emoji_at, extra_with_cover,
    favorites_in_sidebar_order, favorites_list, icon_at, icon_text, icon_value, info_lines,
    page_cover, page_favorite, page_icon, recent_in_viewed_order, recent_list,
    web_address_with_scheme, CoverChoice, IconChoice, IconColor, RandomKind,
};
use httpmock::prelude::*;
use serde_json::{json, Value};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const SPACE: &str = "a0000004-0000-4000-8000-000000000004";
const PAGE: &str = "a0000005-0000-4000-8000-000000000005";
const OTHER: &str = "a0000006-0000-4000-8000-000000000006";

async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

fn folder(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/folder"));
        then.status(200).json_body(ok(json!({
            "view_id": WS, "name": "Workspace", "layout": 0,
            "children": [
                {"view_id": SPACE, "name": "General", "is_space": true, "layout": 0, "children": [
                    {"view_id": PAGE, "name": "Notes", "layout": 0, "children": []}
                ]}
            ]
        })));
    });
}

fn page_path() -> String {
    format!("/api/workspace/{WS}/page-view/{PAGE}")
}

#[test]
fn an_emoji_is_one_emoji() {
    for emoji in ["🚀", "😀", "👨‍👩‍👧", "1️⃣", "🇧🇷"] {
        assert!(check_emoji(emoji).is_ok(), "{emoji}");
    }
    for word in ["", "hi", "A", "😀 😀", "😀\n", &"😀".repeat(40)] {
        assert!(check_emoji(word).is_err(), "{word:?}");
    }
}

#[test]
fn an_icon_of_the_icon_tab_holds_its_group_name_and_colour() {
    let icon = icon_value("artificial_intelligence/ai-chip-spark", IconColor::Green).unwrap();
    assert_eq!(icon["ty"], 2);
    let inner: Value = serde_json::from_str(icon["value"].as_str().unwrap()).unwrap();
    assert_eq!(
        inner,
        json!({"color": "0xFF2AC985", "groupName": "artificial_intelligence", "iconName": "ai-chip-spark"})
    );
    for wrong in ["chip", "/chip", "group/", "a/b/c", "a b/c", "a/<svg>"] {
        assert!(icon_value(wrong, IconColor::Purple).is_err(), "{wrong}");
    }
}

#[test]
fn a_linked_image_needs_a_web_address() {
    assert!(check_web_address("https://example.com/a.png").is_ok());
    assert!(check_web_address("HTTP://example.com").is_ok());
    for wrong in [
        "ftp://example.com",
        "example.com",
        "https://",
        "https:///a",
        "https://a b",
    ] {
        assert!(check_web_address(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn a_bare_web_address_gets_https_in_front() {
    for (given, made) in [
        ("www.example.com", "https://www.example.com"),
        ("example.com/a?b=c", "https://example.com/a?b=c"),
        ("https://example.com", "https://example.com"),
        ("HTTP://example.com", "HTTP://example.com"),
    ] {
        assert_eq!(web_address_with_scheme(given).unwrap(), made, "{given}");
    }
    for wrong in [
        "",
        "localhost",
        "a b.com",
        "ftp://example.com",
        ".com",
        "/a.b",
        "https://",
    ] {
        assert!(web_address_with_scheme(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn each_kind_of_icon_is_told_in_words() {
    assert_eq!(
        icon_text(&json!({"ty": 0, "value": "🚀"})).as_deref(),
        Some("emoji 🚀")
    );
    assert_eq!(
        icon_text(&json!({"ty": 1, "value": "https://example.com/a.png"})).as_deref(),
        Some("image https://example.com/a.png")
    );
    let chip = json!({"ty": 2, "value": "{\"color\":\"0xFFA34AFD\",\"groupName\":\"g\",\"iconName\":\"n\"}"});
    assert_eq!(icon_text(&chip).as_deref(), Some("icon g/n purple"));
    let odd = json!({"ty": 2, "value": "{\"color\":\"0xFF123456\",\"groupName\":\"g\",\"iconName\":\"n\"}"});
    assert_eq!(icon_text(&odd).as_deref(), Some("icon g/n 0xFF123456"));
    assert_eq!(icon_text(&json!({"ty": 0, "value": ""})), None);
    assert_eq!(icon_text(&Value::Null), None);
}

#[test]
fn cover_colours_take_the_web_app_names() {
    let stored = |name: &str| cover_value(name).unwrap();
    assert_eq!(
        stored("purple"),
        json!({"type": "color", "value": "appflowy_them_color_tint1", "offset": 0})
    );
    assert_eq!(stored("Blue")["value"], "appflowy_them_color_tint9");
    assert_eq!(stored("gray")["value"], "appflowy_them_color_tint10");
    assert_eq!(stored("tint4")["value"], "appflowy_them_color_tint4");
    assert_eq!(
        stored("appflowy_them_color_tint2")["value"],
        "appflowy_them_color_tint2"
    );
    assert_eq!(
        stored("gradient10"),
        json!({"type": "gradient", "value": "appflowy_them_color_gradient10", "offset": 0})
    );
    for wrong in ["teal", "tint11", "tint0", "gradient0", "gradient11", ""] {
        assert!(cover_value(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn each_kind_of_cover_is_told_in_words() {
    let text = |cover: Value| cover_text(&cover);
    assert_eq!(
        text(json!({"type": "color", "value": "appflowy_them_color_tint3"})).as_deref(),
        Some("colour light-pink")
    );
    assert_eq!(
        text(json!({"type": "gradient", "value": "appflowy_them_color_gradient2"})).as_deref(),
        Some("gradient2")
    );
    assert_eq!(
        text(json!({"type": "custom", "value": "https://example.com/c.png"})).as_deref(),
        Some("image https://example.com/c.png")
    );
    assert_eq!(
        text(json!({"type": "unsplash", "value": "https://example.com/u"})).as_deref(),
        Some("unsplash https://example.com/u")
    );
    assert_eq!(text(json!({"type": "none", "value": "x"})), None);
    assert_eq!(text(json!({"type": "color", "value": ""})), None);
}

#[test]
fn a_new_cover_keeps_the_other_settings_of_the_page() {
    let cover = json!({"type": "color", "value": "appflowy_them_color_tint1", "offset": 0});
    let extra = json!({"is_pinned": true, "cover": {"type": "custom", "value": "old"}});
    assert_eq!(
        extra_with_cover(&extra, Some(cover.clone())),
        json!({"is_pinned": true, "cover": cover})
    );
    assert_eq!(extra_with_cover(&extra, None), json!({"is_pinned": true}));
    assert_eq!(
        extra_with_cover(&json!("{\"is_pinned\":false}"), None),
        json!({"is_pinned": false})
    );
    assert_eq!(extra_with_cover(&Value::Null, None), json!({}));
}

#[test]
fn page_info_shows_the_icon_and_the_cover() {
    let view = json!({
        "name": "Notes", "view_id": PAGE, "layout": 0, "is_favorite": true,
        "icon": {"ty": 0, "value": "🚀"},
        "extra": {"cover": {"type": "gradient", "value": "appflowy_them_color_gradient3"}},
    });
    let lines = info_lines(&view);
    assert!(lines.contains(&"icon:        emoji 🚀".to_string()));
    assert!(lines.contains(&"cover:       gradient3".to_string()));
    assert!(lines.contains(&"favorite:    yes".to_string()));
    let bare = info_lines(&json!({"name": "Notes", "icon": null, "extra": null}));
    assert!(bare.contains(&"icon:        -".to_string()));
    assert!(bare.contains(&"cover:       -".to_string()));
}

#[test]
fn favorites_come_pinned_first_then_newest_first() {
    let view = |id: &str, at: &str, pinned: Option<bool>| {
        let mut view = json!({"view_id": id, "favorited_at": at});
        if let Some(pinned) = pinned {
            view["extra"] = json!({"is_pinned": pinned});
        }
        view
    };
    let views = [
        view("c", "2026-01-01T00:00:00Z", Some(true)),
        view("d", "2026-03-01T00:00:00Z", Some(false)),
        view("b", "2026-02-01T00:00:00Z", None),
        view("a", "2026-02-01T00:00:00Z", Some(true)),
    ];
    let sorted = favorites_in_sidebar_order(&views);
    let ids: Vec<&str> = sorted
        .iter()
        .map(|v| v["view_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["a", "b", "c", "d"]);
    assert_eq!(sorted[3]["is_pinned"], false);
    assert_eq!(sorted[1]["is_pinned"], true);
    let top_level = [json!({"view_id": "x", "is_pinned": false, "extra": {"is_pinned": true}})];
    assert_eq!(
        favorites_in_sidebar_order(&top_level)[0]["is_pinned"],
        false
    );
}

#[tokio::test]
async fn an_emoji_icon_is_sent_the_way_the_web_app_sends_it() {
    let server = MockServer::start_async().await;
    folder(&server);
    let set = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{}/update-icon", page_path()))
            .json_body(json!({"icon": {"ty": 0, "value": "🚀"}}));
        then.status(200).json_body(ok(Value::Null));
    });
    page_icon(
        &ctx(&server).await,
        "General/Notes",
        IconChoice::Emoji("🚀"),
    )
    .await
    .unwrap();
    set.assert();
}

#[tokio::test]
async fn removing_the_icon_leaves_an_empty_emoji_like_the_web_app() {
    let server = MockServer::start_async().await;
    folder(&server);
    let removed = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{}/update-icon", page_path()))
            .json_body(json!({"icon": {"ty": 0, "value": ""}}));
        then.status(200).json_body(ok(Value::Null));
    });
    page_icon(&ctx(&server).await, PAGE, IconChoice::Remove)
        .await
        .unwrap();
    removed.assert();
}

#[tokio::test]
async fn an_image_icon_is_uploaded_beside_the_page() {
    let server = MockServer::start_async().await;
    folder(&server);
    let folder_path = tempfile::tempdir().unwrap();
    let file = folder_path.path().join("icon.png");
    std::fs::write(&file, b"\x89PNG\r\n\x1a\n").unwrap();
    let upload = server.mock(|when, then| {
        when.method(PUT)
            .path(format!("/api/file_storage/{WS}/v1/blob/{PAGE}"));
        then.status(200).json_body(ok(json!({"file_id": "f1"})));
    });
    let url = format!(
        "{}/api/file_storage/{WS}/v1/blob/{PAGE}/f1",
        server.base_url()
    );
    let set = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{}/update-icon", page_path()))
            .json_body(json!({"icon": {"ty": 1, "value": url}}));
        then.status(200).json_body(ok(Value::Null));
    });
    page_icon(&ctx(&server).await, PAGE, IconChoice::File(&file))
        .await
        .unwrap();
    upload.assert();
    set.assert();
}

#[tokio::test]
async fn a_file_that_is_not_an_image_is_refused_before_any_upload() {
    let server = MockServer::start_async().await;
    folder(&server);
    let folder_path = tempfile::tempdir().unwrap();
    let file = folder_path.path().join("paper.pdf");
    std::fs::write(&file, b"%PDF-1.4").unwrap();
    let upload = server.mock(|when, then| {
        when.method(PUT).path_includes("/api/file_storage/");
        then.status(200).json_body(ok(json!({"file_id": "f1"})));
    });
    let err = page_cover(&ctx(&server).await, PAGE, CoverChoice::File(&file))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("is not an image"), "{err}");
    upload.assert_calls(0);
}

#[tokio::test]
async fn a_cover_is_merged_into_the_settings_of_the_page() {
    let server = MockServer::start_async().await;
    folder(&server);
    server.mock(|when, then| {
        when.method(GET).path(page_path());
        then.status(200).json_body(ok(json!({"view": {
            "view_id": PAGE, "extra": {"is_pinned": true}
        }})));
    });
    let sent = json!({
        "is_pinned": true,
        "cover": {"type": "gradient", "value": "appflowy_them_color_gradient3", "offset": 0}
    });
    let set = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{}/update-extra", page_path()))
            .json_body(json!({"extra": sent.to_string()}));
        then.status(200).json_body(ok(Value::Null));
    });
    page_cover(&ctx(&server).await, PAGE, CoverChoice::Color("gradient3"))
        .await
        .unwrap();
    set.assert();
}

#[tokio::test]
async fn a_wrong_colour_is_refused_before_anything_is_sent() {
    let server = MockServer::start_async().await;
    let err = page_cover(&ctx(&server).await, PAGE, CoverChoice::Color("teal"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not a cover colour"), "{err}");
}

#[tokio::test]
async fn favorite_and_unfavorite_send_the_pin_too() {
    let server = MockServer::start_async().await;
    folder(&server);
    let path = format!("{}/favorite", page_path());
    let pinned = server.mock(|when, then| {
        when.method(POST)
            .path(&path)
            .json_body(json!({"is_favorite": true, "is_pinned": true}));
        then.status(200).json_body(ok(Value::Null));
    });
    let unpinned = server.mock(|when, then| {
        when.method(POST)
            .path(&path)
            .json_body(json!({"is_favorite": true, "is_pinned": false}));
        then.status(200).json_body(ok(Value::Null));
    });
    let out = server.mock(|when, then| {
        when.method(POST)
            .path(&path)
            .json_body(json!({"is_favorite": false, "is_pinned": false}));
        then.status(200).json_body(ok(Value::Null));
    });
    let c = ctx(&server).await;
    page_favorite(&c, PAGE, true, true).await.unwrap();
    page_favorite(&c, PAGE, true, false).await.unwrap();
    page_favorite(&c, PAGE, false, true).await.unwrap();
    pinned.assert();
    unpinned.assert();
    out.assert();
}

#[tokio::test]
async fn the_workspace_root_cannot_be_a_favorite() {
    let server = MockServer::start_async().await;
    assert!(page_favorite(&ctx(&server).await, WS, true, true)
        .await
        .is_err());
}

#[tokio::test]
async fn favorites_are_read_from_the_server() {
    let server = MockServer::start_async().await;
    let list = server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/favorite"));
        then.status(200).json_body(ok(json!({"views": [
            {"view_id": OTHER, "name": "Later", "favorited_at": "2026-01-02T00:00:00Z", "is_pinned": true},
        ]})));
    });
    favorites_list(&ctx(&server).await).await.unwrap();
    list.assert();
}

#[test]
fn recent_pages_come_last_viewed_first() {
    let views = vec![
        json!({"view_id": PAGE, "name": "Older", "last_viewed_at": "2026-01-01T08:00:00Z"}),
        json!({"view_id": OTHER, "name": "Newer", "last_viewed_at": "2026-01-02T08:00:00Z"}),
    ];
    let sorted = recent_in_viewed_order(&views);
    assert_eq!(sorted[0]["name"], "Newer");
    assert_eq!(sorted[1]["name"], "Older");
}

#[tokio::test]
async fn recent_pages_are_read_from_the_server_and_nothing_is_added() {
    let server = MockServer::start_async().await;
    let list = server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/recent"));
        then.status(200).json_body(ok(json!({"views": [
            {"view_id": PAGE, "name": "Notes", "layout": 0, "last_viewed_at": "2026-01-02T00:00:00Z"},
        ]})));
    });
    let added = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/add-recent-pages"));
        then.status(200).json_body(ok(json!(null)));
    });
    recent_list(&ctx(&server).await).await.unwrap();
    list.assert();
    added.assert_calls(0);
}

#[test]
fn every_random_emoji_is_one_emoji() {
    let picked: Vec<String> = (0..300).map(emoji_at).collect();
    for emoji in &picked {
        assert!(check_emoji(emoji).is_ok(), "{emoji:?}");
    }
    assert_eq!(emoji_at(0), "😀");
    assert_eq!(emoji_at(picked.len()), emoji_at(picked.len() % 213));
}

#[test]
fn a_random_icon_is_one_of_the_list_the_web_app_serves() {
    let icons = json!({
        "empty": [],
        "food_drink": [{"id": "food_drink/apple", "name": "apple"}, {"id": "food_drink/pear", "name": "pear"}],
        "mail": [{"id": "mail/inbox", "name": "inbox"}],
    });
    assert_eq!(icon_at(&icons, 0, 1).as_deref(), Some("food_drink/pear"));
    assert_eq!(icon_at(&icons, 1, 5).as_deref(), Some("mail/inbox"));
    assert_eq!(icon_at(&json!({}), 0, 0), None);
}

#[tokio::test]
async fn a_random_icon_is_picked_from_the_icons_of_the_server() {
    let server = MockServer::start_async().await;
    folder(&server);
    server.mock(|when, then| {
        when.method(GET).path("/af_icons/icons.json");
        then.status(200)
            .json_body(json!({"mail": [{"id": "mail/inbox", "name": "inbox"}]}));
    });
    let set = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{}/update-icon", page_path()))
            .body_includes("inbox");
        then.status(200).json_body(ok(Value::Null));
    });
    page_icon(
        &ctx(&server).await,
        PAGE,
        IconChoice::Random(RandomKind::Icon),
    )
    .await
    .unwrap();
    set.assert();
}
