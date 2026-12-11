// HangulComposer 상태 기계 시험. 맥 WKWebView에서 기록한 실제 한글 IME 이벤트 순서를 재생한다.
// 실행: node --test apps/desktop/tests/hangulIme.test.ts (Node 22.18 이상, 타입 제거 기본 지원)
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { HangulComposer, attachHangulIme, isComposableHangul, type HangulImeHandle } from '../src/hangulIme.ts'

type Step =
  | ['insert', string]
  | ['replace', string, string]
  | ['backspace']
  | ['key'] // IME 밖의 keydown (Enter, 공백, 숫자 등): 확정한다.

/** 이벤트를 재생하고 PTY로 보낸 덩어리 목록과 남은 조합 글자를 반환한다. */
function play(steps: Step[]): { sent: string[]; composing: string } {
  const sent: string[] = []
  const c = new HangulComposer((t) => sent.push(t))
  for (const step of steps) {
    if (step[0] === 'insert') c.insert(step[1])
    else if (step[0] === 'replace') c.replace(step[1], step[2])
    else if (step[0] === 'backspace') {
      if (!c.backspace()) sent.push('\x7f')
    } else c.commit()
  }
  return { sent, composing: c.composing }
}

test('조합 중 자모는 보내지 않고 확정된 음절만 한 번 보낸다', () => {
  // "gksrmf" + Enter: ㅎ→하→한, (한 확정) ㄱ→그→글, (글 확정) Enter.
  const { sent, composing } = play([
    ['insert', 'ㅎ'],
    ['replace', 'ㅎ', '하'],
    ['replace', '하', '한'],
    ['replace', '한', '한'],
    ['insert', 'ㄱ'],
    ['replace', 'ㄱ', '그'],
    ['replace', '그', '글'],
    ['replace', '글', '글'],
    ['key'],
  ])
  assert.deepEqual(sent, ['한', '글'])
  assert.equal(composing, '')
})

test('조합이 끝나기 전에는 아무것도 보내지 않는다 (raw TUI 보호)', () => {
  const { sent, composing } = play([
    ['insert', 'ㅎ'],
    ['replace', 'ㅎ', '하'],
    ['replace', '하', '한'],
  ])
  assert.deepEqual(sent, [])
  assert.equal(composing, '한')
})

test('받침이 다음 음절로 넘어가도 음절마다 한 번씩 보낸다', () => {
  // "gktpdy" (하세요): 핫 + ㅔ → 하 + 세.
  const { sent } = play([
    ['insert', 'ㅎ'],
    ['replace', 'ㅎ', '하'],
    ['replace', '하', '핫'],
    ['replace', '핫', '하'],
    ['insert', '세'],
    ['replace', '세', '셍'],
    ['replace', '셍', '세'],
    ['insert', '요'],
    ['replace', '요', '요'],
    ['key'],
  ])
  assert.deepEqual(sent, ['하', '세', '요'])
})

test('조합 중 Backspace는 IME가 처리하고 남은 자모는 보내지 않고 지운다', () => {
  // "gk" 뒤 Backspace 3번: 하→ㅎ (IME), ㅎ 확정 후 keydown 8 (보내지 않은 ㅎ 삭제),
  // 마지막 Backspace만 PTY로 간다.
  const { sent, composing } = play([
    ['insert', 'ㅎ'],
    ['replace', 'ㅎ', '하'],
    ['replace', '하', 'ㅎ'],
    ['replace', 'ㅎ', 'ㅎ'],
    ['backspace'],
    ['backspace'],
  ])
  assert.deepEqual(sent, ['\x7f'])
  assert.equal(composing, '')
})

test('이미 보낸 글자를 IME가 바꾸면 Backspace로 고친다', () => {
  const sent: string[] = []
  const c = new HangulComposer((t) => sent.push(t))
  c.insert('가')
  c.commit()
  c.replace('가', '각')
  c.commit()
  assert.deepEqual(sent, ['가', '\x7f각'])
})

test('한글이 아닌 insertText는 보류하지 않고 바로 보낸다', () => {
  const { sent, composing } = play([['insert', 'ㅎ'], ['insert', 'å']])
  assert.deepEqual(sent, ['ㅎ', 'å'])
  assert.equal(composing, '')
})

test('isComposableHangul', () => {
  assert.equal(isComposableHangul('ㅎ'), true)
  assert.equal(isComposableHangul('한'), true)
  assert.equal(isComposableHangul('a'), false)
  assert.equal(isComposableHangul(''), false)
})

test('보류 글자가 없을 때 온 대체(자동 고침 등)는 보류하지 않고 바로 보낸다', () => {
  const sent: string[] = []
  const c = new HangulComposer((t) => sent.push(t))
  c.replace('', 'x') // 빈 것을 바꿈 = 삽입
  c.replace('teh', 'the')
  c.replace('a', 'a') // 같은 글자로 바꿈은 아무것도 안 한다
  assert.deepEqual(sent, ['x', '\x7f\x7f\x7fthe'])
  assert.equal(c.composing, '')
})

// ---- DOM 연결 재생 시험 ----
// Node의 EventTarget으로 컨테이너와 textarea를 흉내 낸다. 실제 DOM처럼
// 컨테이너 캡처 리스너(hangulIme)가 먼저 돌고, 전파가 막히지 않았으면
// xterm 흉내 리스너가 키를 PTY로 보낸다.

type Fake = {
  log: string[]
  /** IME가 보낸 글자와 그 대상 surface. */
  routed: Array<[string, string]>
  /** 지금 입력이 가는 surface. 시험이 바꾼다 (surface 전환). */
  surface: string
  ime: HangulImeHandle
  textarea: EventTarget & { value: string; selectionStart: number; selectionEnd: number }
  fire: (type: string, init: Record<string, unknown>) => void
  detach: () => void
  container: EventTarget
  xtermData: (d: string) => void
}

function setup(): Fake {
  ;(globalThis as Record<string, unknown>).document = {
    createElement: () => ({
      className: '',
      textContent: '',
      style: {},
      classList: { add() {}, remove() {} },
      remove() {},
    }),
  }
  const log: string[] = []
  const routed: Array<[string, string]> = []
  const container = new EventTarget()
  const textarea = Object.assign(new EventTarget(), { value: '', selectionStart: 0, selectionEnd: 0 })
  const dataListeners: Array<(d: string) => void> = []
  const term = {
    textarea: textarea as unknown as HTMLTextAreaElement,
    element: undefined,
    cols: 80,
    rows: 24,
    buffer: { active: { cursorX: 0, cursorY: 0, baseY: 0, viewportY: 0 } },
    onData: (l: (d: string) => void) => {
      dataListeners.push(l)
      return { dispose() {} }
    },
    onCursorMove: () => ({ dispose() {} }),
  }
  const handle = attachHangulIme(
    term,
    container as unknown as HTMLElement,
    (t, target: string) => {
      log.push(t)
      routed.push([t, target])
    },
    () => f.surface,
  )
  // xterm 흉내: IME가 처리하지 않은 keydown(229 아님)을 PTY로 보낸다.
  const KEYS: Record<string, string> = {
    Enter: '\r',
    ' ': ' ',
    Escape: '\x1b',
    ArrowLeft: '\x1b[D',
    Tab: '\t',
    Backspace: '\x7f',
    '.': '.',
  }
  container.addEventListener('keydown', (e) => {
    const ev = e as unknown as { keyCode: number; key: string; cancelBubble: boolean }
    if (ev.cancelBubble || ev.keyCode === 229) return
    const data = KEYS[ev.key]
    if (data) {
      for (const l of dataListeners) l(data)
      log.push(`KEY:${data}`)
    }
  })
  const fire = (type: string, init: Record<string, unknown>) => {
    const ev = new Event(type, { cancelable: true })
    Object.defineProperty(ev, 'target', { value: textarea })
    for (const [k, v] of Object.entries(init)) Object.defineProperty(ev, k, { value: v })
    container.dispatchEvent(ev)
  }
  const xtermData = (d: string) => {
    for (const l of dataListeners) l(d)
  }
  const f: Fake = {
    log,
    routed,
    surface: 'A',
    ime: handle,
    textarea: textarea as Fake['textarea'],
    fire,
    detach: handle.detach,
    container,
    xtermData,
  }
  return f
}

/** IME 입력 이벤트 하나를 재생한다. textarea 끝 `replaceLen` 글자를 `data`로 바꾼다. */
function ime(f: Fake, inputType: 'insertText' | 'insertReplacementText', data: string, replaceLen = 0) {
  const ta = f.textarea
  ta.selectionStart = ta.value.length - replaceLen
  ta.selectionEnd = ta.value.length
  f.fire('beforeinput', { inputType, data, isComposing: false })
  ta.value = ta.value.slice(0, ta.selectionStart) + data
  ta.selectionStart = ta.selectionEnd = ta.value.length
  f.fire('input', { inputType, data, isComposing: false })
  f.fire('keydown', { keyCode: 229, key: 'Process', isComposing: false })
}

/** "한" 조합 후 IME가 같은 글자로 바꿔 확정 신호를 낸 상태. */
function composeHan(f: Fake) {
  ime(f, 'insertText', 'ㅎ')
  ime(f, 'insertReplacementText', '하', 1)
  ime(f, 'insertReplacementText', '한', 1)
  const ta = f.textarea
  ta.selectionStart = ta.value.length - 1
  ta.selectionEnd = ta.value.length
  f.fire('beforeinput', { inputType: 'insertReplacementText', data: '한', isComposing: false })
  f.fire('input', { inputType: 'insertReplacementText', data: '한', isComposing: false })
}

const key = (f: Fake, k: string, keyCode: number, extra: Record<string, unknown> = {}) =>
  f.fire('keydown', { key: k, keyCode, isComposing: false, ctrlKey: false, altKey: false, metaKey: false, ...extra })

for (const [name, k, code, expected] of [
  ['Enter', 'Enter', 13, 'KEY:\r'],
  ['Space', ' ', 32, 'KEY: '],
  ['Esc', 'Escape', 27, 'KEY:\x1b'],
  ['방향키', 'ArrowLeft', 37, 'KEY:\x1b[D'],
  ['Tab', 'Tab', 9, 'KEY:\t'],
  ['구두점', '.', 190, 'KEY:.'],
] as const) {
  test(`확정 경로 ${name}: 확정 음절이 그 키보다 먼저 정확히 한 번 간다`, () => {
    const f = setup()
    composeHan(f)
    assert.deepEqual(f.log, [], '조합 중에는 아무것도 보내지 않는다')
    key(f, k, code)
    assert.deepEqual(f.log, ['한', expected])
    f.detach()
  })
}

test('확정 경로 수식키: Shift 단독 keydown은 확정하지 않는다', () => {
  const f = setup()
  ime(f, 'insertText', 'ㄱ')
  key(f, 'Shift', 16, { shiftKey: true })
  assert.deepEqual(f.log, [])
  f.detach()
})

test('확정 경로 붙여넣기와 blur: 확정 음절을 한 번 보낸다', () => {
  const f = setup()
  composeHan(f)
  f.fire('paste', {})
  f.fire('paste', {})
  assert.deepEqual(f.log, ['한'])
  ime(f, 'insertText', 'ㄱ')
  f.textarea.dispatchEvent(new Event('blur'))
  f.textarea.dispatchEvent(new Event('blur'))
  assert.deepEqual(f.log, ['한', 'ㄱ'])
  f.detach()
})

test('확정 경로 한/영 전환: 키가 오지 않으면 확정 신호 뒤 한 번 간다', async () => {
  const f = setup()
  composeHan(f)
  assert.deepEqual(f.log, [])
  await new Promise((r) => setTimeout(r, 80))
  assert.deepEqual(f.log, ['한'])
  key(f, 'Enter', 13)
  assert.deepEqual(f.log, ['한', 'KEY:\r'])
  f.detach()
})

test('자모 하나에서 Backspace: IME 확정 신호 뒤 keydown 8이 오면 자모만 지우고 아무것도 보내지 않는다', async () => {
  const f = setup()
  ime(f, 'insertText', 'ㅎ')
  const ta = f.textarea
  ta.selectionStart = 0
  ta.selectionEnd = 1
  f.fire('beforeinput', { inputType: 'insertReplacementText', data: 'ㅎ', isComposing: false })
  f.fire('input', { inputType: 'insertReplacementText', data: 'ㅎ', isComposing: false })
  key(f, 'Backspace', 8)
  await new Promise((r) => setTimeout(r, 80))
  assert.deepEqual(f.log, [])
  key(f, 'Backspace', 8)
  assert.deepEqual(f.log, ['KEY:\x7f'])
  f.detach()
})

test('xterm이 keypress에서 보낸 키는 keypress 기본 동작을 막아 input 이벤트가 생기지 않게 한다', () => {
  const f = setup()
  // xterm 흉내: 'a' keypress에서 onData로 보낸다. 'b'는 보내지 않는다.
  f.container.addEventListener('keypress', (e) => {
    if ((e as unknown as { key: string }).key === 'a') f.xtermData('a')
  })
  const press = (k: string) => {
    const ev = new Event('keypress', { cancelable: true })
    Object.defineProperty(ev, 'target', { value: f.textarea })
    Object.defineProperty(ev, 'key', { value: k })
    f.container.dispatchEvent(ev)
    return ev.defaultPrevented
  }
  assert.equal(press('a'), true)
  assert.equal(press('b'), false)
  f.detach()
})

// ---- surface 전환 경합 ----
// 조합 중에 pane의 surface가 바뀌어도 보류 글자는 조합이 시작된 surface로 간다.

test('보류 글자의 대상은 조합이 시작된 순간에 정해지고 확정 때까지 바뀌지 않는다', () => {
  const sent: Array<[string, string]> = []
  let current = 'A'
  const c = new HangulComposer<string>((t, target) => sent.push([t, target]), () => {}, () => current)
  c.insert('ㅎ')
  c.replace('ㅎ', '하')
  current = 'B' // 조합 중에 surface 전환
  c.replace('하', '한')
  c.commit()
  c.insert('a') // 전환 뒤의 새 입력은 B로 간다.
  c.insert('ㄱ')
  c.commit()
  assert.deepEqual(sent, [
    ['한', 'A'],
    ['a', 'B'],
    ['ㄱ', 'B'],
  ])
})

test('이미 보낸 글자를 고치는 Backspace는 그 글자를 보낸 surface로 간다', () => {
  const sent: Array<[string, string]> = []
  let current = 'A'
  const c = new HangulComposer<string>((t, target) => sent.push([t, target]), () => {}, () => current)
  c.insert('가')
  c.commit()
  c.insert('나')
  current = 'B'
  c.replace('가나', '간')
  c.commit()
  assert.deepEqual(sent, [
    ['가', 'A'],
    ['\x7f', 'A'],
    ['간', 'A'],
  ])
})

test('전환 경합 DOM: surface 전환 때 commit()이 보류 음절을 원래 surface로 먼저 보낸다', () => {
  const f = setup()
  composeHan(f)
  f.surface = 'B' // App: surfaceIdRef가 바뀐 뒤
  f.ime.commit() // App: surface 전환 effect
  f.ime.commit() // 두 번 불러도 한 번만 간다.
  assert.deepEqual(f.routed, [['한', 'A']])
  ime(f, 'insertText', 'ㄱ')
  key(f, 'Enter', 13)
  assert.deepEqual(f.routed, [
    ['한', 'A'],
    ['ㄱ', 'B'],
  ])
  f.detach()
})

test('전환 경합 DOM: commit 전에 확정 키가 와도 보류 음절은 원래 surface로 간다', async () => {
  const f = setup()
  composeHan(f)
  f.surface = 'B'
  key(f, 'Enter', 13)
  assert.deepEqual(f.routed, [['한', 'A']])
  ime(f, 'insertText', 'ㅎ')
  ime(f, 'insertReplacementText', '하', 1)
  f.surface = 'A'
  // 확정 신호 타이머로 확정돼도 조합이 시작된 B로 간다.
  const ta = f.textarea
  ta.selectionStart = ta.value.length - 1
  ta.selectionEnd = ta.value.length
  f.fire('beforeinput', { inputType: 'insertReplacementText', data: '하', isComposing: false })
  f.fire('input', { inputType: 'insertReplacementText', data: '하', isComposing: false })
  await new Promise((r) => setTimeout(r, 80))
  assert.deepEqual(f.routed, [
    ['한', 'A'],
    ['하', 'B'],
  ])
  f.detach()
})

test('전환 경합 DOM: 전환 때 확정한 조합의 늦은 바꿈(ㅎ→하)은 새 surface에 적용하지 않는다', () => {
  const f = setup()
  ime(f, 'insertText', 'ㅎ')
  f.surface = 'B'
  f.ime.commit() // App: surface 전환 effect. ㅎ은 A로 간다.
  // 전환 전에 출발한 IME 바꿈 이벤트가 늦게 도착한다.
  ime(f, 'insertReplacementText', '하', 1)
  ime(f, 'insertReplacementText', '한', 1)
  assert.deepEqual(f.routed, [['ㅎ', 'A']], 'B에 Backspace나 하가 가면 안 된다')
  // 새 조합은 B로 간다.
  ime(f, 'insertText', 'ㄱ')
  key(f, 'Enter', 13)
  assert.deepEqual(f.routed, [
    ['ㅎ', 'A'],
    ['ㄱ', 'B'],
  ])
  f.detach()
})

test('전환 경합 DOM: beforeinput 없이 온 늦은 바꿈도 무시하고, IME 밖의 키 뒤의 바꿈은 평소대로 처리한다', () => {
  const f = setup()
  ime(f, 'insertText', 'ㅎ')
  f.surface = 'B'
  f.ime.commit()
  // beforeinput을 못 받은 바꿈.
  f.fire('input', { inputType: 'insertReplacementText', data: '하', isComposing: false })
  assert.deepEqual(f.routed, [['ㅎ', 'A']])
  // IME 밖의 키가 오면 그 조합은 끝났다. 뒤의 자동 고침은 B에 바로 간다.
  key(f, 'ArrowLeft', 37)
  const ta = f.textarea
  ta.value = 'teh'
  ime(f, 'insertReplacementText', 'the', 3)
  assert.deepEqual(f.routed, [
    ['ㅎ', 'A'],
    ['\x7f\x7f\x7fthe', 'B'],
  ])
  f.detach()
})

test('전환 경합 DOM: A→B→C 연속 전환 뒤 늦은 바꿈(ㅎ→하)도 C에 적용하지 않는다', () => {
  const f = setup()
  ime(f, 'insertText', 'ㅎ')
  f.surface = 'B'
  f.ime.commit() // A→B: ㅎ은 A로 간다.
  f.surface = 'C'
  f.ime.commit() // B→C: 보류 글자가 없다. 앞 조합의 무시 상태를 지우면 안 된다.
  ime(f, 'insertReplacementText', '하', 1)
  assert.deepEqual(f.routed, [['ㅎ', 'A']], 'C에 Backspace나 하가 가면 안 된다')
  ime(f, 'insertText', 'ㄱ')
  key(f, 'Enter', 13)
  assert.deepEqual(f.routed, [
    ['ㅎ', 'A'],
    ['ㄱ', 'C'],
  ])
  f.detach()
})
