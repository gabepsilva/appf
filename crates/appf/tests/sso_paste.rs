#![cfg(unix)]

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _};
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use httpmock::prelude::*;
use serde_json::{json, Value};

const PATIENCE: Duration = Duration::from_secs(30);
const EXCHANGE_TAKES: Duration = Duration::from_millis(400);
const ENDED_BY_CONTROL_C: i32 = 128 + libc::SIGINT;
const SHELL_THAT_KEEPS_THE_TERMINAL_OPEN: &str =
    r#"trap : INT; "$@"; echo "$?." > "$0"; exec /bin/sleep 300"#;

fn binary() -> PathBuf {
    match std::env::var_os("APPF_BIN") {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(env!("CARGO_BIN_EXE_appf")),
    }
}

fn pseudo_terminal() -> (File, File) {
    let (mut near, mut far) = (0, 0);
    let opened = unsafe {
        libc::openpty(
            &mut near,
            &mut far,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(opened, 0, "a pseudo terminal opens");
    unsafe {
        libc::fcntl(near, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(far, libc::F_SETFD, libc::FD_CLOEXEC);
        (File::from_raw_fd(near), File::from_raw_fd(far))
    }
}

fn echo_and_line_mode(terminal: &File) -> (bool, bool) {
    let mut settings = unsafe { std::mem::zeroed::<libc::termios>() };
    assert_eq!(
        unsafe { libc::tcgetattr(terminal.as_raw_fd(), &mut settings) },
        0
    );
    (
        settings.c_lflag & libc::ECHO != 0,
        settings.c_lflag & libc::ICANON != 0,
    )
}

#[derive(Clone, Copy)]
enum Input {
    Terminal,
    Closed,
}

struct SignIn {
    shell: Child,
    keyboard: File,
    terminal: File,
    screen: Arc<Mutex<Vec<u8>>>,
    redirect_to: String,
    config: tempfile::TempDir,
    _server: MockServer,
}

impl SignIn {
    fn start(input: Input) -> Self {
        let server = MockServer::start();
        let asked = Arc::new(Mutex::new(Value::Null));
        let kept = asked.clone();
        server.mock(move |when, then| {
            when.method(POST)
                .path("/gotrue/sso")
                .is_true(move |request| {
                    if let (Ok(body), Ok(mut kept)) =
                        (serde_json::from_slice(request.body_ref()), kept.lock())
                    {
                        *kept = body;
                    }
                    true
                });
            then.status(200)
                .json_body(json!({"url": "https://idp.example.com/saml"}));
        });
        server.mock(|when, then| {
            when.method(POST).path("/gotrue/token");
            then.status(200).delay(EXCHANGE_TAKES).json_body(json!({
                "access_token": "MADE-UP-ACCESS",
                "refresh_token": "MADE-UP-REFRESH",
                "user": {"email": "user@example.com"},
            }));
        });
        let config = tempfile::tempdir().unwrap();
        let (keyboard, terminal) = pseudo_terminal();
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", SHELL_THAT_KEEPS_THE_TERMINAL_OPEN])
            .arg(config.path().join("status"))
            .arg(binary())
            .env_clear()
            .env("APPF_CONFIG_DIR", config.path())
            .env("HOME", config.path())
            .env("PATH", config.path())
            .args(["--base-url", &server.base_url()])
            .args(["login", "--sso", "--email", "user@example.com"])
            .stdin(match input {
                Input::Terminal => Stdio::from(terminal.try_clone().unwrap()),
                Input::Closed => Stdio::null(),
            })
            .stdout(terminal.try_clone().unwrap())
            .stderr(Stdio::from(terminal.try_clone().unwrap()));
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(1, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let shell = command.spawn().expect("the shell starts");
        let screen = Arc::new(Mutex::new(Vec::new()));
        let shown = screen.clone();
        let mut reader = keyboard.try_clone().unwrap();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 1024];
            while let Ok(read @ 1..) = reader.read(&mut chunk) {
                shown.lock().unwrap().extend_from_slice(&chunk[..read]);
            }
        });
        let mut sign_in = Self {
            shell,
            keyboard,
            terminal,
            screen,
            redirect_to: String::new(),
            config,
            _server: server,
        };
        sign_in.wait_for_text(match input {
            Input::Terminal => "paste it here",
            Input::Closed => "https://idp.example.com/saml",
        });
        sign_in.redirect_to = asked.lock().unwrap()["redirect_to"]
            .as_str()
            .unwrap()
            .to_string();
        sign_in
    }

    fn screen(&self) -> String {
        String::from_utf8_lossy(&self.screen.lock().unwrap()).into_owned()
    }

    fn wait_for_text(&mut self, text: &str) {
        let until = Instant::now() + PATIENCE;
        while !self.screen().contains(text) {
            if Instant::now() > until {
                self.shell.kill().ok();
                panic!("no {text:?} on the screen:\n{}", self.screen());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn type_in(&mut self, text: &str) {
        self.keyboard.write_all(text.as_bytes()).unwrap();
    }

    fn end(&mut self) -> i32 {
        let until = Instant::now() + PATIENCE;
        loop {
            let written =
                std::fs::read_to_string(self.config.path().join("status")).unwrap_or_default();
            if let Some((status, _)) = written.split_once('.') {
                return status.parse().unwrap();
            }
            if Instant::now() > until {
                self.shell.kill().ok();
                panic!("appf did not end:\n{}", self.screen());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn open_the_callback_as_a_browser_does(&self) {
        let (authority, path) = self
            .redirect_to
            .trim_start_matches("http://")
            .split_once('/')
            .unwrap();
        let mut browser = std::net::TcpStream::connect(authority).unwrap();
        write!(
            browser,
            "GET /{path}?code=from-the-browser HTTP/1.1\r\n\r\n"
        )
        .unwrap();
        browser.read_to_end(&mut Vec::new()).unwrap();
    }

    fn signal(&self, signal: libc::c_int) {
        let group = libc::pid_t::try_from(self.shell.id()).unwrap();
        assert_eq!(unsafe { libc::killpg(group, signal) }, 0);
    }

    fn wait_for_hidden_input(&mut self) {
        let until = Instant::now() + PATIENCE;
        while echo_and_line_mode(&self.terminal) != (false, false) {
            if Instant::now() > until {
                self.shell.kill().ok();
                panic!("the input is shown again");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn bytes_left_for_the_shell(&self) -> libc::c_int {
        let mut waiting = 0;
        let asked = unsafe { libc::ioctl(self.terminal.as_raw_fd(), libc::FIONREAD, &mut waiting) };
        assert_eq!(asked, 0);
        waiting
    }

    fn saved_session(&self) -> String {
        std::fs::read_to_string(self.config.path().join("credentials.json")).unwrap_or_default()
    }
}

impl Drop for SignIn {
    fn drop(&mut self) {
        self.shell.kill().ok();
        self.shell.wait().ok();
    }
}

#[test]
fn a_long_address_pasted_into_the_terminal_signs_in_and_is_never_shown() {
    let mut sign_in = SignIn::start(Input::Terminal);
    assert_eq!(echo_and_line_mode(&sign_in.terminal), (false, false));

    sign_in.type_in("\r\n  SECRET-not-an-address\r\n");
    sign_in.wait_for_text("not the address this sign-in waits for");
    let padding = "p".repeat(10_000);
    let address = format!("{}?padding={padding}&code=SECRET-code", sign_in.redirect_to);
    sign_in.type_in(&format!("\n\n{address}\n\n"));

    let status = sign_in.end();
    sign_in.wait_for_text("Session saved to");
    assert_eq!(status, 0, "{}", sign_in.screen());
    assert!(!sign_in.screen().contains("SECRET"), "{}", sign_in.screen());
    assert!(!sign_in.screen().contains("pppp"), "{}", sign_in.screen());
    assert!(sign_in.saved_session().contains("MADE-UP-ACCESS"));
    assert_eq!(echo_and_line_mode(&sign_in.terminal), (true, true));
}

#[test]
fn an_address_pasted_again_while_the_server_answers_is_neither_shown_nor_left_for_the_shell() {
    let mut sign_in = SignIn::start(Input::Terminal);
    let address = format!("{}?code=SECRET-code\r", sign_in.redirect_to);
    sign_in.type_in(&address);
    sign_in.wait_for_text("Address received");
    sign_in.type_in(&address);

    assert_eq!(sign_in.end(), 0, "{}", sign_in.screen());
    assert!(!sign_in.screen().contains("SECRET"), "{}", sign_in.screen());
    assert_eq!(sign_in.bytes_left_for_the_shell(), 0);
}

#[test]
fn control_d_and_control_z_do_not_end_the_wait_for_a_pasted_address() {
    let mut sign_in = SignIn::start(Input::Terminal);
    sign_in.type_in("\x04\x1a");
    std::thread::sleep(Duration::from_millis(200));
    sign_in.wait_for_hidden_input();
    sign_in.type_in(&format!("{}?code=SECRET-code\r", sign_in.redirect_to));

    assert_eq!(sign_in.end(), 0, "{}", sign_in.screen());
    assert!(!sign_in.screen().contains("SECRET"), "{}", sign_in.screen());
}

#[test]
fn a_refusal_in_a_pasted_address_leaves_the_terminal_as_it_was() {
    let mut sign_in = SignIn::start(Input::Terminal);
    let address = format!("{}?error=access_denied\r", sign_in.redirect_to);
    sign_in.type_in(&address);

    assert_eq!(sign_in.end(), 1);
    sign_in.wait_for_text("Sign-in failed: access_denied");
    assert_eq!(echo_and_line_mode(&sign_in.terminal), (true, true));
}

#[test]
fn control_c_while_waiting_ends_appf_and_leaves_the_terminal_as_it_was() {
    let mut sign_in = SignIn::start(Input::Terminal);
    sign_in.type_in("half an addr\x03");

    assert_eq!(sign_in.end(), ENDED_BY_CONTROL_C);
    assert_eq!(echo_and_line_mode(&sign_in.terminal), (true, true));
    assert!(sign_in.saved_session().is_empty());
}

#[test]
fn the_browser_on_this_computer_wins_and_the_terminal_is_given_back() {
    let mut sign_in = SignIn::start(Input::Terminal);
    sign_in.type_in("half an addr");
    sign_in.open_the_callback_as_a_browser_does();

    assert_eq!(sign_in.end(), 0, "{}", sign_in.screen());
    assert!(sign_in.saved_session().contains("MADE-UP-ACCESS"));
    assert_eq!(echo_and_line_mode(&sign_in.terminal), (true, true));
}

#[test]
fn input_stays_hidden_after_appf_is_stopped_and_continued() {
    let mut sign_in = SignIn::start(Input::Terminal);
    sign_in.signal(libc::SIGSTOP);
    let mut shell = unsafe { std::mem::zeroed::<libc::termios>() };
    let terminal = sign_in.terminal.as_raw_fd();
    assert_eq!(unsafe { libc::tcgetattr(terminal, &mut shell) }, 0);
    shell.c_lflag |= libc::ECHO | libc::ICANON;
    assert_eq!(
        unsafe { libc::tcsetattr(terminal, libc::TCSANOW, &shell) },
        0
    );
    sign_in.signal(libc::SIGCONT);

    sign_in.wait_for_hidden_input();
    sign_in.type_in(&format!("{}?code=SECRET-code\r", sign_in.redirect_to));
    assert_eq!(sign_in.end(), 0, "{}", sign_in.screen());
    assert!(!sign_in.screen().contains("SECRET"), "{}", sign_in.screen());
}

#[test]
fn without_a_terminal_on_standard_input_nothing_about_pasting_is_said() {
    let mut sign_in = SignIn::start(Input::Closed);
    sign_in.open_the_callback_as_a_browser_does();

    assert_eq!(sign_in.end(), 0, "{}", sign_in.screen());
    sign_in.wait_for_text("Session saved to");
    assert!(!sign_in.screen().contains("paste"), "{}", sign_in.screen());
    assert_eq!(echo_and_line_mode(&sign_in.terminal), (true, true));
}
