//! 터미널 질의(셸 출력)와 그 응답(xterm.js가 보내는 입력)을 종류별로 짝짓는다.
//!
//! 응답은 질의한 프로세스 그룹이 아직 PTY 전경일 때만 써야 한다.
//! 프런트는 출력을 100ms 간격으로 폴링해서 그리므로 응답이 늦게
//! 온다. 그 사이에 질의한 프로그램이 끝나거나(셸 라인 편집기가
//! 응답을 키 입력으로 읽어 `;1R` 같은 쓰레기가 남는다) 작업이 바뀌면
//! (Ctrl-Z) 응답이 엉뚱한 프로그램으로 간다. 그래서 질의 바이트를
//! PTY에서 읽은 순간의 전경 프로세스 그룹을 기록하고, 응답이 오면
//! 같은 종류의 가장 오래된 질의와 짝지어 그 그룹이 지금도 전경인지
//! 비교한다. 짝이 없는 응답(이미 답한 질의를 다시 그리며 생긴 응답)은
//! 버린다.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// xterm.js가 답하는 질의 종류. 응답도 같은 종류로 분류한다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QueryKind {
    /// `CSI c` → `CSI ? … c`
    Da1,
    /// `CSI > c` → `CSI > … c`
    Da2,
    /// `CSI 5 n` → `CSI 0 n`
    Status,
    /// `CSI 6 n` → `CSI row ; col R`
    Cpr,
    /// `CSI ? 6 n` → `CSI ? row ; col R`
    DecCpr,
    /// `CSI Ps $ p` → `CSI Ps ; v $ y`
    DecrqmAnsi,
    /// `CSI ? Ps $ p` → `CSI ? Ps ; v $ y`
    DecrqmDec,
    /// `OSC 4/10/11/12 ; … ? …` → `OSC 4/10/11/12 ; rgb:…`
    Color,
    /// `DCS $ q … ST` → `DCS 1 $ r … ST` 또는 `DCS 0 $ r ST`
    Decrqss,
}

/// 한 시퀀스에 모을 최대 바이트. OSC 52(클립보드)처럼 긴 페이로드는
/// 질의가 아니므로 앞부분만 보면 된다.
const MAX_SEQ: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Ground,
    Esc,
    Csi,
    Osc,
    OscEsc,
    Dcs,
    DcsEsc,
}

/// 출력 바이트에서 질의를 찾는 스트리밍 스캐너. 시퀀스가 read 경계에
/// 걸쳐도 이어서 해석한다.
pub struct QueryScanner {
    state: State,
    seq: Vec<u8>,
}

impl Default for QueryScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl QueryScanner {
    pub fn new() -> Self {
        Self {
            state: State::Ground,
            seq: Vec::new(),
        }
    }

    /// 바이트를 넣고, 찾은 질의를 `out`에 순서대로 더한다.
    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<QueryKind>) {
        for &b in bytes {
            match self.state {
                State::Ground => {
                    if b == 0x1b {
                        self.state = State::Esc;
                    }
                }
                State::Esc => {
                    self.seq.clear();
                    self.state = match b {
                        b'[' => State::Csi,
                        b']' => State::Osc,
                        b'P' => State::Dcs,
                        0x1b => State::Esc,
                        _ => State::Ground,
                    };
                }
                State::Csi => match b {
                    0x40..=0x7e => {
                        if let Some(kind) = classify_csi_query(&self.seq, b) {
                            out.push(kind);
                        }
                        self.state = State::Ground;
                    }
                    0x20..=0x3f => self.push(b),
                    0x1b => self.state = State::Esc,
                    0x18 | 0x1a => self.state = State::Ground,
                    // C0 제어 문자는 CSI 안에서도 실행되고 시퀀스는 이어진다.
                    _ => {}
                },
                State::Osc => match b {
                    0x07 => {
                        count_color_queries(&self.seq, out);
                        self.state = State::Ground;
                    }
                    0x1b => self.state = State::OscEsc,
                    0x18 | 0x1a => self.state = State::Ground,
                    _ => self.push(b),
                },
                State::OscEsc => {
                    if b == b'\\' {
                        count_color_queries(&self.seq, out);
                        self.state = State::Ground;
                    } else {
                        // ST가 아니면 OSC는 취소되고 새 ESC 시퀀스다.
                        self.state = State::Esc;
                        self.feed(&[b], out);
                    }
                }
                State::Dcs => match b {
                    0x1b => self.state = State::DcsEsc,
                    0x18 | 0x1a => self.state = State::Ground,
                    _ => self.push(b),
                },
                State::DcsEsc => {
                    if b == b'\\' {
                        if is_decrqss(&self.seq) {
                            out.push(QueryKind::Decrqss);
                        }
                        self.state = State::Ground;
                    } else {
                        self.state = State::Esc;
                        self.feed(&[b], out);
                    }
                }
            }
        }
    }

    fn push(&mut self, b: u8) {
        if self.seq.len() < MAX_SEQ {
            self.seq.push(b);
        }
    }
}

/// CSI 본문을 (접두사, 첫 매개변수, 중간 바이트)로 나눈다.
fn split_csi(body: &[u8]) -> (Option<u8>, u32, Vec<u8>) {
    let mut rest = body;
    let prefix = match rest.first() {
        Some(&p @ (b'<' | b'=' | b'>' | b'?')) => {
            rest = &rest[1..];
            Some(p)
        }
        _ => None,
    };
    let params_end = rest
        .iter()
        .position(|b| !(0x30..=0x3f).contains(b))
        .unwrap_or(rest.len());
    let params = &rest[..params_end];
    let intermediates = rest[params_end..].to_vec();
    let first = params
        .split(|&b| b == b';' || b == b':')
        .next()
        .and_then(|p| std::str::from_utf8(p).ok())
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(0);
    (prefix, first, intermediates)
}

fn classify_csi_query(body: &[u8], fin: u8) -> Option<QueryKind> {
    let (prefix, first, inter) = split_csi(body);
    match (prefix, fin, inter.as_slice()) {
        (None, b'c', []) if first == 0 => Some(QueryKind::Da1),
        (Some(b'>'), b'c', []) if first == 0 => Some(QueryKind::Da2),
        (None, b'n', []) if first == 5 => Some(QueryKind::Status),
        (None, b'n', []) if first == 6 => Some(QueryKind::Cpr),
        (Some(b'?'), b'n', []) if first == 6 => Some(QueryKind::DecCpr),
        (None, b'p', b"$") => Some(QueryKind::DecrqmAnsi),
        (Some(b'?'), b'p', b"$") => Some(QueryKind::DecrqmDec),
        _ => None,
    }
}

/// OSC 4/10/11/12의 `?` 수만큼 색 질의를 더한다. xterm.js는 `?` 하나에
/// 응답 하나를 보낸다 (OSC 10/11/12는 앞의 세 칸까지만 본다).
fn count_color_queries(payload: &[u8], out: &mut Vec<QueryKind>) {
    let Ok(text) = std::str::from_utf8(payload) else {
        return;
    };
    let mut slots = text.split(';');
    let Some(ident) = slots.next().and_then(|s| s.parse::<u32>().ok()) else {
        return;
    };
    let slots: Vec<&str> = slots.collect();
    let count = match ident {
        4 => slots
            .chunks(2)
            .filter(|pair| {
                pair.len() == 2
                    && pair[1] == "?"
                    && pair[0].parse::<u32>().map(|i| i < 256).unwrap_or(false)
            })
            .count(),
        10..=12 => slots
            .iter()
            .take(3 - (ident - 10) as usize)
            .filter(|s| **s == "?")
            .count(),
        _ => 0,
    };
    out.extend(std::iter::repeat_n(QueryKind::Color, count));
}

fn is_decrqss(body: &[u8]) -> bool {
    body.starts_with(b"$q")
}

/// 응답 텍스트를 시퀀스 단위로 나누고 종류를 붙인다. 응답이 아닌
/// 조각은 `None`이다.
pub fn split_replies(text: &str) -> Vec<(Option<QueryKind>, &str)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != 0x1b || i + 1 >= bytes.len() {
            // 다음 ESC까지를 알 수 없는 조각으로 묶는다.
            let end = bytes[i + 1..]
                .iter()
                .position(|&b| b == 0x1b)
                .map(|p| i + 1 + p)
                .unwrap_or(bytes.len());
            out.push((None, &text[i..end]));
            i = end;
            continue;
        }
        let start = i;
        match bytes[i + 1] {
            b'[' => {
                let mut j = i + 2;
                while j < bytes.len() && !(0x40..=0x7e).contains(&bytes[j]) {
                    j += 1;
                }
                let end = (j + 1).min(bytes.len());
                let kind = if j < bytes.len() {
                    classify_csi_reply(&bytes[i + 2..j], bytes[j])
                } else {
                    None
                };
                out.push((kind, &text[start..end]));
                i = end;
            }
            b']' | b'P' => {
                let osc = bytes[i + 1] == b']';
                let mut j = i + 2;
                let mut end = bytes.len();
                while j < bytes.len() {
                    if osc && bytes[j] == 0x07 {
                        end = j + 1;
                        break;
                    }
                    if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                        end = j + 2;
                        break;
                    }
                    j += 1;
                }
                let body = &bytes[i + 2..j.min(bytes.len())];
                let kind = if osc {
                    let ident = body
                        .split(|&b| b == b';')
                        .next()
                        .and_then(|s| std::str::from_utf8(s).ok())
                        .and_then(|s| s.parse::<u32>().ok());
                    matches!(ident, Some(4 | 10 | 11 | 12)).then_some(QueryKind::Color)
                } else {
                    (body.len() >= 3 && &body[1..3] == b"$r").then_some(QueryKind::Decrqss)
                };
                out.push((kind, &text[start..end]));
                i = end;
            }
            _ => {
                let ch_len = text[i + 1..].chars().next().map_or(0, char::len_utf8);
                let end = i + 1 + ch_len;
                out.push((None, &text[start..end]));
                i = end;
            }
        }
    }
    out
}

fn classify_csi_reply(body: &[u8], fin: u8) -> Option<QueryKind> {
    let (prefix, _first, inter) = split_csi(body);
    match (prefix, fin, inter.as_slice()) {
        (Some(b'?'), b'c', []) => Some(QueryKind::Da1),
        (Some(b'>'), b'c', []) => Some(QueryKind::Da2),
        (None, b'n', []) => Some(QueryKind::Status),
        (None, b'R', []) => Some(QueryKind::Cpr),
        (Some(b'?'), b'R', []) => Some(QueryKind::DecCpr),
        (None, b'y', b"$") => Some(QueryKind::DecrqmAnsi),
        (Some(b'?'), b'y', b"$") => Some(QueryKind::DecrqmDec),
        _ => None,
    }
}

/// 답을 기다리는 질의 하나: 종류, 질의를 읽은 순간의 전경 프로세스
/// 그룹, 읽은 시각.
#[derive(Clone, Copy, Debug)]
struct Pending {
    kind: QueryKind,
    pgid: Option<i32>,
    at: Instant,
}

/// 답을 기다리는 질의 목록. 오래된 질의는 버린다 (프런트가 없어서
/// 아무도 답하지 않는 경우 등).
#[derive(Debug, Default)]
pub struct PendingQueries {
    items: VecDeque<Pending>,
}

/// 이보다 오래 답이 없는 질의는 버린다.
pub const QUERY_TTL: Duration = Duration::from_secs(10);
const MAX_PENDING: usize = 256;

impl PendingQueries {
    pub fn record(&mut self, kind: QueryKind, pgid: Option<i32>, now: Instant) {
        self.prune(now);
        if self.items.len() >= MAX_PENDING {
            self.items.pop_front();
        }
        self.items.push_back(Pending {
            kind,
            pgid,
            at: now,
        });
    }

    /// 같은 종류의 가장 오래된 질의를 꺼내 그 전경 그룹을 돌려준다.
    /// 짝이 없으면 `None`이다. 바깥 `Option`은 짝 유무, 안쪽은 그룹을
    /// 알 수 있었는지다.
    pub fn take(&mut self, kind: QueryKind, now: Instant) -> Option<Option<i32>> {
        self.prune(now);
        let idx = self.items.iter().position(|p| p.kind == kind)?;
        self.items.remove(idx).map(|p| p.pgid)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn prune(&mut self, now: Instant) {
        while let Some(front) = self.items.front() {
            if now.duration_since(front.at) > QUERY_TTL {
                self.items.pop_front();
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(chunks: &[&[u8]]) -> Vec<QueryKind> {
        let mut s = QueryScanner::new();
        let mut out = Vec::new();
        for c in chunks {
            s.feed(c, &mut out);
        }
        out
    }

    #[test]
    fn scanner_finds_queries_xterm_answers() {
        use QueryKind::*;
        assert_eq!(scan(&[b"\x1b[c\x1b[0c\x1b[1c"]), vec![Da1, Da1]);
        assert_eq!(scan(&[b"\x1b[>c\x1b[>0c"]), vec![Da2, Da2]);
        assert_eq!(
            scan(&[b"\x1b[5n\x1b[6n\x1b[?6n\x1b[?15n"]),
            vec![Status, Cpr, DecCpr]
        );
        assert_eq!(
            scan(&[b"\x1b[4$p\x1b[?2004$p"]),
            vec![DecrqmAnsi, DecrqmDec]
        );
        assert_eq!(scan(&[b"\x1bP$qm\x1b\\"]), vec![Decrqss]);
        assert_eq!(
            scan(&[b"\x1b]11;?\x07\x1b]10;?;?\x1b\\\x1b]4;1;?;2;?\x07\x1b]4;1;#ff0000\x07"]),
            vec![Color, Color, Color, Color, Color]
        );
        // 질의가 아닌 시퀀스는 무시한다.
        assert_eq!(
            scan(&[b"\x1b[31mred\x1b[0m\x1b[2J\x1b]0;title\x07\x1b[?1049h"]),
            vec![]
        );
    }

    #[test]
    fn scanner_handles_read_boundaries() {
        assert_eq!(
            scan(&[b"abc\x1b", b"[", b"6", b"n def"]),
            vec![QueryKind::Cpr]
        );
        assert_eq!(
            scan(&[b"\x1b]11;", b"?\x1b", b"\\"]),
            vec![QueryKind::Color]
        );
    }

    #[test]
    fn replies_are_split_and_classified() {
        use QueryKind::*;
        let text = "\x1b[?1;2c\x1b[24;1R\x1b[>0;276;0c\x1b[0n\x1b[?2004;2$y\x1b]11;rgb:0000/0000/0000\x1b\\\x1bP1$r0m\x1b\\";
        let kinds: Vec<_> = split_replies(text).into_iter().map(|(k, _)| k).collect();
        assert_eq!(
            kinds,
            vec![
                Some(Da1),
                Some(Cpr),
                Some(Da2),
                Some(Status),
                Some(DecrqmDec),
                Some(Color),
                Some(Decrqss)
            ]
        );
        let parts: Vec<_> = split_replies("x\x1b[24;1Ry").into_iter().collect();
        assert_eq!(
            parts,
            vec![(None, "x"), (Some(Cpr), "\x1b[24;1R"), (None, "y")]
        );
    }

    #[test]
    fn pending_matches_oldest_of_same_kind_and_expires() {
        let t0 = Instant::now();
        let mut p = PendingQueries::default();
        p.record(QueryKind::Cpr, Some(10), t0);
        p.record(QueryKind::Da1, Some(20), t0);
        p.record(QueryKind::Cpr, Some(30), t0);
        assert_eq!(p.take(QueryKind::Cpr, t0), Some(Some(10)));
        assert_eq!(p.take(QueryKind::Cpr, t0), Some(Some(30)));
        assert_eq!(p.take(QueryKind::Cpr, t0), None);
        let later = t0 + QUERY_TTL + Duration::from_secs(1);
        assert_eq!(p.take(QueryKind::Da1, later), None);
        assert!(p.is_empty());
    }
}
