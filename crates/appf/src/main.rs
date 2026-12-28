mod account;
mod argument_order;
mod profile;

use std::io::{IsTerminal as _, Read as _, Write as _};
use std::process::ExitCode;

use appf_core::config::{self, Credentials};
use appf_core::output::{print_json, print_table, str_field, term_safe_line};
use appf_core::sso;
use appf_core::terminal_paste::Paste;
use appf_core::{AppFlowyClient, Ctx, Error, GlobalOpts, Method, Result};
use clap::{Args, CommandFactory as _, Parser, Subcommand};
use serde_json::{json, Value};

#[derive(Debug, Parser)]
#[command(
    name = "appf",
    version = env!("APPF_VERSION"),
    about = "Command-line client for AppFlowy Cloud"
)]
struct Cli {
    #[arg(
        long,
        global = true,
        help = "Print raw JSON instead of the summary for people"
    )]
    json: bool,
    #[arg(
        short = 'w',
        long,
        global = true,
        value_name = "NAME_OR_ID",
        help = "Workspace name or id for this one command"
    )]
    workspace: Option<String>,
    #[arg(
        long,
        global = true,
        value_name = "URL",
        help = "Server address, for a self-hosted AppFlowy"
    )]
    base_url: Option<String>,
    #[arg(
        long,
        global = true,
        help = "Accept a plain http:// server address on another machine. The password and \
                the session tokens then cross the network unencrypted"
    )]
    allow_http: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    #[command(about = "Sign in and save the session (tokens only, never the password)")]
    Login(LoginArgs),
    #[command(about = "End the session on the server and delete the saved one")]
    Logout,
    #[command(about = "Show who is signed in")]
    Whoami,
    #[command(about = "Show or set the default workspace")]
    Use {
        #[arg(help = "Workspace name or id. Leave out to show the current default")]
        name: Option<String>,
    },
    #[command(about = "List the workspaces of this account")]
    Workspaces,
    #[command(subcommand, about = "Change the workspace")]
    Workspace(account::WorkspaceCmd),
    #[command(
        about = "Show the account and the settings of Settings > Account & App: date and time format, first day of the week, language, time zone"
    )]
    Account {
        #[command(subcommand)]
        cmd: Option<account::AccountCmd>,
    },
    #[command(
        about = "Show your profile in this workspace, as Settings > Profile: display name, About me, banner"
    )]
    Profile {
        #[command(subcommand)]
        cmd: Option<profile::ProfileCmd>,
    },
    #[command(about = "Check that the server answers, and show its version")]
    Health,
    #[command(flatten)]
    Folder(appf_folder::Cmd),
    #[command(flatten)]
    Doc(appf_doc::Cmd),
    #[command(flatten)]
    Db(appf_db::Cmd),
    #[command(flatten)]
    File(appf_file::Cmd),
    #[command(flatten)]
    Sync(appf_sync::Cmd),
    #[command(flatten)]
    Share(appf_share::Cmd),
}

#[derive(Debug, Args)]
struct LoginArgs {
    #[arg(
        long,
        help = "Email address. Asked for when left out. The password is asked for on a \
                terminal; a script gives it on standard input (`appf login --email \
                user@example.com < password-file`) or in APPFLOWY_PASSWORD"
    )]
    email: Option<String>,
    #[arg(
        long,
        conflicts_with = "token_file",
        help = "Sign in with single sign-on (SAML) in the browser. The domain of the email \
                address picks the identity provider. On a terminal, the address a browser on \
                another computer ends on can be pasted while appf waits"
    )]
    sso: bool,
    #[arg(
        long,
        value_name = "FILE",
        conflicts_with = "email",
        help = "Sign in with a token instead of a password, for accounts that use \
                single sign-on. FILE holds either the access token, or the JSON that \
                the web app keeps under `token` in its local storage. `-` reads it \
                from standard input"
    )]
    token_file: Option<String>,
}

fn asks_for_json(args: impl Iterator<Item = std::ffi::OsString>) -> bool {
    args.take_while(|arg| arg != "--")
        .any(|arg| arg == "--json")
}

fn usage_error(err: &clap::Error) -> String {
    let text = err.render().to_string();
    let text = text.trim();
    text.strip_prefix("error: ").unwrap_or(text).to_string()
}

#[tokio::main]
async fn main() -> ExitCode {
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let args = argument_order::with_the_options_before_a_list(
        Cli::command(),
        std::env::args_os().collect(),
    );
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(err) if err.use_stderr() && asks_for_json(std::env::args_os().skip(1)) => {
            eprintln!("{}", json!({"error": usage_error(&err)}));
            return ExitCode::from(2);
        }
        Err(err) => err.exit(),
    };
    let json_out = cli.json;
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if json_out {
                eprintln!("{}", json!({"error": err.to_string()}));
            } else {
                eprintln!("error: {}", appf_core::output::term_safe(&err.to_string()));
            }
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<()> {
    let ctx = Ctx::connect(GlobalOpts {
        json: cli.json,
        workspace: cli.workspace,
        base_url: cli.base_url,
        allow_http: cli.allow_http,
    })
    .await?;
    let logging_out = matches!(cli.command, Command::Logout);
    let result = dispatch(&ctx, cli.command).await;
    if logging_out {
        return result;
    }
    let saved = ctx.persist().await;
    result.and(saved)
}

async fn dispatch(ctx: &Ctx, command: Command) -> Result<()> {
    match command {
        Command::Login(args) => return cmd_login(ctx, &args).await,
        Command::Logout => return cmd_logout(ctx).await,
        Command::Health => return cmd_health(ctx).await,
        _ => {}
    }
    ctx.require_auth().await?;
    match command {
        Command::Login(_) | Command::Logout | Command::Health => unreachable!("handled above"),
        Command::Whoami => cmd_whoami(ctx).await,
        Command::Use { name } => cmd_use(ctx, name.as_deref()).await,
        Command::Workspaces => cmd_workspaces(ctx).await,
        Command::Workspace(account::WorkspaceCmd::Rename { name }) => {
            account::workspace_rename(ctx, &name).await
        }
        Command::Account { cmd: None } => account::account_show(ctx).await,
        Command::Account {
            cmd: Some(account::AccountCmd::Set(args)),
        } => account::account_set(ctx, &args).await,
        Command::Profile { cmd: None } => profile::profile_show(ctx).await,
        Command::Profile {
            cmd: Some(profile::ProfileCmd::Set(args)),
        } => profile::profile_set(ctx, &args).await,
        Command::Folder(cmd) => appf_folder::run(ctx, cmd).await,
        Command::Doc(cmd) => appf_doc::run(ctx, cmd).await,
        Command::Db(cmd) => appf_db::run(ctx, cmd).await,
        Command::File(cmd) => appf_file::run(ctx, cmd).await,
        Command::Sync(cmd) => appf_sync::run(ctx, cmd).await,
        Command::Share(cmd) => appf_share::run(ctx, cmd).await,
    }
}

fn prompt_line(prompt: &str) -> Result<String> {
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn parse_token_input(text: &str) -> Result<(String, Option<String>)> {
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err(Error::Validation("the token input is empty".into()));
    }
    if text.starts_with('{') {
        let value: Value = serde_json::from_str(text)?;
        let access = str_field(&value, "access_token", "");
        if access.is_empty() {
            return Err(Error::Validation(
                "the token JSON has no access_token".into(),
            ));
        }
        let refresh = value
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        return Ok((access.to_string(), refresh));
    }
    let token = text.trim_matches('"');
    if token.split('.').count() != 3 {
        return Err(Error::Validation(
            "the token input is neither JSON nor an access token".into(),
        ));
    }
    Ok((token.to_string(), None))
}

async fn login_email(client: &AppFlowyClient, args: &LoginArgs) -> Result<String> {
    match args.email.clone().or(client.email().await) {
        Some(email) => Ok(email),
        None => prompt_line("Email: "),
    }
}

async fn sign_in_with_token(client: &AppFlowyClient, source: &str) -> Result<()> {
    let text = if source == "-" {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        text
    } else {
        std::fs::read_to_string(source)?
    };
    let (access, refresh) = parse_token_input(&text)?;
    client.set_access_token(Some(access)).await;
    client.set_refresh_token(refresh).await;
    let profile = client
        .request(Method::GET, "/api/user/profile", None, None)
        .await?;
    client
        .set_email(
            profile
                .get("email")
                .and_then(Value::as_str)
                .map(str::to_string),
        )
        .await;
    Ok(())
}

async fn sign_in_with_password(client: &AppFlowyClient, args: &LoginArgs) -> Result<()> {
    let email = login_email(client, args).await?;
    let password = match client.password().await {
        Some(password) => password,
        None if std::io::stdin().is_terminal() => rpassword::prompt_password_stderr("Password: ")?,
        None => prompt_line("")?,
    };
    client.set_email(Some(email)).await;
    client.set_password(Some(password)).await;
    client.login_locked().await?;
    Ok(())
}

const PASTE_HINT: &str = "If the browser is on another computer, it ends on a page that does not \
     load, with an address that starts with http://127.0.0.1. Copy that whole address, paste it here \
     and press Enter. It is not shown.";

async fn sign_in_with_browser(
    current: &AppFlowyClient,
    args: &LoginArgs,
) -> Result<AppFlowyClient> {
    let email = login_email(current, args).await?;
    let client = AppFlowyClient::new(None, None, current.base_url().await);
    client.set_email(Some(email.clone())).await;
    sso::sign_in(
        &client,
        &email,
        sso::BROWSER_WAIT,
        |url| {
            let paste = Paste::start();
            eprintln!("Opening the browser to sign in. If it does not open, go to:\n{url}");
            if paste.is_some() {
                eprintln!("{PASTE_HINT}");
            }
            sso::open_in_browser(url);
            paste
        },
        |what| eprintln!("{what}"),
    )
    .await?;
    Ok(client)
}

async fn cmd_login(ctx: &Ctx, args: &LoginArgs) -> Result<()> {
    let client = if args.sso {
        sign_in_with_browser(&ctx.client, args).await?
    } else {
        match &args.token_file {
            Some(source) => sign_in_with_token(&ctx.client, source).await?,
            None => sign_in_with_password(&ctx.client, args).await?,
        }
        ctx.client.clone()
    };
    config::save_credentials(&Credentials {
        email: client.email().await,
        base_url: Some(client.base_url().await),
        access_token: client.access_token().await,
        refresh_token: client.refresh_token_value().await,
    })?;
    if let Some(warning) = config::missing_reader_check_warning(config::CHECKS_WHO_CAN_READ) {
        eprintln!("warning: {warning}");
    }
    let email = client.email().await.unwrap_or_default();
    let base_url = client.base_url().await;
    if ctx.json {
        print_json(&json!({
            "email": email,
            "base_url": base_url,
            "credentials_file": config::credentials_path(),
        }));
    } else {
        println!("Signed in as {} at {base_url}", term_safe_line(&email));
        println!("Session saved to {}", config::credentials_path().display());
    }
    Ok(())
}

const SESSION_NOT_ENDED: &str = "not ended (the server refused or did not answer)";

async fn end_session(client: &AppFlowyClient) -> &'static str {
    match client
        .request_bytes_ext(Method::POST, "/gotrue/logout?scope=local", None, None, &[])
        .await
    {
        Ok(_) => "ended",
        Err(_) => SESSION_NOT_ENDED,
    }
}

async fn cmd_logout(ctx: &Ctx) -> Result<()> {
    let mut server = "no session";
    if ctx.client.access_token().await.is_some() {
        server = end_session(&ctx.client).await;
    } else {
        match ctx.client_for_session_saved_at_another_server().await {
            Ok(Some(client)) => server = end_session(&client).await,
            Ok(None) => {}
            Err(_) => server = SESSION_NOT_ENDED,
        }
    }
    let removed = config::delete_credentials()?;
    if ctx.json {
        print_json(&json!({"server_session": server, "credentials_file_removed": removed}));
    } else {
        println!("Session on the server: {server}");
        println!(
            "{}",
            if removed {
                "Saved session deleted."
            } else {
                "There was no saved session."
            }
        );
    }
    Ok(())
}

async fn cmd_whoami(ctx: &Ctx) -> Result<()> {
    let (profile, has_profile) = match ctx.get("/api/user/profile", &[]).await {
        Ok(profile) => (profile, true),
        Err(_) => (ctx.get("/gotrue/user", &[]).await?, false),
    };
    if ctx.json {
        print_json(&profile);
        return Ok(());
    }
    println!("{}", term_safe_line(str_field(&profile, "email", "?")));
    if has_profile {
        println!("name: {}", term_safe_line(str_field(&profile, "name", "")));
        if let Some(uid) = profile.get("uid") {
            println!("uid: {}", term_safe_line(&uid.to_string()));
        }
    } else {
        println!("This account has no AppFlowy profile yet.");
    }
    println!("server: {}", ctx.client.base_url().await);
    Ok(())
}

async fn cmd_use(ctx: &Ctx, target: Option<&str>) -> Result<()> {
    let mut saved = config::load_config();
    let Some(target) = target else {
        match saved.workspace.as_deref().filter(|w| !w.is_empty()) {
            Some(current) => println!("{}", term_safe_line(current)),
            None => println!("(no default workspace)"),
        }
        return Ok(());
    };
    let workspace = ctx.resolve_workspace(target).await?;
    let id = str_field(&workspace, "workspace_id", "").to_string();
    let name = str_field(&workspace, "workspace_name", &id).to_string();
    saved.workspace = Some(id.clone());
    config::save_config(&saved)?;
    if ctx.json {
        print_json(&json!({"workspace_id": id, "workspace_name": name}));
    } else {
        println!(
            "Default workspace: {} ({})",
            term_safe_line(&name),
            term_safe_line(&id)
        );
    }
    Ok(())
}

async fn cmd_workspaces(ctx: &Ctx) -> Result<()> {
    let workspaces = ctx.workspaces().await?;
    if ctx.json {
        print_json(&Value::Array(workspaces));
        return Ok(());
    }
    let current = config::load_config().workspace.unwrap_or_default();
    let rows: Vec<Vec<String>> = workspaces
        .iter()
        .map(|ws| {
            let id = str_field(ws, "workspace_id", "");
            let name = str_field(ws, "workspace_name", "");
            let mark =
                if !current.is_empty() && (current == id || current.eq_ignore_ascii_case(name)) {
                    "*"
                } else {
                    ""
                };
            vec![
                mark.to_string(),
                name.to_string(),
                id.to_string(),
                ws.get("member_count")
                    .map(Value::to_string)
                    .unwrap_or_default(),
            ]
        })
        .collect();
    print_table(&["", "NAME", "ID", "MEMBERS"], &rows);
    Ok(())
}

async fn cmd_health(ctx: &Ctx) -> Result<()> {
    let base_url = ctx.client.base_url().await;
    let (api, auth, info) = tokio::join!(
        ctx.client
            .request_bytes_ext(Method::GET, "/api/health", None, None, &[]),
        ctx.get("/gotrue/health", &[]),
        ctx.get("/api/server-info", &[]),
    );
    let api = api.map(|r| r.status == 200);
    let info = info.ok();
    let version = info
        .as_ref()
        .map(|i| str_field(i, "version", "").to_string())
        .unwrap_or_default();
    let api_ok = matches!(api, Ok(true));
    let auth_ok = auth.is_ok();
    if ctx.json {
        print_json(&json!({
            "base_url": base_url,
            "api": api_ok,
            "auth": auth_ok,
            "version": version,
            "server_info": info,
        }));
    } else {
        println!("server:  {base_url}");
        println!("api:     {}", if api_ok { "ok" } else { "FAILED" });
        println!("sign-in: {}", if auth_ok { "ok" } else { "FAILED" });
        if !version.is_empty() {
            println!("version: {}", term_safe_line(&version));
        }
    }
    if api_ok && auth_ok {
        Ok(())
    } else {
        let detail = api
            .err()
            .or(auth.err())
            .map(|e| e.to_string())
            .unwrap_or_default();
        Err(Error::Other(format!(
            "the server at {base_url} is not healthy. {detail}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn health_is_ok_when_the_api_and_the_sign_in_service_answer_and_fails_when_one_does_not()
    {
        use httpmock::prelude::*;

        let server = MockServer::start_async().await;
        let api = server
            .mock_async(|when, then| {
                when.method(GET).path("/api/health");
                then.status(200).body("ok");
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/gotrue/health");
                then.status(200).json_body(json!({"name": "GoTrue"}));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/api/server-info");
                then.status(200)
                    .json_body(json!({"code": 0, "data": {"version": "1.2.3"}}));
            })
            .await;
        let client = appf_core::AppFlowyClient::new(None, None, server.base_url());
        client.set_access_token(Some("t".into())).await;
        let ctx = Ctx::for_test(client, true, None);
        cmd_health(&ctx).await.unwrap();
        api.delete_async().await;
        let err = cmd_health(&ctx).await.unwrap_err();
        assert!(err.to_string().contains("is not healthy"), "{err}");
    }

    #[test]
    fn token_input_bare_jwt() {
        let (access, refresh) = parse_token_input(" aaa.bbb.ccc\n").unwrap();
        assert_eq!(access, "aaa.bbb.ccc");
        assert!(refresh.is_none());
    }

    #[test]
    fn token_input_web_json() {
        let (access, refresh) =
            parse_token_input(r#"{"access_token":"a.b.c","refresh_token":"r1","expires_at":1}"#)
                .unwrap();
        assert_eq!(access, "a.b.c");
        assert_eq!(refresh.as_deref(), Some("r1"));
    }

    #[test]
    fn token_input_rejects_junk() {
        assert!(parse_token_input("hello").is_err());
        assert!(parse_token_input("").is_err());
        assert!(parse_token_input(r#"{"refresh_token":"r"}"#).is_err());
    }

    #[test]
    fn json_is_asked_for_only_before_two_hyphens() {
        let asks = |args: &[&str]| asks_for_json(args.iter().map(std::ffi::OsString::from));
        assert!(asks(&["doc", "get", "--json"]));
        assert!(!asks(&["doc", "get", "--", "--json"]));
        assert!(!asks(&["doc", "get"]));
    }

    #[test]
    fn a_usage_error_keeps_its_text_without_the_label() {
        let err = Cli::try_parse_from(["appf", "--json", "doc", "fly"]).unwrap_err();
        let text = usage_error(&err);
        assert!(text.starts_with("unrecognized subcommand 'fly'"), "{text}");
    }

    #[test]
    fn single_sign_on_and_a_token_file_exclude_each_other() {
        assert!(
            Cli::try_parse_from(["appf", "login", "--sso", "--email", "user@example.com"]).is_ok()
        );
        assert!(Cli::try_parse_from(["appf", "login", "--sso", "--token-file", "-"]).is_err());
    }

    #[test]
    fn account_set_needs_a_setting_and_workspace_rename_a_name() {
        assert!(Cli::try_parse_from(["appf", "account"]).is_ok());
        assert!(Cli::try_parse_from(["appf", "account", "set"]).is_err());
        assert!(Cli::try_parse_from(["appf", "account", "set", "--date-format", "iso"]).is_ok());
        assert!(Cli::try_parse_from(["appf", "workspace", "rename"]).is_err());
        assert!(Cli::try_parse_from(["appf", "workspace", "rename", "Team"]).is_ok());
    }

    #[test]
    fn profile_set_needs_a_change_and_one_banner() {
        assert!(Cli::try_parse_from(["appf", "profile"]).is_ok());
        assert!(Cli::try_parse_from(["appf", "profile", "set"]).is_err());
        assert!(Cli::try_parse_from(["appf", "profile", "set", "--about", ""]).is_ok());
        assert!(Cli::try_parse_from([
            "appf",
            "profile",
            "set",
            "--banner",
            "blue",
            "--banner-url",
            "https://example.com/a.png"
        ])
        .is_err());
        let one_of = |first: &str, second: &str| {
            Cli::try_parse_from(["appf", "profile", "set", first, "x", second, "y"]).is_err()
        };
        assert!(one_of("--avatar", "--avatar-file"));
        assert!(Cli::try_parse_from(["appf", "profile", "set", "--remove-avatar"]).is_ok());
        assert!(Cli::try_parse_from([
            "appf",
            "profile",
            "set",
            "--remove-avatar",
            "--avatar",
            "x"
        ])
        .is_err());
        assert!(one_of("--banner-file", "--banner-url"));
        assert!(Cli::try_parse_from([
            "appf",
            "profile",
            "set",
            "--banner",
            "blue",
            "--banner-file",
            "y"
        ])
        .is_err());
        assert!(Cli::try_parse_from([
            "appf",
            "profile",
            "set",
            "--avatar",
            "🦊",
            "--banner-file",
            "y"
        ])
        .is_ok());
    }

    #[tokio::test]
    async fn a_workspace_is_renamed_as_the_web_app_renames_it() {
        use httpmock::prelude::*;

        let server = MockServer::start_async().await;
        let renamed = server
            .mock_async(|when, then| {
                when.method(PATCH).path("/api/workspace").json_body(json!({
                    "workspace_id": "a0000001-0000-4000-8000-000000000001",
                    "workspace_name": "Team Room",
                }));
                then.status(200).json_body(json!({"code": 0}));
            })
            .await;
        let client = appf_core::AppFlowyClient::new(None, None, server.base_url());
        client.set_access_token(Some("t".into())).await;
        let ctx = Ctx::for_test(
            client,
            true,
            Some("a0000001-0000-4000-8000-000000000001".into()),
        );
        account::workspace_rename(&ctx, "Team Room").await.unwrap();
        renamed.assert();
        assert!(account::workspace_rename(&ctx, "  ").await.is_err());
    }

    fn parsed(line: &[&str]) -> clap::error::Result<Cli> {
        let args = line.iter().map(std::ffi::OsString::from).collect();
        Cli::try_parse_from(argument_order::with_the_options_before_a_list(
            Cli::command(),
            args,
        ))
    }

    fn block_ids_workspace_and_json(line: &[&str]) -> (Vec<String>, Option<String>, bool) {
        let cli = parsed(line).unwrap();
        let Command::Doc(appf_doc::Cmd::Doc(appf_doc::DocCmd::RmBlock { block_ids, .. })) =
            cli.command
        else {
            panic!("not doc rm-block");
        };
        (block_ids, cli.workspace, cli.json)
    }

    #[test]
    fn an_option_after_a_list_of_dashed_values_is_the_option() {
        let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let team = Some("Team".to_string());
        for line in [
            &[
                "appf", "doc", "rm-block", "P", "a", "-b", "-w", "Team", "--json",
            ][..],
            &[
                "appf",
                "doc",
                "rm-block",
                "P",
                "a",
                "--workspace=Team",
                "--json",
                "-b",
            ],
            &[
                "appf", "doc", "rm-block", "P", "a", "-w=Team", "-b", "--json",
            ],
            &[
                "appf", "-w", "Team", "doc", "--json", "rm-block", "P", "a", "-b",
            ],
            &[
                "appf", "--json", "doc", "rm-block", "-w", "Team", "P", "a", "--", "-b",
            ],
        ] {
            assert_eq!(
                block_ids_workspace_and_json(line),
                (ids(&["a", "-b"]), team.clone(), true),
                "{line:?}"
            );
        }
    }

    #[test]
    fn after_two_hyphens_an_option_is_a_value_of_the_list() {
        let found = block_ids_workspace_and_json(&[
            "appf", "doc", "rm-block", "P", "a", "--", "-w", "--json",
        ]);
        let ids = ["a", "-w", "--json"].map(str::to_string).to_vec();
        assert_eq!(found, (ids, None, false));
    }

    #[test]
    fn an_id_that_starts_with_the_letter_of_an_option_stays_an_id() {
        let found = block_ids_workspace_and_json(&["appf", "doc", "rm-block", "P", "a", "-wXyZ"]);
        assert_eq!(
            found,
            (vec!["a".to_string(), "-wXyZ".to_string()], None, false)
        );
    }

    #[test]
    fn an_option_without_its_value_or_a_request_for_help_is_answered_after_a_list() {
        use clap::error::ErrorKind;
        let kind = |line: &[&str]| parsed(line).unwrap_err().kind();
        let help = kind(&["appf", "doc", "rm-block", "P", "a", "--help"]);
        assert_eq!(help, ErrorKind::DisplayHelp);
        for line in [
            &["appf", "doc", "rm-block", "P", "a", "-w"][..],
            &["appf", "doc", "rm-block", "P", "a", "b", "-w"],
            &["appf", "doc", "rm-block", "P", "a", "b", "-w", "--", "c"],
            &["appf", "doc", "rm-block", "P", "a", "b", "--base-url"],
            &[
                "appf", "db", "field", "option", "add", "D", "F", "a", "b", "-w",
            ],
        ] {
            let error = parsed(line).unwrap_err().to_string();
            assert!(
                error.contains("a value is required for"),
                "{line:?}: {error}"
            );
        }
        assert!(parsed(&["appf"]).is_err());
        assert!(parsed(&[]).is_err());
    }

    #[test]
    fn an_option_after_the_names_of_new_options_is_not_a_name() {
        let cli = parsed(&[
            "appf", "db", "field", "option", "add", "D", "F", "Low", "-x", "-w", "Team",
        ])
        .unwrap();
        assert_eq!(cli.workspace.as_deref(), Some("Team"));
        let command = format!("{:?}", cli.command);
        assert!(command.contains(r#"names: ["Low", "-x"]"#), "{command}");
    }

    #[test]
    fn command_line_is_consistent() {
        Cli::command().debug_assert();
    }
}
