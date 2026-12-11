import { useEffect, useRef, useState } from 'react'
import { Terminal } from '@xterm/xterm'
import '@xterm/xterm/css/xterm.css'
import { call } from './tauri'
import { useZmuxStore, type PaneInfo } from './store'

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
 * Output: capture_pane (scrollback) is polled every 600 ms and only
 * the not-yet-rendered suffix is written, so output never duplicates.
 * If the scrollback no longer starts with what was rendered (e.g.
 * the backend restarted), the terminal is cleared and redrawn.
 */
function PaneView({
  pane,
  focused,
  onFocus,
}: {
  pane: PaneInfo
  focused: boolean
  onFocus: () => void
}) {
  const containerRef = useRef<HTMLDivElement>(null)
  const termRef = useRef<Terminal | null>(null)
  const renderedRef = useRef('')
  const surfaceIdRef = useRef<string | null>(null)
  const surface = pane.surfaces.find((s) => s.id === pane.focused_surface) ?? pane.surfaces[0]
  surfaceIdRef.current = surface ? surface.id : null

  useEffect(() => {
    if (!containerRef.current) return
    const term = new Terminal({ cursorBlink: true, fontSize: 13 })
    term.open(containerRef.current)
    termRef.current = term
    renderedRef.current = ''
    const dataDisp = term.onData((data) => {
      const sid = surfaceIdRef.current
      if (!sid) return
      void call('send_surface', { surface: sid, text: data }).catch(() => {
        // Backend down: input is dropped, the banner explains why.
      })
    })
    return () => {
      dataDisp.dispose()
      term.dispose()
      termRef.current = null
    }
    // Recreate only when the pane itself changes, not when its
    // surfaces update — recreating would lose the scrollback view.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pane.id])

  useEffect(() => {
    if (!surface) return
    const sid = surface.id
    const tick = async () => {
      try {
        const res = await call('capture_pane', { surface: sid, scrollback: true })
        if (!res.ok) return
        const output = (res.data as { output?: string } | undefined)?.output ?? ''
        const term = termRef.current
        if (!term) return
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
      } catch {
        // Backend down: keep the last frame.
      }
    }
    void tick()
    const id = setInterval(() => void tick(), 600)
    return () => clearInterval(id)
  }, [surface?.id])

  const badge = surface ? statusBadge(surface.status) : null
  return (
    <div
      onClick={onFocus}
      style={{
        flex: 1,
        display: 'flex',
        flexDirection: 'column',
        minWidth: 0,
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
          </>
        )}
      </div>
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

export default function App() {
  const panes = useZmuxStore((s) => s.panes)
  const focusedPane = useZmuxStore((s) => s.focusedPane)
  const currentWorkspace = useZmuxStore((s) => s.currentWorkspace)
  const backendError = useZmuxStore((s) => s.backendError)
  const refresh = useZmuxStore((s) => s.refresh)
  const focusPane = useZmuxStore((s) => s.focusPane)
  const newSplit = useZmuxStore((s) => s.newSplit)
  const didInit = useRef(false)
  const [msgTarget, setMsgTarget] = useState('')
  const [msgText, setMsgText] = useState('')
  const [msgError, setMsgError] = useState<string | null>(null)

  // First load: read panes; if there is only one, split once so the
  // MVP always opens with the 2-pane layout from the spec.
  useEffect(() => {
    if (didInit.current) return
    didInit.current = true
    void (async () => {
      try {
        await refresh()
        if (useZmuxStore.getState().panes.length === 1) {
          await newSplit('right')
        }
      } catch (e) {
        useZmuxStore.setState({
          backendError:
            e instanceof Error ? e.message : 'Tauri backend not connected',
        })
      }
    })()
    const id = setInterval(() => {
      void refresh().catch((e: unknown) => {
        useZmuxStore.setState({
          backendError: e instanceof Error ? e.message : 'Tauri backend not connected',
        })
      })
    }, 2000)
    return () => clearInterval(id)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const allSurfaces = panes.flatMap((p) => p.surfaces)
  const target = msgTarget || allSurfaces[1]?.id || allSurfaces[0]?.id || ''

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
        {panes.length === 0 && (
          <div style={{ padding: 16, color: '#888' }}>
            {backendError ? 'No panes — backend not connected.' : 'Loading panes…'}
          </div>
        )}
        {panes.map((pane) => (
          <PaneView
            key={pane.id}
            pane={pane}
            focused={pane.id === focusedPane}
            onFocus={() => void focusPane(pane.id).catch(() => {})}
          />
        ))}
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
    </div>
  )
}
