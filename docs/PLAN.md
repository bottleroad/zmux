# zmux 구현 플랜 (오프라인 재현용)

> 목적: 이 문서 하나만으로, 인터넷이 안 되는 다른 PC의 AI 에이전트도
> `docs/spec.md`를 처음부터 다시 구현하거나, 현재 상태에서 이어서 구현할 수 있게 한다.
> 외부 링크, 검색, 클라우드 서비스에 의존하지 않는다. 필요한 정보는 이 문서와
> 이 리포지토리 안의 파일(`README.md`, `docs/spec.md`, 소스 코드, `Cargo.lock`)에 다 있다.
>
> 읽는 순서: 1장(현재 상태) → 2장(오프라인 준비) → 3장(아키텍처) → 4장(파일 목록)
> → 5장(TODO, 단계별) → 6장(검증) → 7장(결정 사항 / 하지 않을 것)

## 1. 현재 상태 (2026-12-11 기준, 검증됨)

### 1.1 완료된 것

- [x] **Step 0 — 워크스페이스 스캐폴드**: `~/workspace/zmux` 생성.
      구조는 4장 참고.
- [x] **Step 1 — `zmux-core` 완성**: `crates/zmux-core/src/lib.rs`.
      workspace 생성/목록/전환/이름변경/닫기, pane 분할·포커스·닫기,
      surface 생성/닫기/상태 설정, pane 간 `send-message` inbox,
      환경변수 주입(`ZMUX_SURFACE_ID`, `ZMUX_WORKSPACE_ID`, `ZMUX_PANE_ID`).
- [x] **Step 2 — `zmux-pty` 실제 구현**: `crates/zmux-pty/src/lib.rs`.
      `portable-pty 0.8.1`로 실제 셸을 띄운다. 명령 전송, 출력 캡처
      (화면 + 스크롤백), 키 전송이 동작한다.
- [x] **검증**: `cargo test --workspace` 8개 테스트 전부 통과
      (`zmux-core` 4개 + `zmux-pty` 4개).
      `cargo run -p zmux-cli -- pty-demo`로 `echo zmux-pty-ok` 캡처를 직접 확인했다.
- [x] **Step 3 — `zmux-server` + CLI 연결 완료 (2026-12-11)**:
      Unix Socket 서버(`$TMPDIR/zmux-<uid>.sock`, NDJSON, `ServerState` +
      surface별 PTY 세션)와 소켓 클라이언트 CLI(`server`, `identify`,
      `list-workspaces`, `list-panes`, `list-pane-surfaces`, `new-split`,
      `focus-pane`, `close-surface`, `send-surface`, `capture-pane`,
      `send-key-surface`, `send-message`, `set-status`)를 구현했다.
      `cargo test --workspace` 14개 전부 통과(core 4 + pty 4 + server 6).
      수동 E2E로 `new-split right` → `send-surface "echo hello-zmux"` →
      `capture-pane`에서 `hello-zmux` 확인, 없는 surface는
      `surface not found` 에러(종료 코드 1), 서버 미기동 시
      `zmux server is not running. Run 'zmux server' first.` 안내를 확인했다.
- [x] **Step 4 — 데스크톱 pane UI (부분 완료, 2026-12-11)**:
      `apps/desktop/src-tauri/`(Cargo.toml, tauri.conf.json, `src/main.rs`,
      Tauri command 12개 — `zmux-server`의 `handle_request` 위임)와
      `apps/desktop/src/App.tsx` + `src/store.ts` + `src/tauri.ts`
      (Zustand 스토어, pane 2개 flex 분할, pane당 xterm.js Terminal 1개,
      키 입력 → `send_surface`, 600ms `capture_pane` 폴링, 포커스 pane
      테두리 표시, 클릭 시 포커스, pane 헤더에 상태 배지 + `last_log`,
      pane별 inbox 목록, 메시지 전송 바, Split right/down 버튼)를 구현했다.
      `npm run build`(`tsc && vite build`) 통과. **단, 라이브 Tauri 창은
      이 VM에서 검증하지 못했다** — `gdk-sys` 빌드 스크립트가
      `gdk-3.0.pc`를 찾지 못하고, `apt-cache`에 `libgtk-3-dev` 후보가
      없으며, 시스템 패키지 설치는 작업 범위 밖이다. 이 때문에
      `apps/desktop/src-tauri`는 루트 워크스페이스에서 제외됐다
      (`Cargo.toml`의 `exclude`, src-tauri 자체 `[workspace]`).
      macOS 개발 머신(또는 GTK/webkit2gtk dev 패키지가 설치된 Linux)에서
      `cd apps/desktop && npm run tauri dev`로 라이브 창을 확인해야 한다.
      자세한 실패 원인과 검증 범위는 `docs/REVIEW.md` 2절 참고.
- [x] **Step 5 — 오케스트레이션 마무리 (2026-12-11)**:
      `Request::ListInbox` + `Request::TeamUp` 추가, CLI `zmux inbox`,
      `zmux up [--preset zmux-team.json]`, 서버 세션 저장/복원
      (`~/.zmux/session.json`, 원자적 저장, 손상 시 새로 시작),
      죽은 셸 자동 `error` 표시, `close_surface` 시 빈 pane 정리,
      `list-pane-surfaces`의 전체 workspace 검색.
      `cargo test --workspace --offline` 19개 통과(core 4 + pty 4 +
      server 11, 이 중 server 5개가 Step 5 신규) + 수동 E2E 확인
      (`up` → pane 4개, `send-message` → inbox, 재시작 후 복원,
      손상 파일 시 새로 시작). 선택한 설계는 `ListInbox` 요청
      (CapturePane 응답에 inbox를 넣는 방식은 택하지 않음).
      코드 리뷰 완료 — `docs/REVIEW.md` 참고.
- [x] **코드 리뷰 (2026-12-11)**: `cargo fmt --check`,
      `cargo clippy --workspace -- -D warnings`(경고·에러 0건),
      `cargo test --workspace --offline` **22개 전부 통과**
      (CLI 3 + core 4 + pty 4 + server 11), `npm run build` 통과.
      리뷰 결과와 수정 내역은 `docs/REVIEW.md`에 있다.
- [x] **로컬 실행 피드백 수정 2차 (2026-12-11 밤)**:
      중첩 분할(부모 pane 영역 안에서만 갈라짐 — `Pane.split_from` +
      데스크톱 `buildLayout` 이진 트리), `exit` 시 pane 자동 닫기
      (죽은 셸은 `error` 표시가 아니라 pane을 닫는다 — Step 5.2
      동작 변경), 우클릭 메뉴(Split right/down, Close pane) + 헤더
      × 버튼 + `ClosePane` 요청/CLI `close-pane`/Tauri `close_pane`.
      `cargo test --workspace --offline` 27개 통과 + 레이아웃
      트리 node 테스트 6건 + 서버 E2E(`exit`→pane 닫힘,
      `close-pane` 동작) 확인. 자세한 내용은 `docs/REVIEW.md`
      후속 수정 2차 참고.
- [x] **로컬 실행 피드백 수정 3차 (2026-12-11 밤)**:
      한글 입력(셸 UTF-8 로케일 폴백 + 출력 버퍼 UTF-8
      스트리밍 디코딩 — 청크 경계 � 깨짐 수정), 속도 개선
      (증분 `CaptureRaw` + 100ms 폴링 — 600ms 전체 버퍼
      폴링이 느림의 주범, dev 모드 탓은 작음).
      `cargo test --workspace --offline` 31개 통과 + C 로케일
      서버 E2E(한글 왕복, � 0개) 확인. 자세한 내용은
      `docs/REVIEW.md` 후속 수정 3차 참고.
- [x] **로컬 실행 피드백 수정 4차 (2026-12-11 밤)**:
      타이핑 안 됨 — xterm.js textarea에 포커스가 없어서 생긴
      문제. 앱이 `term.focus()`를 한 번도 안 불렀다. 포커스된
      pane은 마운트·포커스 변경 때마다 포커스를 주고, pane
      클릭 시(헤더 포함) 터미널에 먼저 포커스를 준다. 입력
      전송 실패는 배너에 원인을 보여주게 했다. `npm run build`
      통과. 자세한 내용은 `docs/REVIEW.md` 후속 수정 4차 참고.
- [x] **로컬 실행 피드백 수정 5차 (2026-12-11 밤)**:
      빈 검은 화면 — 3차에서 `CaptureRaw`에 `known_bytes`를
      필수로 추가했더니 옛 프런트가 매 tick `missing field
      known_bytes` 에러를 받고 아무것도 안 그렸다. `known_bytes`
      기본값 0 + Tauri `Option<u64>` + 옛 백엔드 응답 폴백으로
      버전 어긋남에도 화면이 비지 않게 했다. 캡처 실패는 pane에
      빨간 오류 줄로 보여준다. D2Coding 폰트 적용(전체 글씨 +
      터미널, jsDelivr CDN @font-face + CSP `font-src` 허용).
      `cargo test --workspace --offline` 33개 통과 + 소켓
      재현으로 수정 전후 확인. 자세한 내용은 `docs/REVIEW.md`
      후속 수정 5차 참고.
- [x] **로컬 실행 피드백 수정 6차 (2026-12-11 밤)**:
      무한 줄바꿈 루프 — 영상 분석: `exti`가 한 글자씩 찍히고
      `command not found: exti` 반복, 14초쯤 셸이 죽어
      `surface not found: surface:1` 배너 + 화면 멈춤. 실험으로
      확인한 것: tick 두 개면 출력이 두 배가 된다, xterm 질의
      응답(CPR/DA)이 zsh 명령줄에 `;1R`/`1;2c` 쓰레기로 남는다,
      셸은 스스로 `;1R`을 뱉지 않는다. 수정은 `App.tsx`만:
      onData 응답 필터(일반 버퍼에서만 버리고 대체 버퍼/TUI는
      그대로 보냄), tick 취소 가드, refresh interval을
      `didInit` 가드 밖으로. 필터 단위 검사 12/12, 라이브 DSR
      검증(응답 1건 버림, 쓰레기 없음, 대체 버퍼는 1건 보냄),
      tick 취소 검증(쓰기 1회), 테스트 33개 통과, clippy 0건,
      `npm run build` 통과. 단, `exti` 글자 자체의 출처는 이
      VM에서 재현하지 못했다 (터미널 응답도 아니고 앱 코드에도
      없음). 자세한 내용은 `docs/REVIEW.md` 후속 수정 6차 참고.
- [x] **로컬 실행 피드백 수정 8차 (2026-12-11 밤, 맥에서 재현)**:
      줄바꿈 반복의 실제 원인 — 프런트가 `capture_raw`에 Tauri 2
      규칙(camelCase)과 다른 `known_bytes` 키를 보내서 백엔드가 매
      tick 전체 버퍼를 `reset: false`로 돌려줬고, 프런트가 그것을
      이어 썼다. 입력 루프가 아니었다 (PTY 쓰기 0건). `knownBytes`로
      고치고 6차 응답 필터·7차 반복 입력 가드를 지웠다. 맥 WKWebView
      한글 IME(`insertReplacementText`) 입력도 고쳤다. macOS에서 깨지던
      테스트 4개를 고쳤다. 자세한 내용은 `docs/REVIEW.md` 후속 수정 8차
      참고.
- [x] **Thomas 검토 반영 9차 (2026-12-12)**: 한글 IME는 조합 중 글자를
      보류하고 확정 음절만 한 번 보낸다(`hangulIme.ts`, raw TUI에 자모가
      가지 않는다). 터미널 질의 응답은 `send_reply`로 보내고, 셸이 PTY
      전경이면 서버가 버린다(`tcgetpgrp`). TUI가 전경이면 그대로 전달한다.
      로그인 셸 시험이 사용자 ZDOTDIR에 기대지 않게 했다. 자세한 내용은
      `docs/REVIEW.md` 후속 수정 9차 참고.
- [x] **Thomas 재검토 반영 10차 (2026-12-12)**: 질의 응답은 질의를 읽은
      순간의 전경 프로세스 그룹이 지금도 전경일 때만 쓴다(종류별 짝짓기,
      `zmux-pty::query`). 셸 내장 read는 응답을 받고, 끝났거나 멈춘 작업의
      늦은 응답은 버린다. 입력 큐는 surface를 입력 시점에 고정하고 실패를
      pane에 보인다. IME 빈 대체 보류 버그를 고치고 확정 경로를 전부
      확인했다. 데스크톱 아이콘을 커밋했다. 자세한 내용은 `docs/REVIEW.md`
      후속 수정 10차 참고.
- [x] **Thomas 2차 재검토 반영 11차 (2026-12-12)**: 주인 결정으로 질의
      응답은 일반 터미널처럼 항상 PTY로 그대로 보낸다. 9·10차의 질의-응답
      짝짓기(`zmux-pty::query`)와 전경 프로세스 그룹 판정, `send_reply`
      경로를 지웠다. 응답은 질의가 들어 있던 출력을 쓴 surface로 보낸다
      (`replyRouting.ts`). 조합 중 한글은 조합이 시작된 surface로 보내고,
      surface가 바뀌면 먼저 확정한다. 입력 오류 표시는 다음 사용자 입력
      성공이나 닫기 버튼까지 남는다. src-tauri `Cargo.lock`을 추적된
      Cargo.toml에 맞췄다. 자세한 내용은 `docs/REVIEW.md` 후속 수정 11차 참고.
- [x] **Rust 설치**: rustup stable, `cargo 1.100.1`, `rustc 1.100.1`.
      PATH에 `~/.cargo/bin` 추가가 필요하다 (`--no-modify-path`로 설치됨).

### 1.2 아직 안 된 것 (이 문서의 TODO)

- [x] **Step 3 — `zmux-server` + CLI 연결**: 완료 (위 1.1 참고).
- [~] **Step 4 — 데스크톱 pane UI**: 부분 완료 (위 1.1 참고).
      남은 것: 라이브 Tauri 창 검증 (`npm run tauri dev`) — 이 VM이 아닌
      GTK/webkit2gtk dev 패키지가 있는 환경에서.
- [x] **Step 5 — 오케스트레이션 마무리**: 완료 (위 1.1 참고).
- [ ] **후속 — 출력 전달 지연 줄이기**: 프런트는 `capture_raw`를 100ms
      간격으로 폴링한다. 질의한 프로그램이 응답을 받기 전에 끝나면 늦은
      응답이 셸 프롬프트에 `1R;2c` 같은 글자로 남는다(11차 알려진 한계).
      폴링 대신 서버가 출력 이벤트를 밀어 주게(Tauri 이벤트) 바꿔 질의에서
      응답까지의 지연을 줄인다. 지연이 줄어도 한계는 일반 터미널과 같은
      수준으로 남는다.
- [ ] **후속 — surface별 그린 바이트 수**: `App.tsx`의 `renderedRef`(이미
      그린 출력)는 pane마다 하나라서 surface가 바뀌어도 초기화하지 않는다.
      새 surface의 첫 `capture_raw`가 어긋날 수 있다.
- **MVP 이후 (범위 밖)**: `swap-pane`, workspace 관리 명령
  (switch/rename/close)의 서버 노출, PTY 출력 버퍼 상한,
  `zmux up` 부분 실패 시 완전 롤백 — `docs/REVIEW.md` 5절 참고.

### 1.3 검증된 버전 (오프라인 재현 시 동일 버전을 쓴다)

| 항목 | 버전 | 확인 방법 |
| --- | --- | --- |
| cargo / rustc | 1.100.1 (stable, 2026-11-25) | `cargo --version`, `rustc --version` |
| Node.js | v24.22.1 | `node --version` |
| portable-pty | 0.8.1 | `Cargo.lock` |
| serde | 1.0.230 | `Cargo.lock` |
| serde_json | 1.0.157 | `Cargo.lock` |
| tokio | 1.54.1 | `Cargo.lock` |
| @xterm/xterm | ^5.3.0 | `apps/desktop/package.json` |
| React | ^19.0.0 | `apps/desktop/package.json` |
| Tauri | 2.13.0 (`Cargo.lock`, tauri-build 2.8.0) | `apps/desktop/src-tauri/Cargo.toml` |

버전이 다르면 동작이 달라질 수 있다. 오프라인 PC에서는 `Cargo.lock`을
지우지 말고 그대로 쓰고, `cargo --offline`로 빌드한다.

## 2. 오프라인 준비 — 다른 PC로 옮기기 전에 할 일

이 작업은 **인터넷이 될 때** 미리 해둔다. 오프라인 PC에서는 아래를 새로 받을 수 없다.

### 2.1 옮길 것 (전부 복사한다)

```
zmux/
  Cargo.toml
  Cargo.lock            # ← 반드시 포함. 없으면 오프라인 빌드가 안 된다.
  README.md
  docs/spec.md
  docs/PLAN.md          # ← 이 문서
  apps/
  crates/
  package.json
```

`target/`, `node_modules/`, `apps/desktop/dist/`는 복사하지 않는다.
`.gitignore`에 이미 제외돼 있다.

### 2.2 Rust 의존성을 미리 받아두기 (온라인 PC에서)

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cd zmux
cargo fetch
cargo test --workspace
```

`cargo fetch`가 끝나면 `~/.cargo/registry/`에 크레이트가 캐시된다.
오프라인 PC로 옮길 때는 이 캐시도 함께 옮기거나, 아래 vendor 방식을 쓴다.
가장 확실한 방법은 vendor다:

```bash
cargo vendor vendor
# 생성된 vendor/ 디렉토리를 리포지토리와 함께 복사한다.
# 오프라인 PC에서는 .cargo/config.toml에 아래를 둔다:
#   [source.crates-io]
#   replace-with = "vendored-sources"
#   [source.vendored-sources]
#   directory = "vendor"
```

vendor를 안 했다면, 오프라인 PC에서 `cargo test --offline --workspace`가
캐시 부족으로 실패할 수 있다. 그때는 온라인 PC에서 `cargo fetch`를 다시
하고 캐시를 통째로 옮긴다.

### 2.3 데스크톱(프런트엔드) 의존성을 미리 받아두기 (온라인 PC에서)

```bash
cd apps/desktop
npm ci   # 추적 중인 package-lock.json 그대로 설치. npm 캐시(~/.npm/_cacache)도 채워진다
```

오프라인 PC로 옮기는 방법은 둘 중 하나다. 온라인 PC와 오프라인 PC의
OS·CPU가 같아야 한다(`@tauri-apps/cli`는 플랫폼별 바이너리 패키지를 쓴다).

- `apps/desktop/node_modules/`를 통째로 복사한다. 오프라인 PC에서는
  `npm ci`를 다시 실행하지 않는다(`npm ci`는 기존 `node_modules/`를
  지운다). 바로 `npm run build`, `npm run tauri dev`를 실행한다.
- npm 캐시 폴더(`~/.npm/_cacache`)를 오프라인 PC의 같은 위치로 복사하고,
  오프라인 PC에서 `npm ci --offline`을 실행한다. 캐시에 없는 패키지가
  있으면 `ENOTCACHED`로 실패한다. 그때는 온라인 PC에서 `npm ci`를 다시
  실행해 캐시를 채운 뒤 다시 복사한다.

Tauri 본체(`src-tauri/`)는 아직 구현되지 않았다. Step 4에서
`cargo tauri init` 상당의 파일들을 직접 만든다. 인터넷 없이 만들 때는
이미 받아둔 Tauri 크레이트 버전에 맞춰 `Cargo.toml`을 작성한다.

### 2.4 오프라인 PC에서 처음 할 일

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo --version   # 1.100.1 확인
rustc --version   # 1.100.1 확인
cd zmux
cargo test --workspace --offline
cargo run -p zmux-cli --offline -- pty-demo
```

두 명령이 모두 성공해야 시작 상태가 정상이다.
`pty-demo`는 `echo zmux-pty-ok`가 캡처에 포함되면 `pty-demo: ok`를 출력한다.

## 3. 아키텍처 — 반드시 지킬 규칙

### 3.1 계층과 데이터 흐름

```
apps/desktop (React + xterm.js, Tauri)
      │ Tauri command / event
      ▼
apps/cli (zmux 바이너리)
      │ Unix Socket + JSON-RPC (zmux-protocol)
      ▼
crates/zmux-server (소켓 서버, 상태 변경의 진입점)
      │ 호출
      ▼
crates/zmux-core (ZmuxState: 진실의 원천, 순수 로직만)
      │
      ├─ crates/zmux-pty (PortablePtySession: 실제 셸 1개 = surface 1개)
      └─ crates/zmux-protocol (Request / Response 타입)
```

규칙:

1. **진실의 원천은 Rust 코어(`ZmuxState`) 하나다.** UI는 상태를 직접 바꾸지 않고,
   서버에 요청을 보내고 이벤트로 미러링만 한다.
2. **UI 로직을 코어에 넣지 않는다.** 코어는 터미널 렌더링, 파일 I/O, 소켓을 모른다.
3. **PTY 세션은 surface 1개당 1개다.** pane이 아니라 surface가 셸을 가진다.
4. **포커스를 훔치지 않는다.** 모든 명령은 `--surface` / `--pane` 타겟을 명시한다.
   포커스 이동은 사용자가 명시적으로 요청할 때만 일어난다.
5. **에러는 문자열로 반환한다.** `Result<_, String>` 패턴을 유지한다.
   존재하지 않는 id는 `"<종류> not found: <id>"` 형태의 에러다.

### 3.2 데이터 모델 (spec.md와 동일, `zmux-core`가 구현한 그대로)

```
Window > Workspace > Pane > Surface
```

| 단위 | 식별자 | 필드 |
| --- | --- | --- |
| Window | `window:N` | (MVP에서는 1개로 가정, `window:1`) |
| Workspace | `workspace:N` | `name`, `panes: Vec<Pane>`, `focused_pane: Option<String>` |
| Pane | `pane:N` | `workspace_id`, `surfaces: Vec<Surface>`, `focused_surface`, `split_direction: Option<Right/Down>` |
| Surface | `surface:N` | `pane_id`, `title`, `status`, `last_log`, `inbox: Vec<Message>` |

- `PaneStatus`: `idle | working | done | error` (serde `snake_case`).
- `Message`: `{ from: Option<String>, text: String }`.
  `from`이 없으면 오케스트레이터/외부에서 보낸 것으로 취급한다.
- id는 카운터로 자동 발급한다 (`workspace:N`, `pane:N`, `surface:N`, 1부터).
  명시적 id로 만든 workspace가 있으면 카운터가 그 숫자를 넘어가게 앞으로 민다.
  (이미 구현됨. `create_workspace` 참고.)
- 새 pane을 만들면 기본 surface가 1개 딸려 오고, 포커스는 새 pane으로 이동한다.
- pane을 닫으면 같은 workspace의 마지막 pane으로 포커스가 옮겨간다.
  surface를 닫으면 같은 pane의 마지막 surface로 포커스가 옮겨간다.
- workspace를 닫으면, 닫힌 게 현재 workspace였다면 남은 workspace 중
  하나가 현재가 되고, 없으면 현재는 비워진다.

### 3.3 환경변수 주입

surface의 셸을 띄울 때 반드시 아래 3개를 주입한다:

```
ZMUX_SURFACE_ID=<surface id>
ZMUX_WORKSPACE_ID=<workspace id>
ZMUX_PANE_ID=<pane id>
```

구현은 `ZmuxState::env_vars_for(surface_id)`가 이미 한다.
`zmux-pty`의 `PortablePtySession::spawn(shell, cols, rows, env)`가
`env` 인자를 받아 `CommandBuilder::env(k, v)`로 넘긴다.
`TERM=xterm-256color`도 함께 설정한다.

### 3.4 프로토콜 (`zmux-protocol`, `Request` enum)

`Request`는 `#[serde(tag = "method", rename_all = "snake_case")]`다.
이미 정의된 요청은 아래와 같다. Step 3에서 이 타입을 그대로 쓴다.
새 요청을 추가할 때는 이 enum에만 추가하고, CLI/서버가 함께 쓰게 한다.

```rust
Identify
ListWorkspaces
ListPanes { workspace: Option<String> }
NewSplit { direction: SplitDirection }        // Right | Down
SendSurface { surface: String, text: String }
SendKeySurface { surface: String, key: String }
CapturePane { surface: String, scrollback: bool }
SendMessage { to: String, text: String }
SetStatus { surface: String, status: String, log: Option<String> }
FocusPane { pane: String }
CloseSurface { surface: String }
ListInbox { surface: String }                 // Step 5: inbox 조회
TeamUp { preset: Option<TeamPreset> }          // Step 5: 팀 프리셋 (없으면 기본 팀)
```

`Response`는 `{ ok: bool, data: Option<Value>, error: Option<String> }`다.
성공이면 `ok: true` + `data`, 실패면 `ok: false` + `error`를 반환한다.

### 3.5 PTY 동작 (`zmux-pty`, 이미 구현됨 — 바꾸지 말고 재사용한다)

- `PortablePtySession::spawn(shell, cols, rows, env)`:
  셸은 `$SHELL`이 존재하는 경로면 그것을 쓰고, 없으면
  `/bin/bash` → `/bin/zsh` → `/bin/sh` 순으로 찾는다.
  `PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }` (기본 80x24).
- 출력은 백그라운드 리더 스레드가 4096바이트씩 읽어 누적 버퍼(`String`)에 쌓는다.
  EOF/에러면 스레드가 끝나고 `alive`가 `false`가 된다.
- `write(text)`: 바이트를 그대로 쓰고 flush한다. 명령은 `\n`을 포함해서 보낸다.
- `send_key(key)`: 키 이름을 바이트로 바꾼다. 매핑표는 아래와 같다.

| 키 | 바이트 |
| --- | --- |
| `enter` / `return` | `\r` (0x0D) |
| `tab` | `\t` |
| `esc` / `escape` | `0x1B` |
| `backspace` | `0x7F` |
| `space` | ` ` |
| `up` / `down` / `right` / `left` | `ESC [ A` / `B` / `C` / `D` |
| `ctrl-c` | `0x03`, `ctrl-d` `0x04`, `ctrl-z` `0x1A`, `ctrl-a` `0x01`, `ctrl-e` `0x05`, `ctrl-k` `0x0B`, `ctrl-l` `0x0C`, `ctrl-u` `0x15`, `ctrl-w` `0x17` |
| `ctrl-<영문자>` (일반 규칙) | 해당 문자 - `'a'` + 1 (예: `ctrl-m` → `0x0D`) |
| 그 외 한 글자 | 그대로 |

- `capture_screen()`: 누적 버퍼에서 ANSI를 제거한 뒤 마지막 `rows`줄만 반환한다.
- `capture_scrollback()`: 누적 버퍼 전체에서 ANSI를 제거해 반환한다.
- `strip_ansi()`: CSI(`ESC [ ...` 최종 바이트 `@`~`~`까지)와
  OSC(`ESC ] ... BEL` 또는 `ESC \`까지), 그 외 `ESC + 한 글자`를 제거한다.
  원본 버퍼는 건드리지 않고 캡처 결과에만 적용한다.
- `is_alive()`: 리더 스레드 플래그 + 자식 프로세스 `try_wait()`로 판단한다.
- `Drop`: 자식 프로세스를 `kill()`한다.

### 3.6 CLI 명령 (spec.md와 동일)

```
zmux identify --json
zmux list-workspaces
zmux list-panes
zmux list-pane-surfaces --pane pane:1
zmux new-split right|down
zmux focus-pane --pane pane:2
zmux close-surface --surface surface:22
zmux swap-pane --pane pane:1 --target-pane pane:2
zmux send-surface --surface surface:22 "npm run build\n"
zmux capture-pane --surface surface:22 [--scrollback]
zmux send-key-surface --surface surface:22 ctrl-c
zmux send-key-surface --surface surface:22 enter
zmux send-message --to surface:22 "이 작업 해줘"
zmux set-status --surface surface:22 --status working --log "빌드 중"
zmux inbox --surface surface:22
zmux up [--preset zmux-team.json]
zmux pty-demo
```

`pty-demo`는 이미 구현돼 있다. Step 3 이후에도 유지한다.
`--help`는 위 사용법을 그대로 출력한다.

## 4. 파일 목록 — 무엇을 어디에 두는가

이미 있는 파일은 건드리지 말고, 없는 파일만 새로 만든다.
새 파일을 만들 때는 이 표의 위치를 지킨다.

```
zmux/
  Cargo.toml                    # Rust 워크스페이스. members: apps/cli,
                                #   crates/zmux-core, zmux-protocol,
                                #   zmux-pty, zmux-server
  Cargo.lock                    # 버전 고정. 지우지 않는다.
  README.md                     # 프로젝트 개요, 스펙 요약, 개발 명령
  package.json                  # 루트 메타데이터 (private, 워크스페이스 아님)
  .gitignore                    # /target, /node_modules, /dist 등
  docs/
    spec.md                     # MVP 스펙 (무엇을 만들 것인가)
    PLAN.md                     # 이 문서 (어떤 순서로 만들 것인가)
  apps/
    cli/
      Cargo.toml                # 바이너리 이름: zmux
      src/main.rs               # CLI 파싱 + pty-demo + 소켓 클라이언트 (Step 3 완료)
    desktop/
      package.json              # React 19, @xterm/xterm ^5.3.0, zustand, vite, typescript
      src/App.tsx               # (Step 4) pane 분할 UI. 지금은 단일 터미널 스텁.
      src-tauri/                # (Step 4) Tauri 본체. 아직 없음. 직접 만든다.
        Cargo.toml
        tauri.conf.json
        src/main.rs
  crates/
    zmux-core/
      Cargo.toml
      src/lib.rs                # ZmuxState, Workspace/Pane/Surface/Message,
                                #   PaneStatus, env_vars. 테스트 4개 포함.
    zmux-protocol/
      Cargo.toml
      src/lib.rs                # Request / Response / SplitDirection
    zmux-pty/
      Cargo.toml                # portable-pty 0.8
      src/lib.rs                # PtySession trait, PortablePtySession,
                                #   key_to_bytes, strip_ansi. 테스트 4개 포함.
    zmux-server/
      Cargo.toml
      src/lib.rs                # ServerState + handle_request + 소켓 서버 (Step 3 완료).
```

## 5. TODO — 단계별 작업 목록

각 단계가 끝나면 6장의 검증 명령을 실행하고, 통과해야 다음 단계로 간다.
완료한 항목은 `[x]`로 바꾸고, `docs/spec.md`의 "다음 단계"도 함께 업데이트한다.

### Step 0 — 환경 확인 (이미 완료, 재현 시 다시 확인)

- [x] Rust 설치: `cargo 1.100.1`, `rustc 1.100.1`
- [x] Node.js 확인: `node --version` → v24.22.1
- [x] `cargo test --workspace` 통과
- [x] `cargo run -p zmux-cli -- pty-demo` → `pty-demo: ok`

### Step 1 — `zmux-core` 완성 (완료, 다시 만들지 않는다)

- [x] `ZmuxState`: `HashMap<String, Workspace>` + `current_workspace` + id 카운터 3개
- [x] Workspace: `create_workspace` / `new_workspace` / `list_workspaces` /
      `get_workspace` / `current_workspace` / `switch_workspace` /
      `rename_workspace` / `close_workspace`
- [x] Pane: `create_pane` / `new_split(direction)` / `focus_pane` /
      `close_pane` / `list_panes` / `find_pane(_mut)`
- [x] Surface: `create_surface` / `close_surface` / `list_surfaces` /
      `find_surface(_mut)` / `set_status`
- [x] Orchestration: `send_message(to, text, from)` / `inbox(surface_id)`
- [x] Env: `env_vars_for(surface_id)`, 순수 헬퍼 `env_vars(...)`
- [x] 테스트 4개: workspace 전환/이름변경/닫기, 분할/포커스/닫기,
      surface 상태/메시지, 환경변수 주입

> 참고: Step 1은 이미 끝났다. 오프라인에서 다시 구현한다면 위 API 이름을
> 그대로 쓰고, 테스트 4개를 먼저 작성한 뒤 구현한다 (테스트가 스펙이다).

### Step 2 — `zmux-pty` 실제 구현 (완료, 다시 만들지 않는다)

- [x] `PtySession` trait: `write` / `send_key` / `capture_screen` /
      `capture_scrollback` / `is_alive`
- [x] `PortablePtySession::spawn(shell, cols, rows, env)` + `spawn_default()`
- [x] `key_to_bytes` 매핑 (3.5절 표 그대로)
- [x] `strip_ansi` (CSI / OSC / ESC+1글자 제거, 원본 버퍼는 유지)
- [x] 백그라운드 리더 스레드 + 누적 버퍼 + `alive` 플래그 + `Drop` 시 `kill()`
- [x] 테스트 4개: `key_mapping`, `strip_ansi_removes_escapes`,
      `spawn_echo_and_capture`, `spawn_with_env`
- [x] CLI `pty-demo`: `echo zmux-pty-ok` 캡처 확인, 성공 시 종료 코드 0

### Step 3 — `zmux-server` + CLI 연결 (완료)

목표: CLI가 소켓을 통해 서버에 말을 걸면, 서버가 `ZmuxState`와 PTY 세션을
실제로 움직인다. 이 단계가 끝나면 데스크톱 없이 터미널만으로
오케스트레이션을 쓸 수 있다.

- [x] **3.1 소켓 위치와 프로토콜을 정한다**
  - 소켓 경로: `$TMPDIR/zmux-<uid>.sock` (macOS/Linux) — 없으면 `/tmp/zmux-<uid>.sock`.
    Windows는 TCP `127.0.0.1:0` (동적 포트, 포트 번호를 파일에 기록)로 대체한다.
    MVP에서는 Unix Socket을 기본으로 하고, Windows는 나중으로 미룬다.
  - 한 연결당 한 줄의 JSON `Request`를 보내고, 한 줄의 JSON `Response`를 받는다
    (NDJSON). `Request`/`Response` 타입은 `zmux-protocol`을 그대로 쓴다.
  - 서버는 한 번에 하나의 `ZmuxState`를 가진다. 동시 접속은
    `tokio::sync::Mutex`로 직렬화한다.
- [x] **3.2 서버 상태 저장소를 만든다**
  - `crates/zmux-server/src/lib.rs`에 `ServerState`를 만든다:
    `state: ZmuxState`, `sessions: HashMap<String, PortablePtySession>`
    (키는 `surface id`).
  - surface를 만들 때(`create_pane` / `create_surface` / `new_split`)마다
    `env_vars_for(surface_id)`로 환경변수를 받아 PTY 세션을 spawn한다.
    surface를 닫을 때는 해당 세션을 drop(자식 kill)한다.
  - 서버가 죽으면 PTY 자식도 죽는다. 세션 복구는 Step 5의 별도 작업이다.
- [x] **3.3 `handle_request`를 실제 동작으로 바꾼다**
  - 지금은 `identify`만 응답한다. 아래를 순서대로 구현한다:
    1. `ListWorkspaces` → `state.list_workspaces()`를 JSON으로 반환
    2. `ListPanes { workspace }` → `state.list_panes(workspace)`
    3. `NewSplit { direction }` → `state.new_split(direction)` + PTY spawn
    4. `FocusPane` / `CloseSurface` → 코어 호출 + (닫을 때) 세션 정리
    5. `SendSurface { surface, text }` → 해당 세션의 `write(text)`
    6. `SendKeySurface { surface, key }` → 해당 세션의 `send_key(key)`
    7. `CapturePane { surface, scrollback }` →
       `scrollback`이면 `capture_scrollback()`, 아니면 `capture_screen()`
    8. `SendMessage { to, text }` → `state.send_message(to, text, from=None)`
       (CLI에서 보낸 것은 `from: None`이다. 나중에 `from`을 받을 수 있게
       `Request::SendMessage`에 `from: Option<String>`을 추가해도 된다.)
    9. `SetStatus { surface, status, log }` →
       `PaneStatus::from_str(status)`로 변환 후 `state.set_status(...)`
  - 존재하지 않는 surface/pane/workspace는 `ok: false` +
    `error: "<종류> not found: <id>"`를 반환한다. 절대 panic하지 않는다.
  - `Identify`는 지금과 같은 형태를 유지한다:
    `{ window: "window:1", workspace, pane, surface }` (현재 workspace/pane 기준).
- [x] **3.4 CLI를 소켓 클라이언트로 바꾼다**
  - `apps/cli/src/main.rs`의 각 명령이 소켓에 `Request`를 보내고
    `Response`를 받아 출력하게 한다.
  - 서버가 안 떠 있으면 CLI가 서버를 자동으로 띄우지 않는다.
    대신 `zmux server` (또는 `zmux serve`) 명령으로 서버를 먼저 띄우고,
    없으면 에러 메시지로 안내한다:
    `zmux server is not running. Run 'zmux server' first.`
  - 인자 파싱은 지금처럼 `std::env::args` 수동 파싱을 유지해도 된다.
    새 의존성(clap 등)을 추가하지 않는다. 오프라인에서 받을 수 없기 때문이다.
  - `pty-demo`와 `--help`는 그대로 유지한다.
- [x] **3.5 수동 검증 시나리오 (자동 테스트 전에 직접 해본다)**
  1. 터미널 A: `cargo run -p zmux-cli -- server` (서버 시작, 포그라운드)
  2. 터미널 B: `zmux new-split right` → 새 `pane:N` 반환 확인
  3. `zmux send-surface --surface surface:2 "echo hello-zmux\n"`
  4. `zmux capture-pane --surface surface:2` → `hello-zmux` 포함 확인
  5. `zmux send-message --to surface:2 "이 작업 해줘"` →
     (이 단계에서는 서버 로그나 별도 조회로 inbox 확인)
  6. `zmux send-key-surface --surface surface:2 ctrl-c` → 셸이 살아있는지 확인

- [x] **3.6 자동 테스트를 추가한다**
  - `zmux-server`에 테스트를 최소 3개 추가한다:
    1. `new-split` → `send` → `capture` 왕복 (PTY 포함, 10초 타임아웃)
    2. 존재하지 않는 surface에 `send` → `ok: false` 반환
    3. `send-message` → inbox에 쌓이는지 확인
  - `cargo test --workspace`가 전부 통과해야 한다.

**Step 3 완료 기준**

```bash
cargo test --workspace --offline   # 전부 통과
cargo run -p zmux-cli -- server & # 서버 시작
cargo run -p zmux-cli -- new-split right
cargo run -p zmux-cli -- send-surface --surface surface:2 "echo hello-zmux\n"
cargo run -p zmux-cli -- capture-pane --surface surface:2  # hello-zmux 포함
```

### Step 4 — 데스크톱 pane UI 연결 (부분 완료 — 라이브 창 미검증)

목표: Tauri 앱에서 pane 2개를 나란히 보고, 각 pane에 xterm.js 터미널이
실제로 동작한다. 이 단계는 Rust보다 프런트엔드 작업이 많다.

- [x] **4.1 Tauri 본체를 만든다 (`apps/desktop/src-tauri/`)**
  - `Cargo.toml`, `tauri.conf.json`, `src/main.rs`를 만든다.
    Tauri 2.13.0 (tauri-build 2.8.0, `Cargo.lock`에 고정).
  - Tauri command 12개를 노출한다:
    `list_workspaces`, `list_panes`, `list_pane_surfaces`, `new_split`,
    `focus_pane`, `close_surface`, `send_surface`, `send_key_surface`,
    `capture_pane`, `send_message`, `set_status`, `list_inbox`.
    각 command는 Tauri 프로세스 안에 둔 `ServerState`의
    `handle_request`로 위임하는 얇은 래퍼다.
  - **주의**: 이 VM에서는 `cargo check`가 안 된다 — `gdk-sys` 빌드
    스크립트가 `gdk-3.0.pc`를 찾지 못하고 `libgtk-3-dev` 후보도 없다.
    그래서 `apps/desktop/src-tauri`는 루트 워크스페이스의 `exclude`에
    들어 있다 (루트 `Cargo.toml` 참고). 시스템 패키지 설치는 이 프로젝트의
    작업 범위 밖이다. 자세한 내용은 `docs/REVIEW.md` 2절 참고.
- [x] **4.2 pane 분할 UI를 만든다 (`apps/desktop/src/App.tsx`)**
  - Zustand 스토어(`src/store.ts`): `workspaces`, `panes`, `focusedPane`,
    `refresh` / `focusPane` / `newSplit`.
  - pane 2개를 좌우로 나누는 flex 레이아웃, pane마다 xterm.js `Terminal` 1개.
    키 입력은 `send_surface`로 보내고, 출력은 600ms 간격 `capture_pane`
    폴링으로 받아 `term.write()`로 그린다 (아직 그리지 않은 접미사만 씀).
  - 포커스된 pane은 테두리로 표시한다. 클릭하면 `focus-pane`을 호출한다.
  - pane 헤더에 상태 배지(`idle / working / done / error`) + `last_log`,
    pane 아래에 inbox 목록, 메시지 전송 바, Split right/down 버튼이 있다.
    처음 열리면 자동으로 한 번 분할해 pane 2개로 시작한다.
- [ ] **4.3 빌드와 실행을 확인한다**
  - [x] `cd apps/desktop && npm install && npm run build` 통과
        (`tsc && vite build`, dist 생성).
  - [ ] `npm run tauri dev`로 라이브 창 확인 — **이 VM에서는 불가**
        (2절·REVIEW.md 2절의 GTK/webkit2gtk 사유). GTK/webkit2gtk dev
        패키지가 있는 환경에서 확인할 것. 창이 뜨고 pane 2개에 각각 셸
        프롬프트가 보이면 성공이다. 한쪽 pane에 `echo hi`를 치면
        그 pane에만 출력이 보여야 한다.

**Step 4 완료 기준**

```bash
cd apps/desktop
npm install
npm run build   # 통과 (이 VM에서 확인됨)
npm run tauri dev   # 창이 뜨고 pane 2개 분할, 각 pane에 셸 동작 (미검증)
```

### Step 5 — 오케스트레이션 마무리 (`send-message` + 상태 + `zmux up`)

목표: 오케스트레이터 pane이 워커 pane들에게 지시를 보내고,
진행 상태를 한눈에 보는 MVP를 완성한다.

- [x] **5.1 `send-message`를 CLI/서버/UI에 노출한다**
  - CLI: `zmux send-message --to surface:2 "이 작업 해줘"` (Step 3에서 이미 구현)
  - 서버: `Request::ListInbox { surface }`를 추가했다.
    `CapturePane` 응답에 inbox를 함께 포함시키는 방식은 택하지 않았다 —
    캡처와 inbox 조회의 관심사가 다르고, UI가 inbox만 따로 갱신하기
    쉽기 때문이다.
  - CLI: `zmux inbox --surface surface:2` (없으면 `surface not found`, 종료 코드 1).
  - UI: 각 pane 아래에 inbox를 작은 목록으로 보여준다.
- [x] **5.2 상태 표시를 UI에 노출한다**
  - `set-status`를 CLI/서버에서 이미 쓸 수 있게 한다 (Step 3).
  - UI: pane 헤더에 `idle / working / done / error` 배지와
    `last_log` 한 줄을 보여준다.
  - PTY가 종료되면 해당 surface 상태를 자동으로 `error`로 바꾼다.
    서버가 `capture`/`send`/`list_panes` 경로에서 `is_alive()`를 확인한다
    (`refresh_dead_surfaces()`).
- [x] **5.3 팀 프리셋 `zmux up`을 추가한다**
  - 프리셋 파일 형식 (JSON, `zmux-team.json`):
    ```json
    {
      "name": "default-team",
      "panes": [
        { "role": "orchestrator", "command": "" },
        { "role": "worker", "command": "" },
        { "role": "worker", "command": "" },
        { "role": "worker", "command": "" }
      ]
    }
    ```
    (구현된 `TeamPreset`은 `workspaces` 래퍼 없이 `name` + `panes`다.
    PLAN 초안의 중첩 형식과 다르니, 프리셋을 만들 때는 이 형식을 쓴다.)
  - `zmux up [--preset zmux-team.json]`:
    workspace 1개를 만들고, 오케스트레이터 pane 1개 + 워커 pane 3개를
    `new-split`으로 만든 뒤, 각 pane의 `command`가 있으면 `send`로 실행한다.
  - 프리셋 파일이 없으면 기본값(오케스트레이터 1 + 워커 3, 명령 없음)으로 동작한다.
- [x] **5.4 세션 복구 (레이아웃만)**
  - 상태 변경 요청이 성공할 때마다 현재 `ZmuxState`를 JSON으로 저장한다
    (`~/.zmux/session.json`, 임시 파일 + rename 원자적 저장).
  - 시작 시 그 파일이 있으면 workspace/pane 구조만 복원한다.
    PTY 세션은 새로 spawn한다 (이전 셸의 출력은 복원하지 않는다).
    상태는 `Idle`로 되돌리고 inbox는 유지한다.
  - 파일이 없거나 깨졌으면 경고만 남기고 빈 상태로 시작한다.
    절대 시작을 막지 않는다 (수동 E2E로 확인).

**Step 5 완료 기준 (MVP 완료)**

```bash
cargo test --workspace --offline   # 전부 통과 (22개: CLI 3 + core 4 + pty 4 + server 11)
cargo run -p zmux-cli -- up
cargo run -p zmux-cli -- list-panes  # pane 4개 (오케스트레이터 1 + 워커 3)
cargo run -p zmux-cli -- send-message --to surface:2 "빌드해줘"
# → surface:2의 inbox에 "빌드해줘"가 쌓인다 (`zmux inbox --surface surface:2`로 확인)
```

## 6. 검증 — 각 단계마다 실행하는 명령

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cd zmux

# Rust 전체 검증 (매 단계마다)
cargo test --workspace --offline
cargo check --workspace --offline

# PTY 단독 검증
cargo run -p zmux-cli --offline -- pty-demo
# 기대 출력: "pty-demo: ok (found zmux-pty-ok)", 종료 코드 0

# CLI 단독 검증 (Step 3 이후)
cargo run -p zmux-cli --offline -- identify --json
cargo run -p zmux-cli --offline -- --help
```

테스트가 실패하면 다음 단계로 가지 않는다.
실패 원인을 먼저 고치고, 테스트를 추가한 뒤 다시 실행한다.
새 기능을 만들 때는 테스트를 먼저 쓰고 구현한다 (Step 1, 2의 테스트가 그 예다).

## 7. 결정 사항 — 바꾸지 않는다 (바꾸려면 이 문서를 먼저 고친다)

1. **스택**: Tauri 2 + Rust + React/TypeScript + xterm.js.
   Electron으로 바꾸지 않는다.
2. **PTY**: `portable-pty 0.8`. `node-pty`로 바꾸지 않는다.
3. **제어 API**: Unix Socket + JSON-RPC (`zmux-protocol`).
   HTTP/REST로 바꾸지 않는다.
4. **상태**: 진실의 원천은 `ZmuxState` 하나. UI가 상태를 직접 바꾸지 않는다.
5. **포커스**: 명시적 요청이 없으면 포커스를 옮기지 않는다.
6. **MVP에서 제외**: 브라우저 자동화, 3단 계층(오케스트레이터-리드-워커),
   네이티브 알림. 이 셋은 MVP가 끝난 뒤에 논의한다.
7. **새 의존성을 추가하지 않는다.** 특히 오프라인에서 받을 수 없는
   크레이트/npm 패키지를 추가하지 않는다. 꼭 필요하면 2장의 vendor 절차를
   먼저 밟고, `Cargo.lock` / `apps/desktop/package-lock.json`을 함께 커밋한다.

## 8. 이 문서를 다른 AI 에이전트에게 넘길 때

다른 PC의 AI 에이전트에게 이 폴더를 통째로 주고, 아래 한 문장만 전한다:

> `docs/PLAN.md`를 읽고, 5장의 TODO에서 체크되지 않은 가장 앞 단계를
> 오프라인으로 구현해줘. `docs/spec.md`가 스펙이고, `docs/PLAN.md` 6장의
> 검증 명령이 전부 통과해야 완료야.

에이전트가 이 문서의 단계를 하나씩 끝낼 때마다, 완료한 항목을 `[x]`로 바꾸고
`docs/spec.md`의 "다음 단계"도 함께 업데이트하게 한다.
