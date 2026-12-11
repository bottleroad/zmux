# zmux 코드 리뷰 (MVP 완료 시점, 2026-12-11)

> 범위: `apps/`, `crates/` 전체, `docs/spec.md`·`docs/PLAN.md`와의 일치 여부.
> 이 문서는 리뷰 당시에 실제로 실행한 명령과 그 결과를 기록한다.
> 실행하지 않은 검증은 "미검증"으로 적는다.
>
> 패키지 관리자: 2026-12-12부터 npm 하나만 쓴다(`apps/desktop/package-lock.json`).
> 아래 기록에 남은 `pnpm ...` 명령은 당시 실행 기록이다. 지금 실행할 때는
> `cd apps/desktop` 뒤 `npm ci`, `npm run build`, `npm run tauri dev`를 쓴다.

## 1. 실행한 검증 명령과 결과

| 명령 | 결과 |
| --- | --- |
| `cargo fmt --check` | 통과 (수정 후 재확인 완료) |
| `cargo clippy --workspace --offline -- -D warnings` | 통과 — 경고·에러 0건 |
| `cargo test --workspace --offline` | **22개 전부 통과** — CLI 3 + core 4 + pty 4 + server 11, 실패 0 |
| `cargo check --workspace --offline` | 통과 (src-tauri 제외 — 아래 2절 참고) |
| `cd apps/desktop && npm run build` (`tsc && vite build`) | 통과 — `dist/index.html` + `dist/assets/index-*.js` (522 kB) 생성. 청크 크기 경고(500 kB 초과)만 있음 |
| `cargo run -p zmux-cli -- pty-demo` | `pty-demo: ok (found zmux-pty-ok)` |
| Tauri `cargo check` (`apps/desktop/src-tauri`, tauri 2.13.0) | **실패 (환경 문제, 코드 문제 아님)** — `gdk-sys` 빌드 스크립트가 `gdk-3.0.pc`를 찾지 못함. 2절 참고 |
| 서버 E2E (`zmux server` + CLI) | 통과 — 4절 참고 |

## 2. Step 4 한계 — 라이브 Tauri 창은 이 VM에서 검증하지 못했다

정확한 실패 원인을 기록한다. 추측이 아니라 재현한 결과다.

1. `cargo fetch`로 tauri 2.13.0 크레이트는 받아진다 (crates.io는 cargo 경유로 도달 가능).
   `Cargo.lock`에 `tauri 2.13.0`, `tauri-build 2.8.0`이 고정돼 있다.
2. `apps/desktop/src-tauri`에서 `cargo check --offline`를 실행하면
   `gdk-sys v0.19.0` 빌드 스크립트가 실패한다:
   `Package gdk-3.0 was not found in the pkg-config search path` —
   `gdk-3.0.pc`가 없다. 같은 이유로 `webkit2gtk-4.1.pc`도 없다.
3. `apt-cache policy libgtk-3-dev`의 Candidate는 `(none)`이다.
   apt 저장소 목록이 비어 있어 dev 패키지를 받을 수 없고,
   시스템 패키지 설치는 이 프로젝트의 작업 범위 밖이다.
4. 따라서 `apps/desktop/src-tauri`는 루트 워크스페이스에서 **제외**했다
   (루트 `Cargo.toml`의 `exclude`, src-tauri 자체의 `[workspace]`).
   포함시켰다면 `cargo check --workspace` 자체가 깨져
   Step 5 이후의 모든 게이트가 무너진다.
5. 대신 검증한 것:
   - Tauri 소스(`src-tauri/src/main.rs`, `tauri.conf.json`)는 Tauri 2 API에
     맞게 작성했고, 모든 command는 `ServerState::handle_request`로 위임하는
     얇은 래퍼라서 로직은 `zmux-server` 테스트 11개가 커버한다.
   - 프런트엔드는 `tsc` + `vite build`로 검증했다.
   - 라이브 창이 뜨는지, pane 2개에 셸이 보이는지는 **미검증**이다.
     macOS 개발 머신(또는 `libgtk-3-dev` + `libwebkit2gtk-4.1-dev`가
     설치된 Linux)에서 `cd apps/desktop && npm run tauri dev`로 확인해야 한다.

## 3. 리뷰에서 찾아서 고친 것

| # | 발견 | 조치 |
| --- | --- | --- |
| 1 | clippy `io_other_error` 6건 — `std::io::Error::new(ErrorKind::Other, …)` 사용 (`zmux-pty` 4건, `zmux-server` 2건) | `std::io::Error::other(…)`로 교체 |
| 2 | clippy `new_without_default` — `ServerState::new()`에 `Default` 없음 | `impl Default for ServerState` 추가 |
| 3 | clippy `redundant_closure` — `.map_err(\|e\| Error::other(e))` | `.map_err(std::io::Error::other)`로 교체 |
| 4 | `zmux-pty/Cargo.toml`의 미사용 의존성 `serde`, `tokio` (cargo 경고) | 두 의존성 제거. `zmux-pty`는 `portable-pty`만 쓴다 |
| 5 | `cargo fmt --check` 차이 (주로 `apps/cli/src/main.rs`) | `cargo fmt` 실행 후 재확인 통과 |
| 6 | `ZmuxState::close_pane`의 `.unwrap()` 2건 — 비테스트 코드에서 유일한 panic 가능 지점 | `ok_or_else(...)?`로 바꿔 `Result` 반환. 이제 비테스트 코드의 `unwrap()`은 `to_string_pretty(Value)`(직렬화 실패 불가)와 Tauri `run().expect()`(시작 실패 시 fatal) 2건만 남았다 |
| 7 | `list-pane-surfaces --pane pane:2`가 현재 workspace에만 있는 pane을 찾음 — `zmux up` 뒤에는 현재 workspace가 바뀌어 pane을 못 찾음 (E2E에서 실제 재현) | CLI가 현재 workspace → 전체 workspace 순으로 pane을 검색하게 수정. 수정 후 `pane:2` 조회 성공 확인 |
| 8 | `tauri.ts`의 `isTauri()` 미사용 export (dead code) | 제거 |

## 4. 리뷰한 항목 — 문제없음 (또는 의도된 동작)

- **나쁜 입력에 panic 없음**: 서버 `handle_request`는 존재하지 않는
  surface/pane/workspace에 `ok: false` + `"<종류> not found: <id>"`를
  반환한다. 테스트 `send_to_missing_surface_returns_error`가 이를 고정한다.
  CLI도 서버 에러를 받아 종료 코드 1로 나간다.
- **포커스 훔치지 않음**: 포커스 이동은 `focus-pane` 명시 요청,
  pane 클릭, `new-split` 직후(새 pane이 작업 대상이라서) 3가지 경우에만
  일어난다. 폴링·캡처·상태 갱신은 포커스를 바꾸지 않는다.
- **PTY 세션 누수 없음**: `CloseSurface`는 세션을 `remove`해 자식을 kill하고,
  surface가 0개가 된 pane은 함께 닫는다(좀비 pane 방지).
  `close_surface_drops_pty_session` 테스트가 고정한다.
  단, `close_workspace`는 코어에만 있고 서버/CLI에 노출돼 있지 않아
  workspace 단위 종료 시 세션 정리는 아직 없다 — 아래 5절 참고.
- **소켓 낡은 파일 처리**: `serve()`는 연결을 먼저 시도해 이미 뜬
  서버가 있으면 시작하지 않고, 낡은 소켓 파일은 지우고 바인딩한다.
  단, 두 서버가 동시에 뜨는 경우의 경쟁은 MVP에서 다루지 않는다.
- **unescape 정확성**: `send-surface`의 `\n \t \r \\ \"`를 실제 문자로
  바꾸고, 알 수 없는 이스케이프(`\q`)와 마지막 `\`는 그대로 둔다.
  CLI 테스트 3개(`unescape_*`, `positional_text_*`)로 고정했다.
- **세션 저장**: 상태 변경 요청 성공 뒤에만 저장하고, 저장은 임시 파일에
  쓰고 rename하는 원자적 방식이다. 저장 실패는 무시돼 서버를 막지 않는다.
  복원 시 상태는 `Idle`로 되돌리고 inbox는 유지한다.
- **죽은 셸 상태**: `capture`/`send`/`list_panes` 경로에서
  `refresh_dead_surfaces()`가 `is_alive() == false`인 surface를
  `error` + `"shell exited"`로 바꾼다. 테스트 `dead_shell_marked_error`가 고정한다.
- **캡처 폴링 diff**: UI는 scrollback 전체가 아니라 아직 그리지 않은
  접미사만 쓰고, scrollback이 이전 렌더링과 이어지지 않으면
  clear 후 다시 그린다 (백엔드 재시작 대응).

## 5. 받아들인 한계 (알고 있는 미비점, MVP 범위 밖)

1. **Tauri 라이브 창 미검증** — 2절 참고. Step 4는 부분 완료다.
2. **`swap-pane` 미구현** — spec.md의 핵심 명령 목록에는 있으나
   프로토콜(`Request`)과 서버/CLI에 없다. pane 순서 변경은 MVP에서 빠졌다.
3. **workspace 관리 명령 미노출** — 코어의 `switch_workspace`,
   `rename_workspace`, `close_workspace`, `create_surface`는 구현돼
   있으나 서버/CLI에 노출돼 있지 않다. 서버는 기본 workspace 1개 +
   `team_up`으로 만든 workspace만 다룬다.
4. **세션 저장은 동기 파일 쓰기** — 상태 변경 요청마다
   `~/.zmux/session.json`을 쓴다. MVP 규모에서는 문제없으나
   요청이 많아지면 쓰로틀링이 필요하다.
5. **PTY 출력 버퍼 무제한** — `PortablePtySession`의 누적 버퍼는
   상한이 없다. 장시간 실행되는 셸은 메모리가 계속 늘어난다.
   스크롤백 상한(예: 최근 N줄/ N바이트)은 후속 작업이다.
6. **Vite 청크 경고** — 번들이 522 kB로 500 kB 경고를 받는다
   (xterm.js 때문). 동작에는 문제없다. 코드 스플리팅은 후속 작업이다.
7. **`zmux up`의 부분 실패** — 팀 생성 중 spawn이 실패하면
   그 pane만 되돌리고 에러를 반환한다. 이미 만든 앞 pane들은 남는다.
   완전한 롤백은 후속 작업이다.
8. **서버 테스트가 실제 세션 경로에 쓴다** — `handle_request`의
   save-on-mutation이 `save_session()`(기본 경로 `~/.zmux/session.json`)을
   호출하므로, `cargo test`를 실행하면 테스트용 상태가 실제 세션 파일로
   저장될 수 있다. 파일 내용은 기본 workspace 1개짜리라 해롭지는 않지만,
   테스트 격리 관점에서는 개선 대상이다 (세션 경로를 주입 가능하게
   바꾸는 것이 정석이다).

## 6. Step 5 수동 E2E 결과 (서버 + CLI, 실제 실행)

```text
$ zmux up
team up in workspace:2:
pane:2 (surface: surface:2) role=orchestrator
pane:3 (surface: surface:3) role=worker
pane:4 (surface: surface:4) role=worker
pane:5 (surface: surface:5) role=worker

$ zmux send-message --to surface:2 "빌드해줘"
sent message to surface:2
$ zmux inbox --surface surface:2
빌드해줘

$ zmux up --preset zmux-team.json
team up in workspace:3: (pane:6..9, 동일 구조)

# 서버 재시작 후 복원:
$ zmux list-workspaces
workspace:1  default
workspace:2  team
workspace:3  team (current)
$ zmux inbox --surface surface:2
빌드해줘
$ zmux send-surface --surface surface:2 "echo restored-ok\n"
$ zmux capture-pane --surface surface:2 --scrollback
... restored-ok ...   (2회 포함 확인)

# 세션 파일 손상 시:
zmux server: cannot parse session file /home/hatch/.zmux/session.json: ...; starting fresh
$ zmux identify --json
{"workspace": "workspace:1", "pane": "pane:1", "surface": "surface:1"}
```

## 7. 결론

- MVP 기능(Step 0–3, 5)은 테스트 22개 통과 + 서버 E2E로 검증됐다.
- Step 4는 UI와 Tauri 소스까지는 완성됐으나, 이 VM의 시스템 라이브러리
  부족으로 라이브 창 검증이 안 돼 **부분 완료**다.
  `docs/PLAN.md`와 `docs/spec.md`에도 그렇게 기록했다.

## 후속 수정 (2026-12-11 밤, 로컬 실행 피드백)

사용자가 GitHub에서 클론해 `tauri dev`로 실행하고 보고한 문제 3건.

### 1. 기본 2개 pane → 1개로
원인: `apps/desktop/src/App.tsx` 첫 로드 시 pane이 1개면
`newSplit('right')`를 자동으로 호출했다. 자동 분할 코드를
삭제했다. 이제 pane 1개로 시작하고, 분할은 상단 버튼으로 한다.
(참고: 데스크톱 앱은 `ServerState::new()`로 시작해서 세션
복원을 안 하므로, 실행할 때마다 1개로 시작한다.)

### 2. Split down도 오른쪽으로 갈라짐
원인: 백엔드는 방향을 제대로 저장했는데(`SplitDirection::Down`),
UI가 모든 pane을 하나의 가로 flex 행에 그려서 방향을
렌더링에 쓰지 않았다. `paneRows()`를 추가해 `split_direction`
이 `down`인 pane부터 새 행을 시작하게 했다. `right`는 같은
행에 이어 붙는다.

### 3. claude 같은 에이전트 실행 안 됨
원인 두 가지:
- PTY가 로그인/인터랙티브가 아닌 셸을 띄웠다.
  `CommandBuilder::new(&shell)`만 써서 `~/.zprofile` /
  `~/.zshrc`를 안 읽고, 그 결과 프로파일에서 PATH에 추가되는
  위치(`~/.local/bin`, Homebrew `/opt/homebrew/bin`)의 명령을
  못 찾았다 (`command not found`). 이제 셸을 `shell -l -i`로
  띄워 일반 터미널과 같은 셸이 된다.
- 캡처가 ANSI를 전부 strip해서 평문만 xterm에 썼다. claude
  같은 풀스크린 TUI는 이스케이프로 화면을 그리는데, strip하면
  다시 그릴 때마다 화면 전체가 평문으로 쌓여서 렌더링이
  망가진다. `capture_raw`(ANSI 그대로) 경로를 추가했다:
  `zmux-protocol`의 `Request::CaptureRaw`, `zmux-server` 처리,
  Tauri `capture_raw` command, `zmux-pty`의 `capture_raw()`.
  데스크톱 터미널은 이제 raw 출력을 폴링해 xterm.js가
  이스케이프를 직접 해석한다. CLI `capture-pane`은 읽기 편한
  strip 결과를 그대로 쓴다.

### 검증
- `cargo fmt --check` 통과
- `cargo clippy --workspace --offline -- -D warnings` 경고·에러 0건
- `cargo test --workspace --offline` **25개 전부 통과**
  (CLI 3 + core 4 + pty 6 + server 12). 신규 테스트 3개:
  `spawn_uses_login_shell`(프로파일 소싱 확인 — `$0`은
  portable-pty가 프로그램 경로로 채워서 판별이 안 돼 프로파일
  마커로 확인한다), `capture_raw_keeps_ansi`,
  `capture_raw_keeps_ansi_escapes`(서버).
- `cd apps/desktop && npm run build` 통과.
- 라이브 Tauri 창 검증은 여전히 이 VM에서 못 한다(webkit2gtk
  dev 라이브러리 부재). 사용자가 로컬에서 확인할 것.

## 후속 수정 2차 (2026-12-11 밤, 로컬 실행 피드백)

### 1. Split down이 아래쪽 화면 전체를 차지
원인: `paneRows()`가 pane들을 하나의 가로 행에 묶고, `down`이면
새 행을 시작하게 했다. 그래서 down으로 가른 pane이 아래쪽
전체 행이 됐다. 올바른 분할은 갈라진 pane의 영역 안에서만
일어나야 한다.
수정: `Pane.split_from`(부모 pane id, 코어)를 추가하고,
`new_split`이 분할 직전 포커스된 pane을 기록하게 했다.
데스크톱은 `apps/desktop/src/layout.ts`의 `buildLayout()`으로
pane 목록을 이진 분할 트리로 바꿔서 재귀 렌더링한다. 부모를
못 찾으면(닫힌 pane의 자식) 루트로 둬서 평평하게 이어 붙인다.
검증: node로 트리 테스트 6건(단일 pane, split right, 중첩
down, 자기 영역 내 down, 부모 없음 폴백, 팀 4개 행) 전부 통과.

### 2. 터미널에서 `exit`을 쳐도 종료가 안 됨
원인: 죽은 셸을 `error` 상태로만 표시하고 pane을 남겨뒀다.
수정: `refresh_dead_surfaces()`가 죽은 셸의 surface를 닫고,
pane이 비면 pane도 닫는다(tmux와 같은 동작). 닫은 게 있으면
세션 파일을 저장해 재시작 때 죽은 pane이 되살아나지 않게 한다.
pane이 0개가 되면 빈 화면에 "No panes yet" + New terminal
버튼을 보여준다. 검증: 서버 E2E로 `exit` 후 `list-panes`가
`(no panes)`가 되는 것을 확인했다.

### 3. 우클릭 close 메뉴 없음
추가: pane 우클릭 시 컨텍스트 메뉴(Split right / Split down /
Close pane). 메뉴의 분할은 메뉴가 뜬 pane을 먼저 포커스한
뒤에 한다(분할은 항상 포커스된 pane 기준). 헤더에 × 버튼도
추가했다. 백엔드에는 `ClosePane` 요청, CLI `close-pane`,
Tauri `close_pane` command를 추가했다. 검증: 서버 E2E로
`close-pane --pane pane:2` 동작을 확인했다.

### 검증
- `cargo fmt --check` 통과
- `cargo clippy --workspace --offline -- -D warnings` 경고·에러 0건
- `cargo test --workspace --offline` **27개 전부 통과**
  (CLI 3 + core 4 + pty 6 + server 14). 신규/변경 테스트:
  `split_from` 기록(코어), `close_pane_drops_sessions`,
  `dead_shell_closes_pane`, `dead_shell_closes_only_its_surface`.
- `cd apps/desktop && npm run build` 통과.
- 라이브 Tauri 창 검증은 여전히 이 VM에서 못 한다. 사용자가
  로컬에서 확인할 것.

## 후속 수정 3차 (2026-12-11 밤, 한글 입력 + 속도)

### 1. 한글 입력이 안 됨 — 원인 두 가지
- **셸 로케일:** 앱이 띄우는 셸이 UTF-8 로케일이 아니면(C 로케일,
  `LANG` 비어 있음 + `LC_CTYPE=POSIX`) 셸의 라인 편집기가
  바이트 단위로 동작해서 한글 입력이 깨지거나 안 된다. 이제
  `LANG`/`LC_*`에 UTF-8이 없으면 셸에 UTF-8 로케일을 넣어준다
  (Linux `C.UTF-8`, macOS `en_US.UTF-8`). 이미 UTF-8이면
  그대로 쓴다.
- **출력 버퍼의 UTF-8 깨짐:** 리더 스레드가 4096바이트 청크마다
  `from_utf8_lossy`를 써서, '한' 같은 3바이트 문자가 청크
  경계에서 잘리면 앞뒤가 각각 �로 깨졌다. 재현: '한' 3000자
  출력 시 �가 15개 생김. 이제 덜 된 시퀀스는 다음 read까지
  들고 있는 스트리밍 디코딩으로 바꿨다. 같은 재현에서 � 0개.
- 검증: C 로케일 환경에서 서버 E2E로 `echo 한글테스트` 왕복
  확인 + '한' 3000자 출력에서 � 0개 확인. 테스트:
  `utf8_locale_for_decides_fallback`(순수 함수),
  `spawn_falls_back_to_utf8_locale`,
  `korean_output_survives_chunk_boundaries`.
- 참고: 상속 케이스는 순수 함수로만 테스트한다. 로그인 셸의
  프로파일이 `LANG`을 덮어쓸 수 있어 값 단언이 안 된다
  (이 VM도 `/etc/profile.d/01-locale-fix.sh`가 `C.UTF-8`로
  고정한다). xterm.js IME 자체는 별도 설정이 필요 없다
  (기본 동작으로 composition을 처리한다).

### 2. 느린 느낌 — dev 모드 탓이 크지 않다
주범은 폴링 구조였다. 600ms마다 전체 출력 버퍼를 통째로
복사+JSON으로 보내고 프런트가 접두사 비교를 했다. 세션이
길어질수록 폴링 한 번이 무거워지고, 입력 에코도 최대 600ms
늦게 보였다. 수정: `CaptureRaw`에 `known_bytes`(UTF-8 바이트)를
받아 그 뒤의 출력만 보내는 증분 캡처로 바꾸고, 폴링 간격을
100ms로 줄였다. 프런트는 `TextEncoder`로 그린 바이트 수를 잰다
(JS 문자열 길이는 UTF-16 단위라 다르기 때문). dev 모드(디버그
Rust + Vite 개발 서버)도 릴리스보다 느리긴 하지만, 체감의
대부분은 폴링 때문이었다. 릴리스 빌드(`cd apps/desktop && npm run tauri build`)로
비교해볼 수 있다.
- 검증: `capture_raw_incremental` 테스트(증분 반환, 빈 폴링,
  reset 시 전체 버퍼). `cargo test --workspace --offline`
  **31개 전부 통과** (CLI 3 + core 4 + pty 9 + server 15).
- 라이브 Tauri 창 검증은 여전히 이 VM에서 못 한다. 사용자가
  로컬에서 확인할 것.

## 후속 수정 4차 (2026-12-11 밤, 타이핑이 안 됨)

### 원인: 터미널에 키보드 포커스가 없었다
xterm.js는 자기 textarea가 포커스돼야 키 입력을 받는다.
그런데 앱이 한 번도 `term.focus()`를 안 불렀다. 실행 직후에는
아무 데도 포커스가 없어서 타이핑이 안 됐고, 터미널 영역을
직접 클릭해야만 입력이 됐다. 백엔드 입력 경로(`send_surface`
→ 서버 → PTY)는 E2E로 멀쩡한 것을 확인했다 — 문제는
프런트엔드의 포커스였다.
수정: 포커스된 pane은 마운트·포커스 변경 때마다
`term.focus()`를 부르고, pane 컨테이너를 클릭하면(헤더
포함) 터미널에 먼저 포커스를 준 뒤 백엔드 포커스를 옮긴다.
분할로 터미널이 다시 만들어져도 포커스된 pane은 스스로
포커스를 되돌린다.

### 함께 고친 것
- 입력 전송이 실패하면 조용히 버리지 않고 배너에 원인을
  보여준다. 전에는 `send_surface` 실패가 아무 표시 없이
  사라져서 "타이핑이 안 된다"로만 보였다.
- 100ms tick이 겹치면 같은 출력을 두 번 그릴 수 있어서
  in-flight 가드를 넣었다.
- `TextEncoder`를 모듈 스코프로 옮겼다 (렌더마다 생성 안 하게).

### 검증
- `cd apps/desktop && npm run build` 통과.
- 라이브 Tauri 창 검증은 여전히 이 VM에서 못 한다. 사용자가
  로컬에서 확인할 것 — 실행 직후 클릭 없이 바로 타이핑이
  돼야 한다.

## 후속 수정 5차 (2026-12-11 밤, 빈 검은 화면 + D2Coding)

### 1. 터미널이 텅 빈 검은 화면 — 프런트/백엔드 버전 어긋남
증상: 프롬프트(`~`)도 없이 검은 화면만 나오고 타이핑도 안 됨.
원인 추적: pane이 보이는 것으로 보아 `refresh()`(백엔드 연결)는
되는데, `capture_raw`만 실패하는 상태였다. 소켓에 직접
옛날 형식 요청을 보내 재현했다:
`{"method":"capture_raw","surface":"surface:1"}` (known_bytes 없음)
→ `{"ok":false,"error":"invalid request: missing field
`known_bytes`"}`. 3차에서 `CaptureRaw`에 `known_bytes`를 필수로
추가했더니, 그 필드 없이 부르는 옛 프런트는 매 tick마다
에러를 받고 아무것도 그리지 못했다. 에코도 안 보이니
타이핑이 안 되는 것처럼 보였다. 초점이 문제가 아니었다.
수정 (호환성을 깨지 않게):
- 프로토콜: `known_bytes`에 `#[serde(default)]` — 없으면 0
  (전체 버퍼)으로 간주한다.
- Tauri command: `known_bytes: Option<u64>` — 없어도 동작한다.
- 프런트: 옛 백엔드 응답에는 `reset`이 없으므로, 그 경우
  접두사 비교(예전 방식)로 새 부분만 그린다. 새 프런트+옛
  백엔드 조합도 동작한다.
- 캡처가 실패하면 pane 안에 빨간 오류 줄을 보여준다. 전에는
  조용히 버려져서 빈 화면만 남았다.
검증: 수정 전후로 같은 소켓 재현을 돌렸다. 수정 전 옛날 형식은
`missing field known_bytes` 에러, 수정 후에는 프롬프트 출력이
돌아온다 (`ok:true`, `root@...:~#`). 테스트:
`capture_raw_known_bytes_defaults_to_zero`(프로토콜),
`capture_raw_without_known_bytes_returns_full_buffer`(서버).
`cargo test --workspace --offline` **33개 전부 통과**
(CLI 3 + core 4 + protocol 1 + pty 9 + server 16).
- `npm run tauri dev`는 pull 뒤에 완전히 껐다가 다시 켜야 한다.
  프런트(HMR)와 Rust 백엔드(재빌드)가 따로 갱신돼서 어긋나면
  이런 일이 생긴다. 이번 수정으로 어긋나도 화면이 비지는
  않지만, 완전히 껐다 켜는 게 확실하다.

### 2. D2Coding 폰트 적용
- `apps/desktop/src/index.css`에 `@font-face`(Regular 400 /
  Bold 700)를 추가하고 `body, button, input, select, textarea,
  summary`에 `font-family: 'D2Coding', ...`을 적용했다.
  xterm.js도 `fontFamily: "'D2Coding', monospace"`로 지정했다.
- TTF는 바이너리라 GitHub 스냅샷 push에 올릴 수 없어서
  jsDelivr CDN에서 받는다 (커밋 고정 주소,
  `naver/d2-coding-font@48d29413...`). CSP에도 `font-src
  'self' https://cdn.jsdelivr.net`을 추가했다 — 원래 CSP가
  `default-src 'self'`라 CDN 폰트가 막혔을 것이다.
- 맥에 D2Coding이 설치돼 있으면 시스템 폰트를 먼저 쓴다
  (오프라인에서도 동작). 빌드 결과 CSS에 D2Coding
  @font-face가 들어 있는 것을 확인했다.
- 라이브 Tauri 창 검증은 여전히 이 VM에서 못 한다. 사용자가
  로컬에서 확인할 것 — 프롬프트가 바로 보이고, 글씨가
  D2Coding으로 바뀌었는지, 클릭 없이 타이핑이 되는지.

## 후속 수정 6차 — 무한 줄바꿈 루프 (영상 분석 + 입력 경로 강화)

### 증상 (사용자 영상 37초, 앞 15초가 핵심)
- 실행 직후 터미널 왼쪽에 줄이 계속 쌓인다. 8초쯤 되면
  읽힌다: 프롬프트 `~ ` 뒤에 `exti`가 한 글자씩 찍히고
  (`ex` → `ext` → `exti`), `zsh: command not found: exti`가
  반복된다. 프롬프트 색이 초록/빨강으로 바뀐다 (직전 명령
  실패 표시).
- 14초쯤 빨간 배너 `출력 오류: surface not found: surface:1`이
  뜨고 화면이 멈춘다 (15초~21초 프레임이 동일). 셸이 죽어
  서버가 surface를 닫았는데, 프런트가 그걸 모르고 죽은
  pane을 계속 보여준 상태다.

### 실험으로 확인한 것 (이 VM, 실제 서버 + headless xterm.js)
- **tick이 두 개면 출력이 두 배가 된다.** 두 개 tick 루프를
  같은 터미널에 붙이니 입력 `exti`가 화면에 `eeexttii`로,
  `command not found: exti`가 두 번 찍혔다. StrictMode 이중
  마운트에서 setup1의 tick이 cleanup 뒤에도 살아서 쓰는 게
  같은 종류의 중복이다.
- **xterm 질의 응답이 zsh 명령줄에 쓰레기로 남는다.**
  CPR `\x1b[24;1R`을 PTY에 보내면 버퍼에 `\x07;\b;1R`이
  남고, DA `\x1b[?1;2c`는 `1;2c`를 남긴다. 이 쓰레기는 다음
  명령에 붙어 `command not found: 1R` 같은 엉뚱한 명령을
  실행한다. 셸은 스스로 `;1R`을 뱉지 않는다 (무입력 대조
  실험에서 깨끗함). 한 번 나온 `;1R` 대량 반복은 낡은 서버
  프로세스가 남아 있던 오염이었고, 깨끗이 띄우면 사라진다.
  (주의: 서버 시작과 `pkill`을 같은 exec에 넣으면 exec 래퍼
  자기 명령줄에 서버 경로가 있어 자신을 죽인다. 분리할 것.)
- **`exti`라는 글자 자체는 터미널 응답이 아니다.**
  CPR/DA/DSR 응답에는 `exti`가 들어 있지 않고, 앱 코드에도
  `exit`/`exti` 문자열이 없으며, 서버 `SendSurface`는 텍스트를
  그대로 쓴다 (변환 없음). 그래서 `exti`가 어디서 타이핑되는지
  이 VM에서는 재현하지 못했다. 남은 후보는 사용자의 zsh 설정
  (프롬프트 테마/플러그인)이나 브라우저 textarea의 엉뚱한
  키 이벤트다. 아래 수정은 그 입력이 어디서 오든 (1) 질의
  응답 쓰레기를 막고 (2) 중복 그리기를 막고 (3) 죽은 pane을
  프런트가 바로 알아채게 한다. `exti`가 계속 나오면 깨끗한
  zsh(`zsh -f`)에서도 나는지, 프롬프트 테마가 뭔지 알려줘야
  원인을 특정할 수 있다.

### 수정 (`apps/desktop/src/App.tsx`만)
1. **onData 응답 필터 `isTerminalResponse`.** onData 전체가
   터미널 질의 응답(CPR `\x1b[..R`, DA `\x1b[..c`, DSR
   `\x1b[..n`, 창 보고 `\x1b[..t`, OSC 응답)으로만 이뤄졌고
   일반 버퍼(셸 프롬프트)일 때만 PTY로 안 보내고 버린다.
   붙여넣기처럼 일반 텍스트와 섞인 경우는 건드리지 않는다.
   풀스크린 TUI(claude 등)는 대체 버퍼를 쓰는데, 그쪽은
   질의 응답이 필요하므로 그대로 보낸다
   (`term.buffer.active === term.buffer.alternate`로 판별).
2. **tick 취소 가드.** cleanup에서 `cancelled = true`로 하고
   tick은 `await` 뒤에 `if (cancelled) return`으로 쓰지
   않는다. StrictMode setup1의 tick이 늦게 끝나도 중복으로
   안 그린다.
3. **refresh interval을 `didInit` 가드 밖으로.** dev
   StrictMode 이중 마운트에서 setup1의 interval이 cleanup1에
   지워지고 setup2는 가드에 걸려 interval을 안 만들어서,
   pane 목록이 초기 1회만 갱신되고 stale해졌다. 이제 interval은
   마운트마다 만들고, 초기 1회 refresh만 didInit으로 막는다.
   죽은 pane이 사라지지 않고 `surface not found` 배너만
   남던 상태가 고쳐진다.

### 검증
- 필터 단위 검사 12/12 통과 (CPR/DA/2차 DA/DSR/연결된 응답은
  버림, `exti\r`·`echo hi\r`·한 글자·Ctrl-C·ANSI 섞인
  붙여넣기는 보냄).
- 라이브 검증 (실제 zsh 서버 + headless xterm): 셸이 DSR
  질의 `\x1b[6n`을 내보내면 xterm CPR 응답이 1건 버려지고
  (`dropped: 1`), 버퍼에 `;1R` 쓰레기가 없다. 대체 버퍼에서는
  응답 1건이 그대로 보내진다 (TUI 동작 유지).
- tick 취소 검증: 취소된 tick은 쓰지 않고 (`writes: 1`),
  현재 실행의 출력 마커가 화면에 정확히 1번만 나온다.
- `cargo test --workspace --offline` **33개 전부 통과**
  (CLI 3 + core 4 + protocol 1 + pty 9 + server 16).
  단, 한 번은 `capture_raw_keeps_ansi`가 전체 실행에서
  타임아웃으로 떨어졌고 단독 실행과 재실행에서는 통과했다
  (3차 때부터 알려진 플레이키 테스트).
- `cargo fmt --check` 통과, `cargo clippy --workspace
  --offline -- -D warnings` 0건, `npm run build` 통과
  (청크 크기 경고는 기존과 동일).
- 로컬 확인 항목: pull 뒤 `npm run tauri dev`를 완전히 껐다가
  다시 켜고, 실행 직후 줄바꿈 루프가 나는지 본다. 안 나면
  `exti`를 쳐보고, claude 같은 TUI가 정상 동작하는지 본다.
  루프가 계속되면 깨끗한 zsh에서 나는지 알려줄 것.

### 정정 — "exti"가 아니라 반복 줄바꿈이 본질이다 (2026-12-11 밤)
- 사용자가 지적: 영상 문제는 `exit`의 오타가 아니라, 실행하자마자
  아무 입력도 안 했는데 Enter를 계속 누른 것처럼 줄바꿈이
  되는 것이다. "exti"는 화면에 실제로 보이지만 원인 추적의
  초점이 잘못됐다. 6차 수정(질의 응답 필터)은 `;1R` 쓰레기
  입력을 막는 것으로는 맞지만, 줄바꿈 루프의 원인은 아니다.
- 재확인한 것 (이 VM, headless xterm.js):
  - xterm 질의 응답(CPR/DA/DSR/창 보고)에 `\r`·`\n`이
    들어 있지 않다. zsh 시작 출력은 onData를 0건 낸다. 즉
    질의 응답 피드백으로는 Enter가 만들어지지 않는다.
  - tick/서버도 스스로 새 줄을 만들지 못한다.
    `capture_raw_since`는 `known_bytes` 뒤의 suffix만 보내고,
    `known_bytes`가 버퍼보다 크면 전체 버퍼를 `reset=true`로
    보내는데, 프런트는 그때 `term.clear()` 후 전체를 다시
    그릴 뿐 새 줄을 추가하지 않는다. 새 줄이 쌓이려면 버퍼에
    `\n`이 있거나 셸이 `\r`을 받아야 한다.
  - 그래서 줄바꿈 루프는 셸이 실제로 `\r` (또는 `\n`을
    출력하는 명령)을 받고 있다는 뜻이고, 유일한 입력 경로는
    onData → `send_surface`다. 이 VM에서는 재현되지 않으므로
    원인은 실제 브라우저 xterm의 textarea에서 나는 엉뚱한
    입력이거나 사용자의 zsh 설정 쪽이다. 확정하려면 사용자
    머신에서 실제로 PTY로 들어가는 바이트를 봐야 한다.

## 후속 수정 7차 — 반복 입력 루프 차단 + 입력 로그 (2026-12-11 밤)
- `App.tsx` onData에 반복 입력 차단 가드를 넣었다. 같은
  payload가 1.5초 이상 똑같이 25회 이상 들어오면 사람이 친
  게 아니라고 보고 그 입력을 PTY로 보내지 않고 노란 배너로
  보여준다 (`반복 입력이 감지돼 전송을 멈췄습니다: "\r" (25회)`).
  다른 키가 들어오면 차단이 풀린다. 정상 타이핑(계속 바뀌는
  payload)과 붙여넣기(한 번에 큰 chunk)는 걸리지 않는다.
- 검증: 가드 로직 시뮬레이션 — `\r` 10회/초 루프는 2.4초에
  차단, 정상 타이핑은 차단 안 됨, Enter 1초 연타(30회)는
  차단 안 됨, Enter 2초 꾹 누르기는 차단됨(드물고, 다른 키로
  풀림).
- 이 수정은 원인을 특정하는 진단이기도 하다. 배너에 뜨는
  payload(`"\r"`, `"exti\r"` 등)가 실제로 PTY로 들어가던
  바이트다. pull 뒤 실행해서 배너가 뜨면 그 문구를 알려줄
  것. 또 일반 터미널(iTerm/Terminal.app)의 같은 zsh에서도
  줄바꿈이 나는지 확인해주면 원인이 zmux 쪽인지 zsh 설정
  쪽인지 갈린다.
- `npm run build` 통과, `cargo test --workspace --offline`
  33개 전부 통과.

## 후속 수정 8차 — 줄바꿈 반복의 실제 원인: Tauri 인자 이름 (2026-12-11 밤, 맥에서 재현)

### 원인
- 맥(M4, macOS, zsh)에서 `pnpm tauri dev`로 재현했다. PTY 입출력과
  `capture_raw` 인자를 파일 로그로 남겼다.
- 수정 전 로그: PTY 쓰기(WRITE)는 0건이었다. 셸 출력(READ)은 시작할
  때 7건뿐이었다. 그런데 `capture_raw`는 매 tick `known_bytes=None`을
  받았다. 화면에는 `➜ ~ %` 프롬프트가 100ms마다 한 줄씩 쌓였다.
- Tauri 2는 command 인자 키를 JS에서 camelCase로 받는다. Rust 인자
  `known_bytes`는 JS에서 `knownBytes`로 보내야 한다. 프런트는
  `known_bytes`로 보냈다. 그래서 백엔드는 인자가 없는 것으로 보고
  0을 썼다. 매 tick 전체 버퍼를 `reset: false`로 돌려줬다. 프런트는
  그것을 새 출력으로 보고 `term.write()`로 이어 썼다. 결과: 같은
  프롬프트(zsh PROMPT_SP의 `%` + 공백 + `\r`)가 끝없이 반복됐다.
- 즉 입력 루프가 아니었다. 셸은 `\r`을 한 번도 받지 않았다. 출력
  캡처 → 재기록이 반복됐다.
- 5차의 "옛 프런트 버전 어긋남" 분석도 같은 원인이었다. 3차에서
  `known_bytes`를 필수로 했을 때 프런트의 `known_bytes` 키가 Tauri에서
  인식되지 않아 매 tick 에러가 났다. 5차에서 `Option<u64>`로 바꾸자
  에러가 사라지고, 대신 이 반복이 생겼다. 소켓 재현은 Tauri 인자
  변환을 거치지 않아서 이 차이가 보이지 않았다.
- 6차·7차의 분석(질의 응답이 입력으로 돌아감, 같은 입력이 반복
  전송됨)은 틀렸다. 반복된 전체 버퍼 안의 질의에 xterm이 다시 답한
  것이 `;1R` 쓰레기의 출처였다.

### 수정
- `App.tsx`: `capture_raw` 호출 인자를 `knownBytes`로 바꿨다.
- 7차 반복 입력 차단 가드를 지웠다. 원인이 아니었다. 또 방향키나
  Backspace를 1.5초 넘게 누르고 있으면 입력을 막는 부작용이 있었다.
- 6차 질의 응답 필터(일반 버퍼의 CPR/DA 응답 버림)를 지웠다. 반복
  재기록이 없어지면 질의마다 응답은 한 번만 간다. claude 같은 TUI는
  일반 버퍼에서도 질의(DA 등)를 보내고 응답을 기다린다. 필터는 그
  응답을 버렸다.
- 6차의 tick 취소 가드와 refresh interval 수정은 그대로 둔다.

### 한글 IME 입력 (같은 재현에서 발견)
- 맥 WKWebView의 한글 IME는 composition 이벤트를 내지 않는다. 첫
  자모는 `insertText`로, 음절 갱신(ㅎ→하→한)은 `insertReplacementText`로
  온다. input 이벤트가 keydown(229)보다 먼저 올 때도 있다. xterm.js
  5.5는 `insertText`만 보낸다. 그래서 PTY에 "한글" 대신 "ㅎㄱ"이
  들어갔다 (`zsh: command not found: ㅎㄱ`).
- 수정: 조합 중이 아닌 `insertText`/`insertReplacementText`는 pane
  컨테이너의 캡처 단계에서 직접 처리한다. textarea 값이 바뀐 만큼
  Backspace(0x7f)와 새 글자를 보낸다 (ㅎ, ⌫하, ⌫한, ㄱ, ⌫그, ⌫글).
  xterm이 keydown에서 이미 보낸 같은 글자는 다시 보내지 않는다.
  229 keydown의 xterm textarea 비교 경로는 막는다. composition
  이벤트를 쓰는 IME는 그대로 xterm이 처리한다.

### 검증 (맥, `pnpm tauri dev`)
- 수정 전: 프롬프트가 100ms마다 쌓임(화면 캡처), `known_bytes=None`.
- 수정 후: `known_bytes=Some(245)` 등 정상 값. 셸 유휴 10초 동안 PTY
  입출력 0건. `echo hello-zmux`, Enter, `echo 한글 입력`(키 간격
  150ms·30ms), 조합 중 Backspace(`학`) 정상. claude TUI 실행, 신뢰
  대화상자 방향키·Enter, 입력창 `hello 한글 입력`, Ctrl-C 종료 정상.
- 테스트: macOS에서 기존 테스트 4개가 실패하거나 간헐 실패했다.
  `utf8_locale_for_decides_fallback`(macOS 폴백 값을 몰랐음), 환경변수를
  바꾸는 테스트와 셸 테스트의 병렬 경합, 명령 에코에도 있는 문자열을
  기다리던 `capture_raw_keeps_ansi`·`capture_raw_incremental`. 테스트만
  고쳤다. `cargo test --workspace` 8회 연속 33개 통과.

### 남은 점
- Cmd+V 붙여넣기는 터미널로 전달되지 않았다 (이번 원인과 별개).
- 터미널 크기는 80x24 고정이다. 창 크기에 맞춰 바뀌지 않는다.
- 한글 IME 검증은 System Events 합성 키 입력(실제 한글 입력기
  경유)으로 했다. 실제 키보드 타이핑으로 한 번 더 확인할 것.

## 후속 수정 9차 — Thomas 검토 반영: 한글 IME 보류 + 질의 응답 게이트 (2026-12-12)

Thomas 판정: 수정 필요. 두 가지를 고쳤다.

### 1. 한글 IME: 조합 중에는 보내지 않는다

#### 원인
- 8차 방식은 조합 중 자모를 먼저 PTY로 보내고 Backspace로 고쳤다
  (ㅎ, ⌫하, ⌫한). 키 하나를 바로 명령으로 쓰는 raw TUI(vim 일반 모드,
  claude 단축키)는 자모 `ㅎ`를 먼저 명령으로 처리할 수 있다.
- 같은 글자 비교(`ev.data === keyData`)로 중복을 걸렀고, 그때 이벤트
  전파를 막지 않았다. xterm의 `insertText` 처리가 같은 글자를 한 번 더
  보낼 수 있었다.
- beforeinput 값이나 textarea 갱신에 기대서, 그것이 없으면 입력을
  놓칠 수 있었다.

#### 맥 WKWebView에서 기록한 이벤트 순서 (`pnpm tauri dev`, 2벌식)
- composition 이벤트가 없다. `ㅎ`는 `insertText`, `하`·`한`은
  `insertReplacementText`다. beforeinput 때 textarea 선택 영역이 바뀔
  글자를 가리킨다.
- 음절이 끝나면 IME가 같은 글자로 한 번 더 바꾼다(`한`→`한`). 그 뒤에
  다음 음절의 `insertText`나 IME 밖의 keydown(Enter 13, 공백 32,
  `.` 190, Backspace 8)이 온다. 이 keydown은 input과 다른 태스크다.
- IME가 처리한 키의 keydown(229)은 input보다 늦게 온다.
- 자모 하나만 남았을 때 Backspace를 누르면 IME가 그 자모를 확정하고
  keydown(8)을 앱에 넘긴다.
- `핫`+`ㅔ`는 `핫`→`하` 바꿈 뒤 `세` insertText로 온다.

#### 수정 (`apps/desktop/src/hangulIme.ts` 새 파일, `App.tsx`)
- `HangulComposer` 상태 기계: 조합 중인 한글은 보류한다. 다음 음절의
  `insertText`, IME 밖의 keydown(수식키 제외), 붙여넣기, blur가 오면
  확정으로 보고 한 번 보낸다. 보류 중인 글자는 커서 위치에 미리보기로
  그린다(xterm `composition-view` 스타일, 커서 이동을 따라간다).
- 보내지 않은 자모에서 온 Backspace(keydown 8)는 보류 글자만 지운다.
  PTY에는 아무것도 가지 않는다.
- xterm은 IME 텍스트 input을 받지 않는다(캡처 단계에서 전파를 막는다).
  xterm이 keypress에서 글자를 보내면 그 keypress의 기본 동작을 막는다.
  그러면 브라우저가 input 이벤트를 만들지 않는다. 그래서 같은 글자
  비교 없이 중복이 생기지 않는다. 229 keydown의 xterm 경로는 계속 막는다.
- 바뀐 글자 길이는 beforeinput 선택 영역으로 알고, 없으면 조합 중 음절
  하나로 본다. 이미 보낸 글자를 IME가 바꾸면 그만큼만 Backspace를 보낸다.
- composition 이벤트를 쓰는 IME(일본어 등)는 xterm이 처리한다.
- 입력과 응답은 한 줄 큐로 차례대로 보낸다. invoke를 겹쳐 부르면 도착
  순서가 보장되지 않는다.

### 2. 터미널 질의 응답: 셸이 전경이면 버린다

#### 원인
- 8차에서 일반 버퍼의 CPR/DA 응답 필터를 지웠다. 셸 프롬프트가 질의
  (`ESC[6n`, `ESC[c`)를 출력하면 xterm 응답이 셸 라인 편집기에 키 입력으로
  들어간다. 질의한 프로그램이 응답이 오기 전에 끝나도 같다(100ms 폴링
  지연). 6차 필터는 버퍼 종류로 판단해서 일반 버퍼를 쓰는 claude의
  응답까지 버렸다.

#### 수정
- 판단 기준을 "누가 PTY 전경인가"로 바꿨다. `zmux-pty`가 master를 들고
  `tcgetpgrp`(portable-pty `process_group_leader`)로 전경 프로세스 그룹을
  본다. 셸 pid와 같으면 셸 라인 편집기가 읽는 중이므로 응답을 버린다.
  다른 프로그램(claude, vim, 질의한 스크립트)이 전경이면 그대로 보낸다.
- 새 요청 `SendReply { surface, text }` (응답 `data.delivered`), Tauri
  명령 `send_reply`. 일반 입력(`send_surface`)은 그대로다.
- 프런트는 xterm 파서 훅(CSI `c`, `>c`, `n`, `?n`, `$p`, `?$p`, `t`,
  DCS `$q`, OSC 4/10/11/12)으로 질의를 해석하는 순간 표시를 하고, 그
  표시가 있는 onData만 `send_reply`로 보낸다. 응답 문자열 모양으로
  추측하지 않는다. 반복 입력 숫자 차단 같은 증상 가리기는 넣지 않았다.

### 3. 로그인 셸 시험의 ZDOTDIR 의존 제거
- `spawn_uses_login_shell`은 HOME만 바꿨다. 사용자 환경에 ZDOTDIR이
  있으면 zsh는 `$ZDOTDIR/.zprofile`을 읽어서 시험이 실패했다(Thomas 환경).
  이제 HOME과 ZDOTDIR을 자식 셸 환경에만 빈 임시 디렉터리로 넣는다.
  프로세스 환경을 바꾸지 않는다. 질의 응답 시험도 같은 격리 셸을 쓴다.
- 확인: `ZDOTDIR=<다른 .zprofile이 있는 디렉터리>`로 이전 시험은 실패,
  새 시험은 통과.

### 검증
- 자동 시험:
  - `reply_is_dropped_while_shell_is_foreground`: 프롬프트에서 CPR/DA
    응답이 `delivered=false`이고 다음 명령에 `1R`/`2c` 쓰레기가 없다.
    게이트를 끄면 다음 명령이 실행되지 않아 실패한다(확인함).
  - `reply_reaches_foreground_program`: raw 모드로 7바이트를 읽는
    전경 프로그램이 `ESC[24;1R`을 그대로 받는다.
  - `send_reply_is_dropped_at_shell_prompt`(server): 요청 경로와 없는
    surface 에러.
  - `node --test apps/desktop/tests/hangulIme.test.ts`: 기록한 IME
    이벤트 순서 재생 7건 (확정 전 무전송, 음절당 1회, 받침 이동,
    조합 중 Backspace, 보낸 글자 수정, 비한글 즉시 전송).
- `cargo test --workspace` 3회 연속 36개 통과, `cargo fmt --check`,
  `cargo clippy --workspace -- -D warnings`, `pnpm build`, src-tauri
  `cargo check` 통과.
- 실제 WKWebView (`pnpm tauri dev`, System Events 키코드 입력이 2벌식
  한글 입력기를 거친다). PTY로 간 바이트는 임시 로그로 확인했다.
  - 셸: `echo␣` + `gks ⌫⌫⌫⌫` + `한글 입력 하세요.1⏎` → 보낸 덩어리
    `한`,`글`,` `,`입`,`력`,` `,`하`,`세`,`요`,`.`,`1`,`\r`. Backspace는
    마지막 한 번(공백 삭제)만 갔다. 자모는 하나도 가지 않았다. 영문
    keypress의 input 이벤트는 0건이었다.
  - raw TUI(raw 모드 바이트 기록기): 읽은 덩어리가 `한`,`글`,` `,`입`,
    `력`,`\x7f`,`하`,`세`,`요`,`.`,`1`,`\r`다. 자모가 없다.
  - 셸 프롬프트 `PROMPT=$'%{\e[6n\e[c%}q> '`: Enter마다 CPR/DA 응답이
    `send_reply`로 가서 `delivered=false`. `echo ok-$((1+1))` 결과
    `ok-2`, 쓰레기 없음.
  - TUI 질의: 기록기가 시작 때 `ESC[c ESC[6n`을 쓰면 `ESC[?1;2c`,
    `ESC[7;1R`을 받았다(`delivered=true`). 기록기가 끝난 뒤 프롬프트
    질의는 다시 버려졌다.
  - claude: 신뢰 대화상자 방향키·Enter 정상, DA 응답 `delivered=true`.
    입력창에 `한글 입력 하세요` 정상, 조합 중 `요`가 미리보기로 커서
    위치에 보였다.

### 남은 위험
- 셸 프로세스 자신이 질의하고 응답을 읽는 경우(셸 함수 안의
  `read -sdR -p $'\e[6n'` 등)는 응답이 버려져서 `read`가 시간 초과까지
  기다린다. 별도 프로그램(스크립트, TUI)은 자기 프로세스 그룹이라 괜찮다.
- 응답이 PTY에 쓰이는 시점과 전경 판단 사이에 경합이 있다. 프로그램이
  막 끝나는 순간의 응답은 셸로 갈 수 있다(창이 매우 짧다).
- pane이 다시 만들어지면(분할 등) 전체 버퍼를 다시 그리면서 옛 질의에
  다시 답한다. 그때 TUI가 전경이면 늦은 응답이 TUI로 간다. 이번 범위
  밖이고 이전부터 있던 경로다.
- 한글 확정은 다음 이벤트로 판단한다. 음절을 입력한 뒤 아무 키도 누르지
  않으면 그 음절은 미리보기로만 있고 PTY에는 가지 않는다(다음 키, 붙여넣기,
  포커스 이동 때 간다). 일반 한글 입력기와 같은 동작이다.
- IME 검증은 System Events 키코드(실제 한글 입력기 경유)로 했다. 실제
  키보드로 한 번 더 확인할 것. 첫 `keystroke` 문자열 입력이 Option 조합으로
  바뀌는 것은 시험 도구 문제였다(앱 입력 경로와 무관).
- 다른 composition 없는 IME가 한글이 아닌 글자를 나중에 바꾸면 그 글자는
  이미 보낸 뒤라 Backspace로 고친다(8차와 같은 방식).

## 후속 수정 10차 — Thomas 재검토 반영 (2026-12-12)

### 1. IME

#### 보류 글자가 없을 때의 대체 (`hangulIme.ts` `replace`)
- 원인: 보류 글자와 바뀐 글자가 모두 빈 문자열이면 `''.endsWith('')`가
  참이라서, IME가 아닌 대체(자동 고침 등)도 보류됐다.
- 수정: 보류 글자가 없으면 조합 중인 IME 입력이 아니다. 바뀐 글자 수만큼
  Backspace와 새 글자를 바로 보낸다. 같은 글자로 바꾸면 아무것도 안 한다.
  시험을 추가했다.

#### 확정 경로 점검
macOS 터미널 IME처럼 조합 중 글자는 확정 전까지 보내지 않는다. 확정 경로마다
실제 WKWebView에서 이벤트와 PTY로 간 바이트를 기록해 확인했다(`gks` 뒤 각 키).

| 경로 | WKWebView 이벤트 | PTY로 간 순서 |
| --- | --- | --- |
| Enter | keydown 13 | `한`, `\r` |
| Space | keydown 32 | `한`, ` ` |
| Esc | keydown 27 | `한`, `\x1b` |
| 방향키 | keydown 37 | `한`, `\x1bOD` |
| Tab | keydown 9 | `한`, `\t` |
| Backspace(자모 하나) | 같은 글자 대체 + keydown 8 | 없음 (보내지 않은 자모만 지움) |
| blur(다른 앱 활성) | blur | `한` |
| 한/영 전환(F19) | 이벤트 없음 | 다음 키 `a` 때 `한`, `a` |
| 마우스 클릭 | 이벤트 없음 | 다음 키 때 |

- 근거: IME 밖의 키는 모두 keyCode가 229가 아닌 keydown으로 온다. 이
  keydown은 컨테이너 캡처 단계에서 xterm보다 먼저 처리되므로 확정 글자가
  그 키보다 먼저 큐에 들어간다. 큐는 순서를 지킨다. 보류 글자를 보내면
  비우므로 두 번 가지 않는다.
- 한/영 전환과 마우스 클릭은 WKWebView에 아무 이벤트도 오지 않는다(로그로
  확인). 그래서 그 순간에는 보낼 수 없고, 다음 키나 blur 때 그 키보다 먼저
  한 번 간다. 보류 글자는 미리보기로 보인다.
- 추가 안전장치: IME가 같은 글자로 바꾸는 확정 신호 뒤 50ms 안에 키가
  없으면 확정한다. 실측에서는 확정 신호 뒤에 항상 키가 바로 왔다.
- 붙여넣기: 이 앱에는 Edit 메뉴가 없어 Cmd+V가 WKWebView에 붙여넣기를
  만들지 않는다(8차에 기록). Cmd+V keydown은 IME 밖의 키라서 확정한다.
  paste 이벤트도 확정한다(시험).
- DOM 재생 시험(Node EventTarget): 위 경로 전부, Shift 단독(확정 안 함),
  xterm이 keypress로 보낸 키의 기본 동작 차단.

#### 단일 키 TUI 검증 (vim)
- `vim -u NONE -N` 에서 `i`, `gks`, Enter, `rmf`, Esc, `:wq`: PTY로 간 순서
  `i`, `한`, `\r`, `글`, `\x1b`, `:`, `w`, `q`, `\r`. 파일 내용 `한\n글\n`.
  일반 모드로 자모가 먼저 가지 않았다.
- claude: `한글 입력` 뒤 방향키 → `력`이 방향키보다 먼저 갔다.

### 2. 전송 큐 (`App.tsx`, `tauri.ts`)
- 입력이 생긴 순간의 surface를 큐 항목에 넣는다. 합치기도 같은 명령·같은
  surface끼리만 한다. 보내기를 기다리는 동안 pane의 surface가 바뀌어도
  이전 입력은 원래 surface로 간다.
- `callChecked`는 `ok: false`도 실패로 본다. 실패하면 콘솔(`console.error`)에
  남기고 pane 아래에 "입력 전송 오류: <surface>: <원인>"을 보인다. 큐는 다음
  항목을 계속 보낸다. 다음 전송이 성공하면 표시를 지운다. surface가 없을 때
  생긴 입력도 같은 방식으로 알린다.

### 3. 질의 응답 정책: 질의한 프로세스 그룹에만 보낸다

#### 9차 정책의 문제
- "셸이 전경이면 버린다"는 셸 내장 `read`가 직접 질의하고 기다리는 경우
  응답을 없앴다. 작업 전환 뒤 늦은 응답이 다른 작업으로 갈 수도 있었다.

#### 새 정책 (`crates/zmux-pty/src/query.rs`)
- PTY 리더 스레드가 출력에서 xterm.js가 답하는 질의(DA1, DA2, DSR 5n,
  CPR 6n, DECXCPR ?6n, DECRQM, OSC 4/10/11/12 `?`, DECRQSS)를 찾는다.
  질의 바이트를 읽은 순간의 전경 프로세스 그룹을 기록한다. 기록은 버퍼에
  넣기 전에 한다.
- 응답이 오면 같은 종류의 가장 오래된 미응답 질의와 짝짓는다. 그 질의의
  그룹이 지금도 전경이면 쓰고, 아니면 버린다. 짝이 없는 응답(pane을 다시
  그리며 옛 질의에 또 답한 것)도 버린다. 10초 넘게 답이 없는 질의는 지운다.
- 근거: 쓰레기 입력은 질의한 프로그램이 응답을 받기 전에 끝나거나 멈춰서
  응답이 다른 읽는 쪽(셸 라인 편집기, 다른 작업)에 가서 생긴다. 응답의
  주인은 "질의한 그룹"이다. Thomas가 제안한 기준에 종류별 짝짓기를
  더해서, 질의가 여러 개 겹치거나 옛 출력을 다시 그려도 응답이 엉뚱한
  질의와 짝지어지지 않게 했다.
- 프롬프트가 직접 질의를 출력하고 읽지 않으면 셸이 계속 전경이므로 응답이
  셸 라인 편집기로 간다. 일반 터미널(iTerm, Terminal.app)과 같은 동작이다.
  질의하는 쪽이 응답을 읽어야 한다. 9차의 `PROMPT=$'%{\e[6n%}'` 시험은
  이 규칙에서는 쓰레기가 남는 것이 정상이다.

#### 검증
- 자동 시험(`zmux-pty`): 셸 내장 read가 응답을 받음
  (`printf '\033[6n'; read -rs -d R r`), 질의한 `sh`가 끝난 뒤의 늦은 응답
  버림, Ctrl-Z로 멈춘 작업에 대한 응답 버림, 전경 raw 리더가 응답을 받음,
  짝 없는 응답 버림, 스캐너·응답 분류·짝짓기 단위 시험.
  그룹 비교를 끄면 늦은 응답·작업 전환 시험 2개가 실패하는 것을 확인했다.
- 실제 WKWebView(zsh):
  - 셸 내장 read: `got[3;1` 출력, `delivered=1`.
  - `sh -c 'printf "\033[6n\033[c"'` 뒤 늦은 응답: CPR·DA 모두 `dropped`,
    다음 명령 `late-2` 깨끗함.
  - `sh -c 'printf "\033[6n"; kill -STOP $$'`(질의 직후 정지): 응답
    `dropped`, `fg` 뒤 `echo ok-$((1+1))` → `ok-2`, 쓰레기 없음.
  - vim: CPR·DA2·DECRQM 응답 4건 전달. claude: DA 응답 전달, 신뢰 대화상자와
    한글 입력 정상.
- SSH 안의 TUI: `ssh localhost`가 공개키 인증 없이 되지 않아(Permission
  denied) 확인하지 못했다. 원리상 ssh 클라이언트가 로컬 전경 그룹이고 원격
  질의는 로컬 출력으로 보이므로 응답은 ssh로 간다.

### 4. 데스크톱 아이콘과 깨끗한 체크아웃 빌드
- 주인 결정으로 `apps/desktop/src-tauri/icons/icon.png`를 커밋했다(주인
  체크아웃의 추적 안 된 파일을 복사).
- `git archive HEAD`로 푼 깨끗한 디렉터리에서 `apps/desktop/src-tauri`의
  `cargo check`가 통과했다(추적된 Cargo.toml·Cargo.lock 그대로).
- `npm run tauri dev`로 실행하려면 `@tauri-apps/cli`가 devDependency에 있어야
  한다. 이 기록 당시에는 주인 로컬 `package.json` 변경에만 있었고, 01e5e7c에서
  커밋했다. 프런트 의존성 설치(`cd apps/desktop && npm ci`)도 필요하다.

### 검증 요약
- `cargo test --workspace` 3회 연속 43개 통과, `cargo fmt --check`,
  `cargo clippy --workspace -- -D warnings`, `pnpm build`, src-tauri
  `cargo check` 통과.
- `node --test apps/desktop/tests/hangulIme.test.ts` 19개 통과.

### 남은 위험
- 지연: 프런트는 출력을 100ms 간격으로 폴링한다. 짧은 시간 제한으로 응답을
  기다리는 셸 함수(`read -t 0.05` 등)는 시간이 지나 포기하고, 셸이 계속
  전경이라 늦은 응답이 라인 편집기로 간다. 근본 해결은 폴링 대신 출력
  이벤트를 밀어 주는 것이다.
- 질의 프로그램이 질의를 쓰고 리더 스레드가 읽기 전에 끝나면 그 질의는
  셸 그룹으로 기록된다(창이 매우 짧다).
- xterm.js가 답하지 않는 질의 변형을 스캐너가 질의로 세면, 그 종류의 다음
  응답이 옛 기록과 짝지어져 버려질 수 있다. xterm.js 5.5 코드 기준으로
  답하는 경우만 센다.
- 한/영 전환·마우스 클릭은 WKWebView 이벤트가 없어 그 순간 확정하지 못한다.
- SSH 경로는 실측하지 못했다.

## 후속 수정 11차 — Thomas 2차 재검토 반영 (2026-12-12)

### 1. 질의 응답: 항상 전달 (주인 결정)
- 주인 결정: 터미널 질의 응답(CPR, DA, DSR, DECRQM, 창 보고, OSC 색,
  DECRQSS)은 iTerm, Terminal.app 같은 일반 터미널처럼 항상 PTY로 그대로
  보낸다.
- 9·10차에서 넣은 질의-응답 짝짓기(`crates/zmux-pty/src/query.rs`), 전경
  프로세스 그룹 판정(`tcgetpgrp`), `write_reply`, `shell_in_foreground`,
  `Request::SendReply`, Tauri `send_reply` 명령을 지웠다. 응답은 일반 입력과
  같은 `send_surface` 경로로 간다(더 단순한 쪽).
- 시험을 새 정책에 맞게 바꿨다. `shell_builtin_read_gets_reply`,
  `reply_reaches_foreground_program`은 응답 바이트가 그대로 셸 `read`와
  raw 모드 프로그램에 닿는지 확인한다. 응답을 버리는 시험(늦은 응답, 작업
  전환, 서버 `unsolicited_send_reply_is_dropped`)은 지웠다.
- **알려진 한계**: 질의한 프로그램이 응답을 받기 전에 끝나면 응답이 셸
  라인 편집기에 입력으로 들어간다. 예: `sh -c 'printf "\033[6n\033[c"'`
  뒤 프롬프트에 `1R;2c`가 남고, Enter를 누르면 `command not found: 1R`이
  나온다(실제 WKWebView에서 확인). 일반 터미널도 같은 경합이 있지만 zmux는
  출력을 100ms 간격으로 폴링해 창이 더 넓다. 근본 개선(폴링 지연 줄이기)은
  `docs/PLAN.md` 1.2의 후속 작업이다.

### 2. surface 전환 경합 (지적 2)
- 응답의 대상: `term.write`는 비동기라서 출력이 해석되기 전에 pane의
  surface가 바뀔 수 있다. 새 `apps/desktop/src/replyRouting.ts`가 쓰기마다
  출처 surface를 차례대로 줄 세우고, xterm 쓰기 콜백(그 쓰기의 해석이 끝난
  직후)에서 뺀다. 질의 처리기는 해석 중인 쓰기(줄 맨 앞)의 surface를
  응답 대상으로 잡는다. 그래서 응답은 지금 보이는 surface가 아니라 질의가
  들어 있던 출력을 쓴 surface로 간다. 캡처 폴링은 `term.write` 대신
  `routing.write(sid, output)`를 쓴다.
- 조합 중 한글의 대상: `HangulComposer`가 보류 글자의 대상을 조합이 시작된
  순간에 정하고 확정 때까지 바꾸지 않는다. 이미 보낸 글자를 고치는
  Backspace도 그 글자를 보낸 대상으로 간다. `attachHangulIme`는
  `{ commit, detach }`를 반환한다. App은 surface가 바뀌면 `commit()`을 불러
  보류 글자를 원래 surface로 먼저 확정한다. 확정 키나 확정 신호 타이머가
  먼저 와도 대상은 같다.
- 사용자 키 입력은 지금 보이는 surface로 간다(변경 없음).
- 시험:
  - `apps/desktop/tests/replyRouting.test.ts`(새, 실제 xterm.js 5.5를 DOM
    없이 사용): 해석 전 전환, 두 surface 출력 연속, 사용자 입력 구분, 질의
    없는 출력. 응답 대상을 "지금 보이는 surface"로 바꾸면 첫 시험이
    실패한다.
  - `hangulIme.test.ts`에 4개 추가: 조합 중 전환, 보낸 글자 고침의 대상,
    전환 때 `commit()`, `commit()` 전 확정 키와 확정 신호 타이머.

### 3. 오류 표시와 잠금 파일 (지적 3)
- 입력 오류 표시는 다음 사용자 입력(`input`)이 성공하거나 표시의 닫기
  버튼(×)을 누를 때만 지운다. 질의 응답 전송의 성공으로는 지우지 않는다.
- `apps/desktop/src-tauri/Cargo.lock`이 `zmux-pty`의 옛 의존성(serde,
  tokio)을 담고 있어 `cargo check --locked`가 실패했다. 추적된 Cargo.toml
  기준으로 `cargo check`를 돌려 갱신했다(2줄 삭제). 주인 체크아웃의
  커밋하지 않은 Cargo.toml·Cargo.lock 내용은 섞지 않았다.

### 검증 요약
- `cargo test --workspace --locked` 35개 통과, `cargo fmt --all --check`,
  `cargo clippy --workspace -- -D warnings`, src-tauri
  `cargo clippy -- -D warnings` 통과.
- `node --test apps/desktop/tests/hangulIme.test.ts` 23개,
  `node --test apps/desktop/tests/replyRouting.test.ts` 4개 통과.
- `pnpm build` 통과.
- `git archive HEAD`로 푼 깨끗한 디렉터리의 src-tauri에서
  `cargo check --locked` 통과.
- 실제 WKWebView(zsh): 셸 내장 read가 CPR 응답을 받았다(`got[3;1`). 늦은
  응답은 위 알려진 한계대로 프롬프트에 남았다.

### 남은 위험
- 늦은 응답이 셸 입력으로 들어가는 한계(1절).
- pane 하나의 surface 전환 UI가 없어 surface 전환 경합은 실제 앱에서
  재현하지 못했다. 실제 xterm.js와 DOM 재생 시험으로만 확인했다.
- `renderedRef`(이미 그린 바이트 수)는 pane마다 하나라서 surface가 바뀌어도
  초기화하지 않는다(이번 변경 전부터 있던 문제). 새 surface의 첫 캡처가
  어긋날 수 있다.
- 이번 실행에서는 자동화 도구로 입력 소스를 한글로 바꾸지 못해 한글 IME를
  다시 실측하지 못했다. IME 이벤트 처리는 대상 묶기 외에 바뀌지 않았다.

## 후속 수정 12차 — Thomas 3차 재검토 반영 (2026-12-12)

- IME 전환 경합: A에서 `ㅎ`을 조합하는 중에 B로 바꾸면 `ㅎ`은 A로
  확정된다. 그 뒤에 늦게 도착한 `ㅎ→하` 바꿈이 B에 Backspace와 `하`로
  가던 문제를 고쳤다. surface 전환 때의 확정(`HangulComposer.release`)은
  보낸 글자를 기억하고, 그 조합의 뒤따르는 바꿈 이벤트를 버린다. 다음
  `insertText`, IME 밖의 키, 붙여넣기, blur가 오면 그 기억을 지운다.
- 응답 출처 큐: `term.write`가 예외를 던지면 출처 항목이 큐에 남아 뒤
  쓰기의 응답이 이전 surface로 갔다. 실패한 쓰기의 항목을 큐에서 빼고
  예외를 다시 던진다.
- 시험 3개를 추가했다. 수정 전 코드에서는 실패하고 수정 후에는 통과한다.
- 실제 WKWebView(zsh)에서 한글 `한글 입력` + Enter를 입력해
  `command not found: 한글`을 확인했다(중복·누락 없음).
- `renderedRef` 공유 문제는 `docs/PLAN.md` 1.2 후속 항목으로 기록만 했다.
