//! zmux desktop (Tauri 2) entry point.
//!
//! The Tauri commands below are deliberately thin: each one builds a
//! `zmux_protocol::Request` and hands it to
//! `zmux_server::ServerState::handle_request`, the same code path the
//! Unix-socket server and the CLI use. The in-process `ServerState`
//! lives in Tauri-managed state, so the desktop app does not need a
//! separate `zmux server` process. All real logic (pane model, PTY
//! sessions, error handling) lives in `zmux-core` / `zmux-server` and
//! is covered by `cargo test --workspace` — the Tauri layer itself has
//! no logic of its own to unit-test, and it cannot be compiled on the
//! headless VM this project was built on (see Cargo.toml note: the
//! gdk-3.0 system library is missing). Run `cargo check` here on a dev
//! machine with the Tauri system dependencies installed.

use serde_json::json;
use std::sync::Mutex;
use tauri::State;
use zmux_protocol::{Request, Response, SplitDirection};
use zmux_server::ServerState;

struct AppState(Mutex<ServerState>);

/// Lock the state without panicking on a poisoned mutex: if a previous
/// command panicked while holding the lock, take the inner state back
/// instead of crashing the app.
fn lock<'a>(state: &'a State<'_, AppState>) -> std::sync::MutexGuard<'a, ServerState> {
    state.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn call(state: &State<AppState>, req: Request) -> Response {
    lock(state).handle_request(req)
}

fn err(msg: impl Into<String>) -> Response {
    Response {
        ok: false,
        data: None,
        error: Some(msg.into()),
    }
}

#[tauri::command]
fn list_workspaces(state: State<AppState>) -> Response {
    call(&state, Request::ListWorkspaces)
}

#[tauri::command]
fn list_panes(state: State<AppState>, workspace: Option<String>) -> Response {
    call(&state, Request::ListPanes { workspace })
}

#[tauri::command]
fn list_pane_surfaces(state: State<AppState>, pane: String) -> Response {
    let res = call(&state, Request::ListPanes { workspace: None });
    let Some(data) = res.data else {
        return err("list_panes returned no data");
    };
    let panes = data
        .get("panes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    match panes
        .iter()
        .find(|p| p.get("id").and_then(|v| v.as_str()) == Some(pane.as_str()))
    {
        Some(pane) => Response {
            ok: true,
            data: Some(json!({
                "pane": pane.get("id"),
                "surfaces": pane.get("surfaces"),
                "focused_surface": pane.get("focused_surface"),
            })),
            error: None,
        },
        None => err(format!("pane not found: {pane}")),
    }
}

#[tauri::command]
fn new_split(state: State<AppState>, direction: String) -> Response {
    let direction = match direction.as_str() {
        "right" => SplitDirection::Right,
        "down" => SplitDirection::Down,
        other => return err(format!("unknown direction: {other} (right|down)")),
    };
    call(&state, Request::NewSplit { direction })
}

#[tauri::command]
fn focus_pane(state: State<AppState>, pane: String) -> Response {
    call(&state, Request::FocusPane { pane })
}

#[tauri::command]
fn close_surface(state: State<AppState>, surface: String) -> Response {
    call(&state, Request::CloseSurface { surface })
}

#[tauri::command]
fn close_pane(state: State<AppState>, pane: String) -> Response {
    call(&state, Request::ClosePane { pane })
}

#[tauri::command]
fn send_surface(state: State<AppState>, surface: String, text: String) -> Response {
    call(&state, Request::SendSurface { surface, text })
}

/// xterm.js의 터미널 질의 응답을 보낸다. 서버는 질의한 프로세스
/// 그룹이 지금도 PTY 전경일 때만 쓴다 (`data.delivered`/`data.dropped`).
#[tauri::command]
fn send_reply(state: State<AppState>, surface: String, text: String) -> Response {
    call(&state, Request::SendReply { surface, text })
}

#[tauri::command]
fn send_key_surface(state: State<AppState>, surface: String, key: String) -> Response {
    call(&state, Request::SendKeySurface { surface, key })
}

#[tauri::command]
fn capture_pane(state: State<AppState>, surface: String, scrollback: bool) -> Response {
    call(&state, Request::CapturePane {
        surface,
        scrollback,
    })
}

/// 데스크톱 터미널 렌더링용: ANSI를 그대로 반환한다.
#[tauri::command]
fn capture_raw(state: State<AppState>, surface: String, known_bytes: Option<u64>) -> Response {
    // known_bytes가 없어도 동작한다 — 옛 프런트가 필드 없이
    // 부르면 0(전체 버퍼)으로 간주한다.
    call(
        &state,
        Request::CaptureRaw {
            surface,
            known_bytes: known_bytes.unwrap_or(0),
        },
    )
}

#[tauri::command]
fn send_message(state: State<AppState>, to: String, text: String) -> Response {
    call(&state, Request::SendMessage { to, text })
}

#[tauri::command]
fn list_inbox(state: State<AppState>, surface: String) -> Response {
    call(&state, Request::ListInbox { surface })
}

#[tauri::command]
fn set_status(
    state: State<AppState>,
    surface: String,
    status: String,
    log: Option<String>,
) -> Response {
    call(&state, Request::SetStatus {
        surface,
        status,
        log,
    })
}

fn main() {
    tauri::Builder::default()
        .manage(AppState(Mutex::new(ServerState::new())))
        .invoke_handler(tauri::generate_handler![
            list_workspaces,
            list_panes,
            list_pane_surfaces,
            new_split,
            focus_pane,
            close_surface,
            close_pane,
            send_surface,
            send_reply,
            send_key_surface,
            capture_pane,
            capture_raw,
            send_message,
            list_inbox,
            set_status
        ])
        .run(tauri::generate_context!())
        .expect("error while running zmux");
}
