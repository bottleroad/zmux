import type { PaneInfo } from './store'

/**
 * pane 분할 레이아웃 트리.
 *
 * 예전에는 pane들을 방향과 무관하게 하나의 가로 행에 그려서,
 * Split down을 해도 아래쪽 화면 전체를 차지하는 pane이 생겼다.
 * 올바른 분할은 갈라진 pane의 영역 안에서만 일어난다. 그래서
 * pane 목록(생성 순서)을 이진 트리로 바꾼다: `split_from`이 있는
 * pane은 그 부모 pane의 잎을 갈라서 만든 자식이다.
 */
export type LayoutNode =
  | { kind: 'pane'; pane: PaneInfo }
  | {
      kind: 'split'
      direction: 'right' | 'down'
      first: LayoutNode
      second: LayoutNode
    }

function contains(node: LayoutNode, paneId: string): boolean {
  if (node.kind === 'pane') return node.pane.id === paneId
  return contains(node.first, paneId) || contains(node.second, paneId)
}

/** 잎 `parentId`를 `direction` 방향의 분할로 바꾼다. */
function splitLeaf(
  node: LayoutNode,
  parentId: string,
  direction: 'right' | 'down',
  child: LayoutNode,
): LayoutNode {
  if (node.kind === 'pane') {
    if (node.pane.id === parentId) {
      return { kind: 'split', direction, first: node, second: child }
    }
    return node
  }
  return {
    kind: 'split',
    direction: node.direction,
    first: splitLeaf(node.first, parentId, direction, child),
    second: splitLeaf(node.second, parentId, direction, child),
  }
}

/**
 * pane 목록을 루트 노드들의 배열로 바꾼다. 보통 루트는 하나다.
 * 부모를 못 찾으면(닫힌 pane의 자식 등) 루트로 둬서 평평하게
 * 이어 붙인다 — 트리가 깨져도 화면이 비지는 않는다.
 */
export function buildLayout(panes: PaneInfo[]): LayoutNode[] {
  const roots: LayoutNode[] = []
  for (const pane of panes) {
    const leaf: LayoutNode = { kind: 'pane', pane }
    const parentId = pane.split_from ?? null
    if (parentId === null) {
      roots.push(leaf)
      continue
    }
    let placed = false
    for (let i = 0; i < roots.length; i++) {
      if (contains(roots[i], parentId)) {
        roots[i] = splitLeaf(
          roots[i],
          parentId,
          pane.split_direction ?? 'right',
          leaf,
        )
        placed = true
        break
      }
    }
    if (!placed) roots.push(leaf)
  }
  return roots
}
