use appf_core::{AppFlowyClient, Ctx};
use appf_share::{
    access_label, general_access, member_invite, member_link, member_remove, member_role,
    members_rows, page_publish, page_unpublish, publish_lines, published_pages, share_add,
    share_remove, space_of, Access, PublishOptions, Role,
};
use httpmock::prelude::*;
use serde_json::{json, Value};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const SPACE: &str = "a0000004-0000-4000-8000-000000000004";
const PAGE: &str = "a0000005-0000-4000-8000-000000000005";
const SUB: &str = "a0000006-0000-4000-8000-000000000006";

async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

fn done() -> Value {
    json!({"code": 0, "message": "ok"})
}

fn tree() -> Value {
    json!({
        "view_id": WS, "name": "Workspace", "children": [
            {"view_id": SPACE, "name": "General", "extra": {"is_space": true}, "children": [
                {"view_id": PAGE, "name": "Notes", "children": [
                    {"view_id": SUB, "name": "Deep", "children": []}
                ]}
            ]}
        ]
    })
}

fn published(name: &str) -> Value {
    json!({
        "namespace": "space-ns", "publish_name": name, "view_id": PAGE,
        "publisher_email": "user@example.com", "publish_timestamp": "2026-01-02T03:04:05Z",
        "unpublished_timestamp": null, "comments_enabled": true, "duplicate_enabled": true
    })
}

#[test]
fn access_levels_are_the_web_app_numbers() {
    assert_eq!(Access::View.level(), 10);
    assert_eq!(Access::Comment.level(), 20);
    assert_eq!(Access::Edit.level(), 30);
    assert_eq!(Access::Full.level(), 50);
    assert_eq!(access_label(20), "can comment");
    assert_eq!(access_label(50), "full access");
    assert_eq!(access_label(7), "access level 7");
}

#[test]
fn general_access_follows_the_space_settings() {
    let public = json!({"visibility": "public", "member_default_access_level": 30});
    let text = |value: Value| value["text"].as_str().unwrap().to_string();
    assert_eq!(
        text(general_access(Some(&public), "Team")),
        "anyone at Team: can edit"
    );
    let private = json!({"visibility": "private"});
    assert_eq!(
        general_access(Some(&private), "Team")["anyone_in_workspace"],
        false
    );
    let custom_closed = json!({"visibility": "custom", "everyone_else_access_level": null});
    assert_eq!(
        general_access(Some(&custom_closed), "Team")["anyone_in_workspace"],
        false
    );
    let custom_open = json!({"visibility": "custom"});
    assert_eq!(
        text(general_access(Some(&custom_open), "Team")),
        "anyone at Team: can view"
    );
}

#[test]
fn the_space_of_a_deep_page_is_its_nearest_space() {
    assert_eq!(space_of(&tree(), SUB).as_deref(), Some(SPACE));
    assert_eq!(space_of(&tree(), "missing"), None);
}

#[test]
fn published_pages_are_listed_newest_first_without_their_children() {
    let outline = json!({"view_id": "root", "is_published": false, "children": [
        {"view_id": "old", "is_published": true, "publish_timestamp": "2026-01-01T00:00:00Z",
         "children": [{"view_id": "new", "is_published": true,
                       "publish_timestamp": "2026-02-01T00:00:00Z", "children": []}]},
        {"view_id": "not", "is_published": false, "children": []}
    ]});
    let pages = published_pages(&outline);
    let ids: Vec<&str> = pages
        .iter()
        .map(|p| p["view_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["new", "old"]);
    assert!(pages[1].get("children").is_none());
}

#[test]
fn publish_lines_show_the_address_and_the_switches() {
    let mut info = published("notes");
    info["url"] = json!("https://example.com/space-ns/notes");
    info["comments_enabled"] = json!(false);
    let lines = publish_lines(&info);
    assert!(lines[0].ends_with("https://example.com/space-ns/notes"));
    assert!(lines[2].ends_with("off"));
    assert!(lines[3].ends_with("on"));
}

#[test]
fn members_rows_mark_pending_invitations() {
    let rows = members_rows(&json!([
        {"email": "owner@example.com", "role": "Owner", "name": "Owner",
         "joined_at": "2026-01-02T03:04:05Z", "is_pending_invitation": false},
        {"email": "user@example.com", "role": "Member", "name": "User",
         "is_pending_invitation": true}
    ]));
    assert_eq!(rows[0][2], "2026-01-02");
    assert_eq!(rows[1][2], "pending");
}

#[tokio::test]
async fn first_publish_sends_the_chosen_settings() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/v1/published-info/{PAGE}"));
        then.status(200)
            .json_body(json!({"code": -2, "message": "Record not found"}));
    });
    let post = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/page-view/{PAGE}/publish"))
            .json_body(json!({"publish_name": "notes", "comments_enabled": false}));
        then.status(200).json_body(done());
    });
    let options = PublishOptions {
        name: Some("notes".into()),
        comments: Some(false),
        duplicate: None,
    };
    let result = page_publish(&ctx(&server).await, PAGE, options).await;
    post.assert();
    assert!(result.unwrap_err().to_string().contains("did not publish"));
}

#[tokio::test]
async fn publishing_again_renames_and_changes_only_what_is_given() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/v1/published-info/{PAGE}"));
        then.status(200).json_body(ok(published("notes")));
    });
    let post = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/page-view/{PAGE}/publish"))
            .json_body(json!({}));
        then.status(200).json_body(done());
    });
    let rename = server.mock(|when, then| {
        when.method(PATCH)
            .path(format!("/api/workspace/{WS}/publish"))
            .json_body(json!([{"view_id": PAGE, "publish_name": "journal"}]));
        then.status(200).json_body(done());
    });
    let config = server.mock(|when, then| {
        when.method(PATCH)
            .path(format!("/api/workspace/{WS}/publish/{PAGE}/config"))
            .json_body(json!({"duplicate_enabled": false}));
        then.status(200).json_body(ok(json!({})));
    });
    let options = PublishOptions {
        name: Some("journal".into()),
        comments: None,
        duplicate: Some(false),
    };
    page_publish(&ctx(&server).await, PAGE, options)
        .await
        .unwrap();
    post.assert();
    rename.assert();
    config.assert();
}

#[tokio::test]
async fn a_publish_name_that_cannot_be_an_address_is_refused_before_any_request() {
    let server = MockServer::start_async().await;
    let options = PublishOptions {
        name: Some("two words".into()),
        ..PublishOptions::default()
    };
    let err = page_publish(&ctx(&server).await, PAGE, options)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("web address"));
}

#[tokio::test]
async fn unpublish_needs_yes_and_then_unpublishes() {
    let server = MockServer::start_async().await;
    let c = ctx(&server).await;
    let err = page_unpublish(&c, PAGE, false).await.unwrap_err();
    assert!(err.to_string().contains("--yes"));
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/v1/published-info/{PAGE}"));
        then.status(200).json_body(ok(published("notes")));
    });
    let unpublish = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/page-view/{PAGE}/unpublish"));
        then.status(200).json_body(done());
    });
    page_unpublish(&c, PAGE, true).await.unwrap();
    unpublish.assert();
}

#[tokio::test]
async fn sharing_sends_the_emails_and_the_access_level() {
    let server = MockServer::start_async().await;
    let put = server.mock(|when, then| {
        when.method(PUT)
            .path(format!("/api/sharing/workspace/{WS}/view"))
            .json_body(
                json!({"view_id": PAGE, "emails": ["user@example.com"], "access_level": 20}),
            );
        then.status(200).json_body(done());
    });
    share_add(
        &ctx(&server).await,
        PAGE,
        &["user@example.com".into()],
        Access::Comment,
    )
    .await
    .unwrap();
    put.assert();
}

#[tokio::test]
async fn sharing_refuses_what_is_not_an_email_address() {
    let server = MockServer::start_async().await;
    let err = share_add(&ctx(&server).await, PAGE, &["nobody".into()], Access::View)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not an email address"));
}

#[tokio::test]
async fn removing_access_needs_yes() {
    let server = MockServer::start_async().await;
    let c = ctx(&server).await;
    let emails = ["user@example.com".to_string()];
    assert!(share_remove(&c, PAGE, &emails, false)
        .await
        .unwrap_err()
        .to_string()
        .contains("--yes"));
    let revoke = server.mock(|when, then| {
        when.method(POST)
            .path(format!(
                "/api/sharing/workspace/{WS}/view/{PAGE}/revoke-access"
            ))
            .json_body(json!({"emails": ["user@example.com"]}));
        then.status(200).json_body(done());
    });
    share_remove(&c, PAGE, &emails, true).await.unwrap();
    revoke.assert();
}

#[tokio::test]
async fn members_are_invited_changed_and_removed_as_the_web_app_does() {
    let server = MockServer::start_async().await;
    let c = ctx(&server).await;
    let invite = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/invite"))
            .json_body(json!([{"email": "user@example.com", "role": "Member"}]));
        then.status(200).json_body(done());
    });
    let role = server.mock(|when, then| {
        when.method(PUT)
            .path(format!("/api/workspace/{WS}/member"))
            .json_body(json!({"email": "user@example.com", "role": "Guest"}));
        then.status(200).json_body(done());
    });
    let remove = server.mock(|when, then| {
        when.method(DELETE)
            .path(format!("/api/workspace/{WS}/member"))
            .json_body(json!(["user@example.com"]));
        then.status(200).json_body(done());
    });
    let emails = ["user@example.com".to_string()];
    member_invite(&c, &emails).await.unwrap();
    member_role(&c, "user@example.com", Role::Guest)
        .await
        .unwrap();
    assert!(member_remove(&c, &emails, false)
        .await
        .unwrap_err()
        .to_string()
        .contains("--yes"));
    member_remove(&c, &emails, true).await.unwrap();
    invite.assert();
    role.assert();
    remove.assert();
}

#[tokio::test]
async fn the_invite_link_is_made_when_the_workspace_has_none() {
    let server = MockServer::start_async().await;
    let get = server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/invite-code"));
        then.status(200).json_body(ok(json!({"code": null})));
    });
    let make = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/invite-code"));
        then.status(200).json_body(ok(json!({"code": "abc123"})));
    });
    member_link(&ctx(&server).await, false).await.unwrap();
    get.assert();
    make.assert();
}
