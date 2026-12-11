// HangulComposer 상태 기계 시험. 맥 WKWebView에서 기록한 실제 한글 IME 이벤트 순서를 재생한다.
// 실행: node --test apps/desktop/tests/hangulIme.test.ts (Node 22.18 이상, 타입 제거 기본 지원)
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { HangulComposer, isComposableHangul } from '../src/hangulIme.ts'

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
  assert.deepEqual(sent, ['가', '\x7f', '각'])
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
