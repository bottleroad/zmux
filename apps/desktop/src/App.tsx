import { useEffect, useRef, useState } from 'react'
import { Terminal } from '@xterm/xterm'
import '@xterm/xterm/css/xterm.css'
import { call } from './tauri'
import { useZmuxStore, type PaneInfo } from './store'
import { buildLayout, type LayoutNode } from './layout'

const STATUS_COLORS: Record<string, string> = {
  idle: '#888',
  working: '#e5a00d',
  done: '#3fb950',
  error: '#f85149',
}

function statusBadge(status: string): { background: string; label: string } {
  return { background: STATUS_COLORS[status] ?? '#888', label: status }
}

/**
 * One pane: header (id + status badge + last log), an xterm.js
 * terminal bound to the pane's focused surface, and the surface's
 * inbox (messages sent via send-message).
 *
 * Input: xterm onData sends raw bytes to the surface through the
 * `send_surface` Tauri command (Enter arrives as \r, Ctrl-C as
 * 0x03 — the PTY line discipline handles them).
 * Output: 증분 `capture_raw`를 100ms 간격으로 폴링해 새로 생긴
 * 출력만 `term.write()`로 그린다. 이스케이프를 xterm.js가 직접
 * 해석해야 claude 같은 풀스크린 TUI가 동작한다.
 * Focus: xterm.js는 자기 textarea가 포커스돼야 키 입력을 받는다.
 * 그래서 포커스된 pane은 마운트·포커스 변경·클릭 때마다
 * `term.focus()`를 부른다. 이걸 안 하면 실행 직후에는
 * 타이핑이 안 된다 (클릭해야만 입력이 됐었다).
 */
const encoder = new TextEncoder()

/**
 * IME가 textarea의 글자를 바꿨을 때 PTY로 보낼 키를 만든다.
 * 공통 접두사 뒤에서 지워진 글자 수만큼 Backspace(0x7f)를 보내고
 * 새 글자를 보낸다. 예: "한그" → "한글"이면 "\x7f글"이다.
 * 바뀐 것이 없으면 빈 문자열이다.
 */
function replacementKeys(before: string, after: string): string {
  // textarea는 공백을 NBSP(U+00A0)로 바꿔 담기도 한다.
  const prev = [...before.replace(/\u00a0/g, ' ')]
  const next = [...after.replace(/\u00a0/g, ' ')]
  let same = 0
  while (same < prev.length && same < next.length && prev[same] === next[same]) same += 1
  const removed = prev.length - same
  const added = next.slice(same).join('')
  if (removed === 0 && added === '') return ''
  return '\x7f'.repeat(removed) + added
}

function PaneView({
  pane,
  focused,
  onFocus,
  onClose,
  onContextMenu,
}: {
  pane: PaneInfo
  focused: boolean
  onFocus: () => void
  onClose: () => void
  onContextMenu: (x: number, y: number) => void
}) {
  const containerRef = useRef<HTMLDivElement>(null)
  const termRef = useRef<Terminal | null>(null)
  const renderedRef = useRef('')
  const surfaceIdRef = useRef<string | null>(null)
  const surface = pane.surfaces.find((s) => s.id === pane.focused_surface) ?? pane.surfaces[0]
  surfaceIdRef.current = surface ? surface.id : null

  useEffect(() => {
    if (!containerRef.current) return
    const term = new Terminal({
      cursorBlink: true,
      fontSize: 13,
      fontFamily: "'D2Coding', monospace",
    })
    term.open(containerRef.current)
    termRef.current = term
    renderedRef.current = ''
    const send = (data: string) => {
      const sid = surfaceIdRef.current
      if (!sid) return
      void call('send_surface', { surface: sid, text: data }).catch((e: unknown) => {
        // 입력이 조용히 버려지면 "타이핑이 안 된다"로만 보인다.
        // 배너에 원인을 보여준다.
        useZmuxStore.setState({
          backendError: e instanceof Error ? e.message : 'send_surface failed',
        })
      })
    }
    // xterm이 keydown/keypress에서 보낸 글자. 같은 키의 input
    // 이벤트가 같은 이벤트 처리 안에서 뒤따라 오면 이미 보낸
    // 것이므로 다시 보내지 않는다 (setTimeout 0으로 비운다).
    let keyData: string | null = null
    const dataDisp = term.onData((data) => {
      keyData = data
      setTimeout(() => {
        keyData = null
      }, 0)
      send(data)
    })
    // macOS 한글 IME 보정. WKWebView에서 한글 IME는 composition
    // 이벤트를 내지 않는다. 음절의 첫 자모는 `insertText`로, 그 뒤
    // 음절 갱신(ㅎ→하→한)은 `insertReplacementText`로 온다. 또
    // input 이벤트가 keydown(229)보다 먼저 올 때가 있다. xterm.js는
    // `insertText`만 보내고 그마저 keydown 순서에 따라 보내기도
    // 안 보내기도 해서 PTY에 "한글" 대신 "ㅎㄱ"이 들어갔다.
    // 그래서 조합 중이 아닌 텍스트 input은 여기서 직접 처리한다:
    // textarea 값이 바뀐 만큼 Backspace와 새 글자를 보낸다. xterm의
    // 같은 경로(input 처리, 229 keydown의 textarea 비교)는 막아서
    // 두 번 보내지 않게 한다. composition 이벤트를 쓰는 IME는
    // 그대로 xterm이 처리한다.
    const container = containerRef.current
    const textarea = term.textarea
    let valueBeforeInput = ''
    const onBeforeInput = (e: Event) => {
      if (e.target === textarea) valueBeforeInput = textarea.value
    }
    const onInput = (e: Event) => {
      const ev = e as InputEvent
      if (!textarea || ev.target !== textarea || ev.isComposing) return
      if (ev.inputType !== 'insertText' && ev.inputType !== 'insertReplacementText') return
      if (ev.data !== null && ev.data === keyData) return
      ev.stopPropagation()
      const keys = replacementKeys(valueBeforeInput, textarea.value)
      if (keys) send(keys)
    }
    container.addEventListener('beforeinput', onBeforeInput, true)
    container.addEventListener('input', onInput, true)
    term.attachCustomKeyEventHandler(
      (ev) => !(ev.type === 'keydown' && ev.keyCode === 229 && !ev.isComposing),
    )
    return () => {
      container.removeEventListener('beforeinput', onBeforeInput, true)
      container.removeEventListener('input', onInput, true)
      dataDisp.dispose()
      term.dispose()
      termRef.current = null
    }
    // Recreate only when the pane itself changes, not when its
    // surfaces update — recreating would lose the scrollback view.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pane.id])

  // 포커스된 pane의 터미널에 키보드 포커스를 준다. xterm.js는
  // 자기 textarea가 포커스돼야 키 입력을 받는데, 앱이 한 번도
  // term.focus()를 안 불러서 실행 직후에는 타이핑이 안 됐다.
  // 클릭으로 포커스를 옮기거나 분할로 터미널이 다시 만들어져도
  // 이 effect가 포커스를 되돌린다.
  useEffect(() => {
    if (focused) termRef.current?.focus()
  }, [focused])

  const [captureError, setCaptureError] = useState<string | null>(null)

  // 증분 캡처 폴링: 서버에 이미 그린 바이트 수를 보내고,
  // 그 뒤에 생긴 출력만 받아서 그린다. 매번 전체 버퍼를 받으면
  // 세션이 길어질수록 폴링이 느려진다. 100ms 간격으로 돌려
  // 입력 에코가 눈에 띄게 늦지 않게 한다. UTF-8 바이트 수는
  // TextEncoder로 잰다 (JS 문자열 길이는 UTF-16 단위라 다르다).
  useEffect(() => {
    if (!surface) return
    const sid = surface.id
    // tick이 100ms보다 오래 걸리면 다음 tick이 겹쳐서 같은
    // 출력을 두 번 그릴 수 있다. 겹치는 tick은 건너뛴다.
    // StrictMode 이중 마운트에서는 setup1의 tick이 끝나기 전에
    // cleanup1이 돌아도 그 tick이 계속 살아서 같은 출력을 한 번
    // 더 그린다. cleanup된 tick은 await 뒤에 쓰지 않는다.
    let inFlight = false
    let cancelled = false
    const tick = async () => {
      if (inFlight || cancelled) return
      inFlight = true
      try {
        // Tauri 2는 command 인자 키를 camelCase로 받는다. Rust의
        // `known_bytes`는 JS에서 `knownBytes`로 보내야 한다.
        // `known_bytes`로 보내면 인자가 없는 것으로 처리돼 백엔드가
        // 0으로 보고 매 tick 전체 버퍼를 `reset: false`로 돌려준다.
        // 그러면 같은 출력(프롬프트)이 100ms마다 다시 이어 써져서
        // 줄바꿈이 끝없이 반복되는 것처럼 보인다.
        const res = await call('capture_raw', {
          surface: sid,
          knownBytes: encoder.encode(renderedRef.current).length,
        })
        if (cancelled) return
        if (!res.ok) {
          // 출력을 못 가져오면 텅 빈 검은 화면만 보인다. 에러를
          // pane에 보여줘야 원인을 알 수 있다.
          setCaptureError(res.error ?? 'capture_raw failed')
          return
        }
        setCaptureError(null)
        const data = res.data as { output?: string; reset?: boolean } | undefined
        const output = data?.output ?? ''
        const term = termRef.current
        if (!term) return
        if (data?.reset === undefined) {
          // 옛 백엔드 응답에는 reset이 없다. 전체 버퍼가 온
          // 것이므로 접두사 비교로 새 부분만 그린다.
          const prev = renderedRef.current
          if (output.startsWith(prev)) {
            const next = output.slice(prev.length)
            if (next) term.write(next)
            renderedRef.current = output
          } else {
            term.clear()
            term.write(output)
            renderedRef.current = output
          }
        } else if (data.reset) {
          // 이미 그린 내용과 같으면 다시 그리지 않는다. 전체
          // 버퍼를 다시 쓰면 그 안의 질의(ESC[6n 등)에 xterm이
          // 또 답해서 셸에 늦은 답이 입력으로 들어가고, 프롬프트가
          // 다시 그려지며 루프가 될 수 있다.
          term.clear()
          term.write(output)
          renderedRef.current = output
        } else if (output) {
          term.write(output)
          renderedRef.current += output
        }
      } catch (e) {
        setCaptureError(e instanceof Error ? e.message : 'capture_raw failed')
      } finally {
        inFlight = false
      }
    }
    void tick()
    const id = setInterval(() => void tick(), 100)
    return () => {
      cancelled = true
      clearInterval(id)
    }
  }, [surface?.id])

  const badge = surface ? statusBadge(surface.status) : null
  return (
    <div
      onClick={() => {
        termRef.current?.focus()
        onFocus()
      }}
      onContextMenu={(e) => {
        e.preventDefault()
        onContextMenu(e.clientX, e.clientY)
      }}
      style={{
        flex: 1,
        display: 'flex',
        flexDirection: 'column',
        minWidth: 0,
        minHeight: 0,
        border: focused ? '2px solid #2f81f7' : '2px solid #333',
        background: '#111',
      }}
    >
      <div
        style={{
          display: 'flex',
          gap: 8,
          alignItems: 'center',
          padding: '4px 8px',
          background: '#1a1a1a',
          color: '#ddd',
          fontSize: 12,
        }}
      >
        <strong>{pane.id}</strong>
        {surface && (
          <>
            <span>{surface.id}</span>
            <span
              style={{
                background: badge?.background,
                color: '#fff',
                borderRadius: 8,
                padding: '0 6px',
              }}
            >
              {badge?.label}
            </span>
            <span style={{ color: '#aaa', overflow: 'hidden', textOverflow: 'ellipsis' }}>
              {surface.last_log}
            </span>
            <button
              title="Close pane"
              onClick={(e) => {
                e.stopPropagation()
                onClose()
              }}
              style={{
                marginLeft: 'auto',
                background: 'transparent',
                color: '#aaa',
                border: 'none',
                cursor: 'pointer',
                fontSize: 14,
                padding: '0 2px',
              }}
            >
              ×
            </button>
          </>
        )}
      </div>
      {captureError && (
        <div style={{ background: '#3a1111', color: '#f85149', fontSize: 12, padding: '4px 8px' }}>
          출력 오류: {captureError}
        </div>
      )}
      <div ref={containerRef} style={{ flex: 1, minHeight: 0 }} />
      {surface && surface.inbox.length > 0 && (
        <details style={{ background: '#1a1a1a', color: '#ddd', fontSize: 12, padding: '4px 8px' }}>
          <summary>inbox ({surface.inbox.length})</summary>
          <ul style={{ margin: '4px 0', paddingLeft: 16 }}>
            {surface.inbox.slice(-5).map((m, i) => (
              <li key={i}>
                {m.from ? `${m.from}: ` : ''}
                {m.text}
              </li>
            ))}
          </ul>
        </details>
      )}
    </div>
  )
}

/** 분할 트리의 한 노드를 그린다. 잎은 터미널 pane, 분할은 방향대로 나눈 flex다. */
function LayoutView({
  node,
  focusedPane,
  onFocus,
  onClose,
  onContextMenu,
}: {
  node: LayoutNode
  focusedPane: string | null
  onFocus: (paneId: string) => void
  onClose: (paneId: string) => void
  onContextMenu: (paneId: string, x: number, y: number) => void
}) {
  if (node.kind === 'pane') {
    const pane = node.pane
    return (
      <PaneView
        pane={pane}
        focused={pane.id === focusedPane}
        onFocus={() => onFocus(pane.id)}
        onClose={() => onClose(pane.id)}
        onContextMenu={(x, y) => onContextMenu(pane.id, x, y)}
      />
    )
  }
  return (
    <div
      style={{
        flex: 1,
        display: 'flex',
        flexDirection: node.direction === 'down' ? 'column' : 'row',
        gap: 4,
        minWidth: 0,
        minHeight: 0,
      }}
    >
      <LayoutView
        node={node.first}
        focusedPane={focusedPane}
        onFocus={onFocus}
        onClose={onClose}
        onContextMenu={onContextMenu}
      />
      <LayoutView
        node={node.second}
        focusedPane={focusedPane}
        onFocus={onFocus}
        onClose={onClose}
        onContextMenu={onContextMenu}
      />
    </div>
  )
}

export default function App() {
  const panes = useZmuxStore((s) => s.panes)
  const focusedPane = useZmuxStore((s) => s.focusedPane)
  const currentWorkspace = useZmuxStore((s) => s.currentWorkspace)
  const backendError = useZmuxStore((s) => s.backendError)
  const refresh = useZmuxStore((s) => s.refresh)
  const focusPane = useZmuxStore((s) => s.focusPane)
  const newSplit = useZmuxStore((s) => s.newSplit)
  const closePane = useZmuxStore((s) => s.closePane)
  const didInit = useRef(false)
  const [msgTarget, setMsgTarget] = useState('')
  const [msgText, setMsgText] = useState('')
  const [msgError, setMsgError] = useState<string | null>(null)
  const [menu, setMenu] = useState<{ x: number; y: number; paneId: string } | null>(null)

  // 첫 로드: pane 목록만 읽는다. pane 1개로 시작한다.
  // 예전에는 여기서 1개면 자동으로 split right를 해서 항상
  // 2개로 열렸는데, 그게 기본값이 되길 원하지 않아서 뺐다.
  // 분할은 상단의 Split right / Split down 버튼으로 한다.
  useEffect(() => {
    // StrictMode 이중 마운트(dev): setup1에서 interval을 만들고
    // cleanup1이 지우는데, setup2에서 didInit이 이미 true라
    // interval을 안 만들면 pane 목록이 초기 1회만 갱신되고
    // stale해진다 (죽은 pane이 사라지지 않고 그대로 보인다).
    // interval 생성은 가드 밖으로 빼서 마운트마다 새로 만든다.
    // 초기 1회 refresh만 didInit으로 막는다.
    const id = setInterval(() => {
      void refresh().catch((e: unknown) => {
        useZmuxStore.setState({
          backendError: e instanceof Error ? e.message : 'Tauri backend not connected',
        })
      })
    }, 2000)
    if (didInit.current) return () => clearInterval(id)
    didInit.current = true
    void (async () => {
      try {
        await refresh()
      } catch (e) {
        useZmuxStore.setState({
          backendError:
            e instanceof Error ? e.message : 'Tauri backend not connected',
        })
      }
    })()
    return () => clearInterval(id)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const allSurfaces = panes.flatMap((p) => p.surfaces)
  const target = msgTarget || allSurfaces[1]?.id || allSurfaces[0]?.id || ''

  // 우클릭 메뉴 동작: 메뉴가 뜬 pane을 먼저 포커스하고 갈라야
  // 그 pane의 영역 안에서 갈라진다. 분할은 항상 포커스된 pane 기준이다.
  const splitFromMenu = async (dir: 'right' | 'down') => {
    if (!menu) return
    const paneId = menu.paneId
    setMenu(null)
    await focusPane(paneId).catch(() => {})
    await newSplit(dir).catch(() => {})
  }

  const closeFromMenu = async () => {
    if (!menu) return
    const paneId = menu.paneId
    setMenu(null)
    await closePane(paneId).catch(() => {})
  }

  const sendMsg = async () => {
    if (!target || !msgText.trim()) return
    try {
      const res = await call('send_message', { to: target, text: msgText })
      if (!res.ok) throw new Error(res.error ?? 'send_message failed')
      setMsgText('')
      setMsgError(null)
      await refresh()
    } catch (e) {
      setMsgError(e instanceof Error ? e.message : 'send_message failed')
    }
  }

  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100vh', background: '#0a0a0a', color: '#ddd' }}>
      <div style={{ display: 'flex', gap: 8, alignItems: 'center', padding: '6px 10px', background: '#161616' }}>
        <strong>zmux</strong>
        <span style={{ color: '#888', fontSize: 12 }}>{currentWorkspace ?? ''}</span>
        <button onClick={() => void newSplit('right')}>Split right</button>
        <button onClick={() => void newSplit('down')}>Split down</button>
        {backendError && (
          <span style={{ color: '#f85149', fontSize: 12 }}>
            Tauri backend not connected — run with `pnpm tauri dev`. ({backendError})
          </span>
        )}
      </div>
      <div style={{ display: 'flex', flex: 1, gap: 4, padding: 4, minHeight: 0 }}>
        {panes.length === 0 ? (
          <div style={{ padding: 16, color: '#888' }}>
            {backendError ? 'No panes — backend not connected.' : 'No panes yet.'}
            {!backendError && (
              <div style={{ marginTop: 8 }}>
                <button onClick={() => void newSplit('right')}>New terminal</button>
              </div>
            )}
          </div>
        ) : (
          buildLayout(panes).map((node, i) => (
            <LayoutView
              key={i}
              node={node}
              focusedPane={focusedPane}
              onFocus={(paneId) => void focusPane(paneId).catch(() => {})}
              onClose={(paneId) => void closePane(paneId).catch(() => {})}
              onContextMenu={(paneId, x, y) => setMenu({ x, y, paneId })}
            />
          ))
        )}
      </div>
      <div style={{ display: 'flex', gap: 8, padding: '6px 10px', background: '#161616', alignItems: 'center' }}>
        <span style={{ fontSize: 12 }}>Message to</span>
        <select value={target} onChange={(e) => setMsgTarget(e.target.value)}>
          {allSurfaces.map((s) => (
            <option key={s.id} value={s.id}>
              {s.id}
            </option>
          ))}
        </select>
        <input
          value={msgText}
          onChange={(e) => setMsgText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') void sendMsg()
          }}
          placeholder="이 작업 해줘"
          style={{ flex: 1, background: '#222', color: '#ddd', border: '1px solid #444', padding: 4 }}
        />
        <button onClick={() => void sendMsg()}>Send</button>
        {msgError && <span style={{ color: '#f85149', fontSize: 12 }}>{msgError}</span>}
      </div>
      {menu && (
        <>
          <div
            style={{ position: 'fixed', inset: 0, zIndex: 40 }}
            onClick={() => setMenu(null)}
            onContextMenu={(e) => {
              e.preventDefault()
              setMenu(null)
            }}
          />
          <div
            style={{
              position: 'fixed',
              left: Math.min(menu.x, window.innerWidth - 170),
              top: Math.min(menu.y, window.innerHeight - 140),
              zIndex: 50,
              background: '#222',
              border: '1px solid #444',
              borderRadius: 6,
              padding: 4,
              display: 'flex',
              flexDirection: 'column',
              minWidth: 150,
            }}
          >
            <button onClick={() => void splitFromMenu('right')}>Split right</button>
            <button onClick={() => void splitFromMenu('down')}>Split down</button>
            <button onClick={() => void closeFromMenu()}>Close pane</button>
          </div>
        </>
      )}
    </div>
  )
}
