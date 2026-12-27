use std::process::{Command, Stdio};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

use crate::b64::base64url_encode;
use crate::client::AppFlowyClient;
use crate::error::{Error, Result};
use crate::sha256::sha256;
use crate::terminal_paste::{Line, Paste};

pub const BROWSER_WAIT: Duration = Duration::from_secs(300);

const REQUEST_LIMIT_BYTES: usize = 64 * 1024;

const RECEIVED: &str = "appf received the answer. Close this tab and go back to the terminal.";

const NOT_RECEIVED: &str = "Sign-in failed. The terminal says why.";

const NO_CODE: &str = "the browser came back without a code";

const WRONG_ADDRESS: &str = "That is not the address this sign-in waits for. Copy the whole address, \
     starting with http://127.0.0.1, from the browser that you signed in with now, then paste it and \
     press Enter.";

const ADDRESS_WITHOUT_CODE: &str =
    "That address has no code in it. Copy the whole address, then paste it and press Enter.";

const PASTE_TOO_LONG: &str =
    "That is too long to be the address of this sign-in. Copy only the address, then paste it and \
     press Enter.";

const PASTE_RECEIVED: &str = "Address received. Signing in.";

const CODE_REFUSED: &str =
    "The server did not accept the code in that address. Copy the whole address again, paste it once \
     and press Enter. If that does not help, press Ctrl+C and start again.";

fn random_secret() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

fn email_domain(email: &str) -> Result<String> {
    match email.trim().rsplit_once('@') {
        Some((name, domain)) if !name.is_empty() && !domain.is_empty() => {
            Ok(domain.to_ascii_lowercase())
        }
        _ => Err(Error::Validation(
            "single sign-on needs an email address such as user@example.com".into(),
        )),
    }
}

fn web_address(address: &str) -> Result<String> {
    match reqwest::Url::parse(address) {
        Ok(url) if matches!(url.scheme(), "https" | "http") => Ok(url.to_string()),
        _ => Err(Error::Other(
            "The server gave a sign-in address that is not a web address; appf does not open it."
                .into(),
        )),
    }
}

pub async fn sign_in(
    client: &AppFlowyClient,
    email: &str,
    wait: Duration,
    open: impl FnOnce(&str) -> Option<Paste>,
    mut tell: impl FnMut(&'static str),
) -> Result<()> {
    let domain = email_domain(email)?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let path = format!("/callback/{}", uuid::Uuid::new_v4().simple());
    let redirect_to = format!("http://127.0.0.1:{}{path}", listener.local_addr()?.port());
    let verifier = random_secret();
    let challenge = base64url_encode(&sha256(verifier.as_bytes()));
    let address = web_address(&client.sso_url(&domain, &redirect_to, &challenge).await?)?;
    let redirect_to = reqwest::Url::parse(&redirect_to)
        .map_err(|_| Error::Other("appf could not make its return address.".into()))?;
    let mut waiting = Waiting {
        listener,
        redirect_to,
        connections: JoinSet::new(),
        paste: open(&address),
    };
    let until = tokio::time::Instant::now() + wait;
    loop {
        let received = tokio::time::timeout_at(until, receive_code(&mut waiting, &mut tell))
            .await
            .map_err(|_| no_answer(wait))??;
        if received.is_pasted {
            tell(PASTE_RECEIVED);
        }
        match client.login_with_code(&received.code, &verifier).await {
            Err(e) if received.is_pasted && !e.is_server_failure() => tell(CODE_REFUSED),
            outcome => return outcome.map(|_| ()),
        }
    }
}

struct Waiting {
    listener: TcpListener,
    redirect_to: reqwest::Url,
    connections: JoinSet<Option<Result<String>>>,
    paste: Option<Paste>,
}

struct Received {
    code: String,
    is_pasted: bool,
}

fn no_answer(wait: Duration) -> Error {
    Error::Other(format!(
        "No answer from the browser within {} seconds. If the sign-in ended on a web page \
         instead of coming back to appf, the server does not allow this return address: \
         its operator adds http://127.0.0.1:** to GOTRUE_URI_ALLOW_LIST.",
        wait.as_secs()
    ))
}

async fn receive_code(
    waiting: &mut Waiting,
    tell: &mut impl FnMut(&'static str),
) -> Result<Received> {
    let Waiting {
        listener,
        redirect_to,
        connections,
        paste,
    } = waiting;
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                connections.spawn(answer(stream, redirect_to.path().to_string()));
            }
            Some(done) = connections.join_next() => {
                if let Ok(Some(outcome)) = done {
                    return outcome.map(|code| Received { code, is_pasted: false });
                }
            }
            line = pasted_line(paste) => match line {
                Some(Line::Text(text)) if text.trim().is_empty() => {}
                Some(Line::Text(text)) => match pasted_outcome(&text, redirect_to) {
                    Ok(outcome) => {
                        return outcome.map(|code| Received { code, is_pasted: true });
                    }
                    Err(why) => tell(why),
                },
                Some(Line::TooLong) => tell(PASTE_TOO_LONG),
                None => *paste = None,
            }
        }
    }
}

async fn pasted_line(paste: &mut Option<Paste>) -> Option<Line> {
    match paste {
        Some(paste) => paste.lines.recv().await,
        None => std::future::pending().await,
    }
}

fn pasted_outcome(
    text: &str,
    redirect_to: &reqwest::Url,
) -> std::result::Result<Result<String>, &'static str> {
    let text = text.trim();
    let url = if text.starts_with("127.0.0.1:") {
        reqwest::Url::parse(&format!("http://{text}"))
    } else {
        reqwest::Url::parse(text)
    }
    .map_err(|_| WRONG_ADDRESS)?;
    if url.origin() != redirect_to.origin() || url.path() != redirect_to.path() {
        return Err(WRONG_ADDRESS);
    }
    query_outcome(&url).ok_or(ADDRESS_WITHOUT_CODE)
}

async fn answer(mut stream: TcpStream, path: String) -> Option<Result<String>> {
    let mut request = Vec::new();
    let mut chunk = [0u8; 4096];
    while !request.windows(4).any(|end| end == b"\r\n\r\n") && request.len() < REQUEST_LIMIT_BYTES {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            break;
        }
        request.extend_from_slice(chunk.get(..read)?);
    }
    let outcome = callback_outcome(&String::from_utf8_lossy(&request), &path);
    let (status, text) = match &outcome {
        Some(Ok(_)) => ("200 OK", RECEIVED),
        Some(Err(_)) => ("200 OK", NOT_RECEIVED),
        None => ("404 Not Found", "Not found."),
    };
    let page = format!("<!doctype html><meta charset=\"utf-8\"><title>appf</title><p>{text}</p>");
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{page}",
        page.len()
    );
    stream.write_all(response.as_bytes()).await.ok();
    stream.shutdown().await.ok();
    outcome
}

fn callback_outcome(request: &str, path: &str) -> Option<Result<String>> {
    let target = request.strip_prefix("GET ")?.split_whitespace().next()?;
    let url = reqwest::Url::parse(&format!("http://127.0.0.1{target}")).ok()?;
    if url.path() != path {
        return None;
    }
    Some(query_outcome(&url).unwrap_or_else(|| Err(refusal(NO_CODE))))
}

fn refusal(reason: &str) -> Error {
    Error::Other(format!("Sign-in failed: {reason}"))
}

fn query_outcome(url: &reqwest::Url) -> Option<Result<String>> {
    let value = |wanted: &str| {
        url.query_pairs()
            .find(|(name, value)| name == wanted && !value.is_empty())
            .map(|(_, value)| value.into_owned())
    };
    if let Some(code) = value("code") {
        return Some(Ok(code));
    }
    value("error_description")
        .or_else(|| value("error"))
        .map(|reason| Err(refusal(&reason)))
}

pub fn open_in_browser(url: &str) {
    let mut command = if cfg!(windows) {
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else if cfg!(target_os = "macos") {
        Command::new("open")
    } else {
        Command::new("xdg-open")
    };
    command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok();
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use httpmock::prelude::*;
    use serde_json::{json, Value};

    use super::*;

    type Seen = Arc<Mutex<Value>>;

    fn keep_body(seen: &Seen, body: &[u8]) -> bool {
        if let (Ok(value), Ok(mut seen)) = (serde_json::from_slice(body), seen.lock()) {
            *seen = value;
        }
        true
    }

    fn text(seen: &Seen, key: &str) -> String {
        seen.lock().unwrap()[key]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    async fn provider(server: &MockServer, url: &str) -> Seen {
        let seen = Seen::default();
        let kept = seen.clone();
        let url = url.to_string();
        server
            .mock_async(move |when, then| {
                when.method(POST)
                    .path("/gotrue/sso")
                    .is_true(move |request| keep_body(&kept, request.body_ref()));
                then.status(200).json_body(json!({"url": url}));
            })
            .await;
        seen
    }

    #[tokio::test]
    async fn the_code_the_browser_brings_back_is_exchanged_for_a_session() {
        let server = MockServer::start_async().await;
        let asked = provider(&server, "https://idp.example.com/saml").await;
        let exchanged = Seen::default();
        let kept = exchanged.clone();
        server
            .mock_async(move |when, then| {
                when.method(POST)
                    .path("/gotrue/token")
                    .query_param("grant_type", "pkce")
                    .is_true(move |request| keep_body(&kept, request.body_ref()));
                then.status(200).json_body(json!({
                    "access_token": "access",
                    "refresh_token": "refresh",
                    "user": {"email": "user@example.com"},
                }));
            })
            .await;
        let client = AppFlowyClient::new(None, None, server.base_url());

        let redirect = asked.clone();
        sign_in(
            &client,
            "User@Example.COM",
            Duration::from_secs(30),
            |url| {
                assert_eq!(url, "https://idp.example.com/saml");
                let redirect_to = text(&redirect, "redirect_to");
                tokio::spawn(async move {
                    let other = redirect_to.split("/callback").next().unwrap().to_string();
                    let stray = reqwest::get(format!("{other}/favicon.ico")).await.unwrap();
                    assert_eq!(stray.status().as_u16(), 404);
                    reqwest::get(format!("{redirect_to}?code=one-time"))
                        .await
                        .unwrap();
                });
                None
            },
            |_| {},
        )
        .await
        .unwrap();

        assert_eq!(client.access_token().await.as_deref(), Some("access"));
        assert_eq!(
            client.refresh_token_value().await.as_deref(),
            Some("refresh")
        );
        assert_eq!(client.email().await.as_deref(), Some("user@example.com"));
        assert_eq!(text(&asked, "domain"), "example.com");
        assert_eq!(text(&asked, "code_challenge_method"), "s256");
        assert_eq!(text(&exchanged, "auth_code"), "one-time");
        assert_eq!(
            text(&asked, "code_challenge"),
            base64url_encode(&sha256(text(&exchanged, "code_verifier").as_bytes()))
        );
    }

    #[tokio::test]
    async fn a_refusal_by_the_identity_provider_is_the_error() {
        let server = MockServer::start_async().await;
        let asked = provider(&server, "https://idp.example.com/saml").await;
        let client = AppFlowyClient::new(None, None, server.base_url());

        let err = sign_in(
            &client,
            "user@example.com",
            Duration::from_secs(30),
            |_| {
                let redirect_to = text(&asked, "redirect_to");
                tokio::spawn(async move {
                    reqwest::get(format!(
                        "{redirect_to}?error=access_denied&error_description=Not+assigned"
                    ))
                    .await
                    .unwrap();
                });
                None
            },
            |_| {},
        )
        .await
        .unwrap_err();

        assert_eq!(err.to_string(), "Sign-in failed: Not assigned");
        assert!(client.access_token().await.is_none());
    }

    #[tokio::test]
    async fn waiting_for_the_browser_ends_with_advice() {
        let server = MockServer::start_async().await;
        provider(&server, "https://idp.example.com/saml").await;
        let client = AppFlowyClient::new(None, None, server.base_url());
        let err = sign_in(
            &client,
            "user@example.com",
            Duration::from_millis(50),
            |_| None,
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("GOTRUE_URI_ALLOW_LIST"), "{err}");
    }

    #[tokio::test]
    async fn an_address_that_is_not_a_web_address_is_not_opened() {
        let server = MockServer::start_async().await;
        provider(&server, "file:///etc/passwd").await;
        let client = AppFlowyClient::new(None, None, server.base_url());
        let err = sign_in(
            &client,
            "user@example.com",
            Duration::from_secs(1),
            |_| panic!("opened"),
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("not a web address"), "{err}");
    }

    fn has_a_cut_code(body: &[u8]) -> bool {
        String::from_utf8_lossy(body).contains("cut")
    }

    fn meets_a_busy_server(body: &[u8]) -> bool {
        String::from_utf8_lossy(body).contains("busy")
    }

    async fn token_exchange(server: &MockServer) -> Seen {
        let exchanged = Seen::default();
        let kept = exchanged.clone();
        server
            .mock_async(move |when, then| {
                when.method(POST)
                    .path("/gotrue/token")
                    .is_true(|request| !has_a_cut_code(request.body_ref()))
                    .is_true(|request| !meets_a_busy_server(request.body_ref()))
                    .is_true(move |request| keep_body(&kept, request.body_ref()));
                then.status(200)
                    .json_body(json!({"access_token": "access", "refresh_token": "refresh"}));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/gotrue/token")
                    .is_true(|request| has_a_cut_code(request.body_ref()));
                then.status(403)
                    .json_body(json!({"code": 403, "msg": "invalid flow state"}));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/gotrue/token")
                    .is_true(|request| meets_a_busy_server(request.body_ref()));
                then.status(200)
                    .json_body(json!({"code": -5, "message": "the server is busy"}));
            })
            .await;
        exchanged
    }

    async fn paste_each(
        lines: impl FnOnce(&str) -> Vec<Line>,
    ) -> (Result<()>, Vec<&'static str>, Seen) {
        let server = MockServer::start_async().await;
        let asked = provider(&server, "https://idp.example.com/saml").await;
        let exchanged = token_exchange(&server).await;
        let client = AppFlowyClient::new(None, None, server.base_url());
        let mut told = Vec::new();
        let outcome = sign_in(
            &client,
            "user@example.com",
            Duration::from_secs(5),
            |_| {
                let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
                for line in lines(&text(&asked, "redirect_to")) {
                    sender.send(line).ok();
                }
                Some(Paste::from_lines(receiver))
            },
            |what| told.push(what),
        )
        .await;
        (outcome, told, exchanged)
    }

    fn typed(text: impl Into<String>) -> Line {
        Line::Text(text.into())
    }

    #[tokio::test]
    async fn the_pasted_callback_address_finishes_the_sign_in() {
        let (outcome, told, exchanged) = paste_each(|redirect_to| {
            vec![
                typed(""),
                typed("   "),
                typed(format!("  {redirect_to}?code=pasted-code \r\n")),
            ]
        })
        .await;
        outcome.unwrap();
        assert_eq!(told, [PASTE_RECEIVED]);
        assert_eq!(text(&exchanged, "auth_code"), "pasted-code");
    }

    #[tokio::test]
    async fn an_address_pasted_without_its_scheme_is_taken() {
        let (outcome, _, exchanged) = paste_each(|redirect_to| {
            vec![typed(format!(
                "{}?code=bare",
                redirect_to.trim_start_matches("http://")
            ))]
        })
        .await;
        outcome.unwrap();
        assert_eq!(text(&exchanged, "auth_code"), "bare");
    }

    #[tokio::test]
    async fn a_wrong_paste_is_refused_without_repeating_it_and_the_wait_goes_on() {
        let (outcome, told, exchanged) = paste_each(|redirect_to| {
            let port = reqwest::Url::parse(redirect_to).unwrap().port().unwrap();
            let path = redirect_to.rsplit_once("/callback/").unwrap().1;
            vec![
                typed("SECRET-words"),
                typed(format!(
                    "http://127.0.0.1:{port}/callback/other?code=SECRET-1"
                )),
                typed(format!("http://127.0.0.1:1/callback/{path}?code=SECRET-2")),
                typed(format!(
                    "http://example.com:{port}/callback/{path}?code=SECRET-3"
                )),
                typed(format!(
                    "https://127.0.0.1:{port}/callback/{path}?code=SECRET-4"
                )),
                typed(format!("{redirect_to}?state=SECRET-5")),
                Line::TooLong,
                typed(format!("{redirect_to}?code=right")),
            ]
        })
        .await;
        outcome.unwrap();
        assert_eq!(
            told,
            [
                WRONG_ADDRESS,
                WRONG_ADDRESS,
                WRONG_ADDRESS,
                WRONG_ADDRESS,
                WRONG_ADDRESS,
                ADDRESS_WITHOUT_CODE,
                PASTE_TOO_LONG,
                PASTE_RECEIVED
            ]
        );
        assert_eq!(text(&exchanged, "auth_code"), "right");
    }

    #[tokio::test]
    async fn a_pasted_code_the_server_does_not_accept_leaves_time_to_paste_again() {
        let (outcome, told, exchanged) = paste_each(|redirect_to| {
            vec![
                typed(format!("{redirect_to}?code=cut")),
                typed(format!("{redirect_to}?code=whole")),
            ]
        })
        .await;
        outcome.unwrap();
        assert_eq!(told, [PASTE_RECEIVED, CODE_REFUSED, PASTE_RECEIVED]);
        assert_eq!(text(&exchanged, "auth_code"), "whole");
    }

    #[tokio::test]
    async fn a_busy_server_is_the_error_and_not_a_wrong_code() {
        let (outcome, told, _) =
            paste_each(|redirect_to| vec![typed(format!("{redirect_to}?code=busy"))]).await;
        let error = outcome.unwrap_err().to_string();
        assert!(error.contains("the server is busy"), "{error}");
        assert_eq!(told, [PASTE_RECEIVED]);
    }

    #[tokio::test]
    async fn a_pasted_refusal_of_the_identity_provider_is_the_error() {
        let (outcome, _, _) = paste_each(|redirect_to| {
            vec![typed(format!(
                "{redirect_to}?error=access_denied&error_description=Not+assigned"
            ))]
        })
        .await;
        assert_eq!(
            outcome.unwrap_err().to_string(),
            "Sign-in failed: Not assigned"
        );
    }

    #[tokio::test]
    async fn the_browser_still_answers_when_the_terminal_input_has_ended() {
        let server = MockServer::start_async().await;
        let asked = provider(&server, "https://idp.example.com/saml").await;
        token_exchange(&server).await;
        let client = AppFlowyClient::new(None, None, server.base_url());
        sign_in(
            &client,
            "user@example.com",
            Duration::from_secs(5),
            |_| {
                let redirect_to = text(&asked, "redirect_to");
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    reqwest::get(format!("{redirect_to}?code=one-time"))
                        .await
                        .unwrap();
                });
                let (_, receiver) = tokio::sync::mpsc::unbounded_channel();
                Some(Paste::from_lines(receiver))
            },
            |_| {},
        )
        .await
        .unwrap();
    }

    #[test]
    fn the_domain_comes_from_the_email_address() {
        assert_eq!(email_domain(" user@Example.com ").unwrap(), "example.com");
        for bad in ["", "user", "@example.com", "user@"] {
            assert!(email_domain(bad).is_err(), "{bad}");
        }
    }
}
