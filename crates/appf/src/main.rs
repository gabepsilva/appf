//! `appf`: a command-line client for AppFlowy Cloud.
//!
//! This file holds the command line itself and the session commands (login,
//! logout, whoami, use, workspaces, health). Every other command lives in its
//! own crate and is joined in below.

use std::io::{IsTerminal as _, Read as _, Write as _};
use std::process::ExitCode;

use appf_core::config::{self, Credentials};
use appf_core::output::{print_json, print_table, str_field};
use appf_core::{Ctx, Error, GlobalOpts, Method, Result};
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};

#[derive(Debug, Parser)]
#[command(name = "appf", version, about = "Command-line client for AppFlowy Cloud")]
struct Cli {
    /// Print raw JSON instead of the summary for people.
    #[arg(long, global = true)]
    json: bool,
    /// Workspace name or id for this one command.
    #[arg(short = 'w', long, global = true, value_name = "NAME_OR_ID")]
    workspace: Option<String>,
    /// Server address, for a self-hosted AppFlowy.
    #[arg(long, global = true, value_name = "URL")]
    base_url: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Sign in and save the session (tokens only, never the password).
    Login(LoginArgs),
    /// End the session on the server and delete the saved one.
    Logout,
    /// Show who is signed in.
    Whoami,
    /// Show or set the default workspace.
    Use {
        /// Workspace name or id. Leave out to show the current default.
        name: Option<String>,
    },
    /// List the workspaces of this account.
    Workspaces,
    /// Check that the server answers, and show its version.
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
}

#[derive(Debug, Args)]
struct LoginArgs {
    /// Email address. Asked for when left out.
    #[arg(long)]
    email: Option<String>,
    /// Password. Asked for when left out; this way it stays out of the shell
    /// history.
    #[arg(long)]
    password: Option<String>,
    /// Sign in with a token instead of a password, for accounts that use
    /// single sign-on. FILE holds either the access token, or the JSON that
    /// the web app keeps under `token` in its local storage. `-` reads it
    /// from standard input.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["email", "password"])]
    token_file: Option<String>,
}

#[tokio::main]
async fn main() -> ExitCode {
    // Let a closed pipe (`appf tree | head`) end the program quietly, the
    // way other command-line tools do, instead of a panic in `println!`.
    #[cfg(unix)]
    // SAFETY: called once at start, before any other thread prints.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let cli = Cli::parse();
    let json_out = cli.json;
    let ctx = Ctx::connect(GlobalOpts {
        json: cli.json,
        workspace: cli.workspace,
        base_url: cli.base_url,
    })
    .await;
    let result = dispatch(&ctx, cli.command).await;
    // Keep a refreshed session even when the command itself failed.
    let saved = ctx.persist().await;
    match result.and(saved) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if json_out {
                eprintln!("{}", json!({"error": err.to_string()}));
            } else {
                eprintln!("error: {err}");
            }
            ExitCode::FAILURE
        }
    }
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
        Command::Folder(cmd) => appf_folder::run(ctx, cmd).await,
        Command::Doc(cmd) => appf_doc::run(ctx, cmd).await,
        Command::Db(cmd) => appf_db::run(ctx, cmd).await,
        Command::File(cmd) => appf_file::run(ctx, cmd).await,
        Command::Sync(cmd) => appf_sync::run(ctx, cmd).await,
    }
}

fn prompt_line(prompt: &str) -> Result<String> {
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

/// The session in a token file: a bare access token, or JSON with
/// `access_token` and maybe `refresh_token`.
fn parse_token_input(text: &str) -> Result<(String, Option<String>)> {
    let text = text.trim();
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

async fn cmd_login(ctx: &Ctx, args: &LoginArgs) -> Result<()> {
    let client = &ctx.client;
    if let Some(source) = &args.token_file {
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
        // Prove the token before saving it. The profile also gives the email.
        let profile = client
            .request(Method::GET, "/api/user/profile", None, None)
            .await?;
        client
            .set_email(profile.get("email").and_then(Value::as_str).map(str::to_string))
            .await;
    } else {
        let email = match args.email.clone().or(client.email().await) {
            Some(email) => email,
            None => prompt_line("Email: ")?,
        };
        let password = match args.password.clone().or(client.password().await) {
            Some(password) => password,
            None if std::io::stdin().is_terminal() => {
                rpassword::prompt_password_stderr("Password: ")?
            }
            None => prompt_line("")?,
        };
        client.set_email(Some(email)).await;
        client.set_password(Some(password)).await;
        client.login_locked().await?;
    }
    config::save_credentials(&Credentials {
        email: client.email().await,
        base_url: Some(client.base_url().await),
        access_token: client.access_token().await,
        refresh_token: client.refresh_token_value().await,
    })?;
    let email = client.email().await.unwrap_or_default();
    let base_url = client.base_url().await;
    if ctx.json {
        print_json(&json!({
            "email": email,
            "base_url": base_url,
            "credentials_file": config::credentials_path(),
        }));
    } else {
        println!("Signed in as {email} at {base_url}");
        println!("Session saved to {}", config::credentials_path().display());
    }
    Ok(())
}

async fn cmd_logout(ctx: &Ctx) -> Result<()> {
    // End this one session on the server. A dead or missing session is fine:
    // the goal is that the saved one is gone.
    let mut server = "no session";
    if ctx.client.access_token().await.is_some() {
        server = match ctx
            .client
            .request_bytes_ext(Method::POST, "/gotrue/logout?scope=local", None, None, &[])
            .await
        {
            Ok(_) => "ended",
            Err(_) => "not ended (the server refused or did not answer)",
        };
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
    // An account that never opened AppFlowy has no profile yet; the sign-in
    // service still knows it.
    let (profile, has_profile) = match ctx.get("/api/user/profile", &[]).await {
        Ok(profile) => (profile, true),
        Err(_) => (ctx.get("/gotrue/user", &[]).await?, false),
    };
    if ctx.json {
        print_json(&profile);
        return Ok(());
    }
    println!("{}", str_field(&profile, "email", "?"));
    if has_profile {
        println!("name: {}", str_field(&profile, "name", ""));
        if let Some(uid) = profile.get("uid") {
            println!("uid: {uid}");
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
            Some(current) => println!("{current}"),
            None => println!("(no default workspace)"),
        }
        return Ok(());
    };
    let workspace = ctx.resolve_workspace(target).await?;
    let id = str_field(&workspace, "workspace_id", "").to_string();
    let name = str_field(&workspace, "workspace_name", &id).to_string();
    // Save the id: a name can be renamed or become ambiguous later.
    saved.workspace = Some(id.clone());
    config::save_config(&saved)?;
    if ctx.json {
        print_json(&json!({"workspace_id": id, "workspace_name": name}));
    } else {
        println!("Default workspace: {name} ({id})");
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
            let mark = if !current.is_empty() && (current == id || current.eq_ignore_ascii_case(name)) {
                "*"
            } else {
                ""
            };
            vec![
                mark.to_string(),
                name.to_string(),
                id.to_string(),
                ws.get("member_count").map(Value::to_string).unwrap_or_default(),
            ]
        })
        .collect();
    print_table(&["", "NAME", "ID", "MEMBERS"], &rows);
    Ok(())
}

async fn cmd_health(ctx: &Ctx) -> Result<()> {
    let base_url = ctx.client.base_url().await;
    // `/api/health` answers plain text, so it goes through the raw request.
    let api = ctx
        .client
        .request_bytes_ext(Method::GET, "/api/health", None, None, &[])
        .await
        .map(|r| r.status == 200);
    let auth = ctx.get("/gotrue/health", &[]).await;
    let info = ctx.get("/api/server-info", &[]).await.ok();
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
            println!("version: {version}");
        }
    }
    if api_ok && auth_ok {
        Ok(())
    } else {
        let detail = api.err().or(auth.err()).map(|e| e.to_string()).unwrap_or_default();
        Err(Error::Other(format!("the server at {base_url} is not healthy. {detail}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_input_bare_jwt() {
        let (access, refresh) = parse_token_input(" aaa.bbb.ccc\n").unwrap();
        assert_eq!(access, "aaa.bbb.ccc");
        assert!(refresh.is_none());
    }

    #[test]
    fn token_input_web_json() {
        let (access, refresh) =
            parse_token_input(r#"{"access_token":"a.b.c","refresh_token":"r1","expires_at":1}"#).unwrap();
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
    fn command_line_is_consistent() {
        use clap::CommandFactory as _;
        Cli::command().debug_assert();
    }
}
