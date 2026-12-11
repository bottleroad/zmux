//! zmux-protocol: CLI / 데스크톱 / 서버가 공유하는 JSON-RPC 타입.
//! 소켓으로 주고받는 요청·응답 형식을 여기서 한 번만 정의한다.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Request {
    Identify,
    ListWorkspaces,
    ListPanes {
        workspace: Option<String>,
    },
    NewSplit {
        direction: SplitDirection,
    },
    SendSurface {
        surface: String,
        text: String,
    },
    SendKeySurface {
        surface: String,
        key: String,
    },
    /// 터미널 질의 응답(CPR, DA, DSR 등)을 surface에 보낸다.
    /// 데스크톱 xterm.js가 출력 속 질의에 답할 때 쓴다. 응답마다 같은
    /// 종류의 미응답 질의와 짝짓고, 그 질의를 읽은 순간의 전경 프로세스
    /// 그룹이 지금도 전경일 때만 쓴다 (`zmux_pty::query`).
    /// 응답 `data.delivered` / `data.dropped`는 쓴 응답 수와 버린 응답 수다.
    SendReply {
        surface: String,
        text: String,
    },
    CapturePane {
        surface: String,
        scrollback: bool,
    },
    /// 데스크톱 터미널 렌더링용 raw 캡처. ANSI 이스케이프를 그대로
    /// 반환해 xterm.js가 해석하게 한다. CLI의 `capture-pane`은
    /// 읽기 편한 strip 결과를 쓰므로 그대로 둔다.
    CaptureRaw {
        surface: String,
        /// 프런트가 이미 그린 바이트 수 (UTF-8 바이트 기준).
        /// 0이면 전체 버퍼를 반환한다. 옛 클라이언트가 이 필드 없이
        /// 보내면 0으로 간주한다 — 필수를 유지하면 옛 프런트가
        /// 매번 `missing field known_bytes` 에러를 받고 터미널이
        /// 텅 빈 검은 화면이 된다.
        #[serde(default)]
        known_bytes: u64,
    },
    SendMessage {
        to: String,
        text: String,
    },
    SetStatus {
        surface: String,
        status: String,
        log: Option<String>,
    },
    FocusPane {
        pane: String,
    },
    CloseSurface {
        surface: String,
    },
    /// pane 닫기 (안의 surface 세션도 함께 정리한다).
    /// 우클릭 메뉴 / 헤더 × 버튼에서 쓴다.
    ClosePane {
        pane: String,
    },
    /// Step 5.1 — inbox 조회. 선택: ListInbox 요청을 추가하는 방식을 택했다.
    /// (대안인 CapturePane 응답에 inbox를 포함시키는 방식은 쓰지 않는다.
    /// inbox는 출력과 무관한 오케스트레이션 상태라 별도 요청이 깔끔하다.)
    ListInbox {
        surface: String,
    },
    /// Step 5.3 — 팀 프리셋으로 workspace + pane들을 한 번에 만든다.
    TeamUp {
        preset: Option<TeamPreset>,
    },
}

/// Step 5.3 — `zmux up` 팀 프리셋. `zmux-team.json` 파일 형식과 동일하다.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamPreset {
    pub name: String,
    #[serde(default)]
    pub panes: Vec<PresetPane>,
}

/// 프리셋의 pane 한 개. `role`은 `orchestrator` 또는 `worker`,
/// `command`는 pane이 만들어진 직후 실행할 명령 (없으면 빈 문자열).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresetPane {
    pub role: String,
    #[serde(default)]
    pub command: String,
}

impl TeamPreset {
    /// 기본 팀: 오케스트레이터 1개 + 워커 3개, 명령 없음.
    pub fn default_team() -> Self {
        Self {
            name: "team".to_string(),
            panes: vec![
                PresetPane {
                    role: "orchestrator".to_string(),
                    command: String::new(),
                },
                PresetPane {
                    role: "worker".to_string(),
                    command: String::new(),
                },
                PresetPane {
                    role: "worker".to_string(),
                    command: String::new(),
                },
                PresetPane {
                    role: "worker".to_string(),
                    command: String::new(),
                },
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitDirection {
    Right,
    Down,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_raw_known_bytes_defaults_to_zero() {
        // 옛 클라이언트는 known_bytes 없이 CaptureRaw를 보낸다.
        // 없으면 0(전체 버퍼)이다. 필수를 유지하면 옛 프런트가
        // 매번 `missing field known_bytes` 에러를 받고 터미널이
        // 텅 빈 검은 화면이 된다.
        let req: Request =
            serde_json::from_str(r#"{"method":"capture_raw","surface":"surface:1"}"#)
                .expect("old-style CaptureRaw should deserialize");
        match req {
            Request::CaptureRaw {
                surface,
                known_bytes,
            } => {
                assert_eq!(surface, "surface:1");
                assert_eq!(known_bytes, 0);
            }
            other => panic!("unexpected request: {other:?}"),
        }
        let req: Request = serde_json::from_str(
            r#"{"method":"capture_raw","surface":"surface:1","known_bytes":42}"#,
        )
        .expect("new-style CaptureRaw should deserialize");
        match req {
            Request::CaptureRaw { known_bytes, .. } => assert_eq!(known_bytes, 42),
            other => panic!("unexpected request: {other:?}"),
        }
    }
}
