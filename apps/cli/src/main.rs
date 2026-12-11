//! zmux CLI: `zmux identify`, `zmux new-split right` 등.
//! 소켓 클라이언트: 각 명령이 Unix Socket으로 서버에 `Request`를 보내고
//! `Response`를 받아 출력한다. 서버가 안 떠 있으면 안내하고 종료한다.
//! `pty-demo`와 `--help`는 서버 없이 로컬로 동작한다.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};
use zmux_protocol::{Request, Response, SplitDirection, TeamPreset};
use zmux_pty::{PortablePtySession, PtySession};
use zmux_server::{serve_blocking, socket_path};

/// 셸을 띄우고 `echo zmux-pty-ok`를 보내 캡처에 포함되는지 확인한다.
/// 성공하면 0, 출력에 마커가 없으면 1을 반환한다.
fn pty_demo() -> i32 {
    let mut session = match PortablePtySession::spawn(
        None,
        80,
        24,
        &[
            ("ZMUX_SURFACE_ID", "surface:1"),
            ("ZMUX_WORKSPACE_ID", "workspace:1"),
            ("ZMUX_PANE_ID", "pane:1"),
        ],
    ) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("pty-demo: failed to spawn shell: {e}");
            return 1;
        }
    };
    if session.write("echo zmux-pty-ok\n").is_err() {
        eprintln!("pty-demo: failed to write to shell");
        return 1;
    }
    let start = Instant::now();
    let timeout = Duration::from_secs(10);
    loop {
        if session.capture_scrollback().contains("zmux-pty-ok") {
            break;
        }
        if start.elapsed() >= timeout {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let screen = session.capture_screen();
    let scrollback = session.capture_scrollback();
    println!("--- capture (screen) ---");
    print!("{screen}");
    println!("--- capture (scrollback) ---");
    print!("{scrollback}");
    println!("--- alive: {} ---", session.is_alive());
    if scrollback.contains("zmux-pty-ok") {
        println!("pty-demo: ok (found zmux-pty-ok)");
        0
    } else {
        eprintln!("pty-demo: FAILED (zmux-pty-ok not in capture)");
        1
    }
}

/// 서버에 Request 한 줄(NDJSON)을 보내고 Response 한 줄을 받는다.
/// 서버가 안 떠 있으면 안내 메시지와 함께 Err를 반환한다.
fn send_request(req: &Request) -> Result<Response, String> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path)
        .map_err(|_| "zmux server is not running. Run 'zmux server' first.".to_string())?;
    let line = serde_json::to_string(req).map_err(|e| e.to_string())?;
    stream
        .write_all(line.as_bytes())
        .and_then(|_| stream.write_all(b"\n"))
        .and_then(|_| stream.flush())
        .map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let mut response_line = String::new();
    reader
        .read_line(&mut response_line)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&response_line).map_err(|e| format!("invalid response from server: {e}"))
}

/// 요청을 보내고, 실패(ok: false)면 에러를 출력하고 종료 코드 1로 나간다.
/// 성공하면 Response를 반환한다.
fn run(req: Request) -> Response {
    match send_request(&req) {
        Ok(res) => {
            if !res.ok {
                eprintln!(
                    "error: {}",
                    res.error.unwrap_or_else(|| "unknown error".to_string())
                );
                std::process::exit(1);
            }
            res
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

fn print_help() {
    println!("zmux - terminal multiplexer + orchestrator (MVP)");
    println!();
    println!("USAGE:");
    println!("  zmux server | serve            서버를 포그라운드로 띄운다");
    println!("  zmux identify --json");
    println!("  zmux list-workspaces");
    println!("  zmux list-panes [--workspace workspace:1]");
    println!("  zmux list-pane-surfaces --pane pane:1");
    println!("  zmux new-split right|down");
    println!("  zmux focus-pane --pane pane:2");
    println!("  zmux close-pane --pane pane:2");
    println!("  zmux close-surface --surface surface:22");
    println!("  zmux send-surface --surface surface:22 \"echo hi\\n\"");
    println!("  zmux capture-pane --surface surface:22 [--scrollback]");
    println!("  zmux send-key-surface --surface surface:22 ctrl-c");
    println!("  zmux send-key-surface --surface surface:22 enter");
    println!("  zmux send-message --to surface:22 \"이 작업 해줘\"");
    println!("  zmux inbox --surface surface:22");
    println!("  zmux set-status --surface surface:22 --status working [--log \"빌드 중\"]");
    println!("  zmux up [--preset zmux-team.json]  # 오케스트레이터 1 + 워커 3 팀 부팅");
    println!("  zmux pty-demo");
}

/// `--이름 값` 형태의 플래그 값을 찾는다.
fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].as_str())
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// 필수 플래그. 없으면 사용법을 출력하고 종료 코드 1로 나간다.
fn required_flag(args: &[String], name: &str, usage: &str) -> String {
    match flag(args, name) {
        Some(v) => v.to_string(),
        None => {
            eprintln!("missing required flag: {name}");
            eprintln!("usage: {usage}");
            std::process::exit(1);
        }
    }
}

/// `--플래그 값` 쌍을 건너뛰고 남은 첫 번째 위치 인자를 반환한다.
/// (예: `send-surface --surface surface:2 "echo hi"` → `"echo hi"`)
fn positional_text(args: &[String]) -> Option<String> {
    const VALUE_FLAGS: [&str; 6] = [
        "--surface",
        "--to",
        "--pane",
        "--status",
        "--log",
        "--workspace",
    ];
    let mut i = 2; // 바이너리 이름 + 명령어 이름 건너뛰기
    while i < args.len() {
        let a = &args[i];
        if VALUE_FLAGS.contains(&a.as_str()) {
            i += 2;
        } else if a.starts_with("--") {
            i += 1;
        } else {
            return Some(a.clone());
        }
    }
    None
}

fn required_positional(args: &[String], usage: &str) -> String {
    match positional_text(args) {
        Some(v) => v,
        None => {
            eprintln!("missing argument");
            eprintln!("usage: {usage}");
            std::process::exit(1);
        }
    }
}

/// send-surface 텍스트의 `\n`, `\t`, `\r`, `\\`, `\"` 이스케이프를 실제 문자로 바꾼다.
/// (셸에서 `"echo hi\n"`을 그대로 넘기면 `\n` 두 글자가 되기 때문이다.)
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("--help");

    match cmd {
        "--help" | "-h" | "help" => print_help(),
        "identify" => {
            let res = run(Request::Identify);
            let data = res.data.unwrap_or(serde_json::Value::Null);
            println!("{}", serde_json::to_string_pretty(&data).unwrap());
        }
        "server" | "serve" => {
            if let Err(e) = serve_blocking() {
                eprintln!("zmux server failed: {e}");
                std::process::exit(1);
            }
        }
        "pty-demo" => {
            std::process::exit(pty_demo());
        }
        "list-workspaces" => {
            let res = run(Request::ListWorkspaces);
            let data = res.data.unwrap_or_default();
            let current = data
                .get("current_workspace")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let workspaces = data
                .get("workspaces")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for ws in workspaces {
                let id = ws.get("id").and_then(|v| v.as_str()).unwrap_or("?");
                let name = ws.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let marker = if id == current { " (current)" } else { "" };
                println!("{id}\t{name}{marker}");
            }
        }
        "list-panes" => {
            let workspace = flag(&args, "--workspace").map(|s| s.to_string());
            let res = run(Request::ListPanes { workspace });
            let data = res.data.unwrap_or_default();
            let ws_id = data
                .get("workspace")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            let panes = data
                .get("panes")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if panes.is_empty() {
                println!("(no panes in {ws_id})");
            }
            for pane in panes {
                let id = pane.get("id").and_then(|v| v.as_str()).unwrap_or("?");
                let direction = pane
                    .get("split_direction")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-");
                let surfaces = pane
                    .get("surfaces")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                let focused = pane
                    .get("focused_surface")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-");
                println!("{id}\tsplit:{direction}\tsurfaces:{surfaces}\tfocused:{focused}");
            }
        }
        "list-pane-surfaces" => {
            let pane_id = required_flag(&args, "--pane", "zmux list-pane-surfaces --pane pane:1");
            // 프로토콜에 ListSurfaces가 없어서 pane 목록에서 찾는다.
            // 현재 workspace에 없으면 다른 workspace도 뒤진다
            // (up으로 팀을 만든 뒤에는 현재 workspace가 바뀌어 있기 때문이다).
            let mut pane: Option<serde_json::Value> = None;
            let mut search_workspaces = vec![None];
            let ws_res = run(Request::ListWorkspaces);
            if let Some(list) = ws_res
                .data
                .and_then(|d| d.get("workspaces").and_then(|v| v.as_array()).cloned())
            {
                for ws in list {
                    if let Some(id) = ws.get("id").and_then(|v| v.as_str()) {
                        search_workspaces.push(Some(id.to_string()));
                    }
                }
            }
            for workspace in search_workspaces {
                let res = run(Request::ListPanes { workspace });
                let data = res.data.unwrap_or_default();
                let panes = data
                    .get("panes")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if let Some(found) = panes
                    .iter()
                    .find(|p| p.get("id").and_then(|v| v.as_str()) == Some(pane_id.as_str()))
                {
                    pane = Some(found.clone());
                    break;
                }
            }
            match pane {
                Some(pane) => {
                    let surfaces = pane
                        .get("surfaces")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let focused = pane
                        .get("focused_surface")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    for s in surfaces {
                        let id = s.get("id").and_then(|v| v.as_str()).unwrap_or("?");
                        let status = s.get("status").and_then(|v| v.as_str()).unwrap_or("?");
                        let title = s.get("title").and_then(|v| v.as_str()).unwrap_or("");
                        let log = s.get("last_log").and_then(|v| v.as_str()).unwrap_or("");
                        let marker = if id == focused { " *" } else { "" };
                        println!("{id}\t{status}\t{title}\t{log}{marker}");
                    }
                }
                None => {
                    eprintln!("error: pane not found: {pane_id}");
                    std::process::exit(1);
                }
            }
        }
        "new-split" => {
            let dir = required_positional(&args, "zmux new-split right|down");
            let direction = match dir.as_str() {
                "right" => SplitDirection::Right,
                "down" => SplitDirection::Down,
                other => {
                    eprintln!("unknown direction: {other} (right|down)");
                    std::process::exit(1);
                }
            };
            let res = run(Request::NewSplit { direction });
            let data = res.data.unwrap_or_default();
            let pane = data.get("pane").and_then(|v| v.as_str()).unwrap_or("?");
            let surface = data.get("surface").and_then(|v| v.as_str()).unwrap_or("?");
            println!("{pane} (surface: {surface})");
        }
        "focus-pane" => {
            let pane = required_flag(&args, "--pane", "zmux focus-pane --pane pane:2");
            run(Request::FocusPane { pane: pane.clone() });
            println!("focused {pane}");
        }
        "close-pane" => {
            let pane = required_flag(&args, "--pane", "zmux close-pane --pane pane:2");
            run(Request::ClosePane { pane: pane.clone() });
            println!("closed {pane}");
        }
        "close-surface" => {
            let surface = required_flag(
                &args,
                "--surface",
                "zmux close-surface --surface surface:22",
            );
            run(Request::CloseSurface {
                surface: surface.clone(),
            });
            println!("closed {surface}");
        }
        "send-surface" => {
            let surface = required_flag(
                &args,
                "--surface",
                "zmux send-surface --surface surface:22 \"...\"",
            );
            let text = required_positional(
                &args,
                "zmux send-surface --surface surface:22 \"echo hi\\n\"",
            );
            run(Request::SendSurface {
                surface: surface.clone(),
                text: unescape(&text),
            });
            println!("sent to {surface}");
        }
        "capture-pane" => {
            let surface =
                required_flag(&args, "--surface", "zmux capture-pane --surface surface:22");
            let scrollback = has_flag(&args, "--scrollback");
            let res = run(Request::CapturePane {
                surface: surface.clone(),
                scrollback,
            });
            let output = res
                .data
                .and_then(|d| {
                    d.get("output")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                })
                .unwrap_or_default();
            print!("{output}");
        }
        "send-key-surface" => {
            let surface = required_flag(
                &args,
                "--surface",
                "zmux send-key-surface --surface surface:22 ctrl-c",
            );
            let key =
                required_positional(&args, "zmux send-key-surface --surface surface:22 ctrl-c");
            run(Request::SendKeySurface {
                surface: surface.clone(),
                key: key.clone(),
            });
            println!("sent key {key} to {surface}");
        }
        "send-message" => {
            let to = required_flag(&args, "--to", "zmux send-message --to surface:22 \"...\"");
            let text = required_positional(&args, "zmux send-message --to surface:22 \"...\"");
            run(Request::SendMessage {
                to: to.clone(),
                text,
            });
            println!("sent message to {to}");
        }
        "inbox" => {
            let surface = required_flag(&args, "--surface", "zmux inbox --surface surface:22");
            let res = run(Request::ListInbox {
                surface: surface.clone(),
            });
            let messages = res
                .data
                .and_then(|d| d.get("messages").and_then(|v| v.as_array()).cloned())
                .unwrap_or_default();
            if messages.is_empty() {
                println!("(inbox empty for {surface})");
            }
            for m in messages {
                let from = m.get("from").and_then(|v| v.as_str());
                let text = m.get("text").and_then(|v| v.as_str()).unwrap_or("");
                match from {
                    Some(from) => println!("{from}: {text}"),
                    None => println!("{text}"),
                }
            }
        }
        "up" => {
            // --preset이 없으면 기본 팀(오케스트레이터 1 + 워커 3)이다.
            let preset = match flag(&args, "--preset") {
                Some(path) => {
                    let text = match std::fs::read_to_string(path) {
                        Ok(t) => t,
                        Err(e) => {
                            eprintln!("cannot read preset file {path}: {e}");
                            std::process::exit(1);
                        }
                    };
                    match serde_json::from_str::<TeamPreset>(&text) {
                        Ok(p) => Some(p),
                        Err(e) => {
                            eprintln!("invalid preset file {path}: {e}");
                            std::process::exit(1);
                        }
                    }
                }
                None => None,
            };
            let res = run(Request::TeamUp { preset });
            let data = res.data.unwrap_or_default();
            let workspace = data
                .get("workspace")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            let panes = data
                .get("panes")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            println!("team up in {workspace}:");
            for p in panes {
                let pane = p.get("pane").and_then(|v| v.as_str()).unwrap_or("?");
                let surface = p.get("surface").and_then(|v| v.as_str()).unwrap_or("?");
                let role = p.get("role").and_then(|v| v.as_str()).unwrap_or("?");
                println!("{pane} (surface: {surface}) role={role}");
            }
        }
        "set-status" => {
            let surface = required_flag(
                &args,
                "--surface",
                "zmux set-status --surface surface:22 --status working",
            );
            let status = required_flag(
                &args,
                "--status",
                "zmux set-status --surface surface:22 --status working",
            );
            let log = flag(&args, "--log").map(|s| s.to_string());
            run(Request::SetStatus {
                surface: surface.clone(),
                status: status.clone(),
                log,
            });
            println!("{surface} status={status}");
        }
        _ => {
            eprintln!("unknown command: {cmd}");
            print_help();
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescape_newline_tab_and_backslash() {
        assert_eq!(unescape("echo hi\\n"), "echo hi\n");
        assert_eq!(unescape("a\\tb"), "a\tb");
        assert_eq!(unescape("a\\rb"), "a\rb");
        assert_eq!(unescape("a\\\\b"), "a\\b");
        assert_eq!(unescape("a\\\"b"), "a\"b");
    }

    #[test]
    fn unescape_unknown_escape_and_trailing_backslash_are_kept() {
        assert_eq!(unescape("a\\qb"), "a\\qb");
        assert_eq!(unescape("abc\\"), "abc\\");
        assert_eq!(unescape("plain"), "plain");
    }

    #[test]
    fn positional_text_skips_value_flags() {
        let args = vec![
            "zmux".to_string(),
            "send-surface".to_string(),
            "--surface".to_string(),
            "surface:2".to_string(),
            "echo hi".to_string(),
        ];
        assert_eq!(positional_text(&args).as_deref(), Some("echo hi"));
        let args = vec![
            "zmux".to_string(),
            "new-split".to_string(),
            "right".to_string(),
        ];
        assert_eq!(positional_text(&args).as_deref(), Some("right"));
    }
}
