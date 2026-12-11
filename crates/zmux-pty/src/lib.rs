//! zmux-pty: PTY 생성, 입출력, 스크롤백 캡처.
//!
//! `portable-pty`로 실제 셸을 띄운다. 셸 출력은 백그라운드 스레드가
//! 읽어 누적 버퍼에 쌓고, `capture_screen` / `capture_scrollback`은
//! 그 버퍼에서 읽는다. ANSI 이스케이프는 버퍼에는 그대로 두되,
//! 캡처 결과에서는 최소한으로(이스케이프 시퀀스 제거) 다룬다.

use portable_pty::{native_pty_system, Child, CommandBuilder, PtySize};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// PTY 세션 인터페이스. 구현체는 pane마다 하나씩 가진다.
pub trait PtySession: Send {
    /// 셸에 텍스트(명령)를 보낸다. `\n` 포함.
    fn write(&mut self, text: &str) -> std::io::Result<()>;
    /// 키를 보낸다. 예: "ctrl-c", "enter"
    fn send_key(&mut self, key: &str) -> std::io::Result<()>;
    /// 현재 화면 텍스트를 반환한다.
    fn capture_screen(&self) -> String;
    /// 전체 스크롤백을 반환한다.
    fn capture_scrollback(&self) -> String;
    /// 전체 출력 버퍼를 ANSI 이스케이프 그대로 반환한다.
    /// claude 같은 풀스크린 TUI는 커서 이동·색상·대체 화면을
    /// 이스케이프로 그리므로, strip한 텍스트로는 렌더링이 안 된다.
    /// xterm.js가 이스케이프를 직접 해석하게 이 값을 쓴다.
    fn capture_raw(&self) -> String;
    /// 프로세스가 살아있는지 여부.
    fn is_alive(&self) -> bool;
}

/// `"ctrl-c"`, `"enter"` 같은 키 이름을 셸에 보낼 바이트로 바꾼다.
/// 한 글자는 그대로, `ctrl-<영문자>`는 컨트롤 문자(예: ctrl-c -> 0x03)로 바꾼다.
pub fn key_to_bytes(key: &str) -> Vec<u8> {
    match key {
        "enter" | "return" => b"\r".to_vec(),
        "tab" => b"\t".to_vec(),
        "esc" | "escape" => b"\x1b".to_vec(),
        "backspace" => b"\x7f".to_vec(),
        "space" => b" ".to_vec(),
        "up" => b"\x1b[A".to_vec(),
        "down" => b"\x1b[B".to_vec(),
        "right" => b"\x1b[C".to_vec(),
        "left" => b"\x1b[D".to_vec(),
        "ctrl-c" => b"\x03".to_vec(),
        "ctrl-d" => b"\x04".to_vec(),
        "ctrl-z" => b"\x1a".to_vec(),
        "ctrl-a" => b"\x01".to_vec(),
        "ctrl-e" => b"\x05".to_vec(),
        "ctrl-k" => b"\x0b".to_vec(),
        "ctrl-l" => b"\x0c".to_vec(),
        "ctrl-u" => b"\x15".to_vec(),
        "ctrl-w" => b"\x17".to_vec(),
        other => {
            if let Some(letter) = other
                .strip_prefix("ctrl-")
                .and_then(|s| s.chars().next())
                .filter(|c| c.is_ascii_alphabetic())
            {
                // ctrl-a = 0x01, ..., ctrl-z = 0x1a
                vec![letter.to_ascii_lowercase() as u8 - b'a' + 1]
            } else {
                other.as_bytes().to_vec()
            }
        }
    }
}

/// ANSI 이스케이프 시퀀스(`ESC [ ...`, `ESC ] ... BEL` 등)를 최소한으로 제거한다.
/// 버퍼 원본은 건드리지 않고 캡처 결과에만 적용한다.
pub fn strip_ansi(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    // CSI: ESC [ ... 최종 바이트(@..~)까지 건너뛴다.
                    let mut j = i + 2;
                    while j < bytes.len() && !(0x40..=0x7e).contains(&bytes[j]) {
                        j += 1;
                    }
                    i = (j + 1).min(bytes.len());
                }
                b']' => {
                    // OSC: ESC ] ... BEL 또는 ESC \ 까지 건너뛴다.
                    let mut j = i + 2;
                    while j < bytes.len() {
                        if bytes[j] == 0x07 {
                            j += 1;
                            break;
                        }
                        if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                            j += 2;
                            break;
                        }
                        j += 1;
                    }
                    i = j;
                }
                _ => {
                    // ESC + 한 글자(예: ESC c, ESC 7)
                    i += 2;
                }
            }
        } else {
            // UTF-8 경계를 유지하며 한 문자씩 복사한다.
            let ch_len = utf8_len(bytes[i]);
            let end = (i + ch_len).min(bytes.len());
            out.push_str(&text[i..end]);
            i = end;
        }
    }
    out
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >> 5 == 0b110 {
        2
    } else if first >> 4 == 0b1110 {
        3
    } else {
        4
    }
}

fn default_shell() -> String {
    if let Ok(shell) = std::env::var("SHELL") {
        if !shell.is_empty() && std::path::Path::new(&shell).exists() {
            return shell;
        }
    }
    for candidate in ["/bin/bash", "/bin/zsh", "/bin/sh"] {
        if std::path::Path::new(candidate).exists() {
            return candidate.to_string();
        }
    }
    "/bin/sh".to_string()
}

/// `portable-pty`로 실제 셸을 띄우는 세션.
pub struct PortablePtySession {
    writer: Box<dyn Write + Send>,
    child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
    /// 누적 출력 (원본, ANSI 포함). 백그라운드 리더 스레드가 채운다.
    buffer: Arc<Mutex<String>>,
    rows: u16,
    #[allow(dead_code)]
    cols: u16,
    alive: Arc<AtomicBool>,
}

impl PortablePtySession {
    /// 기본 셸(`$SHELL` 없으면 /bin/bash, /bin/sh 순)로 세션을 띄운다.
    pub fn spawn_default() -> std::io::Result<Self> {
        Self::spawn(None, 80, 24, &[])
    }

    /// 셸을 띄운다.
    ///
    /// * `shell` - 없으면 기본 셸. `cols`/`rows` - 터미널 크기.
    /// * `env` - 자식 프로세스에 주입할 환경변수
    ///   (예: `ZMUX_SURFACE_ID` 등, `zmux-core`의 `env_vars_for` 결과).
    pub fn spawn(
        shell: Option<&str>,
        cols: u16,
        rows: u16,
        env: &[(&str, &str)],
    ) -> std::io::Result<Self> {
        let shell = shell.map(|s| s.to_string()).unwrap_or_else(default_shell);
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| std::io::Error::other(e.to_string()))?;

        // 로그인(-l) + 인터랙티브(-i) 셸로 띄운다. 일반 터미널과
        // 같은 셸이다. 그냥 셸만 띄우면 로그인 셸이 아니어서
        // ~/.zprofile / ~/.zshrc 같은 프로파일을 안 읽고, 그 결과
        // ~/.local/bin 이나 Homebrew(/opt/homebrew/bin)처럼
        // 프로파일에서 PATH에 추가되는 위치의 명령(claude 등)을
        // 못 찾는다 (`command not found`). -l -i면 프로파일이
        // 실행돼 일반 터미널과 같은 PATH가 된다.
        let mut cmd = CommandBuilder::new(&shell);
        cmd.arg("-l");
        cmd.arg("-i");
        cmd.env("TERM", "xterm-256color");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| std::io::Error::other(e.to_string()))?;

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| std::io::Error::other(e.to_string()))?;

        let buffer: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let buffer_clone = Arc::clone(&buffer);
        let alive_clone = Arc::clone(&alive);
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) => break, // EOF: 셸 종료
                    Ok(n) => {
                        let text = String::from_utf8_lossy(&chunk[..n]).into_owned();
                        if let Ok(mut buf) = buffer_clone.lock() {
                            buf.push_str(&text);
                        }
                    }
                    Err(_) => break,
                }
            }
            alive_clone.store(false, Ordering::SeqCst);
        });

        Ok(Self {
            writer,
            child: Arc::new(Mutex::new(child)),
            buffer,
            rows,
            cols,
            alive,
        })
    }
}

impl PtySession for PortablePtySession {
    fn write(&mut self, text: &str) -> std::io::Result<()> {
        self.writer.write_all(text.as_bytes())?;
        self.writer.flush()
    }

    fn send_key(&mut self, key: &str) -> std::io::Result<()> {
        let bytes = key_to_bytes(key);
        self.writer.write_all(&bytes)?;
        self.writer.flush()
    }

    fn capture_screen(&self) -> String {
        let buf = self.buffer.lock().map(|b| b.clone()).unwrap_or_default();
        let stripped = strip_ansi(&buf);
        // 마지막 화면 분량: 마지막 `rows`줄.
        let lines: Vec<&str> = stripped.lines().collect();
        let start = lines.len().saturating_sub(self.rows as usize);
        let mut out = lines[start..].join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    fn capture_scrollback(&self) -> String {
        let buf = self.buffer.lock().map(|b| b.clone()).unwrap_or_default();
        strip_ansi(&buf)
    }

    fn capture_raw(&self) -> String {
        self.buffer.lock().map(|b| b.clone()).unwrap_or_default()
    }

    fn is_alive(&self) -> bool {
        if !self.alive.load(Ordering::SeqCst) {
            return false;
        }
        match self.child.lock() {
            Ok(mut child) => match child.try_wait() {
                Ok(None) => true,     // 아직 실행 중
                Ok(Some(_)) => false, // 종료됨
                Err(_) => false,
            },
            Err(_) => false,
        }
    }
}

impl Drop for PortablePtySession {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(session: &PortablePtySession, needle: &str, timeout: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if session.capture_scrollback().contains(needle) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        session.capture_scrollback().contains(needle)
    }

    #[test]
    fn key_mapping() {
        assert_eq!(key_to_bytes("ctrl-c"), vec![0x03]);
        assert_eq!(key_to_bytes("ctrl-d"), vec![0x04]);
        assert_eq!(key_to_bytes("enter"), vec![b'\r']);
        assert_eq!(key_to_bytes("tab"), vec![b'\t']);
        assert_eq!(key_to_bytes("esc"), vec![0x1b]);
        assert_eq!(key_to_bytes("ctrl-a"), vec![0x01]);
        assert_eq!(key_to_bytes("a"), vec![b'a']);
    }

    #[test]
    fn strip_ansi_removes_escapes() {
        assert_eq!(strip_ansi("\x1b[31mhi\x1b[0m"), "hi");
        assert_eq!(strip_ansi("a\x1b]0;title\x07b"), "ab");
    }

    #[test]
    fn spawn_echo_and_capture() {
        let mut session = PortablePtySession::spawn_default().expect("spawn shell");
        assert!(session.is_alive());
        session.write("echo zmux-pty-ok\n").expect("write echo");
        assert!(
            wait_for(&session, "zmux-pty-ok", Duration::from_secs(10)),
            "scrollback did not contain echo output: {:?}",
            session.capture_scrollback()
        );
        assert!(session.capture_screen().contains("zmux-pty-ok"));

        // enter 키 전송이 동작하는지 확인한다.
        session.write("echo key-test").expect("write partial");
        session.send_key("enter").expect("send enter");
        assert!(
            wait_for(&session, "key-test", Duration::from_secs(10)),
            "enter key did not submit command: {:?}",
            session.capture_scrollback()
        );
    }

    #[test]
    fn spawn_with_env() {
        let mut session = PortablePtySession::spawn(
            None,
            80,
            24,
            &[
                ("ZMUX_SURFACE_ID", "surface:7"),
                ("ZMUX_WORKSPACE_ID", "workspace:1"),
            ],
        )
        .expect("spawn with env");
        session.write("echo $ZMUX_SURFACE_ID\n").expect("write");
        assert!(
            wait_for(&session, "surface:7", Duration::from_secs(10)),
            "env var not visible in shell: {:?}",
            session.capture_scrollback()
        );
    }

    #[test]
    fn spawn_uses_login_shell() {
        // 로그인 셸이 프로파일을 읽는지 직접 확인한다.
        // $0으로는 판별이 안 된다: portable-pty가 argv[0]을
        // 프로그램 경로(/bin/bash)로 채우기 때문에 로그인
        // 셸이어도 $0은 "-bash"가 아니라 "/bin/bash"다.
        let home = std::env::temp_dir().join(format!("zmux-login-test-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("create temp home");
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());
        let profile = if shell.ends_with("zsh") {
            ".zprofile"
        } else if shell.ends_with("bash") {
            ".bash_profile"
        } else {
            ".profile"
        };
        std::fs::write(home.join(profile), "export ZMUX_LOGIN_MARKER=login-ok\n")
            .expect("write profile");
        let old_home = std::env::var("HOME").ok();
        std::env::set_var("HOME", &home);
        let mut session = PortablePtySession::spawn_default().expect("spawn shell");
        session
            .write("echo \"marker=$ZMUX_LOGIN_MARKER\"\n")
            .expect("write");
        let ok = wait_for(&session, "marker=login-ok", Duration::from_secs(10));
        match old_home {
            Some(h) => std::env::set_var("HOME", h),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            ok,
            "login shell did not source profile: {:?}",
            session.capture_scrollback()
        );
    }

    #[test]
    fn capture_raw_keeps_ansi() {
        let mut session = PortablePtySession::spawn_default().expect("spawn shell");
        session
            .write("printf '\\033[31mred\\033[0m\\n'\n")
            .expect("write printf");
        assert!(
            wait_for(&session, "red", Duration::from_secs(10)),
            "printf output missing: {:?}",
            session.capture_scrollback()
        );
        // raw 캡처에는 ANSI가 그대로 있어야 TUI가 렌더링된다.
        assert!(
            session.capture_raw().contains("\x1b[31mred"),
            "raw capture lost ANSI escapes: {:?}",
            session.capture_raw()
        );
        // strip한 스크롤백에는 이스케이프가 없어야 한다.
        assert!(
            !session.capture_scrollback().contains('\x1b'),
            "stripped scrollback still has escapes: {:?}",
            session.capture_scrollback()
        );
    }
}
