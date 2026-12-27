use std::io::IsTerminal as _;

use tokio::sync::mpsc;

pub enum Line {
    Text(String),
    TooLong,
}

pub struct Paste {
    pub(crate) lines: mpsc::UnboundedReceiver<Line>,
    _terminal: Option<platform::Terminal>,
}

impl Paste {
    pub fn start() -> Option<Self> {
        if !std::io::stdin().is_terminal() {
            return None;
        }
        let (sender, lines) = mpsc::unbounded_channel();
        let terminal = platform::Terminal::take(sender)?;
        Some(Self {
            lines,
            _terminal: Some(terminal),
        })
    }

    #[cfg(test)]
    pub(crate) fn from_lines(lines: mpsc::UnboundedReceiver<Line>) -> Self {
        Self {
            lines,
            _terminal: None,
        }
    }
}

#[cfg(unix)]
const LINE_LIMIT_BYTES: usize = 64 * 1024;

#[cfg(unix)]
#[derive(Default)]
struct Typed {
    line: Vec<u8>,
    too_long: bool,
}

#[cfg(unix)]
impl Typed {
    fn push(&mut self, bytes: &[u8]) -> Vec<Line> {
        const BACKSPACE: u8 = 0x08;
        const DELETE: u8 = 0x7f;
        const ERASE_LINE: u8 = 0x15;
        const END_OF_INPUT: u8 = 0x04;
        let mut lines = Vec::new();
        for &byte in bytes {
            match byte {
                b'\r' | b'\n' => {
                    let line = std::mem::take(&mut self.line);
                    lines.push(if std::mem::take(&mut self.too_long) {
                        Line::TooLong
                    } else {
                        Line::Text(String::from_utf8_lossy(&line).into_owned())
                    });
                }
                BACKSPACE | DELETE => {
                    self.line.pop();
                }
                ERASE_LINE => {
                    self.line.clear();
                    self.too_long = false;
                }
                END_OF_INPUT => {}
                _ if self.line.len() < LINE_LIMIT_BYTES => self.line.push(byte),
                _ => self.too_long = true,
            }
        }
        lines
    }
}

#[cfg(unix)]
mod platform {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, OnceLock};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use tokio::sync::mpsc;

    use super::{Line, Typed};

    const ENDING_SIGNALS: [libc::c_int; 5] = [
        libc::SIGINT,
        libc::SIGTERM,
        libc::SIGHUP,
        libc::SIGQUIT,
        libc::SIGPIPE,
    ];

    const IDLE: Duration = Duration::from_millis(50);

    static BEFORE: OnceLock<libc::termios> = OnceLock::new();

    fn in_foreground() -> bool {
        unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) == libc::getpgrp() }
    }

    fn hide_input() -> bool {
        let Some(before) = BEFORE.get() else {
            return false;
        };
        let mut hidden = *before;
        hidden.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ECHONL);
        hidden.c_cc[libc::VMIN] = 0;
        hidden.c_cc[libc::VTIME] = 0;
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &hidden) == 0 }
    }

    fn give_back() {
        if let Some(before) = BEFORE.get() {
            if in_foreground() {
                unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, before) };
            }
        }
    }

    extern "C" fn end(signal: libc::c_int) {
        give_back();
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    }

    extern "C" fn pause(signal: libc::c_int) {
        give_back();
        unsafe {
            let mut this_signal: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut this_signal);
            libc::sigaddset(&mut this_signal, signal);
            libc::signal(signal, libc::SIG_DFL);
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &this_signal, std::ptr::null_mut());
            libc::raise(signal);
        }
        handle(signal, pause);
        resume(signal);
    }

    extern "C" fn resume(_: libc::c_int) {
        if in_foreground() {
            hide_input();
        }
    }

    fn handle(
        signal: libc::c_int,
        handler: extern "C" fn(libc::c_int),
    ) -> Option<(libc::c_int, libc::sigaction)> {
        unsafe {
            let mut before: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, std::ptr::null(), &mut before) != 0
                || before.sa_sigaction == libc::SIG_IGN
            {
                return None;
            }
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handler as *const () as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            (libc::sigaction(signal, &action, std::ptr::null_mut()) == 0)
                .then_some((signal, before))
        }
    }

    fn read_lines(stop: &AtomicBool, lines: &mpsc::UnboundedSender<Line>) {
        let mut typed = Typed::default();
        let mut chunk = [0u8; 4096];
        while !stop.load(Ordering::Relaxed) {
            let read = if in_foreground() {
                unsafe { libc::read(libc::STDIN_FILENO, chunk.as_mut_ptr().cast(), chunk.len()) }
            } else {
                0
            };
            match usize::try_from(read)
                .ok()
                .and_then(|read| chunk.get(..read))
            {
                Some(bytes) if !bytes.is_empty() => {
                    for line in typed.push(bytes) {
                        lines.send(line).ok();
                    }
                }
                _ => std::thread::sleep(IDLE),
            }
        }
    }

    pub struct Terminal {
        stop: Arc<AtomicBool>,
        reader: Option<JoinHandle<()>>,
        handlers: Vec<(libc::c_int, libc::sigaction)>,
    }

    impl Terminal {
        pub fn take(lines: mpsc::UnboundedSender<Line>) -> Option<Self> {
            if !in_foreground() {
                return None;
            }
            let mut before = unsafe { std::mem::zeroed::<libc::termios>() };
            if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut before) } != 0 {
                return None;
            }
            BEFORE.get_or_init(|| before);
            let mut handlers: Vec<_> = ENDING_SIGNALS
                .into_iter()
                .filter_map(|signal| handle(signal, end))
                .collect();
            handlers.extend(handle(libc::SIGTSTP, pause));
            handlers.extend(handle(libc::SIGCONT, resume));
            let mut terminal = Self {
                stop: Arc::default(),
                reader: None,
                handlers,
            };
            if !hide_input() {
                return None;
            }
            let stop = terminal.stop.clone();
            terminal.reader = Some(std::thread::spawn(move || read_lines(&stop, &lines)));
            Some(terminal)
        }
    }

    impl Drop for Terminal {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(reader) = self.reader.take() {
                reader.join().ok();
            }
            give_back();
            for (signal, before) in &self.handlers {
                unsafe { libc::sigaction(*signal, before, std::ptr::null_mut()) };
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::sync::atomic::{AtomicU32, Ordering};

    use tokio::sync::mpsc;
    use windows_sys::core::BOOL;
    use windows_sys::Win32::System::Console::{
        FlushConsoleInputBuffer, GetConsoleMode, GetStdHandle, SetConsoleCtrlHandler,
        SetConsoleMode, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
        STD_INPUT_HANDLE,
    };

    use super::Line;

    static BEFORE: AtomicU32 = AtomicU32::new(0);

    fn give_back() {
        unsafe {
            SetConsoleMode(
                GetStdHandle(STD_INPUT_HANDLE),
                BEFORE.load(Ordering::SeqCst),
            )
        };
    }

    unsafe extern "system" fn end(_: u32) -> BOOL {
        give_back();
        0
    }

    pub struct Terminal;

    impl Terminal {
        pub fn take(lines: mpsc::UnboundedSender<Line>) -> Option<Self> {
            let mut before = 0;
            let hidden = unsafe {
                let input = GetStdHandle(STD_INPUT_HANDLE);
                if GetConsoleMode(input, &mut before) == 0 {
                    return None;
                }
                BEFORE.store(before, Ordering::SeqCst);
                SetConsoleCtrlHandler(Some(end), 1);
                SetConsoleMode(
                    input,
                    (before & !ENABLE_ECHO_INPUT) | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT,
                )
            };
            let terminal = Self;
            if hidden == 0 {
                return None;
            }
            std::thread::spawn(move || {
                let mut line = String::new();
                while matches!(std::io::stdin().read_line(&mut line), Ok(read) if read > 0) {
                    if lines.send(Line::Text(std::mem::take(&mut line))).is_err() {
                        break;
                    }
                }
            });
            Some(terminal)
        }
    }

    impl Drop for Terminal {
        fn drop(&mut self) {
            unsafe {
                FlushConsoleInputBuffer(GetStdHandle(STD_INPUT_HANDLE));
            }
            give_back();
            unsafe { SetConsoleCtrlHandler(Some(end), 0) };
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn read(typed: &mut Typed, bytes: &[u8]) -> Vec<String> {
        typed
            .push(bytes)
            .into_iter()
            .map(|line| match line {
                Line::Text(text) => text,
                Line::TooLong => "TOO LONG".into(),
            })
            .collect()
    }

    #[test]
    fn a_line_is_put_together_from_pieces_and_can_be_corrected() {
        let mut typed = Typed::default();
        assert!(read(&mut typed, b"\nhttp").len() == 1);
        assert_eq!(read(&mut typed, b"://x\x7fy\r"), ["http://y"]);
        assert_eq!(read(&mut typed, b"wrong\x15right\n"), ["right"]);
        assert_eq!(read(&mut typed, b"\x04ri\x04ght\n"), ["right"]);
    }

    #[test]
    fn a_line_longer_than_the_terminal_allows_is_whole_and_one_without_end_is_refused() {
        let mut typed = Typed::default();
        let long = "a".repeat(20_000);
        assert_eq!(read(&mut typed, format!("{long}\n").as_bytes()), [long]);
        let endless = "a".repeat(LINE_LIMIT_BYTES + 1);
        assert_eq!(
            read(&mut typed, format!("{endless}\nnext\n").as_bytes()),
            ["TOO LONG", "next"]
        );
    }
}
