# zmux MVP 스펙

## 목표

cmux처럼 동작하는 나만의 zmux. pane으로 터미널을 분할해서 workspace를 관리하고, 하나의 pane에서 다른 pane으로 지시할 수 있는 오케스트레이션을 MVP로 만든다.

## 모델

```
Window > Workspace > Pane > Surface
```

| 단위 | 설명 | 식별자 |
| --- | --- | --- |
| Window | 최상위 창 | `window:N` |
| Workspace | 작업 / 팀 단위 | `workspace:N` |
| Pane | 분할된 터미널 영역 | `pane:N` |
| Surface | Pane 안의 탭 | `surface:N` |

환경변수로 자동 주입한다:

- `$ZMUX_SURFACE_ID`
- `$ZMUX_WORKSPACE_ID`
- `$ZMUX_PANE_ID`

## 핵심 명령 (CLI / 소켓 API)

```
zmux identify --json
zmux list-workspaces
zmux list-panes
zmux list-pane-surfaces --pane pane:1

zmux new-split right        # 좌우 분할
zmux new-split down         # 상하 분할
zmux focus-pane --pane pane:2
zmux close-surface --surface surface:22
zmux swap-pane --pane pane:1 --target-pane pane:2

zmux send-surface --surface surface:22 "npm run build\n"
zmux capture-pane --surface surface:22
zmux capture-pane --surface surface:22 --scrollback
zmux send-key-surface --surface surface:22 ctrl-c
zmux send-key-surface --surface surface:22 enter

zmux send-message --to surface:22 "이 작업 해줘"
zmux set-status --surface surface:22 --status working --log "빌드 중"
```

원칙: 포커스를 훔치지 않는다. 항상 `--surface` / `--pane` 타겟을 명시한다.

## MVP 기능 목록

### 필수

1. **Pane 분할**
   - `new-split right / down`
   - 포커스 이동, 닫기, 순서 변경
2. **Workspace 관리**
   - 생성 / 목록 / 전환 / 이름 변경 / 닫기
3. **명령 / 출력**
   - 특정 surface에 명령 전송
   - 현재 화면 캡처 + 스크롤백 캡처
   - 키 전송 (Ctrl-C, Enter 등)
4. **Pane 간 오케스트레이션**
   - `send-message` 로 pane 간 명시적 지시
   - 오케스트레이터 1개가 워커 N개에게 분배하는 flat 패턴
5. **상태 표시**
   - `idle / working / done / error`
   - 한 줄 진행 로그

### 보너스 (MVP에 녹이면 좋음)

6. **팀 프리셋**
   - `zmux up` 으로 오케스트레이터 1 + 워커 3 레이아웃을 한 번에 부팅
   - 프리셋은 JSON/YAML 파일로 정의
7. **세션 복구**
   - 앱을 껐다 켜도 workspace / pane 레이아웃 유지 (초기 버전은 레이아웃만)

### MVP에서 제외

- 브라우저 자동화 (Playwright급)
- 3단 계층 (오케스트레이터 - 리드 - 워커)
- 네이티브 알림, 세밀한 사이드바 뱃지

## 아키텍처

- 진실의 원천은 Rust 코어 (`zmux-core`)에 둔다.
- PTY는 `zmux-pty` (`portable-pty` + `tokio`)에서 관리한다.
- CLI와 데스크톱은 Unix Socket + JSON-RPC (`zmux-protocol`)로 서버(`zmux-server`)와 통신한다.
- React UI는 xterm.js로 터미널을 렌더링하고, Rust 이벤트를 받아 상태를 미러링한다.

## 다음 단계

1. [x] `zmux-core` 모델 + 상태 머신 구현
2. [x] `zmux-pty` 로 단일 터미널 실행 / 출력 캡처
3. [x] `zmux-server` + `zmux` CLI 로 `new-split / send / capture` 동작
4. [~] `apps/desktop` 에 xterm.js pane 2개 분할 UI 연결 — **부분 완료**:
   Tauri 본체(12개 command) + React pane UI(분할, xterm.js, 폴링,
   상태 배지, inbox, 메시지 전송)까지 구현하고 `npm run build` 통과.
   단, 이 VM에 GTK/webkit2gtk dev 라이브러리가 없어 라이브 Tauri 창은
   검증하지 못했다. `docs/REVIEW.md` 2절 참고.
5. [x] `send-message` + 상태 표시 + `zmux up` 프리셋 추가
   (ListInbox, 세션 저장/복원 포함) — 코드 리뷰 완료 (`docs/REVIEW.md`)
