//! zmux-pty: PTY 생성, 입출력, 스크롤백 캡처.
//!
//! `portable-pty`로 실제 셸을 띄운다. 셸 출력은 백그라운드 스레드가
//! 읽어 누적 버퍼에 쌓고, `capture_screen` / `capture_scrollback`은
//! 그 버퍼에서 읽는다. ANSI 이스케이프는 버퍼에는 그대로 두되,
//! 캡처 결과에서는 최소한으로(이스케이프 시퀀스 제거) 다룬다.

pub mod query;

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use query::{PendingQueries, QueryScanner};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// `write_reply` 결과: 쓴 응답 수와 버린 응답 수.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplyOutcome {
    pub delivered: usize,
    pub dropped: usize,
}

/// PTY 세션 인터페이스. 구현체는 pane마다 하나씩 가진다.
pub trait PtySession: Send {
    /// 셸에 텍스트(명령)를 보낸다. `\n` 포함.
    fn write(&mut self, text: &str) -> std::io::Result<()>;
    /// 키를 보낸다. 예: "ctrl-c", "enter"
    fn send_key(&mut self, key: &str) -> std::io::Result<()>;
    /// 터미널 질의 응답(CPR, DA, DSR 등)을 보낸다.
    ///
    /// 응답마다 같은 종류의 가장 오래된 미응답 질의와 짝짓는다. 그
    /// 질의를 PTY에서 읽은 순간의 전경 프로세스 그룹이 지금도 전경일
    /// 때만 쓴다. 질의한 프로그램이 끝났거나(셸 라인 편집기가 응답을
    /// 키 입력으로 읽어 `;1R` 같은 쓰레기가 남는다) 작업이 바뀌었으면
    /// 버린다. 짝이 없는 응답(이미 답한 질의를 다시 그리며 생긴 응답)도
    /// 버린다. 셸 자신이 질의하고 `read`로 기다리면 셸이 계속 전경이므로
    /// 응답이 간다. 자세한 규칙은 `query` 모듈에 있다.
    fn write_reply(&mut self, text: &str) -> std::io::Result<ReplyOutcome>;
    /// 셸 자신이 PTY의 전경 프로세스 그룹인지 반환한다. 알 수
    /// 없으면 `None`이다 (Unix가 아니거나 조회 실패).
    fn shell_in_foreground(&self) -> Option<bool>;
    /// 현재 화면 텍스트를 반환한다.
    fn capture_screen(&self) -> String;
    /// 전체 스크롤백을 반환한다.
    fn capture_scrollback(&self) -> String;
    /// 전체 출력 버퍼를 ANSI 이스케이프 그대로 반환한다.
    /// claude 같은 풀스크린 TUI는 커서 이동·색상·대체 화면을
    /// 이스케이프로 그리므로, strip한 텍스트로는 렌더링이 안 된다.
    /// xterm.js가 이스케이프를 직접 해석하게 이 값을 쓴다.
    fn capture_raw(&self) -> String;
    /// `offset` 바이트 이후의 raw 출력만 반환한다. 폴링이 전체
    /// 버퍼를 매번 복사하지 않게 한다. `offset`이 버퍼보다 크면
    /// 전체 버퍼와 `reset=true`를 반환한다 (프런트가 처음부터
    /// 다시 그려야 한다는 뜻).
    fn capture_raw_since(&self, offset: usize) -> (String, bool);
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

/// UTF-8 로케일이 이미 있으면 `None`, 없으면 넣어줄 로케일을
/// 반환한다. 순수 함수라 테스트가 결정적이다.
fn utf8_locale_for(
    lc_all: Option<&str>,
    lc_ctype: Option<&str>,
    lang: Option<&str>,
) -> Option<&'static str> {
    let has_utf8 = [lc_all, lc_ctype, lang].into_iter().flatten().any(|v| {
        let lower = v.to_ascii_lowercase();
        lower.contains("utf-8") || lower.contains("utf8")
    });
    if has_utf8 {
        None
    } else if cfg!(target_os = "macos") {
        // macOS에는 `C.UTF-8`이 없어서 `en_US.UTF-8`을 쓴다.
        Some("en_US.UTF-8")
    } else {
        Some("C.UTF-8")
    }
}

/// 자식 셸이 UTF-8 로케일로 뜨게 한다. `LANG`/`LC_*`에 UTF-8이
/// 없으면(예: `LANG`이 비어 있고 `LC_CTYPE=POSIX`) 셸이 C 로케일로
/// 떠서 한글 같은 멀티바이트 입력을 제대로 못 다룬다 — 셸의
/// 라인 편집기가 바이트 단위로 동작해서 한글이 깨지거나
/// 입력이 안 된다. 이미 UTF-8 로케일이 있으면 그대로 쓴다.
fn ensure_utf8_locale(cmd: &mut CommandBuilder) {
    if let Some(locale) = utf8_locale_for(
        std::env::var("LC_ALL").ok().as_deref(),
        std::env::var("LC_CTYPE").ok().as_deref(),
        std::env::var("LANG").ok().as_deref(),
    ) {
        cmd.env("LANG", locale);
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

/// PTY의 전경 프로세스 그룹. Unix가 아니거나 조회에 실패하면 `None`이다.
fn foreground_pgid(master: &Mutex<Box<dyn MasterPty + Send>>) -> Option<i32> {
    #[cfg(unix)]
    {
        master.lock().ok()?.process_group_leader()
    }
    #[cfg(not(unix))]
    {
        let _ = master;
        None
    }
}

/// `portable-pty`로 실제 셸을 띄우는 세션.
pub struct PortablePtySession {
    writer: Box<dyn Write + Send>,
    /// 전경 프로세스 그룹 조회(`tcgetpgrp`)에 쓴다. 리더 스레드도 쓴다.
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    /// 출력에서 읽었고 아직 답을 받지 않은 질의.
    queries: Arc<Mutex<PendingQueries>>,
    /// 셸 pid. 셸은 세션 리더라서 pid가 곧 프로세스 그룹 id다.
    shell_pid: Option<u32>,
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
        ensure_utf8_locale(&mut cmd);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let shell_pid = child.process_id();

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
        let master = Arc::new(Mutex::new(pair.master));
        let queries = Arc::new(Mutex::new(PendingQueries::default()));
        let buffer_clone = Arc::clone(&buffer);
        let alive_clone = Arc::clone(&alive);
        let master_clone = Arc::clone(&master);
        let queries_clone = Arc::clone(&queries);
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            let mut scanner = QueryScanner::new();
            let mut found = Vec::new();
            // 덜 읽힌 UTF-8 시퀀스(다음 read까지 들고 있는다).
            let mut pending: Vec<u8> = Vec::new();
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) => break, // EOF: 셸 종료
                    Ok(n) => {
                        // 질의는 버퍼에 넣기 전에 기록한다. 질의를 읽은
                        // 순간의 전경 그룹이 질의한 프로그램이다. 버퍼에서
                        // 질의가 보이면 기록도 이미 있다 (프런트와 시험이
                        // 이 순서에 기댄다).
                        found.clear();
                        scanner.feed(&chunk[..n], &mut found);
                        if !found.is_empty() {
                            let pgid = foreground_pgid(&master_clone);
                            let now = Instant::now();
                            if let Ok(mut q) = queries_clone.lock() {
                                for kind in &found {
                                    q.record(*kind, pgid, now);
                                }
                            }
                        }
                        pending.extend_from_slice(&chunk[..n]);
                        // 청크마다 from_utf8_lossy를 쓰면 안 된다:
                        // '한' 같은 3바이트 문자가 4096바이트 경계에서
                        // 잘리면 앞뒤가 각각 �로 깨진다. 유효한 접두사만
                        // 디코딩하고, 덜 된 꼬리는 다음 read까지 둔다.
                        let mut consumed = 0;
                        while consumed < pending.len() {
                            match std::str::from_utf8(&pending[consumed..]) {
                                Ok(s) => {
                                    if let Ok(mut buf) = buffer_clone.lock() {
                                        buf.push_str(s);
                                    }
                                    consumed = pending.len();
                                }
                                Err(e) => {
                                    let valid = e.valid_up_to();
                                    if valid > 0 {
                                        if let Ok(s) = std::str::from_utf8(
                                            &pending[consumed..consumed + valid],
                                        ) {
                                            if let Ok(mut buf) = buffer_clone.lock() {
                                                buf.push_str(s);
                                            }
                                        }
                                        consumed += valid;
                                    }
                                    match e.error_len() {
                                        Some(len) => {
                                            if let Ok(mut buf) = buffer_clone.lock() {
                                                buf.push('\u{FFFD}');
                                            }
                                            consumed += len;
                                        }
                                        // 끝이 덜 된 시퀀스: 다음 read를 기다린다.
                                        None => break,
                                    }
                                }
                            }
                        }
                        pending.drain(..consumed);
                    }
                    Err(_) => break,
                }
            }
            // 셸이 끝날 때 덜 된 꼬리가 남았으면 lossy로 털어낸다.
            if !pending.is_empty() {
                let tail = String::from_utf8_lossy(&pending).into_owned();
                if let Ok(mut buf) = buffer_clone.lock() {
                    buf.push_str(&tail);
                }
            }
            alive_clone.store(false, Ordering::SeqCst);
        });

        Ok(Self {
            writer,
            master,
            queries,
            shell_pid,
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

    fn write_reply(&mut self, text: &str) -> std::io::Result<ReplyOutcome> {
        let mut outcome = ReplyOutcome::default();
        let now = Instant::now();
        let current = foreground_pgid(&self.master);
        for (kind, part) in query::split_replies(text) {
            let asked_by = match kind {
                Some(kind) => self.queries.lock().ok().and_then(|mut q| q.take(kind, now)),
                None => None,
            };
            // 짝이 있고, 질의한 그룹이 지금도 전경이면 쓴다. 그룹을 알 수
            // 없는 환경(Unix가 아님)에서는 짝만 있으면 쓴다.
            let deliver = match asked_by {
                Some(Some(pgid)) => current == Some(pgid),
                Some(None) => true,
                None => false,
            };
            if deliver {
                self.writer.write_all(part.as_bytes())?;
                outcome.delivered += 1;
            } else {
                outcome.dropped += 1;
            }
        }
        if outcome.delivered > 0 {
            self.writer.flush()?;
        }
        Ok(outcome)
    }

    fn shell_in_foreground(&self) -> Option<bool> {
        let leader = foreground_pgid(&self.master)?;
        let shell = self.shell_pid?;
        Some(leader as i64 == shell as i64)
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

    fn capture_raw_since(&self, offset: usize) -> (String, bool) {
        let buf = self.buffer.lock().map(|b| b.clone()).unwrap_or_default();
        if offset > buf.len() {
            (buf, true)
        } else {
            (buf[offset..].to_string(), false)
        }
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

    /// 셸을 띄우거나 프로세스 환경변수(HOME, LANG, LC_*)를 바꾸는
    /// 테스트는 이 잠금을 잡고 차례로 돈다. 병렬로 돌면 한 테스트가
    /// 바꾼 `LC_ALL=C`나 임시 `HOME`을 다른 테스트의 셸이 물려받아
    /// 간헐적으로 실패한다 (macOS에서 한글 출력에 U+FFFD가 생겼다).
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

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
        let _env = env_lock();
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
        let _env = env_lock();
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

    /// 빈 임시 디렉터리를 만든다. 셸의 HOME과 ZDOTDIR로 쓴다.
    fn temp_home(tag: &str) -> std::path::PathBuf {
        let home = std::env::temp_dir().join(format!("zmux-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("create temp home");
        home
    }

    /// 사용자 설정 파일을 읽지 않는 셸을 띄운다. HOME과 ZDOTDIR을
    /// 빈 임시 디렉터리로 바꾼다. zsh는 ZDOTDIR이 있으면 HOME 대신
    /// 그 디렉터리의 `.zprofile`/`.zshrc`를 읽는다. 사용자 환경에
    /// ZDOTDIR이 있으면 HOME만 바꿔서는 격리되지 않는다.
    fn spawn_isolated(home: &std::path::Path) -> PortablePtySession {
        let home = home.to_str().expect("utf-8 temp path");
        PortablePtySession::spawn(None, 80, 24, &[("HOME", home), ("ZDOTDIR", home)])
            .expect("spawn isolated shell")
    }

    fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        cond()
    }

    #[test]
    fn spawn_uses_login_shell() {
        let _env = env_lock();
        // 로그인 셸이 프로파일을 읽는지 직접 확인한다.
        // $0으로는 판별이 안 된다: portable-pty가 argv[0]을
        // 프로그램 경로(/bin/bash)로 채우기 때문에 로그인
        // 셸이어도 $0은 "-bash"가 아니라 "/bin/bash"다.
        // HOME과 ZDOTDIR은 자식 환경에만 넣는다. 프로세스 환경을
        // 바꾸지 않고, 사용자 ZDOTDIR에도 기대지 않는다.
        let home = temp_home("login-test");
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
        let mut session = spawn_isolated(&home);
        session
            .write("echo \"marker=$ZMUX_LOGIN_MARKER\"\n")
            .expect("write");
        let ok = wait_for(&session, "marker=login-ok", Duration::from_secs(10));
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            ok,
            "login shell did not source profile: {:?}",
            session.capture_scrollback()
        );
    }

    /// 출력(raw)에 질의 바이트가 보일 때까지 기다린다. 리더 스레드는
    /// 질의를 기록한 뒤에 버퍼에 넣으므로, 보이면 기록도 있다.
    fn wait_for_query(session: &PortablePtySession, query: &str, count: usize) -> bool {
        wait_until(Duration::from_secs(10), || {
            session.capture_raw().matches(query).count() >= count
        })
    }

    fn assert_no_reply_garbage(out: &str) {
        assert!(
            !out.contains("1R"),
            "reply leaked into shell input: {out:?}"
        );
        assert!(
            !out.contains("2c"),
            "reply leaked into shell input: {out:?}"
        );
        assert!(
            !out.contains("not found"),
            "reply ran as a command: {out:?}"
        );
    }

    /// 짝이 되는 질의가 없는 응답은 버린다. 예: pane을 다시 만들며 옛
    /// 출력을 다시 그릴 때 xterm이 옛 질의에 또 답한 경우.
    #[test]
    fn unsolicited_reply_is_dropped() {
        let _env = env_lock();
        let home = temp_home("reply-unsolicited");
        let mut session = spawn_isolated(&home);
        session.write("echo ready-$((40+2))\n").expect("write");
        assert!(wait_for(&session, "ready-42", Duration::from_secs(10)));

        let outcome = session
            .write_reply("\x1b[24;1R\x1b[?1;2c")
            .expect("write reply");
        assert_eq!(
            outcome,
            ReplyOutcome {
                delivered: 0,
                dropped: 2
            }
        );

        session.write("echo after-$((1+1))\n").expect("write");
        assert!(
            wait_for(&session, "after-2", Duration::from_secs(10)),
            "command after the reply did not run: {:?}",
            session.capture_scrollback()
        );
        let out = session.capture_scrollback();
        let _ = std::fs::remove_dir_all(&home);
        assert_no_reply_garbage(&out);
    }

    /// 질의한 프로그램이 응답을 받기 전에 끝나면 늦은 응답은 셸 프롬프트로
    /// 가면 안 된다. 예전에는 xterm의 CPR 응답 `ESC[24;1R`이 zsh 명령줄에
    /// `;1R` 쓰레기로 남아 다음 명령에 붙었다.
    #[test]
    fn late_reply_after_program_exit_is_dropped() {
        let _env = env_lock();
        let home = temp_home("reply-late");
        let mut session = spawn_isolated(&home);
        session
            .write("sh -c 'printf \"\\033[6n\\033[c\"'; echo done-$((1+1))\n")
            .expect("write");
        assert!(wait_for_query(&session, "\x1b[6n", 1));
        assert!(wait_for(&session, "done-2", Duration::from_secs(10)));
        assert!(
            wait_until(Duration::from_secs(5), || session.shell_in_foreground()
                == Some(true)),
            "shell is not the foreground process group"
        );

        let outcome = session
            .write_reply("\x1b[24;1R\x1b[?1;2c")
            .expect("write reply");
        assert_eq!(
            outcome,
            ReplyOutcome {
                delivered: 0,
                dropped: 2
            }
        );

        session.write("echo after-$((1+1))\n").expect("write");
        assert!(
            wait_for(&session, "after-2", Duration::from_secs(10)),
            "command after the reply did not run: {:?}",
            session.capture_scrollback()
        );
        let out = session.capture_scrollback();
        let _ = std::fs::remove_dir_all(&home);
        assert_no_reply_garbage(&out);
    }

    /// 셸 내장 `read`가 직접 질의하고 응답을 기다리면 응답이 가야 한다.
    /// 셸이 질의했고 셸이 계속 전경이다.
    #[test]
    fn shell_builtin_read_gets_reply() {
        let _env = env_lock();
        let home = temp_home("reply-read");
        let mut session = spawn_isolated(&home);
        session
            .write("printf '\\033[6n'; read -rs -d R r; echo \"got${r:1}\"\n")
            .expect("write");
        assert!(wait_for_query(&session, "\x1b[6n", 1));
        let outcome = session.write_reply("\x1b[24;1R").expect("write reply");
        assert_eq!(
            outcome,
            ReplyOutcome {
                delivered: 1,
                dropped: 0
            }
        );
        let ok = wait_for(&session, "got[24;1", Duration::from_secs(10));
        let out = session.capture_scrollback();
        let _ = std::fs::remove_dir_all(&home);
        assert!(ok, "builtin read did not get the reply: {out:?}");
    }

    /// 전경 프로그램(TUI)이 질의했으면 응답이 그 프로그램에 가야 한다.
    /// 응답을 그대로 읽어 파일에 쓰는 프로그램으로 확인한다.
    #[test]
    fn reply_reaches_foreground_program() {
        let _env = env_lock();
        let home = temp_home("reply-tui");
        let out_file = home.join("reply.bin");
        let mut session = spawn_isolated(&home);
        // raw 모드로 바꾼 뒤 질의하고 7바이트(`ESC[24;1R` 길이)를 읽는다.
        // TUI가 질의 응답을 읽는 방식과 같다.
        session
            .write(&format!(
                "sh -c 'stty -icanon -echo min 1; printf \"\\033[6n\"; dd bs=1 count=7 of={} 2>/dev/null; stty sane; echo got-$((1+1))'\n",
                out_file.display()
            ))
            .expect("write");
        assert!(wait_for_query(&session, "\x1b[6n", 1));
        assert_eq!(session.shell_in_foreground(), Some(false));
        let outcome = session.write_reply("\x1b[24;1R").expect("write reply");
        assert_eq!(
            outcome,
            ReplyOutcome {
                delivered: 1,
                dropped: 0
            }
        );
        assert!(
            wait_for(&session, "got-2", Duration::from_secs(10)),
            "reader did not finish: {:?}",
            session.capture_scrollback()
        );
        let got = std::fs::read(&out_file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(got, b"\x1b[24;1R");
    }

    /// 질의한 작업을 Ctrl-Z로 멈추면 늦은 응답은 셸로 가면 안 된다.
    #[test]
    fn reply_after_job_switch_is_dropped() {
        let _env = env_lock();
        let home = temp_home("reply-job");
        let mut session = spawn_isolated(&home);
        session
            .write("sh -c 'printf \"\\033[6n\"; sleep 30'\n")
            .expect("write");
        assert!(wait_for_query(&session, "\x1b[6n", 1));
        assert_eq!(session.shell_in_foreground(), Some(false));
        session.write("\x1a").expect("ctrl-z");
        assert!(
            wait_until(Duration::from_secs(10), || session.shell_in_foreground()
                == Some(true)),
            "shell did not take the foreground after ctrl-z"
        );
        let outcome = session.write_reply("\x1b[24;1R").expect("write reply");
        assert_eq!(
            outcome,
            ReplyOutcome {
                delivered: 0,
                dropped: 1
            }
        );

        session
            .write("kill -9 %1; echo after-$((1+1))\n")
            .expect("write");
        assert!(
            wait_for(&session, "after-2", Duration::from_secs(10)),
            "command after the reply did not run: {:?}",
            session.capture_scrollback()
        );
        let out = session.capture_scrollback();
        let _ = std::fs::remove_dir_all(&home);
        assert_no_reply_garbage(&out);
    }

    #[test]
    fn utf8_locale_for_decides_fallback() {
        // 로케일이 없으면 폴백을 주고, UTF-8이 이미 있으면 안 건든다.
        // macOS에는 `C.UTF-8`이 없어서 `en_US.UTF-8`로 폴백한다.
        let fallback = if cfg!(target_os = "macos") {
            "en_US.UTF-8"
        } else {
            "C.UTF-8"
        };
        assert_eq!(utf8_locale_for(None, None, None), Some(fallback));
        assert_eq!(
            utf8_locale_for(Some("C"), Some("C"), Some("C")),
            Some(fallback)
        );
        assert_eq!(utf8_locale_for(None, None, Some("ko_KR.UTF-8")), None);
        assert_eq!(utf8_locale_for(Some("en_US.UTF-8"), None, None), None);
        assert_eq!(utf8_locale_for(None, Some("C.UTF-8"), None), None);
        // LC_ALL이 UTF-8이면 LANG이 C여도 안 건든다.
        assert_eq!(utf8_locale_for(Some("ko_KR.UTF-8"), None, Some("C")), None);
    }

    #[test]
    fn spawn_falls_back_to_utf8_locale() {
        let _env = env_lock();
        // C 로케일에서는 한글 같은 멀티바이트 입력을 못 다룬다.
        // LANG/LC_*에 UTF-8이 없으면 셸이 UTF-8 로케일로 떠야 한다.
        // (상속 케이스는 순수 함수 테스트에서 확인한다 — 로그인
        // 셸의 프로파일이 LANG을 덮어쓸 수 있어 값 단언이 안 된다.
        // 이 VM도 /etc/profile.d/01-locale-fix.sh가 C.UTF-8로
        // 고정한다.)
        let keys = ["LC_ALL", "LC_CTYPE", "LANG"];
        let saved: Vec<(String, Option<String>)> = keys
            .iter()
            .map(|k| (k.to_string(), std::env::var(k).ok()))
            .collect();
        for k in keys {
            std::env::set_var(k, "C");
        }
        let mut session = PortablePtySession::spawn_default().expect("spawn shell");
        session.write("echo \"lang=$LANG\"\n").expect("write");
        // "lang="으로 기다리면 안 된다 — 입력 에코에도 "lang="이
        // 들어 있어서 셸이 실행하기도 전에 true가 된다.
        let fallback_ok = wait_for(&session, "UTF-8", Duration::from_secs(10))
            && session.capture_scrollback().contains("lang=");
        for (k, v) in &saved {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        assert!(fallback_ok, "shell did not fall back to a UTF-8 locale");
    }

    #[test]
    fn korean_output_survives_chunk_boundaries() {
        let _env = env_lock();
        // '한' 3000자(9000바이트)를 한 번에 출력하면 4096바이트
        // read 경계가 멀티바이트 문자 중간에 걸린다. 예전처럼
        // 청크마다 from_utf8_lossy를 쓰면 경계에서 �가 생긴다.
        let mut session = PortablePtySession::spawn_default().expect("spawn shell");
        session
            .write("printf '한%.0s' {1..3000}; printf '\\n'\n")
            .expect("write printf");
        let start = Instant::now();
        let mut done = false;
        while start.elapsed() < Duration::from_secs(10) {
            let raw = session.capture_raw();
            if raw.matches('한').count() >= 3000 {
                done = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(done, "korean output did not arrive");
        // 꼬리가 다 도착할 때까지 잠깐 기다린다.
        std::thread::sleep(Duration::from_millis(500));
        let raw = session.capture_raw();
        // 명령어 에코에 '한'이 1개, 출력에 3000개다.
        assert!(
            raw.matches('한').count() >= 3000,
            "some korean chars were lost or mangled"
        );
        assert!(
            !raw.contains('\u{FFFD}'),
            "chunk boundary corrupted UTF-8 into replacement chars"
        );
    }

    #[test]
    fn capture_raw_keeps_ansi() {
        let _env = env_lock();
        let mut session = PortablePtySession::spawn_default().expect("spawn shell");
        session
            .write("printf '\\033[31mred\\033[0m\\n'\n")
            .expect("write printf");
        // "red"를 기다리면 안 된다 — 명령 에코에도 "red"가 있어서
        // printf가 실행되기 전에 끝날 수 있다 (macOS zsh에서 실패했다).
        // 실제 출력에만 있는 ESC 바이트까지 기다린다.
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10)
            && !session.capture_raw().contains("\x1b[31mred")
        {
            std::thread::sleep(Duration::from_millis(100));
        }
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
