use appf_core::{AppFlowyClient, Ctx};
use appf_share::{
    check_custom_space, find_group, group_add, group_delete, group_rows, share_groups_add,
    shared_group_rows, space_group_add, uid_of, Access, SpaceRole,
};
use httpmock::prelude::*;
use serde_json::{json, Value};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const SPACE: &str = "a0000004-0000-4000-8000-000000000004";
const PAGE: &str = "a0000005-0000-4000-8000-000000000005";
const TEAM: &str = "b0000001-0000-4000-8000-000000000001";
const DESIGN: &str = "b0000002-0000-4000-8000-000000000002";
const BIG_UID: &str = "669964512484397056";

async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

fn groups() -> Vec<Value> {
    vec![
        json!({"group_id": TEAM, "name": "Team", "member_count": 2, "associated_space_count": 1}),
        json!({"group_id": DESIGN, "name": "Design", "member_count": 0, "associated_space_count": 0}),
    ]
}

fn mock_groups(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/groups"));
        then.status(200).json_body(ok(json!({"groups": groups()})));
    });
}

fn mock_tree(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/folder"));
        then.status(200).json_body(ok(json!({
            "view_id": WS, "name": "Workspace", "children": [
                {"view_id": SPACE, "name": "General", "extra": {"is_space": true}, "children": [
                    {"view_id": PAGE, "name": "Notes", "children": []}
                ]}
            ]
        })));
    });
}

#[test]
fn a_group_is_found_by_name_any_case_or_by_id() {
    let groups = groups();
    assert_eq!(find_group(&groups, "Team").unwrap()["group_id"], TEAM);
    assert_eq!(find_group(&groups, "design").unwrap()["group_id"], DESIGN);
    assert_eq!(find_group(&groups, DESIGN).unwrap()["name"], "Design");
    let missing = find_group(&groups, "Sales").unwrap_err().to_string();
    assert!(missing.contains("No group named \"Sales\""), "{missing}");
}

#[test]
fn two_groups_whose_names_differ_only_in_case_need_the_exact_name_or_the_id() {
    let groups = vec![
        json!({"group_id": TEAM, "name": "Team"}),
        json!({"group_id": DESIGN, "name": "TEAM"}),
    ];
    assert_eq!(find_group(&groups, "TEAM").unwrap()["group_id"], DESIGN);
    let both = find_group(&groups, "team").unwrap_err().to_string();
    assert!(both.contains("More than one group"), "{both}");
}

#[test]
fn the_group_table_shows_members_and_spaces() {
    assert_eq!(
        group_rows(&groups())[0],
        vec![TEAM.to_string(), "2".into(), "1".into(), "Team".into()]
    );
}

#[test]
fn a_shared_group_row_names_its_access_and_role_when_asked() {
    let group = json!({"name": "Team", "access_level": 20, "role": "member", "member_count": 3});
    assert_eq!(
        shared_group_rows(std::slice::from_ref(&group), false)[0],
        vec!["Team", "can comment", "3"]
    );
    assert_eq!(
        shared_group_rows(&[group], true)[0],
        vec!["Team", "can comment", "member", "3"]
    );
}

#[test]
fn the_uid_of_a_member_keeps_every_digit() {
    let members: Value = serde_json::from_str(&format!(
        r#"[{{"uid": {BIG_UID}, "email": "user@example.com"}}]"#
    ))
    .unwrap();
    let members = members.as_array().unwrap();
    assert_eq!(
        uid_of(members, "USER@example.com").unwrap().to_string(),
        BIG_UID
    );
    assert!(uid_of(members, "other@example.com").is_none());
}

#[test]
fn a_space_role_gives_the_access_of_the_web_app() {
    let permission = json!({"visibility": "custom", "member_default_access_level": 20});
    assert_eq!(SpaceRole::Member.access_level(&permission), 20);
    assert_eq!(SpaceRole::Owner.access_level(&permission), 50);
    assert_eq!(SpaceRole::Member.access_level(&json!({})), 10);
}

#[test]
fn only_a_space_with_custom_access_takes_groups() {
    assert!(check_custom_space(&json!({"visibility": "custom"}), "Team").is_ok());
    let public = check_custom_space(&json!({"visibility": "public"}), "General")
        .unwrap_err()
        .to_string();
    assert!(public.contains("General has public access"), "{public}");
    assert!(check_custom_space(&json!({"visibility": "private"}), "Mine").is_err());
}

#[tokio::test]
async fn adding_a_member_to_a_group_sends_the_exact_uid() {
    let server = MockServer::start_async().await;
    mock_groups(&server);
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/member"));
        then.status(200).body(format!(
            r#"{{"code":0,"message":"ok","data":[{{"uid":{BIG_UID},"email":"user@example.com"}}]}}"#
        ));
    });
    let add = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/groups/{TEAM}/members"))
            .body(format!(r#"{{"uid":{BIG_UID}}}"#));
        then.status(200).json_body(ok(json!({})));
    });
    group_add(&ctx(&server).await, "team", &["user@example.com".into()])
        .await
        .unwrap();
    add.assert();
}

#[tokio::test]
async fn a_guest_or_stranger_is_not_added_to_a_group() {
    let server = MockServer::start_async().await;
    mock_groups(&server);
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/member"));
        then.status(200).json_body(ok(json!([])));
    });
    let error = group_add(&ctx(&server).await, "Team", &["guest@example.com".into()])
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("not a member of the workspace"), "{error}");
}

#[tokio::test]
async fn deleting_a_group_needs_yes() {
    let server = MockServer::start_async().await;
    mock_groups(&server);
    let delete = server.mock(|when, then| {
        when.method(DELETE)
            .path(format!("/api/workspace/{WS}/groups/{TEAM}"));
        then.status(200)
            .json_body(json!({"code": 0, "message": "ok"}));
    });
    let ctx = ctx(&server).await;
    assert!(group_delete(&ctx, "Team", false).await.is_err());
    delete.assert_calls(0);
    group_delete(&ctx, "Team", true).await.unwrap();
    delete.assert();
}

#[tokio::test]
async fn a_page_is_shared_with_a_group_at_an_access_level() {
    let server = MockServer::start_async().await;
    mock_groups(&server);
    mock_tree(&server);
    let share = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/views/{PAGE}/group/{DESIGN}"))
            .json_body(json!({"access_level": 30}));
        then.status(200)
            .json_body(ok(json!({"group_id": DESIGN, "access_level": 30})));
    });
    share_groups_add(&ctx(&server).await, PAGE, &["Design".into()], Access::Edit)
        .await
        .unwrap();
    share.assert();
}

#[tokio::test]
async fn a_group_joins_a_custom_space_with_the_member_access_of_the_space() {
    let server = MockServer::start_async().await;
    mock_groups(&server);
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/spaces/{SPACE}/permission"));
        then.status(200).json_body(ok(json!({"permission": {
            "visibility": "custom", "member_default_access_level": 20
        }})));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/spaces/{SPACE}/group"));
        then.status(200).json_body(ok(json!({"groups": []})));
    });
    let add = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/spaces/{SPACE}/group/{TEAM}"))
            .json_body(json!({"role": "member", "access_level": 20}));
        then.status(200).json_body(ok(json!({"group_id": TEAM})));
    });
    space_group_add(
        &ctx(&server).await,
        WS,
        SPACE,
        "Team space",
        "Team",
        SpaceRole::Member,
        false,
    )
    .await
    .unwrap();
    add.assert();
}

#[tokio::test]
async fn a_group_already_in_the_space_is_changed_and_becomes_owner_only_with_yes() {
    let server = MockServer::start_async().await;
    mock_groups(&server);
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/spaces/{SPACE}/permission"));
        then.status(200)
            .json_body(ok(json!({"permission": {"visibility": "custom"}})));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/spaces/{SPACE}/group"));
        then.status(200).json_body(ok(
            json!({"groups": [{"group_id": TEAM, "role": "member"}]}),
        ));
    });
    let change = server.mock(|when, then| {
        when.method(PATCH)
            .path(format!("/api/workspace/{WS}/spaces/{SPACE}/group/{TEAM}"))
            .json_body(json!({"role": "owner", "access_level": 50}));
        then.status(200).json_body(ok(json!({"group_id": TEAM})));
    });
    let ctx = ctx(&server).await;
    let refused = space_group_add(
        &ctx,
        WS,
        SPACE,
        "Team space",
        "Team",
        SpaceRole::Owner,
        false,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(refused.contains("--yes"), "{refused}");
    change.assert_calls(0);
    space_group_add(
        &ctx,
        WS,
        SPACE,
        "Team space",
        "Team",
        SpaceRole::Owner,
        true,
    )
    .await
    .unwrap();
    change.assert();
}
