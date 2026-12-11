//! zmux-server: Unix Socket 서버. CLI / 데스크톱의 요청을 받아 코어 상태를 바꾼다.
//!
//! 소켓 경로: `$TMPDIR/zmux-<uid>.sock` (없으면 `/tmp/zmux-<uid>.sock`).
//! 한 연결당 한 줄의 JSON `Request`를 받아 한 줄의 JSON `Response`를 반환한다 (NDJSON).
//! 서버는 하나의 `ServerState`를 가지며, 동시 접속은 `tokio::sync::Mutex`로 직렬화한다.

use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Mutex;
use zmux_core::{PaneStatus, ZmuxState};
use zmux_protocol::{Request, Response, TeamPreset};
use zmux_pty::{PortablePtySession, PtySession};

/// 서버가 듣는 Unix Socket 경로: `$TMPDIR/zmux-<uid>.sock`
/// (`$TMPDIR`이 없으면 `/tmp/zmux-<uid>.sock`).
pub fn socket_path() -> PathBuf {
    let tmp = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(tmp).join(format!("zmux-{}.sock", current_uid()))
}

/// 현재 프로세스의 uid. `/proc/self` 소유자(Linux)를 먼저 보고,
/// 없으면 `id -u`를 실행하고, 그것도 안 되면 0을 쓴다.
fn current_uid() -> u32 {
    use std::os::unix::fs::MetadataExt;
    if let Ok(md) = std::fs::metadata("/proc/self") {
        return md.uid();
    }
    if let Ok(out) = std::process::Command::new("id").arg("-u").output() {
        if let Ok(s) = String::from_utf8(out.stdout) {
            if let Ok(n) = s.trim().parse::<u32>() {
                return n;
            }
        }
    }
    0
}

fn ok(data: serde_json::Value) -> Response {
    Response {
        ok: true,
        data: Some(data),
        error: None,
    }
}

fn err(msg: impl Into<String>) -> Response {
    Response {
        ok: false,
        data: None,
        error: Some(msg.into()),
    }
}

/// `workspace:12` 같은 id의 숫자 부분을 뽑는다. 없으면 0.
fn id_num(id: &str) -> u32 {
    id.rsplit(':')
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0)
}

/// 서버 상태: 코어 상태 + surface별 PTY 세션 (키는 surface id).
/// surface를 만들 때 PTY를 spawn하고, 닫을 때 세션을 drop(자식 kill)한다.
pub struct ServerState {
    pub state: ZmuxState,
    pub sessions: HashMap<String, PortablePtySession>,
}

impl Default for ServerState {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerState {
    /// 기본 workspace(`workspace:1`, 이름 "default") + pane(`pane:1`) +
    /// surface(`surface:1`)를 만들고, surface:1의 PTY 세션을 spawn한다.
    pub fn new() -> Self {
        let mut state = ZmuxState::new();
        let ws = state.new_workspace("default");
        let mut sessions = HashMap::new();
        match state.create_pane(&ws) {
            Ok(pane_id) => {
                if let Some(surface_id) = state
                    .find_pane(&pane_id)
                    .and_then(|p| p.surfaces.first().map(|s| s.id.clone()))
                {
                    match Self::spawn_session(&state, &surface_id) {
                        Ok(session) => {
                            sessions.insert(surface_id, session);
                        }
                        Err(e) => {
                            eprintln!("zmux server: failed to spawn shell for {surface_id}: {e}")
                        }
                    }
                }
            }
            Err(e) => eprintln!("zmux server: failed to create initial pane: {e}"),
        }
        Self { state, sessions }
    }

    /// surface의 환경변수(`env_vars_for`)를 받아 PTY 세션을 spawn한다.
    fn spawn_session(state: &ZmuxState, surface_id: &str) -> std::io::Result<PortablePtySession> {
        let env = state
            .env_vars_for(surface_id)
            .map_err(std::io::Error::other)?;
        let env_refs: Vec<(&str, &str)> =
            env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        PortablePtySession::spawn(None, 80, 24, &env_refs)
    }

    /// Step 5.4 — 세션 파일 경로: `$HOME/.zmux/session.json`.
    /// `$HOME`이 없으면 저장을 건너뛴다 (None).
    pub fn session_path() -> Option<PathBuf> {
        std::env::var("HOME")
            .ok()
            .map(|h| PathBuf::from(h).join(".zmux").join("session.json"))
    }

    /// 현재 `ZmuxState`를 세션 파일에 저장한다. 원자성을 위해 임시
    /// 파일에 쓰고 rename한다. 실패하면 Err를 반환한다 (호출자는 무시해도 된다).
    pub fn save_session(&self) -> std::io::Result<()> {
        match Self::session_path() {
            Some(path) => self.save_session_to(&path),
            None => Ok(()),
        }
    }

    /// 테스트용: 지정한 경로에 세션을 저장한다.
    pub fn save_session_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(&self.state)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// 저장된 `ZmuxState`로부터 서버를 복원한다. PTY 세션은 전부 새로
    /// spawn한다 (이전 셸의 출력은 복원하지 않는다). surface 상태는
    /// 새 셸이므로 `Idle`로 되돌리고, inbox/이름/포커스/구조는 유지한다.
    /// spawn에 실패한 surface는 건너뛰고 계속한다 (시작을 막지 않는다).
    pub fn restore(state: ZmuxState) -> Self {
        let mut sessions = HashMap::new();
        let surface_ids: Vec<String> = state
            .workspaces
            .values()
            .flat_map(|ws| ws.panes.iter())
            .flat_map(|p| p.surfaces.iter())
            .map(|s| s.id.clone())
            .collect();
        let mut state = state;
        for sid in &surface_ids {
            if let Some(s) = state.find_surface_mut(sid) {
                s.status = PaneStatus::Idle;
                s.last_log = String::new();
            }
            match Self::spawn_session(&state, sid) {
                Ok(session) => {
                    sessions.insert(sid.clone(), session);
                }
                Err(e) => eprintln!("zmux server: failed to restore shell for {sid}: {e}"),
            }
        }
        Self { state, sessions }
    }

    /// 지정한 경로의 세션 파일을 읽어 복원한다. 파일이 없거나 깨졌으면 Err.
    pub fn load_session_from(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read session file {}: {e}", path.display()))?;
        let state: ZmuxState = serde_json::from_str(&text)
            .map_err(|e| format!("cannot parse session file {}: {e}", path.display()))?;
        Ok(Self::restore(state))
    }

    /// 기본 경로의 세션을 읽어 복원한다. 파일이 없거나 깨졌으면
    /// 경고를 남기고 빈 서버로 시작한다 (절대 시작을 막지 않는다).
    pub fn load_or_new() -> Self {
        match Self::session_path() {
            Some(path) if path.exists() => match Self::load_session_from(&path) {
                Ok(server) => {
                    eprintln!("zmux server: restored session from {}", path.display());
                    server
                }
                Err(e) => {
                    eprintln!("zmux server: {e}; starting fresh");
                    Self::new()
                }
            },
            _ => Self::new(),
        }
    }

    /// Step 5.2 — 죽은 셸을 가진 surface의 pane을 닫는다.
    /// 셸이 죽으면(tmux처럼) pane이 닫히는 게 기대 동작이다.
    /// `exit`을 쳤는데 pane이 그대로 남아 있으면 사용자는
    /// 종료가 안 된 것으로 느낀다. surface를 닫고, pane이
    /// 비면 pane도 닫는다. 닫은 게 있으면 세션 파일을 저장해
    /// 재시작 때 죽은 pane이 되살아나지 않게 한다.
    /// (예전에는 상태를 `error`로만 바꿨다. 그 동작은 폐기한다.)
    pub fn refresh_dead_surfaces(&mut self) {
        let dead: Vec<String> = self
            .sessions
            .iter()
            .filter(|(_, s)| !s.is_alive())
            .map(|(id, _)| id.clone())
            .collect();
        if dead.is_empty() {
            return;
        }
        for id in &dead {
            let pane_id = self.state.find_surface(id).map(|s| s.pane_id.clone());
            self.sessions.remove(id);
            let _ = self.state.close_surface(id);
            if let Some(pane_id) = pane_id {
                if self.state.list_surfaces(&pane_id).is_empty() {
                    let _ = self.state.close_pane(&pane_id);
                }
            }
        }
        let _ = self.save_session();
    }

    /// Step 5.3 — 팀 프리셋으로 workspace + pane들을 한 번에 만든다.
    /// 첫 pane이 오케스트레이터, 나머지는 `new-split right`으로 만든
    /// 워커다. 각 pane의 `command`가 비어 있지 않으면 만들어진 직후
    /// 해당 surface에 전송한다. 실패한 spawn이 있으면 그 pane을 되돌리고
    /// Err 응답을 반환한다.
    pub fn team_up(&mut self, preset: TeamPreset) -> Response {
        let panes = if preset.panes.is_empty() {
            TeamPreset::default_team().panes
        } else {
            preset.panes.clone()
        };
        let name = if preset.name.is_empty() {
            "team".to_string()
        } else {
            preset.name.clone()
        };
        let ws_id = self.state.new_workspace(name);
        let mut created: Vec<(String, String, String)> = Vec::new(); // (pane, surface, role)
        for (i, preset_pane) in panes.iter().enumerate() {
            let pane_id = if i == 0 {
                match self.state.create_pane(&ws_id) {
                    Ok(id) => id,
                    Err(e) => return err(e),
                }
            } else {
                match self.state.new_split(zmux_protocol::SplitDirection::Right) {
                    Ok(id) => id,
                    Err(e) => return err(e),
                }
            };
            let surface_id = match self
                .state
                .find_pane(&pane_id)
                .and_then(|p| p.surfaces.first().map(|s| s.id.clone()))
            {
                Some(id) => id,
                None => {
                    let _ = self.state.close_pane(&pane_id);
                    return err("new pane has no surface");
                }
            };
            match Self::spawn_session(&self.state, &surface_id) {
                Ok(session) => {
                    self.sessions.insert(surface_id.clone(), session);
                }
                Err(e) => {
                    let _ = self.state.close_pane(&pane_id);
                    return err(format!("failed to spawn shell: {e}"));
                }
            }
            if !preset_pane.command.trim().is_empty() {
                let mut text = preset_pane.command.clone();
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                if let Some(session) = self.sessions.get_mut(&surface_id) {
                    if let Err(e) = session.write(&text) {
                        eprintln!("zmux server: team_up command failed for {surface_id}: {e}");
                    }
                }
            }
            created.push((pane_id, surface_id, preset_pane.role.clone()));
        }
        ok(json!({
            "workspace": ws_id,
            "panes": created.iter().map(|(pane, surface, role)| json!({
                "pane": pane,
                "surface": surface,
                "role": role,
            })).collect::<Vec<_>>(),
        }))
    }

    /// 요청을 처리한다. 존재하지 않는 id는 panic 없이
    /// `ok: false` + `"<종류> not found: <id>"` 에러를 반환한다.
    pub fn handle_request(&mut self, req: Request) -> Response {
        // 상태를 바꾸는 요청은 성공하면 세션 파일을 저장한다 (Step 5.4).
        // 저장 실패는 무시한다 — 서버 동작을 막지 않는다.
        let mutating = matches!(
            req,
            Request::NewSplit { .. }
                | Request::FocusPane { .. }
                | Request::CloseSurface { .. }
                | Request::ClosePane { .. }
                | Request::SendMessage { .. }
                | Request::SetStatus { .. }
                | Request::TeamUp { .. }
        );
        let res = self.handle_request_inner(req);
        if mutating && res.ok {
            let _ = self.save_session();
        }
        res
    }

    fn handle_request_inner(&mut self, req: Request) -> Response {
        match req {
            Request::Identify => {
                let (pane, surface) = match self.state.current_workspace() {
                    Some(ws) => {
                        let pane = ws.focused_pane.clone();
                        let surface = pane
                            .as_ref()
                            .and_then(|p| self.state.find_pane(p))
                            .and_then(|p| p.focused_surface.clone());
                        (pane, surface)
                    }
                    None => (None, None),
                };
                ok(json!({
                    "window": "window:1",
                    "workspace": self.state.current_workspace,
                    "pane": pane,
                    "surface": surface,
                }))
            }
            Request::ListWorkspaces => {
                let mut workspaces = self.state.list_workspaces();
                workspaces.sort_by_key(|ws| id_num(&ws.id));
                ok(json!({
                    "workspaces": workspaces,
                    "current_workspace": self.state.current_workspace,
                }))
            }
            Request::ListPanes { workspace } => {
                self.refresh_dead_surfaces();
                if let Some(ws_id) = &workspace {
                    if self.state.get_workspace(ws_id).is_none() {
                        return err(format!("workspace not found: {ws_id}"));
                    }
                }
                let ws_id = workspace
                    .clone()
                    .or_else(|| self.state.current_workspace.clone());
                let panes = self.state.list_panes(workspace.as_deref());
                ok(json!({
                    "workspace": ws_id,
                    "panes": panes,
                }))
            }
            Request::NewSplit { direction } => {
                let pane_id = match self.state.new_split(direction) {
                    Ok(id) => id,
                    Err(e) => return err(e),
                };
                let surface_id = self
                    .state
                    .find_pane(&pane_id)
                    .and_then(|p| p.surfaces.first().map(|s| s.id.clone()));
                match surface_id {
                    Some(sid) => match Self::spawn_session(&self.state, &sid) {
                        Ok(session) => {
                            self.sessions.insert(sid.clone(), session);
                            ok(json!({
                                "pane": pane_id,
                                "surface": sid,
                                "direction": direction,
                            }))
                        }
                        Err(e) => {
                            // 셸을 못 띄우면 만든 pane을 되돌린다.
                            let _ = self.state.close_pane(&pane_id);
                            err(format!("failed to spawn shell: {e}"))
                        }
                    },
                    None => {
                        let _ = self.state.close_pane(&pane_id);
                        err("new pane has no surface")
                    }
                }
            }
            Request::FocusPane { pane } => match self.state.focus_pane(&pane) {
                Ok(()) => ok(json!({ "pane": pane })),
                Err(e) => err(e),
            },
            Request::ClosePane { pane } => {
                let surfaces: Vec<String> = match self.state.find_pane(&pane) {
                    Some(p) => p.surfaces.iter().map(|s| s.id.clone()).collect(),
                    None => return err(format!("pane not found: {pane}")),
                };
                for sid in &surfaces {
                    self.sessions.remove(sid);
                }
                match self.state.close_pane(&pane) {
                    Ok(_) => ok(json!({ "pane": pane })),
                    Err(e) => err(e),
                }
            }
            Request::CloseSurface { surface } => {
                let pane_id = self.state.find_surface(&surface).map(|s| s.pane_id.clone());
                match self.state.close_surface(&surface) {
                    Ok(_) => {
                        // 세션을 drop하면 자식 셸이 kill된다.
                        self.sessions.remove(&surface);
                        // surface가 전부 닫힌 pane은 좀비 pane이 되므로 함께 닫는다.
                        if let Some(pane_id) = pane_id {
                            if self.state.list_surfaces(&pane_id).is_empty() {
                                let _ = self.state.close_pane(&pane_id);
                            }
                        }
                        ok(json!({ "surface": surface }))
                    }
                    Err(e) => err(e),
                }
            }
            Request::SendSurface { surface, text } => {
                self.refresh_dead_surfaces();
                if self.state.find_surface(&surface).is_none() {
                    return err(format!("surface not found: {surface}"));
                }
                match self.sessions.get_mut(&surface) {
                    Some(session) => match session.write(&text) {
                        Ok(()) => ok(json!({ "surface": surface })),
                        Err(e) => err(format!("failed to write to surface {surface}: {e}")),
                    },
                    None => err(format!("no pty session for surface: {surface}")),
                }
            }
            Request::SendReply { surface, text } => {
                self.refresh_dead_surfaces();
                if self.state.find_surface(&surface).is_none() {
                    return err(format!("surface not found: {surface}"));
                }
                match self.sessions.get_mut(&surface) {
                    Some(session) => match session.write_reply(&text) {
                        Ok(outcome) => ok(json!({
                            "surface": surface,
                            "delivered": outcome.delivered,
                            "dropped": outcome.dropped,
                        })),
                        Err(e) => err(format!("failed to write reply to surface {surface}: {e}")),
                    },
                    None => err(format!("no pty session for surface: {surface}")),
                }
            }
            Request::SendKeySurface { surface, key } => {
                self.refresh_dead_surfaces();
                if self.state.find_surface(&surface).is_none() {
                    return err(format!("surface not found: {surface}"));
                }
                match self.sessions.get_mut(&surface) {
                    Some(session) => match session.send_key(&key) {
                        Ok(()) => ok(json!({ "surface": surface, "key": key })),
                        Err(e) => err(format!("failed to send key to surface {surface}: {e}")),
                    },
                    None => err(format!("no pty session for surface: {surface}")),
                }
            }
            Request::CapturePane {
                surface,
                scrollback,
            } => {
                self.refresh_dead_surfaces();
                if self.state.find_surface(&surface).is_none() {
                    return err(format!("surface not found: {surface}"));
                }
                match self.sessions.get(&surface) {
                    Some(session) => {
                        let output = if scrollback {
                            session.capture_scrollback()
                        } else {
                            session.capture_screen()
                        };
                        ok(json!({
                            "surface": surface,
                            "scrollback": scrollback,
                            "output": output,
                        }))
                    }
                    None => err(format!("no pty session for surface: {surface}")),
                }
            }
            Request::CaptureRaw {
                surface,
                known_bytes,
            } => {
                self.refresh_dead_surfaces();
                if self.state.find_surface(&surface).is_none() {
                    return err(format!("surface not found: {surface}"));
                }
                match self.sessions.get(&surface) {
                    Some(session) => {
                        // 증분 캡처: 프런트가 이미 그린 부분은 안 보낸다.
                        // 매번 전체 버퍼를 복사+JSON으로 보내면 세션이
                        // 길어질수록 폴링이 느려진다 (느림의 주범).
                        let (output, reset) = session.capture_raw_since(known_bytes as usize);
                        ok(json!({
                            "surface": surface,
                            "output": output,
                            "reset": reset,
                        }))
                    }
                    None => err(format!("no pty session for surface: {surface}")),
                }
            }
            Request::SendMessage { to, text } => match self.state.send_message(&to, text, None) {
                Ok(()) => ok(json!({ "to": to })),
                Err(e) => err(e),
            },
            Request::ListInbox { surface } => match self.state.inbox(&surface) {
                Ok(messages) => ok(json!({ "surface": surface, "messages": messages })),
                Err(e) => err(e),
            },
            Request::TeamUp { preset } => {
                self.team_up(preset.unwrap_or_else(TeamPreset::default_team))
            }
            Request::SetStatus {
                surface,
                status,
                log,
            } => {
                let parsed: PaneStatus = match status.parse() {
                    Ok(s) => s,
                    Err(e) => return err(e),
                };
                match self
                    .state
                    .set_status(&surface, parsed, log.unwrap_or_default())
                {
                    Ok(()) => ok(json!({ "surface": surface, "status": status })),
                    Err(e) => err(e),
                }
            }
        }
    }
}

/// 연결 하나를 처리한다. NDJSON: 한 줄의 `Request`를 읽고
/// 한 줄의 `Response`를 쓴다. 연결이 끊길 때까지 반복한다.
async fn handle_connection(
    stream: UnixStream,
    shared: Arc<Mutex<ServerState>>,
) -> std::io::Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Request>(&line) {
            Ok(req) => {
                let mut state = shared.lock().await;
                state.handle_request(req)
            }
            Err(e) => err(format!("invalid request: {e}")),
        };
        let mut out = serde_json::to_string(&response).unwrap_or_else(|_| {
            r#"{"ok":false,"error":"failed to serialize response"}"#.to_string()
        });
        out.push('\n');
        writer.write_all(out.as_bytes()).await?;
        writer.flush().await?;
    }
    Ok(())
}

/// 소켓 서버를 띄운다. 이미 같은 경로에 서버가 떠 있으면 시작하지 않는다.
/// 낡은 소켓 파일이 남아 있으면 지우고 바인딩한다.
pub async fn serve() -> std::io::Result<()> {
    let path = socket_path();
    if std::os::unix::net::UnixStream::connect(&path).is_ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrInUse,
            format!(
                "zmux server is already running (socket: {})",
                path.display()
            ),
        ));
    }
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let listener = UnixListener::bind(&path)?;
    eprintln!("zmux server listening on {}", path.display());
    // Step 5.4 — 저장된 세션이 있으면 레이아웃을 복원한다.
    // 파일이 없거나 깨졌으면 빈 상태로 시작한다.
    let shared = Arc::new(Mutex::new(ServerState::load_or_new()));
    loop {
        let (stream, _) = listener.accept().await?;
        let shared = Arc::clone(&shared);
        tokio::spawn(async move {
            if let Err(e) = handle_connection(stream, shared).await {
                eprintln!("zmux server: connection error: {e}");
            }
        });
    }
}

/// 블로킹 진입점: CLI의 `zmux server`가 호출한다.
/// tokio 런타임을 만들고 `serve()`를 포그라운드로 실행한다.
pub fn serve_blocking() -> std::io::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(serve())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use zmux_protocol::SplitDirection;

    /// `CapturePane(scrollback)`을 폴링해 `needle`이 나올 때까지 기다린다 (최대 timeout).
    fn wait_for_capture(
        server: &mut ServerState,
        surface: &str,
        needle: &str,
        timeout: Duration,
    ) -> bool {
        let start = Instant::now();
        loop {
            let res = server.handle_request(Request::CapturePane {
                surface: surface.to_string(),
                scrollback: true,
            });
            if let Some(data) = res.data {
                if data
                    .get("output")
                    .and_then(|o| o.as_str())
                    .map(|o| o.contains(needle))
                    .unwrap_or(false)
                {
                    return true;
                }
            }
            if start.elapsed() >= timeout {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn new_split_send_capture_roundtrip() {
        let mut server = ServerState::new();
        let res = server.handle_request(Request::NewSplit {
            direction: SplitDirection::Right,
        });
        assert!(res.ok, "new-split failed: {:?}", res.error);
        let pane = res.data.as_ref().unwrap()["pane"].as_str().unwrap();
        let surface = res.data.as_ref().unwrap()["surface"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(pane, "pane:2");
        assert_eq!(surface, "surface:2");

        let res = server.handle_request(Request::SendSurface {
            surface: surface.clone(),
            text: "echo hello-zmux\n".to_string(),
        });
        assert!(res.ok, "send failed: {:?}", res.error);

        assert!(
            wait_for_capture(&mut server, &surface, "hello-zmux", Duration::from_secs(10)),
            "capture did not contain hello-zmux"
        );
    }

    #[test]
    fn send_to_missing_surface_returns_error() {
        let mut server = ServerState::new();
        let res = server.handle_request(Request::SendSurface {
            surface: "surface:99".to_string(),
            text: "echo hi\n".to_string(),
        });
        assert!(!res.ok);
        assert_eq!(res.error.as_deref(), Some("surface not found: surface:99"));

        let res = server.handle_request(Request::CapturePane {
            surface: "surface:99".to_string(),
            scrollback: false,
        });
        assert!(!res.ok);
        assert_eq!(res.error.as_deref(), Some("surface not found: surface:99"));

        let res = server.handle_request(Request::FocusPane {
            pane: "pane:99".to_string(),
        });
        assert!(!res.ok);
        assert_eq!(res.error.as_deref(), Some("pane not found: pane:99"));
    }

    #[test]
    fn send_message_lands_in_inbox() {
        let mut server = ServerState::new();
        let res = server.handle_request(Request::SendMessage {
            to: "surface:1".to_string(),
            text: "이 작업 해줘".to_string(),
        });
        assert!(res.ok, "send-message failed: {:?}", res.error);
        let inbox = server.state.inbox("surface:1").unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].text, "이 작업 해줘");
        assert_eq!(inbox[0].from, None);

        // 존재하지 않는 surface에는 에러를 반환한다.
        let res = server.handle_request(Request::SendMessage {
            to: "surface:99".to_string(),
            text: "x".to_string(),
        });
        assert!(!res.ok);
        assert_eq!(res.error.as_deref(), Some("surface not found: surface:99"));
    }

    #[test]
    fn close_surface_drops_pty_session() {
        let mut server = ServerState::new();
        assert!(server.sessions.contains_key("surface:1"));
        let res = server.handle_request(Request::CloseSurface {
            surface: "surface:1".to_string(),
        });
        assert!(res.ok, "close-surface failed: {:?}", res.error);
        assert!(!server.sessions.contains_key("surface:1"));

        // 닫힌 surface에 보내면 not found 에러다.
        let res = server.handle_request(Request::SendSurface {
            surface: "surface:1".to_string(),
            text: "echo hi\n".to_string(),
        });
        assert!(!res.ok);
        assert_eq!(res.error.as_deref(), Some("surface not found: surface:1"));
    }

    #[test]
    fn set_status_validates_status_string() {
        let mut server = ServerState::new();
        let res = server.handle_request(Request::SetStatus {
            surface: "surface:1".to_string(),
            status: "working".to_string(),
            log: Some("빌드 중".to_string()),
        });
        assert!(res.ok, "set-status failed: {:?}", res.error);
        let s = server.state.find_surface("surface:1").unwrap();
        assert_eq!(s.status, PaneStatus::Working);
        assert_eq!(s.last_log, "빌드 중");

        let res = server.handle_request(Request::SetStatus {
            surface: "surface:1".to_string(),
            status: "flying".to_string(),
            log: None,
        });
        assert!(!res.ok);
        assert!(res.error.as_deref().unwrap().contains("unknown status"));
    }

    #[test]
    fn identify_reflects_current_state() {
        let mut server = ServerState::new();
        let res = server.handle_request(Request::Identify);
        assert!(res.ok);
        let data = res.data.unwrap();
        assert_eq!(data["workspace"].as_str(), Some("workspace:1"));
        assert_eq!(data["pane"].as_str(), Some("pane:1"));
        assert_eq!(data["surface"].as_str(), Some("surface:1"));

        server
            .handle_request(Request::NewSplit {
                direction: SplitDirection::Down,
            })
            .data
            .unwrap();
        let res = server.handle_request(Request::Identify);
        let data = res.data.unwrap();
        assert_eq!(data["pane"].as_str(), Some("pane:2"));
        assert_eq!(data["surface"].as_str(), Some("surface:2"));
    }

    #[test]
    fn list_inbox_request_returns_messages() {
        let mut server = ServerState::new();
        server
            .handle_request(Request::SendMessage {
                to: "surface:1".to_string(),
                text: "첫 번째 지시".to_string(),
            })
            .data
            .unwrap();
        server
            .handle_request(Request::SendMessage {
                to: "surface:1".to_string(),
                text: "두 번째 지시".to_string(),
            })
            .data
            .unwrap();
        let res = server.handle_request(Request::ListInbox {
            surface: "surface:1".to_string(),
        });
        assert!(res.ok, "list-inbox failed: {:?}", res.error);
        let messages = res.data.as_ref().unwrap()["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["text"].as_str(), Some("첫 번째 지시"));
        assert_eq!(messages[1]["text"].as_str(), Some("두 번째 지시"));

        let res = server.handle_request(Request::ListInbox {
            surface: "surface:99".to_string(),
        });
        assert!(!res.ok);
        assert_eq!(res.error.as_deref(), Some("surface not found: surface:99"));
    }

    #[test]
    fn team_up_builds_four_panes_and_runs_commands() {
        let mut server = ServerState::new();
        let preset = TeamPreset {
            name: "e2e-team".to_string(),
            panes: vec![
                zmux_protocol::PresetPane {
                    role: "orchestrator".to_string(),
                    command: String::new(),
                },
                zmux_protocol::PresetPane {
                    role: "worker".to_string(),
                    command: "echo worker-hi".to_string(),
                },
                zmux_protocol::PresetPane {
                    role: "worker".to_string(),
                    command: String::new(),
                },
                zmux_protocol::PresetPane {
                    role: "worker".to_string(),
                    command: String::new(),
                },
            ],
        };
        let res = server.handle_request(Request::TeamUp {
            preset: Some(preset),
        });
        assert!(res.ok, "team-up failed: {:?}", res.error);
        let data = res.data.unwrap();
        assert_eq!(data["workspace"].as_str(), Some("workspace:2"));
        let panes = data["panes"].as_array().unwrap();
        assert_eq!(panes.len(), 4);
        assert_eq!(panes[0]["role"].as_str(), Some("orchestrator"));
        assert_eq!(panes[1]["role"].as_str(), Some("worker"));
        // 기본 workspace(pane:1) + 팀 workspace(pane 4개) = pane 5개
        assert_eq!(server.state.list_panes(None).len(), 4);
        // 워커의 명령이 실제로 실행됐는지 확인한다.
        let worker_surface = panes[1]["surface"].as_str().unwrap().to_string();
        assert!(
            wait_for_capture(
                &mut server,
                &worker_surface,
                "worker-hi",
                Duration::from_secs(10)
            ),
            "team_up worker command did not run"
        );

        // 프리셋이 없으면 기본 팀(오케스트레이터 1 + 워커 3)이 만들어진다.
        let res = server.handle_request(Request::TeamUp { preset: None });
        assert!(res.ok, "default team-up failed: {:?}", res.error);
        assert_eq!(
            res.data.as_ref().unwrap()["panes"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn session_save_load_roundtrip() {
        let path =
            std::env::temp_dir().join(format!("zmux-test-session-{}.json", std::process::id()));
        let mut server = ServerState::new();
        server
            .handle_request(Request::NewSplit {
                direction: SplitDirection::Right,
            })
            .data
            .unwrap();
        server
            .handle_request(Request::SendMessage {
                to: "surface:2".to_string(),
                text: "복원될 지시".to_string(),
            })
            .data
            .unwrap();
        server
            .handle_request(Request::SetStatus {
                surface: "surface:2".to_string(),
                status: "working".to_string(),
                log: Some("빌드 중".to_string()),
            })
            .data
            .unwrap();
        server.save_session_to(&path).expect("save session");

        let restored = ServerState::load_session_from(&path).expect("load session");
        // 레이아웃이 그대로 복원된다.
        assert_eq!(restored.state.list_workspaces().len(), 1);
        assert_eq!(restored.state.list_panes(None).len(), 2);
        assert!(restored.sessions.contains_key("surface:1"));
        assert!(restored.sessions.contains_key("surface:2"));
        // inbox는 유지되고, 상태는 새 셸이므로 Idle로 되돌아간다.
        assert_eq!(restored.state.inbox("surface:2").unwrap().len(), 1);
        assert_eq!(
            restored.state.inbox("surface:2").unwrap()[0].text,
            "복원될 지시"
        );
        let s = restored.state.find_surface("surface:2").unwrap();
        assert_eq!(s.status, PaneStatus::Idle);
        assert_eq!(s.last_log, "");
        // 복원된 세션으로 명령을 보내면 동작한다.
        let mut restored = restored;
        let res = restored.handle_request(Request::SendSurface {
            surface: "surface:2".to_string(),
            text: "echo restored-ok\n".to_string(),
        });
        assert!(res.ok, "send after restore failed: {:?}", res.error);
        assert!(wait_for_capture(
            &mut restored,
            "surface:2",
            "restored-ok",
            Duration::from_secs(10)
        ));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn session_load_corrupt_file_falls_back_to_fresh() {
        let path =
            std::env::temp_dir().join(format!("zmux-test-corrupt-{}.json", std::process::id()));
        std::fs::write(&path, "{not valid json").unwrap();
        assert!(ServerState::load_session_from(&path).is_err());
        // 깨진 파일이 있어도 빈 서버로 시작할 수 있어야 한다.
        let fresh = ServerState::new();
        assert_eq!(fresh.state.list_panes(None).len(), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn capture_raw_keeps_ansi_escapes() {
        let mut server = ServerState::new();
        let res = server.handle_request(Request::SendSurface {
            surface: "surface:1".to_string(),
            text: "printf '\\033[31mred\\033[0m\\n'\n".to_string(),
        });
        assert!(res.ok, "send failed: {:?}", res.error);
        let start = Instant::now();
        let mut saw_raw = false;
        while start.elapsed() < Duration::from_secs(10) {
            let res = server.handle_request(Request::CaptureRaw {
                surface: "surface:1".to_string(),
                known_bytes: 0,
            });
            if let Some(data) = res.data {
                if data
                    .get("output")
                    .and_then(|o| o.as_str())
                    .map(|o| o.contains("\x1b[31mred"))
                    .unwrap_or(false)
                {
                    saw_raw = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(saw_raw, "capture_raw lost ANSI escapes");

        // 없는 surface는 에러다.
        let res = server.handle_request(Request::CaptureRaw {
            surface: "surface:99".to_string(),
            known_bytes: 0,
        });
        assert!(!res.ok);
        assert_eq!(res.error.as_deref(), Some("surface not found: surface:99"));
    }

    #[test]
    fn capture_raw_without_known_bytes_returns_full_buffer() {
        // 옛 프런트/클라이언트는 known_bytes 없이 CaptureRaw를 보낸다.
        // serde default로 0이 돼 전체 버퍼가 와야 한다 (예전에는
        // `missing field known_bytes` 에러로 터미널이 텅 비었다).
        let mut server = ServerState::new();
        server
            .handle_request(Request::SendSurface {
                surface: "surface:1".to_string(),
                text: "echo old-client-check\n".to_string(),
            })
            .data
            .unwrap();
        let req: Request =
            serde_json::from_str(r#"{"method":"capture_raw","surface":"surface:1"}"#)
                .expect("old-style CaptureRaw should deserialize");
        let start = Instant::now();
        let mut saw_output = false;
        while start.elapsed() < Duration::from_secs(10) {
            let res = server.handle_request(req.clone());
            assert!(res.ok, "old-style CaptureRaw failed: {:?}", res.error);
            if let Some(data) = res.data {
                if data
                    .get("output")
                    .and_then(|o| o.as_str())
                    .map(|o| o.contains("old-client-check"))
                    .unwrap_or(false)
                {
                    saw_output = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(saw_output, "old-style CaptureRaw did not return output");
    }

    #[test]
    fn capture_raw_incremental() {
        // known_bytes 이후의 출력만 온다. 프런트가 매번 전체
        // 버퍼를 받지 않게 한다. 명령은 printf로 쓴다: `echo
        // first-line`이면 명령 에코에도 "first-line"이 있어서 실제
        // 출력 전에 대기가 끝나고, 늦게 온 출력이 두 번째 캡처에
        // 섞여 실패한다 (macOS zsh에서 실패했다).
        let mut server = ServerState::new();
        server
            .handle_request(Request::SendSurface {
                surface: "surface:1".to_string(),
                text: "printf 'first-%s\\n' line\n".to_string(),
            })
            .data
            .unwrap();
        let start = Instant::now();
        let mut first_len = 0;
        loop {
            let res = server.handle_request(Request::CaptureRaw {
                surface: "surface:1".to_string(),
                known_bytes: 0,
            });
            let output = res
                .data
                .as_ref()
                .and_then(|d| d.get("output"))
                .and_then(|o| o.as_str())
                .unwrap_or("")
                .to_string();
            if output.contains("first-line") {
                first_len = output.len();
                break;
            }
            if start.elapsed() > Duration::from_secs(10) {
                panic!("first-line did not arrive");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // 같은 오프셋으로 다시 물으면 새 출력이 없어서 빈 문자열이다.
        let res = server.handle_request(Request::CaptureRaw {
            surface: "surface:1".to_string(),
            known_bytes: first_len as u64,
        });
        assert!(res.ok);
        assert_eq!(
            res.data
                .as_ref()
                .and_then(|d| d.get("output"))
                .and_then(|o| o.as_str()),
            Some("")
        );
        assert_eq!(
            res.data
                .as_ref()
                .and_then(|d| d.get("reset"))
                .and_then(|r| r.as_bool()),
            Some(false)
        );
        // 더 출력하면 그 부분만 온다.
        server
            .handle_request(Request::SendSurface {
                surface: "surface:1".to_string(),
                text: "printf 'second-%s\\n' line\n".to_string(),
            })
            .data
            .unwrap();
        let start = Instant::now();
        let mut got_second = false;
        while start.elapsed() < Duration::from_secs(10) {
            let res = server.handle_request(Request::CaptureRaw {
                surface: "surface:1".to_string(),
                known_bytes: first_len as u64,
            });
            let output = res
                .data
                .as_ref()
                .and_then(|d| d.get("output"))
                .and_then(|o| o.as_str())
                .unwrap_or("")
                .to_string();
            if output.contains("second-line") {
                assert!(!output.contains("first-line"), "old output was resent");
                got_second = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(got_second, "second-line did not arrive incrementally");
        // 버퍼보다 큰 오프셋이면 전체 버퍼와 reset=true가 온다.
        let res = server.handle_request(Request::CaptureRaw {
            surface: "surface:1".to_string(),
            known_bytes: 1_000_000,
        });
        assert!(res.ok);
        assert_eq!(
            res.data
                .as_ref()
                .and_then(|d| d.get("reset"))
                .and_then(|r| r.as_bool()),
            Some(true)
        );
        assert!(
            res.data
                .as_ref()
                .and_then(|d| d.get("output"))
                .and_then(|o| o.as_str())
                .map(|o| o.contains("first-line") && o.contains("second-line"))
                .unwrap_or(false),
            "reset did not return the full buffer"
        );
    }

    #[test]
    fn close_pane_drops_sessions() {
        let mut server = ServerState::new();
        server
            .handle_request(Request::NewSplit {
                direction: SplitDirection::Right,
            })
            .data
            .unwrap();
        assert!(server.sessions.contains_key("surface:2"));
        let res = server.handle_request(Request::ClosePane {
            pane: "pane:2".to_string(),
        });
        assert!(res.ok, "close-pane failed: {:?}", res.error);
        assert!(server.state.find_pane("pane:2").is_none());
        assert!(!server.sessions.contains_key("surface:2"));
        // 다른 pane은 그대로다.
        assert!(server.state.find_pane("pane:1").is_some());
        assert!(server.sessions.contains_key("surface:1"));

        let res = server.handle_request(Request::ClosePane {
            pane: "pane:99".to_string(),
        });
        assert!(!res.ok);
        assert_eq!(res.error.as_deref(), Some("pane not found: pane:99"));
    }

    #[test]
    fn dead_shell_closes_pane() {
        let mut server = ServerState::new();
        let res = server.handle_request(Request::SendSurface {
            surface: "surface:1".to_string(),
            text: "exit\n".to_string(),
        });
        assert!(res.ok, "send exit failed: {:?}", res.error);
        // 셸이 죽으면 pane이 닫힌다 (tmux처럼). 상태를 error로만
        // 바꾸고 pane을 남겨두는 예전 동작은 폐기했다.
        let start = Instant::now();
        let mut closed = false;
        while start.elapsed() < Duration::from_secs(10) {
            server.handle_request(Request::CapturePane {
                surface: "surface:1".to_string(),
                scrollback: false,
            });
            if server.state.find_surface("surface:1").is_none() {
                closed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(closed, "dead shell did not close the pane");
        assert!(server.state.find_pane("pane:1").is_none());
        assert!(!server.sessions.contains_key("surface:1"));
    }

    #[test]
    fn dead_shell_closes_only_its_surface() {
        let mut server = ServerState::new();
        server
            .handle_request(Request::NewSplit {
                direction: SplitDirection::Right,
            })
            .data
            .unwrap();
        // surface:1의 셸만 죽인다.
        server
            .handle_request(Request::SendSurface {
                surface: "surface:1".to_string(),
                text: "exit\n".to_string(),
            })
            .data
            .unwrap();
        let start = Instant::now();
        let mut closed = false;
        while start.elapsed() < Duration::from_secs(10) {
            server.handle_request(Request::ListPanes { workspace: None });
            if server.state.find_surface("surface:1").is_none() {
                closed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(closed, "dead surface:1 was not closed");
        // pane:2는 살아 있다.
        assert!(server.state.find_pane("pane:2").is_some());
        assert!(server.sessions.contains_key("surface:2"));
    }

    #[test]
    fn unsolicited_send_reply_is_dropped() {
        let mut server = ServerState::new();
        // 셸이 전경을 잡을 때까지 기다린다.
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10)
            && server.sessions["surface:1"].shell_in_foreground() != Some(true)
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        let res = server.handle_request(Request::SendReply {
            surface: "surface:1".to_string(),
            text: "\x1b[24;1R".to_string(),
        });
        assert!(res.ok, "send_reply failed: {:?}", res.error);
        // 짝이 되는 질의가 없으므로 버린다.
        let data = res.data.unwrap();
        assert_eq!(data["delivered"], json!(0));
        assert_eq!(data["dropped"], json!(1));

        let res = server.handle_request(Request::SendReply {
            surface: "surface:99".to_string(),
            text: "\x1b[24;1R".to_string(),
        });
        assert!(!res.ok);
        assert_eq!(res.error.as_deref(), Some("surface not found: surface:99"));
    }
}
