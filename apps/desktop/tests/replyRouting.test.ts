// 질의 응답 라우팅 시험. 실제 xterm.js로 출력을 해석해, 응답이 질의가 들어 있던 출력의 surface로 가는지 확인한다.
// 실행: node --test apps/desktop/tests/replyRouting.test.ts (Node 22.18 이상, 타입 제거 기본 지원)
import { test } from 'node:test'
import assert from 'node:assert/strict'
import xterm from '@xterm/xterm'
import { attachReplyRouting } from '../src/replyRouting.ts'

type Sent = Array<[kind: string, surface: string, data: string]>

/** DOM 없이 xterm을 만들고 App과 같은 방식으로 라우팅을 붙인다. */
function setup() {
  const term = new xterm.Terminal({ cols: 80, rows: 24 })
  const sent: Sent = []
  // App의 surfaceIdRef: 사용자 입력이 가는 지금 보이는 surface.
  const view = { surface: 'A' }
  const routing = attachReplyRouting(term, {
    input: (data) => sent.push(['input', view.surface, data]),
    reply: (origin, data) => sent.push(['reply', origin, data]),
  })
  const flush = () => new Promise<void>((resolve) => term.write('', resolve))
  return { term, sent, view, routing, flush }
}

test('출력을 해석하기 전에 surface가 바뀌어도 응답은 출력을 쓴 surface로 간다', async () => {
  const t = setup()
  t.routing.write('A', 'prompt\x1b[6n')
  // term.write는 비동기다. 해석 전에 pane이 B로 바뀐다.
  t.view.surface = 'B'
  await t.flush()
  assert.deepEqual(t.sent, [['reply', 'A', '\x1b[1;7R']])
  t.routing.dispose()
  t.term.dispose()
})

test('연달아 쓴 두 surface의 출력은 각자의 응답을 자기 surface로 보낸다', async () => {
  const t = setup()
  t.routing.write('A', '\x1b[6n')
  t.view.surface = 'B'
  t.term.clear()
  t.routing.write('B', '\x1b[c')
  await t.flush()
  assert.equal(t.sent.length, 2)
  assert.deepEqual(t.sent[0], ['reply', 'A', '\x1b[1;1R'])
  assert.equal(t.sent[1][0], 'reply')
  assert.equal(t.sent[1][1], 'B')
  assert.match(t.sent[1][2], /^\x1b\[\?[\d;]+c$/)
  t.routing.dispose()
  t.term.dispose()
})

test('사용자 입력은 응답으로 표시되지 않고 지금 보이는 surface로 간다', async () => {
  const t = setup()
  t.routing.write('A', '\x1b[6n')
  await t.flush()
  t.view.surface = 'B'
  t.term.input('x')
  assert.deepEqual(t.sent, [
    ['reply', 'A', '\x1b[1;1R'],
    ['input', 'B', 'x'],
  ])
  t.routing.dispose()
  t.term.dispose()
})

test('질의가 없는 출력은 아무것도 보내지 않는다', async () => {
  const t = setup()
  t.routing.write('A', 'hello\r\n\x1b[31mred\x1b[0m')
  t.routing.write('A', '')
  await t.flush()
  assert.deepEqual(t.sent, [])
  t.routing.dispose()
  t.term.dispose()
})

test('쓰기가 예외로 실패하면 그 출처를 줄에서 빼서 뒤 쓰기의 응답이 제 surface로 간다', async () => {
  const t = setup()
  const write = t.term.write.bind(t.term)
  // xterm이 쓰기를 버리는 경우(버퍼 초과)를 흉내 낸다.
  t.term.write = () => {
    throw new Error('write data discarded')
  }
  assert.throws(() => t.routing.write('A', 'lost\x1b[6n'), /discarded/)
  t.term.write = write
  t.view.surface = 'B'
  t.routing.write('B', '\x1b[6n')
  await t.flush()
  assert.deepEqual(t.sent, [['reply', 'B', '\x1b[1;1R']])
  t.routing.dispose()
  t.term.dispose()
})
