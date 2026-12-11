import { create } from 'zustand'
import { call } from './tauri'

export interface InboxMessage {
  from?: string
  text: string
}

export interface SurfaceInfo {
  id: string
  pane_id: string
  title: string
  status: 'idle' | 'working' | 'done' | 'error'
  last_log: string
  inbox: InboxMessage[]
}

export interface PaneInfo {
  id: string
  workspace_id: string
  surfaces: SurfaceInfo[]
  focused_surface: string | null
  split_direction: 'right' | 'down' | null
  /** 이 pane을 만들 때 갈라진 부모 pane id. 첫 pane은 null. */
  split_from: string | null
}

interface ZmuxStore {
  panes: PaneInfo[]
  focusedPane: string | null
  currentWorkspace: string | null
  /** Set when the Tauri backend cannot be reached (plain browser, no server). */
  backendError: string | null
  /** Re-read panes from the backend. Throws on transport failure. */
  refresh: () => Promise<void>
  focusPane: (paneId: string) => Promise<void>
  newSplit: (direction: 'right' | 'down') => Promise<void>
  closePane: (paneId: string) => Promise<void>
}

function asRecord(v: unknown): Record<string, unknown> {
  return (v ?? {}) as Record<string, unknown>
}

export const useZmuxStore = create<ZmuxStore>()((set, get) => ({
  panes: [],
  focusedPane: null,
  currentWorkspace: null,
  backendError: null,

  refresh: async () => {
    const res = await call('list_panes', {})
    if (!res.ok) throw new Error(res.error ?? 'list_panes failed')
    const data = asRecord(res.data)
    const panes = (data.panes as PaneInfo[] | undefined) ?? []
    // list_panes does not report the focused pane; keep the local
    // focus if that pane still exists, otherwise take the first pane.
    const focused =
      panes.find((p) => p.id === get().focusedPane) ?? panes[0]
    set({
      panes,
      focusedPane: focused ? focused.id : null,
      currentWorkspace: (data.workspace as string | undefined) ?? null,
      backendError: null,
    })
  },

  focusPane: async (paneId: string) => {
    const res = await call('focus_pane', { pane: paneId })
    if (!res.ok) throw new Error(res.error ?? 'focus_pane failed')
    // Focus is explicit-only: the click is the user's request, so
    // updating the local focus here is not focus-stealing.
    set({ focusedPane: paneId })
    await get().refresh()
  },

  newSplit: async (direction: 'right' | 'down') => {
    const res = await call('new_split', { direction })
    if (!res.ok) throw new Error(res.error ?? 'new_split failed')
    await get().refresh()
  },

  closePane: async (paneId: string) => {
    const res = await call('close_pane', { pane: paneId })
    if (!res.ok) throw new Error(res.error ?? 'close_pane failed')
    await get().refresh()
  },
}))
