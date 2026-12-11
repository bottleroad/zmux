// 터미널 출력과 질의 응답을 묶어, xterm이 만든 응답을 그 질의가 들어 있던 출력의 surface로 보낸다.
//
// 출력 속 질의(CPR `ESC[6n`, DA `ESC[c`, DSR, DECRQM, 창 보고, OSC 색
// 질의, DECRQSS)에 xterm이 답하면 onData로 나온다. 사용자 입력과 섞이지
// 않게 질의를 해석하는 순간에 표시를 해 두고, 그 표시가 있는 onData는
// 응답으로 따로 보낸다.
//
// `term.write`는 비동기다: 받은 출력은 나중 태스크에서 해석된다. 그
// 사이에 pane의 surface가 바뀔 수 있다. 그래서 응답의 대상은 "지금 보이는
// surface"가 아니라 "질의가 들어 있던 출력을 쓴 surface"다. 쓰기마다
// 출처 surface를 차례대로 줄 세우고, xterm이 그 쓰기를 다 해석하면
// (쓰기 콜백) 줄에서 뺀다. 해석 중인 쓰기는 항상 줄의 맨 앞이다.

import type { IDisposable, Terminal } from '@xterm/xterm'

/** xterm.js Terminal에서 이 모듈이 쓰는 부분. */
export type RoutedTerminal = Pick<Terminal, 'write' | 'onData' | 'parser'>

export interface ReplyRoutingHandlers {
  /** 사용자 입력(키, 붙여넣기). 대상 surface는 호출자가 정한다. */
  input(data: string): void
  /** 질의 응답. `origin`은 질의가 들어 있던 출력을 쓴 surface다. */
  reply(origin: string, data: string): void
}

export interface ReplyRouting {
  /** `origin` surface의 출력을 터미널에 쓴다. */
  write(origin: string, data: string): void
  dispose(): void
}

export function attachReplyRouting(
  term: RoutedTerminal,
  handlers: ReplyRoutingHandlers,
): ReplyRouting {
  // 아직 해석이 끝나지 않은 쓰기의 출처 surface. 쓴 순서대로다.
  // 항목은 쓰기마다 새 객체라서 실패한 쓰기의 항목만 골라 뺄 수 있다.
  const writing: Array<{ origin: string }> = []
  // 지금 해석 중인 질의의 출처. 질의 처리기가 정하고, 응답 onData가
  // 쓴다. 질의 해석과 응답 onData는 같은 쓰기 태스크 안에서 동기로
  // 일어나므로 마이크로태스크에서 지운다 (그 사이에 사용자 입력은 없다).
  let replyOrigin: string | null = null
  let replyPending = false
  const markReply = () => {
    replyPending = true
    replyOrigin = writing[0]?.origin ?? null
    queueMicrotask(() => {
      replyPending = false
      replyOrigin = null
    })
    return false // 기본 처리기(실제 응답)를 이어서 실행한다.
  }
  const hooks: IDisposable[] = [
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
    if (!replyPending) {
      handlers.input(data)
      return
    }
    if (replyOrigin === null) {
      // 쓰기 밖에서 질의가 해석될 수는 없다. 대상을 모르는 응답은
      // 어느 surface에도 보내지 않는다.
      console.error('[zmux] reply dropped: no output origin')
      return
    }
    handlers.reply(replyOrigin, data)
  })
  return {
    write(origin, data) {
      if (!data) return
      const entry = { origin }
      writing.push(entry)
      try {
        term.write(data, () => {
          writing.shift()
        })
      } catch (e) {
        // xterm이 쓰기를 받지 않았다(예: 버퍼 초과로 버림). 이 쓰기의
        // 콜백은 오지 않으므로 항목을 빼지 않으면 뒤 쓰기의 응답이 이
        // 출처로 간다.
        const i = writing.indexOf(entry)
        if (i >= 0) writing.splice(i, 1)
        throw e
      }
    },
    dispose() {
      for (const hook of hooks) hook.dispose()
      dataDisp.dispose()
      writing.length = 0
    },
  }
}
