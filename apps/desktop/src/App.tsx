import { useEffect, useRef, useState } from 'react'
import { Terminal } from '@xterm/xterm'
import '@xterm/xterm/css/xterm.css'
import { call, callChecked } from './tauri'
import { useZmuxStore, type PaneInfo } from './store'
import { buildLayout, type LayoutNode } from './layout'
import { attachHangulIme } from './hangulIme'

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
 * 0x03 — the PTY line discipline handles them). 터미널 질의 응답은
 * `send_reply`로 따로 보낸다 (질의한 프로그램이 아직 전경일 때만
 * 서버가 쓴다). 한글
 * IME는 확정된 음절만 보낸다 (hangulIme.ts).
 * Output: 증분 `capture_raw`를 100ms 간격으로 폴링해 새로 생긴
 * 출력만 `term.write()`로 그린다. 이스케이프를 xterm.js가 직접
 * 해석해야 claude 같은 풀스크린 TUI가 동작한다.
 * Focus: xterm.js는 자기 textarea가 포커스돼야 키 입력을 받는다.
 * 그래서 포커스된 pane은 마운트·포커스 변경·클릭 때마다
 * `term.focus()`를 부른다. 이걸 안 하면 실행 직후에는
 * 타이핑이 안 된다 (클릭해야만 입력이 됐었다).
 */
const encoder = new TextEncoder()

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
  const [captureError, setCaptureError] = useState<string | null>(null)
  const [inputError, setInputError] = useState<string | null>(null)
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
    // PTY로 보내는 입력과 질의 응답을 한 줄로 세워 차례대로 보낸다.
    // invoke를 겹쳐 부르면 도착 순서가 보장되지 않는다. 대상 surface는
    // 입력이 생긴 순간에 정한다: 보내기를 기다리는 동안 pane의 surface가
    // 바뀌어도 이전 입력은 원래 surface로 간다. 보내는 중에 쌓인 같은
    // 종류·같은 surface의 입력은 하나로 합친다. 전송이 실패하면(예외나
    // `ok: false`) pane에 오류를 보이고 콘솔에 남긴 뒤 다음 항목을 계속
    // 보낸다.
    type Outgoing = { cmd: 'send_surface' | 'send_reply'; surface: string; text: string }
    const queue: Outgoing[] = []
    let sending = false
    let disposed = false
    const pump = async () => {
      if (sending) return
      sending = true
      while (queue.length > 0 && !disposed) {
        const item = queue.shift()!
        try {
          await callChecked(item.cmd, { surface: item.surface, text: item.text })
          if (!disposed) setInputError(null)
        } catch (e) {
          const message = e instanceof Error ? e.message : String(e)
          console.error(`[zmux] ${item.cmd} to ${item.surface} failed:`, message)
          if (!disposed) setInputError(`${item.surface}: ${message}`)
        }
      }
      sending = false
    }
    const enqueue = (cmd: Outgoing['cmd'], text: string) => {
      if (!text) return
      const surface = surfaceIdRef.current
      if (!surface) {
        console.error('[zmux] input dropped: pane has no surface')
        setInputError('입력을 보낼 surface가 없습니다.')
        return
      }
      const last = queue[queue.length - 1]
      if (last && last.cmd === cmd && last.surface === surface) last.text += text
      else queue.push({ cmd, surface, text })
      void pump()
    }
    const send = (data: string) => enqueue('send_surface', data)

    // 터미널 질의 응답 구분. 출력 속 질의(CPR `ESC[6n`, DA `ESC[c`,
    // DSR, DECRQM, 창 보고, OSC 색 질의, DECRQSS)에 xterm이 답하면
    // onData로 나온다. 사용자 입력과 섞이지 않게 질의를 해석하는
    // 순간에 표시를 해 두고, 그 표시가 있는 onData는 `send_reply`로
    // 보낸다. 서버는 응답을 같은 종류의 미응답 질의와 짝짓고, 그
    // 질의를 읽은 순간의 전경 프로세스 그룹이 지금도 전경일 때만
    // 쓴다. 질의한 프로그램이 끝났거나 작업이 바뀐 뒤의 늦은 응답은
    // 셸 라인 편집기에 `;1R` 같은 쓰레기로 남으므로 버린다. 셸 내장
    // read나 claude 같은 TUI는 계속 전경이므로 응답을 받는다.
    // 질의 해석은 출력 쓰기 태스크 안에서 동기로 끝나므로 표시는
    // 마이크로태스크에서 지운다 (그 사이에 사용자 입력은 없다).
    let replyPending = false
    const markReply = () => {
      replyPending = true
      queueMicrotask(() => {
        replyPending = false
      })
      return false // 기본 처리기(실제 응답)를 이어서 실행한다.
    }
    const replyHooks = [
      term.parser.registerCsiHandler({ final: 'c' }, markReply),
      term.parser.registerCsiHandler({ prefix: '>', final: 'c' }, markReply),
      term.parser.registerCsiHandler({ final: 'n' }, markReply),
      term.parser.registerCsiHandler({ prefix: '?', final: 'n' }, markReply),
      term.parser.registerCsiHandler({ intermediates: '$', final: 'p' }, markReply),
      term.parser.registerCsiHandler({ prefix: '?', intermediates: '$', final: 'p' }, markReply),
      term.parser.registerCsiHandler({ final: 't' }, markReply),
      term.parser.registerDcsHandler({ intermediates: '$', final: 'q' }, markReply),
      ...[4, 10, 11, 12].map((ident) => term.parser.registerOscHandler(ident, markReply)),
    ]
    const dataDisp = term.onData((data) => {
      enqueue(replyPending ? 'send_reply' : 'send_surface', data)
    })

    // macOS 한글 IME: 조합 중인 글자는 보류하고 확정된 글자만 한 번
    // 보낸다. 자세한 동작은 hangulIme.ts에 있다. xterm의 229 keydown
    // 처리(textarea 비교로 글자를 보내는 경로)는 여기서 막는다.
    // composition 이벤트 중의 keydown은 xterm이 그대로 처리한다.
    const container = containerRef.current
    const detachIme = attachHangulIme(term, container, send)
    term.attachCustomKeyEventHandler(
      (ev) => !(ev.type === 'keydown' && ev.keyCode === 229 && !ev.isComposing),
    )
    return () => {
      disposed = true
      detachIme()
      for (const hook of replyHooks) hook.dispose()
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
      {inputError && (
        <div style={{ background: '#3a1111', color: '#f85149', fontSize: 12, padding: '4px 8px' }}>
          입력 전송 오류: {inputError}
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
