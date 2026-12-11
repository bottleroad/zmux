import { invoke } from '@tauri-apps/api/core'

/** The shape every Tauri command in src-tauri returns (zmux-protocol Response). */
export interface TauriResponse {
  ok: boolean
  data?: unknown
  error?: string
}

/**
 * Call a Tauri command. Outside a Tauri window (plain `vite dev` in a
 * browser) this rejects — callers must catch that and show the
 * "backend not connected" state instead of crashing.
 */
export async function call(cmd: string, args?: Record<string, unknown>): Promise<TauriResponse> {
  return invoke<TauriResponse>(cmd, args)
}
