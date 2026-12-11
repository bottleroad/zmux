# zmux

cmux처럼 동작하는 나만의 터미널 멀티플렉서 + 오케스트레이터. MVP 목표는 pane으로 터미널을 분할하고, workspace를 관리하고, 하나의 pane에서 다른 pane으로 지시할 수 있는 것이다.

## 스펙

- **데스크톱:** Tauri 2 (Rust)
- **UI:** React + TypeScript + Vite, 터미널 렌더링은 xterm.js
- **PTY:** Rust `portable-pty` + `tokio`
- **제어 API:** Unix Socket + JSON-RPC
- **상태:** 진실의 원천은 Rust 코어, React는 이벤트로 미러링
- **저장:** workspace 레이아웃 / 세션 복구는 SQLite 또는 JSON

## 구조

```
zmux/
  apps/desktop/          # Tauri + React 앱
  apps/cli/              # zmux CLI 바이너리
  crates/zmux-core/      # Workspace > Pane > Surface 모델, 상태 머신
  crates/zmux-pty/       # PTY 생성, 입출력, 스크롤백 캡처
  crates/zmux-protocol/  # JSON-RPC 타입 정의 (CLI/서버 공용)
  crates/zmux-server/    # 소켓 서버, send-message, capture 처리
  docs/spec.md           # MVP 스펙
  docs/PLAN.md           # 오프라인 재현용 구현 플랜 + TODO (다른 PC의 AI 에이전트용)
```

## 모델

```
Window > Workspace > Pane > Surface
```

- **Window:** 최상위 창
- **Workspace:** 작업 단위 (팀 단위). 생성 / 목록 / 전환 / 이름 변경 / 닫기
- **Pane:** 분할된 터미널 영역 (좌우 / 상하)
- **Surface:** Pane 안의 탭

## MVP 기능

1. Pane 분할 (right / down), 포커스 이동, 닫기
2. Workspace 생성 / 목록 / 전환
3. 특정 Pane/Surface에 명령 전송, 출력 캡처 (현재 화면 + 스크롤백), 키 전송 (Ctrl-C, Enter)
4. Pane 간 메시지 (`send-message`) — 오케스트레이터가 워커에게 지시
5. 상태 표시 (`idle / working / done / error`) + 한 줄 진행 로그
6. 환경변수 주입: `$ZMUX_SURFACE_ID`, `$ZMUX_WORKSPACE_ID`, `$ZMUX_PANE_ID`
7. 팀 프리셋: `zmux up` 으로 오케스트레이터 1 + 워커 N 레이아웃 부팅

MVP에서 제외: 브라우저 자동화, 3단 계층(오케스트레이터-리드-워커), 네이티브 알림

자세한 스펙은 `docs/spec.md`를 참고한다.

## 개발

```bash
# Rust 워크스페이스 확인 (src-tauri는 별도 워크스페이스 — README 상단 참고)
cargo check --workspace
cargo test --workspace --offline   # 22개 테스트 (CLI 3 + core 4 + pty 4 + server 11)

# 데스크톱 (Tauri)
cd apps/desktop
npm install
npm run build   # tsc + vite build (이 VM에서 검증됨)
npm run tauri dev  # 라이브 창 — GTK/webkit2gtk dev 패키지가 있는 환경에서만 가능

# CLI
cargo run -p zmux-cli -- --help
cargo run -p zmux-cli -- pty-demo   # 실제 셸을 띄워 echo zmux-pty-ok 캡처 검증

# 서버 + CLI E2E (Step 3)
# 터미널 A: 서버를 포그라운드로 띄운다 (소켓: $TMPDIR/zmux-<uid>.sock)
cargo run -p zmux-cli -- server
# 터미널 B:
cargo run -p zmux-cli -- new-split right
cargo run -p zmux-cli -- send-surface --surface surface:2 "echo hello-zmux\n"
cargo run -p zmux-cli -- capture-pane --surface surface:2

# 오케스트레이션 (Step 5)
cargo run -p zmux-cli -- up                          # 기본 팀: 오케스트레이터 1 + 워커 3
cargo run -p zmux-cli -- up --preset zmux-team.json  # JSON 프리셋으로 팀 부팅
cargo run -p zmux-cli -- send-message --to surface:2 "빌드해줘"
cargo run -p zmux-cli -- inbox --surface surface:2   # surface:2의 inbox 조회
# 세션은 ~/.zmux/session.json에 저장되고, 서버 재시작 시 레이아웃이 복원된다.
```
