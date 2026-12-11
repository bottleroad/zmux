// macOS WKWebView 한글 IME 입력에서 조합이 끝난 글자만 PTY로 보내는 상태 기계와 DOM 연결.
//
// 배경 (맥 `pnpm tauri dev`에서 이벤트를 기록해 확인했다):
// - WKWebView의 macOS 2벌식 한글 IME는 composition 이벤트를 내지 않는다.
// - 음절의 첫 자모는 `insertText`로 온다. 같은 음절의 갱신(ㅎ→하→한)은
//   `insertReplacementText`로 온다. beforeinput 때 textarea 선택 영역이
//   바뀔 글자를 가리킨다.
// - 음절이 끝나면 IME가 같은 글자로 한 번 더 바꾼다("한"→"한"). 그 뒤에
//   다음 음절의 `insertText`나 IME가 처리하지 않는 키(Enter, 공백, 숫자,
//   Backspace 등, keyCode가 229가 아닌 keydown)가 온다. 이 keydown은
//   input과 다른 태스크로 온다. 그래서 확정은 뒤따르는 이벤트(다음
//   insertText, IME 밖의 keydown, 붙여넣기, blur)로 판단하고, 그런
//   이벤트가 50ms 안에 없으면 "같은 글자로 바꿈" 신호로 확정한다
//   (한/영 전환처럼 키가 앱에 오지 않는 경우).
// - IME가 처리한 키의 keydown(229)은 input 이벤트보다 늦게 온다.
// - 조합 중 Backspace는 IME가 처리한다("하"→"ㅎ"). 자모 하나만 남은
//   상태에서 Backspace를 누르면 IME가 그 자모를 확정하고 Backspace
//   keydown(8)을 앱에 넘긴다.
//
// 그래서 IME가 아직 바꿀 수 있는 글자(조합 중인 음절)는 PTY로 보내지
// 않고 보류한다. 다음 음절이 시작되거나, IME 밖의 키가 오거나, 포커스가
// 빠지면 확정된 것으로 보고 한 번만 보낸다. vim 일반 모드나 claude
// 단축키처럼 키 하나를 바로 명령으로 쓰는 TUI에 자모가 먼저 들어가지
// 않는다. 보류 중인 글자는 커서 위치에 미리보기로 그린다.

/** IME가 나중에 바꿀 수 있는 한글(자모, 음절)이면 true다. */
export function isComposableHangul(text: string): boolean {
  const last = [...text].pop()
  if (!last) return false
  const cp = last.codePointAt(0) ?? 0
  return (
    (cp >= 0x1100 && cp <= 0x11ff) || // 한글 자모
    (cp >= 0x3130 && cp <= 0x318f) || // 호환용 자모 (ㄱ, ㅏ)
    (cp >= 0xac00 && cp <= 0xd7a3) // 완성형 음절
  )
}

function codePoints(text: string): number {
  return [...text].length
}

/**
 * 보류 중인 조합 글자를 관리하는 순수 상태 기계. DOM을 모른다.
 * `emit`은 PTY로 보낼 바이트와 그 바이트의 대상, `preview`는 화면에
 * 미리 보여줄 글자다. `target`은 지금 입력이 가는 곳(surface)을 알려
 * 준다. 보류 글자의 대상은 조합이 시작된 순간에 정하고 확정 때까지
 * 바꾸지 않는다: 조합 중에 대상이 바뀌어도 그 글자는 원래 대상으로 간다.
 */
export class HangulComposer<T = undefined> {
  private pending = ''
  private pendingTarget: T | undefined = undefined
  // `release()`로 IME 조합이 끝나기 전에 확정해 보낸 글자. IME는 이
  // 글자를 계속 바꿀 수 있다(이미 출발한 ㅎ→하 이벤트 등). 그 바꿈은
  // 새 대상에 적용하지 않고 버린다. 다음 조합이나 IME 밖의 키가 오면 비운다.
  private released = ''
  private readonly emit: (text: string, target: T) => void
  private readonly preview: (text: string) => void
  private readonly target: () => T

  // 매개변수 속성(constructor(private x))은 쓰지 않는다. Node의 타입
  // 제거 실행(시험)이 지원하지 않는다.
  constructor(
    emit: (text: string, target: T) => void,
    preview: (text: string) => void = () => {},
    target: () => T = () => undefined as T,
  ) {
    this.emit = emit
    this.preview = preview
    this.target = target
  }

  /** 아직 보내지 않은 조합 글자. */
  get composing(): string {
    return this.pending
  }

  /** IME `insertText`: 앞 글자는 확정이다. 새 글자는 한글이면 보류한다. */
  insert(data: string): void {
    this.commit()
    if (!data) return
    if (isComposableHangul(data)) {
      this.pending = data
      this.pendingTarget = this.target()
      this.preview(this.pending)
    } else {
      this.emit(data, this.target())
    }
  }

  /**
   * IME `insertReplacementText`: textarea의 `removed`를 `data`로 바꿨다.
   * 보류 중인 글자가 있으면 그 글자를 고친다. 이미 보낸 글자까지
   * 바꿨으면 그만큼 Backspace(0x7f)를 보낸다. 보류 중인 글자가 없으면
   * 조합 중인 IME 입력이 아니다(자동 고침 등). 보류하지 않고 바로 보낸다.
   */
  replace(removed: string, data: string): void {
    const pending = this.pending
    if (!pending && this.released) {
      const released = this.released
      const r = removed || [...released].slice(-1).join('')
      if (released.endsWith(r)) {
        // `release()`로 보낸 글자를 IME가 계속 조합한다. 이미 보낸 글자도,
        // 새 대상도 건드리지 않는다.
        this.released = released.slice(0, released.length - r.length) + data
        return
      }
      this.released = ''
    }
    if (!pending) {
      if (removed === data) return
      this.emit('\x7f'.repeat(codePoints(removed)) + data, this.target())
      return
    }
    if (pending.endsWith(removed)) {
      this.pending = pending.slice(0, pending.length - removed.length) + data
    } else if (removed.endsWith(pending)) {
      // 이미 보낸 글자는 보류 글자와 같은 대상으로 갔다.
      const sent = removed.slice(0, removed.length - pending.length)
      this.emit('\x7f'.repeat(codePoints(sent)), this.pendingTarget as T)
      this.pending = data
    } else {
      // textarea가 지워지는 등 상태가 어긋났다. 보류 글자를 새 글자로 바꾼다.
      this.pending = data
    }
    this.preview(this.pending)
  }

  /** 보류 중인 글자를 조합이 시작된 대상으로 확정해 보낸다. */
  commit(): void {
    this.released = ''
    if (!this.pending) return
    const text = this.pending
    const target = this.pendingTarget as T
    this.pending = ''
    this.pendingTarget = undefined
    this.preview('')
    this.emit(text, target)
  }

  /**
   * IME 조합이 끝나기 전에 보류 글자를 확정해 보낸다 (대상 surface가
   * 바뀔 때). 그 뒤에 오는 이 조합의 바꿈 이벤트는 무시한다: 새 대상에
   * Backspace나 글자를 보내지 않고, 원래 대상에 이미 보낸 글자도 고치지
   * 않는다. 보류 글자가 없으면 아무것도 바꾸지 않는다: 연속 전환
   * (A→B→C)에서도 앞 전환의 무시 상태를 유지한다.
   */
  release(): void {
    if (!this.pending) return
    const text = this.pending
    this.commit()
    this.released = text
  }

  /**
   * IME 밖의 Backspace. 보류 글자가 있으면 PTY로 보내지 않은 글자를
   * 지우고 true를 반환한다 (호출자는 Backspace를 PTY로 보내지 않는다).
   */
  backspace(): boolean {
    if (!this.pending) {
      this.released = ''
      return false
    }
    const chars = [...this.pending]
    chars.pop()
    this.pending = chars.join('')
    if (!this.pending) this.pendingTarget = undefined
    this.preview(this.pending)
    return true
  }

  /** 보내지 않고 버린다 (터미널 정리 때). */
  discard(): void {
    this.pending = ''
    this.released = ''
    this.pendingTarget = undefined
    this.preview('')
  }
}

/** xterm.js Terminal에서 이 모듈이 쓰는 부분. 테스트에서 흉내 내기 쉽게 좁혔다. */
export interface ImeTerminal {
  readonly textarea: HTMLTextAreaElement | undefined
  readonly element: HTMLElement | undefined
  readonly cols: number
  readonly rows: number
  readonly buffer: {
    readonly active: {
      readonly cursorX: number
      readonly cursorY: number
      readonly baseY: number
      readonly viewportY: number
    }
  }
  onData(listener: (data: string) => void): { dispose(): void }
  onCursorMove(listener: () => void): { dispose(): void }
}

const MODIFIER_KEYCODES = new Set([16, 17, 18, 20, 91, 92, 93, 224])

/**
 * 터미널 컨테이너의 캡처 단계에서 한글 IME 입력을 가로챈다.
 * xterm.js는 IME 텍스트 input을 받지 않는다 (전파를 막는다). xterm이
 * keydown/keypress에서 직접 보낸 키는 그대로 둔다.
 *
 * xterm의 229 keydown 처리(textarea 비교로 글자를 보내는 경로)는
 * 호출자가 `attachCustomKeyEventHandler`로 막아야 한다.
 *
 * `target`은 지금 입력이 가는 곳(surface)이다. 보류 글자는 조합이
 * 시작된 순간의 대상으로 보낸다 (HangulComposer). 대상이 바뀔 때
 * 호출자는 `commit()`을 불러 보류 글자를 먼저 원래 대상으로 확정한다.
 * 그 조합에 대해 늦게 오는 IME 바꿈 이벤트는 무시한다
 * (`HangulComposer.release`).
 */
export interface HangulImeHandle {
  /**
   * 대상이 바뀔 때 부른다. 보류 중인 글자를 조합이 시작된 대상으로 지금
   * 확정해 보내고, 그 조합의 늦은 바꿈 이벤트는 무시한다.
   */
  commit(): void
  /** 모든 처리기를 떼고 보류 글자를 버린다. */
  detach(): void
}

export function attachHangulIme<T = undefined>(
  term: ImeTerminal,
  container: HTMLElement,
  send: (text: string, target: T) => void,
  target: () => T = () => undefined as T,
): HangulImeHandle {
  const textarea = term.textarea
  if (!textarea) return { commit() {}, detach() {} }

  // 조합 중 글자 미리보기. xterm의 composition-view 스타일을 쓴다.
  const view = document.createElement('div')
  view.className = 'composition-view'
  const helpers = term.element?.querySelector('.xterm-helpers') ?? term.element
  helpers?.appendChild(view)
  const showPreview = (text: string) => {
    const buf = term.buffer.active
    const screen = term.element?.querySelector('.xterm-screen')
    if (!text || !screen || buf.viewportY !== buf.baseY) {
      view.classList.remove('active')
      view.textContent = ''
      return
    }
    const rect = screen.getBoundingClientRect()
    const cellW = rect.width / term.cols
    const cellH = rect.height / term.rows
    view.textContent = text
    view.style.left = `${Math.min(buf.cursorX, term.cols - 1) * cellW}px`
    view.style.top = `${buf.cursorY * cellH}px`
    view.style.height = `${cellH}px`
    view.style.lineHeight = `${cellH}px`
    view.classList.add('active')
  }

  const composer = new HangulComposer<T>(send, showPreview, target)
  // 앞 글자의 에코가 늦게 오면 커서가 나중에 움직인다. 미리보기를 따라 옮긴다.
  const cursorDisp = term.onCursorMove(() => {
    if (composer.composing) showPreview(composer.composing)
  })

  // xterm이 keypress에서 글자를 보냈으면 그 keypress의 기본 동작을
  // 막는다. 그러면 브라우저가 textarea에 글자를 넣지 않아 input
  // 이벤트가 생기지 않는다. 그래서 아래 input 처리는 xterm이 보내지
  // 않은 텍스트만 받는다 (같은 글자 비교로 중복을 거르지 않는다).
  let activeKeypress: KeyboardEvent | null = null
  const dataDisp = term.onData(() => {
    activeKeypress?.preventDefault()
  })
  const onKeypress = (e: Event) => {
    if (e.target !== textarea) return
    activeKeypress = e as KeyboardEvent
    setTimeout(() => {
      if (activeKeypress === e) activeKeypress = null
    }, 0)
  }

  // IME가 같은 글자로 바꾸면(`한`→`한`) 음절을 확정했다는 뜻이다.
  // 보통은 확정시킨 키의 keydown이 곧(다른 태스크로, 1ms 안팎) 온다.
  // 그 keydown이 먼저 처리되게 잠깐 기다린다: Backspace면 보내지 않은
  // 자모를 지우고, 다른 키면 그 키보다 먼저 확정 글자를 보낸다. 키가
  // 오지 않으면(한/영 전환, 마우스 클릭처럼 시스템이 키를 가져간 경우)
  // 이 타이머가 확정 글자를 보낸다.
  const COMMIT_SIGNAL_DELAY_MS = 50
  let commitTimer: ReturnType<typeof setTimeout> | null = null
  const cancelCommitTimer = () => {
    if (commitTimer !== null) {
      clearTimeout(commitTimer)
      commitTimer = null
    }
  }
  const scheduleCommit = () => {
    cancelCommitTimer()
    commitTimer = setTimeout(() => {
      commitTimer = null
      composer.commit()
    }, COMMIT_SIGNAL_DELAY_MS)
  }

  let replaced: string | null = null
  const onBeforeInput = (e: Event) => {
    const ev = e as InputEvent
    if (ev.target !== textarea || ev.isComposing) return
    if (ev.inputType === 'insertReplacementText') {
      replaced = textarea.value.slice(textarea.selectionStart, textarea.selectionEnd)
    }
  }

  // composition 이벤트를 쓰는 IME(일본어 등)는 xterm이 처리한다.
  // 조합이 끝난 직후 같은 글자의 insertText가 따로 오면 xterm이 이미
  // 보낸 것이므로 무시한다.
  let compositionData: string | null = null
  const onCompositionStart = () => composer.commit()
  const onCompositionEnd = (e: Event) => {
    compositionData = (e as CompositionEvent).data
    setTimeout(() => {
      compositionData = null
    }, 0)
  }

  const onInput = (e: Event) => {
    const ev = e as InputEvent
    if (ev.target !== textarea || ev.isComposing) return
    if (ev.inputType !== 'insertText' && ev.inputType !== 'insertReplacementText') return
    // xterm의 input 처리(`insertText`를 바로 보내는 경로)를 막는다.
    ev.stopPropagation()
    const data = ev.data ?? ''
    if (ev.inputType === 'insertText') {
      if (compositionData !== null && data === compositionData) return
      cancelCommitTimer()
      composer.insert(data)
      return
    }
    // beforeinput을 못 받았으면 IME가 조합 중 음절 하나를 바꿨다고 본다.
    const removed = replaced ?? [...composer.composing].slice(-1).join('')
    replaced = null
    cancelCommitTimer()
    composer.replace(removed, data)
    if (removed === data && composer.composing) scheduleCommit()
  }

  const onKeydown = (e: Event) => {
    const ev = e as KeyboardEvent
    if (ev.target !== textarea || ev.isComposing || ev.keyCode === 229) return
    if (MODIFIER_KEYCODES.has(ev.keyCode)) return
    cancelCommitTimer()
    if (
      ev.keyCode === 8 &&
      !ev.ctrlKey &&
      !ev.altKey &&
      !ev.metaKey &&
      composer.backspace()
    ) {
      // 아직 보내지 않은 글자를 지웠다. Backspace를 PTY로 보내지 않는다.
      ev.preventDefault()
      ev.stopPropagation()
      return
    }
    // IME 밖의 키(Enter, 공백, 방향키 등)보다 조합 글자를 먼저 보낸다.
    composer.commit()
  }

  const onCommitEvent = () => {
    cancelCommitTimer()
    composer.commit()
  }

  container.addEventListener('keydown', onKeydown, true)
  container.addEventListener('keypress', onKeypress, true)
  container.addEventListener('beforeinput', onBeforeInput, true)
  container.addEventListener('input', onInput, true)
  container.addEventListener('compositionstart', onCompositionStart, true)
  container.addEventListener('compositionend', onCompositionEnd, true)
  container.addEventListener('paste', onCommitEvent, true)
  textarea.addEventListener('blur', onCommitEvent)
  const detach = () => {
    cancelCommitTimer()
    container.removeEventListener('keydown', onKeydown, true)
    container.removeEventListener('keypress', onKeypress, true)
    container.removeEventListener('beforeinput', onBeforeInput, true)
    container.removeEventListener('input', onInput, true)
    container.removeEventListener('compositionstart', onCompositionStart, true)
    container.removeEventListener('compositionend', onCompositionEnd, true)
    container.removeEventListener('paste', onCommitEvent, true)
    textarea.removeEventListener('blur', onCommitEvent)
    dataDisp.dispose()
    cursorDisp.dispose()
    composer.discard()
    view.remove()
  }
  const commitForSwitch = () => {
    cancelCommitTimer()
    composer.release()
  }
  return { commit: commitForSwitch, detach }
}
