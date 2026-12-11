//! zmux-core: Workspace > Pane > Surface 모델과 상태 머신.
//! 진실의 원천(source of truth). UI는 이 상태를 미러링만 한다.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use zmux_protocol::SplitDirection;

/// Pane 상태. 오케스트레이터가 일일이 캡처하지 않고도 진행을 알 수 있게 한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneStatus {
    Idle,
    Working,
    Done,
    Error,
}

impl std::str::FromStr for PaneStatus {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "idle" => Ok(PaneStatus::Idle),
            "working" => Ok(PaneStatus::Working),
            "done" => Ok(PaneStatus::Done),
            "error" => Ok(PaneStatus::Error),
            other => Err(format!("unknown status: {other}")),
        }
    }
}

/// pane 간 `send-message`로 전달되는 지시. 수신 surface의 inbox에 쌓인다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// 보낸 surface id (없으면 오케스트레이터/외부).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Surface {
    pub id: String, // surface:N
    pub pane_id: String,
    pub title: String,
    pub status: PaneStatus,
    pub last_log: String,
    /// `send-message`로 받은 지시들 (받은 순서대로).
    #[serde(default)]
    pub inbox: Vec<Message>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pane {
    pub id: String, // pane:N
    pub workspace_id: String,
    pub surfaces: Vec<Surface>,
    pub focused_surface: Option<String>,
    /// 이 pane이 만들어질 때의 분할 방향 (`new-split right/down`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_direction: Option<SplitDirection>,
    /// 이 pane을 만들 때 갈라진 부모 pane id (`new-split`으로 만든 경우).
    /// `None`이면 workspace의 첫 pane이다. 데스크톱 UI가 pane들을
    /// 이진 분할 트리로 그릴 때 쓴다: 자식은 부모 pane의 영역
    /// 안에서만 갈라져야지, 화면 전체 행을 차지하면 안 된다.
    /// 옛 세션 파일에는 없는 필드라 `None`이 기본값이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_from: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String, // workspace:N
    pub name: String,
    pub panes: Vec<Pane>,
    /// 현재 포커스된 pane id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused_pane: Option<String>,
}

/// Step 5.4 — 세션 파일(`~/.zmux/session.json`)에 저장하기 위해
/// 직렬화한다. `next_*` 카운터도 함께 저장돼, 복원 뒤에도 id가 겹치지 않는다.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ZmuxState {
    pub workspaces: HashMap<String, Workspace>,
    pub current_workspace: Option<String>,
    next_workspace: u32,
    next_pane: u32,
    next_surface: u32,
}

impl ZmuxState {
    pub fn new() -> Self {
        Self::default()
    }

    // -- Workspace -------------------------------------------------------

    /// 기존 API (유지): 명시적 id로 workspace를 만들고 현재 workspace로 전환한다.
    pub fn create_workspace(
        &mut self,
        id: impl Into<String>,
        name: impl Into<String>,
    ) -> &Workspace {
        let id = id.into();
        // 명시적 id가 자동 카운터와 겹치지 않게 카운터를 앞으로 민다.
        if let Some(n) = id
            .strip_prefix("workspace:")
            .and_then(|s| s.parse::<u32>().ok())
        {
            self.next_workspace = self.next_workspace.max(n + 1);
        }
        let ws = Workspace {
            id: id.clone(),
            name: name.into(),
            panes: Vec::new(),
            focused_pane: None,
        };
        self.workspaces.insert(id.clone(), ws);
        self.current_workspace = Some(id.clone());
        &self.workspaces[&id]
    }

    /// 자동 id(`workspace:N`)로 workspace를 만들고 그 id를 반환한다.
    pub fn new_workspace(&mut self, name: impl Into<String>) -> String {
        let id = format!("workspace:{}", self.next_workspace.max(1));
        self.next_workspace = self.next_workspace.max(1) + 1;
        self.create_workspace(id.clone(), name);
        id
    }

    pub fn list_workspaces(&self) -> Vec<&Workspace> {
        self.workspaces.values().collect()
    }

    pub fn get_workspace(&self, id: &str) -> Option<&Workspace> {
        self.workspaces.get(id)
    }

    pub fn current_workspace(&self) -> Option<&Workspace> {
        self.current_workspace
            .as_ref()
            .and_then(|id| self.workspaces.get(id))
    }

    /// 현재 workspace를 전환한다.
    pub fn switch_workspace(&mut self, id: &str) -> Result<(), String> {
        if self.workspaces.contains_key(id) {
            self.current_workspace = Some(id.to_string());
            Ok(())
        } else {
            Err(format!("workspace not found: {id}"))
        }
    }

    /// workspace 이름을 바꾼다.
    pub fn rename_workspace(
        &mut self,
        id: &str,
        new_name: impl Into<String>,
    ) -> Result<(), String> {
        match self.workspaces.get_mut(id) {
            Some(ws) => {
                ws.name = new_name.into();
                Ok(())
            }
            None => Err(format!("workspace not found: {id}")),
        }
    }

    /// workspace를 닫는다. 닫힌 workspace가 현재 workspace였다면
    /// 남은 workspace 중 하나를 현재로 삼고, 없으면 현재를 비운다.
    /// 닫힌 workspace를 반환한다.
    pub fn close_workspace(&mut self, id: &str) -> Result<Workspace, String> {
        match self.workspaces.remove(id) {
            Some(ws) => {
                if self.current_workspace.as_deref() == Some(id) {
                    self.current_workspace = self.workspaces.keys().next().cloned();
                }
                Ok(ws)
            }
            None => Err(format!("workspace not found: {id}")),
        }
    }

    // -- Pane ------------------------------------------------------------

    /// 현재 workspace(없으면 첫 workspace)에 pane을 만들고 id를 반환한다.
    /// 새 pane에는 기본 surface가 하나 딸려 온다.
    pub fn create_pane(&mut self, workspace_id: &str) -> Result<String, String> {
        let pane_id = format!("pane:{}", self.next_pane.max(1));
        self.next_pane = self.next_pane.max(1) + 1;
        let surface_id = format!("surface:{}", self.next_surface.max(1));
        self.next_surface = self.next_surface.max(1) + 1;
        let ws = self
            .workspaces
            .get_mut(workspace_id)
            .ok_or_else(|| format!("workspace not found: {workspace_id}"))?;
        let surface = Surface {
            id: surface_id.clone(),
            pane_id: pane_id.clone(),
            title: String::new(),
            status: PaneStatus::Idle,
            last_log: String::new(),
            inbox: Vec::new(),
        };
        ws.panes.push(Pane {
            id: pane_id.clone(),
            workspace_id: workspace_id.to_string(),
            surfaces: vec![surface],
            focused_surface: Some(surface_id),
            split_direction: None,
            split_from: None,
        });
        ws.focused_pane = Some(pane_id.clone());
        Ok(pane_id)
    }

    /// 현재 workspace에 `direction` 방향으로 분할해 새 pane을 만든다.
    /// 방향은 새 pane에 저장되고, 포커스는 새 pane으로 이동한다.
    /// 갈라지는 pane(분할 직전 포커스된 pane)도 `split_from`에
    /// 기록한다 — UI가 새 pane을 그 pane의 영역 안에서만
    /// 가르게 하기 위해서다.
    pub fn new_split(&mut self, direction: SplitDirection) -> Result<String, String> {
        let ws_id = self
            .current_workspace
            .clone()
            .ok_or_else(|| "no current workspace".to_string())?;
        let parent = self
            .current_workspace()
            .and_then(|ws| ws.focused_pane.clone());
        let pane_id = self.create_pane(&ws_id)?;
        if let Some(pane) = self.find_pane_mut(&pane_id) {
            pane.split_direction = Some(direction);
            pane.split_from = parent;
        }
        Ok(pane_id)
    }

    /// 포커스를 해당 pane으로 이동한다. pane이 속한 workspace가 현재가
    /// 아니면 현재 workspace도 함께 전환한다.
    pub fn focus_pane(&mut self, pane_id: &str) -> Result<(), String> {
        let ws_id = self
            .workspace_id_of_pane(pane_id)
            .ok_or_else(|| format!("pane not found: {pane_id}"))?;
        self.current_workspace = Some(ws_id.clone());
        if let Some(ws) = self.workspaces.get_mut(&ws_id) {
            ws.focused_pane = Some(pane_id.to_string());
        }
        Ok(())
    }

    /// pane(안의 surface 포함)을 닫는다. 포커스였던 pane이면 같은
    /// workspace의 다른 pane으로 포커스를 옮긴다.
    pub fn close_pane(&mut self, pane_id: &str) -> Result<Pane, String> {
        let ws_id = self
            .workspace_id_of_pane(pane_id)
            .ok_or_else(|| format!("pane not found: {pane_id}"))?;
        let ws = self
            .workspaces
            .get_mut(&ws_id)
            .ok_or_else(|| format!("workspace not found: {ws_id}"))?;
        let pos = ws
            .panes
            .iter()
            .position(|p| p.id == pane_id)
            .ok_or_else(|| format!("pane not found: {pane_id}"))?;
        let pane = ws.panes.remove(pos);
        if ws.focused_pane.as_deref() == Some(pane_id) {
            ws.focused_pane = ws.panes.last().map(|p| p.id.clone());
        }
        Ok(pane)
    }

    pub fn list_panes(&self, workspace_id: Option<&str>) -> Vec<&Pane> {
        let ws_id = workspace_id
            .map(|s| s.to_string())
            .or_else(|| self.current_workspace.clone());
        match ws_id.and_then(|id| self.workspaces.get(&id)) {
            Some(ws) => ws.panes.iter().collect(),
            None => Vec::new(),
        }
    }

    pub fn find_pane(&self, pane_id: &str) -> Option<&Pane> {
        self.workspaces
            .values()
            .flat_map(|ws| ws.panes.iter())
            .find(|p| p.id == pane_id)
    }

    pub fn find_pane_mut(&mut self, pane_id: &str) -> Option<&mut Pane> {
        self.workspaces
            .values_mut()
            .flat_map(|ws| ws.panes.iter_mut())
            .find(|p| p.id == pane_id)
    }

    fn workspace_id_of_pane(&self, pane_id: &str) -> Option<String> {
        self.workspaces
            .values()
            .find(|ws| ws.panes.iter().any(|p| p.id == pane_id))
            .map(|ws| ws.id.clone())
    }

    // -- Surface ---------------------------------------------------------

    /// pane 안에 새 surface(탭)를 만들고 id를 반환한다.
    pub fn create_surface(
        &mut self,
        pane_id: &str,
        title: impl Into<String>,
    ) -> Result<String, String> {
        let surface_id = format!("surface:{}", self.next_surface.max(1));
        self.next_surface = self.next_surface.max(1) + 1;
        let pane = self
            .find_pane_mut(pane_id)
            .ok_or_else(|| format!("pane not found: {pane_id}"))?;
        pane.surfaces.push(Surface {
            id: surface_id.clone(),
            pane_id: pane_id.to_string(),
            title: title.into(),
            status: PaneStatus::Idle,
            last_log: String::new(),
            inbox: Vec::new(),
        });
        pane.focused_surface = Some(surface_id.clone());
        Ok(surface_id)
    }

    /// surface를 닫는다. 닫힌 surface가 포커스였으면 같은 pane의
    /// 다른 surface로 포커스를 옮긴다.
    pub fn close_surface(&mut self, surface_id: &str) -> Result<Surface, String> {
        for ws in self.workspaces.values_mut() {
            for pane in ws.panes.iter_mut() {
                if let Some(pos) = pane.surfaces.iter().position(|s| s.id == surface_id) {
                    let surface = pane.surfaces.remove(pos);
                    if pane.focused_surface.as_deref() == Some(surface_id) {
                        pane.focused_surface = pane.surfaces.last().map(|s| s.id.clone());
                    }
                    return Ok(surface);
                }
            }
        }
        Err(format!("surface not found: {surface_id}"))
    }

    pub fn find_surface(&self, surface_id: &str) -> Option<&Surface> {
        self.workspaces
            .values()
            .flat_map(|ws| ws.panes.iter())
            .flat_map(|p| p.surfaces.iter())
            .find(|s| s.id == surface_id)
    }

    pub fn find_surface_mut(&mut self, surface_id: &str) -> Option<&mut Surface> {
        self.workspaces
            .values_mut()
            .flat_map(|ws| ws.panes.iter_mut())
            .flat_map(|p| p.surfaces.iter_mut())
            .find(|s| s.id == surface_id)
    }

    pub fn list_surfaces(&self, pane_id: &str) -> Vec<&Surface> {
        match self.find_pane(pane_id) {
            Some(pane) => pane.surfaces.iter().collect(),
            None => Vec::new(),
        }
    }

    /// surface 상태와 한 줄 로그를 설정한다.
    pub fn set_status(
        &mut self,
        surface_id: &str,
        status: PaneStatus,
        log: impl Into<String>,
    ) -> Result<(), String> {
        match self.find_surface_mut(surface_id) {
            Some(s) => {
                s.status = status;
                s.last_log = log.into();
                Ok(())
            }
            None => Err(format!("surface not found: {surface_id}")),
        }
    }

    // -- Orchestration: send-message ------------------------------------

    /// `from`(없으면 None)이 `to` surface에 보낸 지시를 inbox에 저장한다.
    pub fn send_message(
        &mut self,
        to: &str,
        text: impl Into<String>,
        from: Option<String>,
    ) -> Result<(), String> {
        match self.find_surface_mut(to) {
            Some(s) => {
                s.inbox.push(Message {
                    from,
                    text: text.into(),
                });
                Ok(())
            }
            None => Err(format!("surface not found: {to}")),
        }
    }

    /// 수신 surface의 inbox를 조회한다 (받은 순서대로).
    pub fn inbox(&self, surface_id: &str) -> Result<Vec<Message>, String> {
        match self.find_surface(surface_id) {
            Some(s) => Ok(s.inbox.clone()),
            None => Err(format!("surface not found: {surface_id}")),
        }
    }

    // -- 환경변수 주입 ----------------------------------------------------

    /// surface에 주입할 환경변수들. PTY spawn 시 그대로 넘기면 된다.
    pub fn env_vars_for(&self, surface_id: &str) -> Result<Vec<(String, String)>, String> {
        let surface = self
            .find_surface(surface_id)
            .ok_or_else(|| format!("surface not found: {surface_id}"))?;
        let pane_id = surface.pane_id.clone();
        let workspace_id = self.workspace_id_of_pane(&pane_id).unwrap_or_default();
        Ok(env_vars(&surface.id, &workspace_id, &pane_id))
    }
}

/// surface에 주입할 환경변수 (surface id만으로 만들 수 있는 순수 헬퍼).
pub fn env_vars(surface_id: &str, workspace_id: &str, pane_id: &str) -> Vec<(String, String)> {
    vec![
        ("ZMUX_SURFACE_ID".to_string(), surface_id.to_string()),
        ("ZMUX_WORKSPACE_ID".to_string(), workspace_id.to_string()),
        ("ZMUX_PANE_ID".to_string(), pane_id.to_string()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with_ws() -> (ZmuxState, String, String) {
        let mut st = ZmuxState::new();
        let ws = st.new_workspace("team");
        let pane = st.create_pane(&ws).unwrap();
        (st, ws, pane)
    }

    #[test]
    fn workspace_create_list_switch_rename_close() {
        let mut st = ZmuxState::new();
        // 기존 API 유지
        st.create_workspace("workspace:1", "one");
        assert_eq!(st.list_workspaces().len(), 1);
        let id2 = st.new_workspace("two");
        assert_eq!(st.list_workspaces().len(), 2);
        assert_eq!(st.current_workspace().unwrap().id, id2);

        st.switch_workspace("workspace:1").unwrap();
        assert_eq!(st.current_workspace().unwrap().id, "workspace:1");
        assert!(st.switch_workspace("workspace:99").is_err());

        st.rename_workspace("workspace:1", "uno").unwrap();
        assert_eq!(st.get_workspace("workspace:1").unwrap().name, "uno");
        assert!(st.rename_workspace("workspace:99", "x").is_err());

        let closed = st.close_workspace(&id2).unwrap();
        assert_eq!(closed.id, id2);
        assert_eq!(st.list_workspaces().len(), 1);
        assert!(st.close_workspace(&id2).is_err());
        // 현재 workspace였던 workspace:1은 그대로
        assert_eq!(st.current_workspace().unwrap().id, "workspace:1");
    }

    #[test]
    fn split_focus_and_close_pane() {
        let (mut st, _ws, first) = state_with_ws();
        let right = st.new_split(SplitDirection::Right).unwrap();
        assert_ne!(right, first);
        assert_eq!(
            st.find_pane(&right).unwrap().split_direction,
            Some(SplitDirection::Right)
        );
        // 새 pane은 갈라진 부모 pane을 split_from에 기록한다.
        assert_eq!(
            st.find_pane(&right).unwrap().split_from.as_deref(),
            Some(first.as_str())
        );
        assert_eq!(
            st.current_workspace().unwrap().focused_pane.as_deref(),
            Some(right.as_str())
        );
        let down = st.new_split(SplitDirection::Down).unwrap();
        assert_eq!(
            st.find_pane(&down).unwrap().split_direction,
            Some(SplitDirection::Down)
        );
        // down은 right를 갈라서 만들었다 (new_split 직전 포커스가 right).
        assert_eq!(
            st.find_pane(&down).unwrap().split_from.as_deref(),
            Some(right.as_str())
        );

        // first를 다시 갈라서 중첩 분할: first의 영역 안에서만 갈라진다.
        st.focus_pane(&first).unwrap();
        let nested = st.new_split(SplitDirection::Down).unwrap();
        assert_eq!(
            st.find_pane(&nested).unwrap().split_from.as_deref(),
            Some(first.as_str())
        );
        assert_eq!(
            st.find_pane(&nested).unwrap().split_direction,
            Some(SplitDirection::Down)
        );

        st.focus_pane(&first).unwrap();
        assert_eq!(
            st.current_workspace().unwrap().focused_pane.as_deref(),
            Some(first.as_str())
        );
        assert!(st.focus_pane("pane:99").is_err());

        st.close_pane(&down).unwrap();
        assert!(st.find_pane(&down).is_none());
        assert_eq!(st.list_panes(None).len(), 3);
        assert!(st.close_pane("pane:99").is_err());
    }

    #[test]
    fn surface_create_close_status_and_message() {
        let (mut st, _ws, pane) = state_with_ws();
        let first_surface = st.find_pane(&pane).unwrap().surfaces[0].id.clone();
        let second = st.create_surface(&pane, "worker").unwrap();
        assert_eq!(st.list_surfaces(&pane).len(), 2);

        st.set_status(&second, PaneStatus::Working, "빌드 중")
            .unwrap();
        let s = st.find_surface(&second).unwrap();
        assert_eq!(s.status, PaneStatus::Working);
        assert_eq!(s.last_log, "빌드 중");
        assert!(st.set_status("surface:99", PaneStatus::Done, "").is_err());

        st.send_message(&second, "이 작업 해줘", Some(first_surface.clone()))
            .unwrap();
        st.send_message(&second, "두 번째 지시", None).unwrap();
        let inbox = st.inbox(&second).unwrap();
        assert_eq!(inbox.len(), 2);
        assert_eq!(inbox[0].text, "이 작업 해줘");
        assert_eq!(inbox[0].from.as_deref(), Some(first_surface.as_str()));
        assert_eq!(inbox[1].from, None);
        assert!(st.send_message("surface:99", "x", None).is_err());
        assert!(st.inbox("surface:99").is_err());

        st.close_surface(&second).unwrap();
        assert!(st.find_surface(&second).is_none());
        assert_eq!(st.list_surfaces(&pane).len(), 1);
        assert!(st.close_surface("surface:99").is_err());
    }

    #[test]
    fn env_vars_injection() {
        let (st, ws, pane) = state_with_ws();
        let surface = st.find_pane(&pane).unwrap().surfaces[0].id.clone();
        let vars = st.env_vars_for(&surface).unwrap();
        assert_eq!(
            vars,
            vec![
                ("ZMUX_SURFACE_ID".to_string(), surface.clone()),
                ("ZMUX_WORKSPACE_ID".to_string(), ws),
                ("ZMUX_PANE_ID".to_string(), pane),
            ]
        );
        assert!(st.env_vars_for("surface:99").is_err());
    }
}
