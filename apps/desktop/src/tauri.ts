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

/**
 * `call`과 같지만 `ok: false` 응답도 실패로 본다. 서버 에러 문구로
 * reject한다. 결과를 꼭 확인해야 하는 호출(입력 전송 등)에 쓴다.
 */
export async function callChecked(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<TauriResponse> {
  const res = await call(cmd, args)
  if (!res.ok) throw new Error(res.error ?? `${cmd} failed`)
  return res
}
