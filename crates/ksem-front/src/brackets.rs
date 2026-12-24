//! 괄호와 낫표의 짝을 스택 하나로 맞추는 훑기(#45, #48).
//!
//! 문장·절 나누기와 괄호 걷기(`lexer`)가 모두 이 훑기를 쓴다. 짝이 맞는 구간 안에서는 문장과 절을 나누지 않고,
//! 걷어 낸 괄호의 내용은 갈래와 위치를 붙여 `parens` 로 넘긴다. 전각 괄호는 `lexer::clean` 이 이미 반각으로 바꾼다.
use crate::karith;
use crate::lexer;
use crate::py::{self, clen, is_space, re, strip, V};
use fancy_regex::Regex;
use std::sync::LazyLock;

/// 짝이 맞는 괄호 하나. `start` 는 여는 글자, `end` 는 닫는 글자 다음의 바이트 위치다.
pub(crate) struct Bracket {
    pub open: char,
    pub start: usize,
    pub end: usize,
    pub depth: usize,
    /// 바로 안쪽 괄호들의 번호(위치 순)
    pub children: Vec<usize>,
}

/// `)` 의 갈래. 목록 번호(`1)`·`가)`)에 붙은 것은 여는 괄호의 짝이 아니다.
#[derive(Clone, Copy, PartialEq)]
enum Close {
    /// 여는 괄호의 짝
    Pair,
    /// 목록 번호: 글머리, 마침표나 쌍점 뒤, `나목2)`
    Mark,
    /// 뒤에 공백이 오는 번호 꼴(`1) 구청장`, `, 2) 군수`). 뒤에 남는 닫는 괄호가 있으면 목록 번호다.
    Spaced,
    /// 뒤에 공백이 오지 않는 번호 꼴(`별표 2)은`). 기본은 닫는 짝이되 뒤에 남는 닫는 괄호가 더 있으면 인라인 번호다.
    Tight,
    /// 범위 표기에 붙은 번호 꼴(`별표1)부터`, `3)까지`, `(첨부 2)부터`, `(1부터 3)까지`).
    /// 목록 범위인지 진짜 괄호의 닫는 짝인지는 뒤에 남는 닫는 괄호 수로 가린다.
    /// 고아 수 합산에서는 세지 않는다. 세면 앞의 진짜 짝(`시장(별표 2)은 별표1)부터 …`)이
    /// 범위 시작을 고아로 보고 목록 번호로 오인돼 주체가 유실된다.
    Range,
}

impl Close {
    fn is_maybe(self) -> bool {
        matches!(self, Close::Spaced | Close::Tight | Close::Range)
    }
}

const MOK: &str = "가나다라마바사아자차카타파하거너더러머버서어저처커터퍼허";
const RANGE_HEADS: [&str; 7] = ["별표", "별지", "첨부", "붙임", "서식", "부록", "별첨"];

fn ends_with_range_sep(s: &str) -> bool {
    s.ends_with("부터") || s.ends_with("내지")
}

/// 여는 따옴표에 대응하는 닫는 따옴표. 곧은 따옴표(`"`·`'`)는 여닫는 글자가 같다.
fn closing_quote(open: char) -> char {
    match open {
        '“' => '”',
        '‘' => '’',
        c => c,
    }
}

/// 범위 시작 조사(`부터`·`내지`)가 자기 문장 안에서 범위 끝(`까지`)으로 닫히지 않은 구간이 있는지.
/// 괄호가 닫히지 않은 채 남아 있으면 지금 괄호 안이므로 범위 시작으로 보지 않으며,
/// 문장 종결 부호 뒤까지 이어져도 뒤의 반복 머리명사 `…까지` 고아를 `Range`로 삼켜
/// 앞 문장의 진짜 괄호(`(별표 2)부터`)가 두 문장을 하나로 병합하지 않도록 지킨다.
/// 다만 `까지`는 범위 시작이 놓인 문장 안에서만 본다. 뒤 문장의 `…N)까지` 고아가
/// 앞 문장의 앵커를 막으면 3문장 사슬(`…부터 …한다. … N)까지 …한다. … M)까지`)이
/// 통째로 한 문장으로 병합된다(#52 재검증 validNB-2).
fn has_range_anchor(p: &str) -> bool {
    let Some(pos) = ["부터", "내지"].iter().filter_map(|s| p.rfind(s)).max() else {
        return false;
    };
    let tail = &p[pos..];
    // 범위 시작이 놓인 문장의 끝까지. 괄호(`( )`·`[ ]`·`「 」`·`『 』`)와 따옴표(`"…"`·`'…'`) 안의
    // 마침표·`!`·`?`·줄바꿈은 문장 경계가 아니고, 소수점(`1.5`)도 문장 경계가 아니다.
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut sent_end = tail.len();
    for (i, ch) in tail.char_indices() {
        let next = &tail[i + ch.len_utf8()..];
        match ch {
            '(' | '[' | '「' | '『' => depth += 1,
            ')' | ']' | '」' | '』' => depth = depth.saturating_sub(1),
            _ => {}
        }
        // `…한다.」 군수는` 처럼 마침표 바로 뒤에 닫는 괄호류가 오고 그 뒤가 공백/끝이면
        // 괄호 깊이 안이라도 문장 경계다. 인용 안 마침표(`「제2조. 이하」`)는 뒤가 공백이라 제외된다.
        if ch == '.' && next.starts_with(['」', '』', ']', ')']) {
            let rest = next.trim_start_matches(['」', '』', ']', ')']);
            if rest.chars().next().map_or(true, is_space) {
                sent_end = i;
                break;
            }
        }
        if depth > 0 {
            continue;
        }
        match quote {
            None if matches!(ch, '"' | '\'' | '“' | '‘') => quote = Some(ch),
            Some(q) if ch == closing_quote(q) => quote = None,
            _ => {}
        }
        if quote.is_none() && matches!(ch, '!' | '?' | '\n') {
            sent_end = i;
            break;
        }
        if ch == '.' {
            match quote {
                None => {
                    let rest = next.trim_start_matches(['"', '\'', '”', '’', '」', '』']);
                    if rest.chars().next().map_or(true, is_space) {
                        sent_end = i;
                        break;
                    }
                }
                // `…한다." 군수는` 처럼 마침표 바로 뒤에 닫는 따옴표가 오고 그 뒤가 문장 끝이면 경계다.
                Some(q) if next.starts_with(closing_quote(q)) => {
                    let after_quote = &next[closing_quote(q).len_utf8()..];
                    if after_quote.chars().next().map_or(true, is_space) {
                        sent_end = i;
                        break;
                    }
                }
                Some(_) => {}
            }
        }
    }
    if tail[..sent_end].contains("까지") {
        return false;
    }
    match tail.rfind('(') {
        Some(open) => tail[open..].contains(')'),
        None => true,
    }
}

/// 반복 부속서 머리명사(`별표1)부터 같은 조 별표3)까지`)나 머리명사 없는 `제3)까지`·`3)까지`·`제3호)까지` 꼴의
/// 범위 끝인지. 앞선 범위 시작(`부터`·`내지`)이 아직 `까지`로 닫히지 않았으면(앵커가 있으면) 머리명사 없이 숫자만
/// 붙은 고아도 반복 범위 끝으로 본다(#52 적대리뷰 validNB-2).
fn is_repeated_range_lead(lead: &str) -> bool {
    let no_je = lead.strip_suffix('제').map_or(lead, |p| p.trim_end_matches(is_space));
    let stem = RANGE_HEADS
        .iter()
        .find_map(|h| no_je.strip_suffix(h))
        .map(|p| p.trim_end_matches(is_space));
    if let Some(p) = stem {
        return ends_with_range_sep(p) || has_range_anchor(p);
    }
    ends_with_range_sep(no_je) || has_range_anchor(no_je)
}

/// `head`(현재 `)` 앞까지)가 아직 닫히지 않은 `(` 안인지.
fn wrapped_in_paren(head: &str) -> bool {
    head.rfind('(').is_some_and(|open| !head[open + 1..].contains(')'))
}

/// `)` 가 괄호 안 부속서 참조(`(별표 2)`, `(별표 3)까지`, `(첨부 3)`, `(다음부터 제3)`)의 닫는 짝인지.
/// 이런 `)` 는 뒤에 남는 고아 닫는 괄호가 있어도 목록 번호로 보지 않는다.
fn wrapped_head_close(lead: &str) -> bool {
    let t = lead.trim_end_matches(is_space);
    let no_je = t.strip_suffix('제').map_or(t, |p| p.trim_end_matches(is_space));
    no_je.len() < t.len() || RANGE_HEADS.iter().any(|h| no_je.ends_with(h))
}

/// 미닫힘 바깥 `(` 안에서 `…호)부터` 뒤쪽에 범위 끝 `)` 와 바깥 닫는 `)` 두 개가 같은 절 안에 이어지는지.
/// 예: `시장(별표1호)부터 별표3호)까지의 시설을 포함한다)은 …` 에서는 `별표3호)까지` 의 `)` 와
/// `포함한다)` 의 바깥 `)` 가 이어지므로 첫 `호)` 를 범위 시작으로 읽어야 바깥 괄호가 온전히 닫힌다.
/// 반면 진짜 괄호 `서류(별지 제3호)부터 제출하고 별표 4)은` 이나 2문장 `서류(별표 3호)부터 제출하여야 한다. 군수는 별표 4)은 …`
/// 에서는 `까지` 범위 끝과 바깥 닫는 `)` 쌍이 같은 절 안에 없으므로 그 `)` 는 진짜 괄호의 닫는 짝(`Pair`)이다.
fn wrapped_ho_range_has_outer_close(after: &str) -> bool {
    let mut depth = 0usize;
    let mut saw_range_end_close = false;
    for (idx, ch) in after.char_indices() {
        match ch {
            '.' | '!' | '?' | '\n' if depth == 0 => return false,
            '(' => depth += 1,
            ')' => {
                if depth > 0 {
                    depth -= 1;
                } else if !saw_range_end_close {
                    let rest = after[idx + 1..].trim_start_matches(is_space);
                    if !rest.starts_with("까지") {
                        return false;
                    }
                    saw_range_end_close = true;
                } else {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// `s` 의 `at` 에 있는 `)` 의 갈래.
fn close_kind(s: &str, at: usize) -> Close {
    let head = &s[..at];
    let after_t = s[at + 1..].trim_start_matches(is_space);
    if let Some(h_ho) = head.strip_suffix('호') {
        let d_ho = h_ho.len() - h_ho.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        // 진짜 괄호 안의 `N호`(`(별지 제3호)부터`, `(별표 3호)내지`)는 괄호의 닫는 짝이되,
        // 괄호 안 범위(`시장(별표1호)부터 별표3호)까지의 시설을 포함한다)`)는 뒤 범위 끝 `)…까지`와
        // 바깥 닫는 `)`가 이어지므로 `Range`로 분류한다.
        if (1..=3).contains(&d_ho) {
            let lead_ho = h_ho[..h_ho.len() - d_ho].trim_end_matches(is_space);
            let is_start_sep = after_t.starts_with("부터") || after_t.starts_with("내지");
            let is_end_sep =
                ends_with_range_sep(lead_ho) || (after_t.starts_with("까지") && is_repeated_range_lead(lead_ho));
            let allow_wrapped = !wrapped_in_paren(head)
                || (is_start_sep && wrapped_ho_range_has_outer_close(&s[at + 1..]));
            if allow_wrapped && (is_start_sep || is_end_sep) {
                return Close::Range;
            }
        }
    }
    let digits = head.len() - head.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let before = match digits {
        0 => match head.chars().next_back() {
            Some(c) if MOK.contains(c) => &head[..head.len() - c.len_utf8()],
            _ => return Close::Pair,
        },
        1..=3 => &head[..head.len() - digits],
        _ => return Close::Pair,
    };
    // 제3호나목2)
    let mut it = before.chars().rev();
    if digits > 0 && it.next() == Some('목') && it.next().is_some_and(|c| MOK.contains(c)) {
        return Close::Mark;
    }
    let lead = before.trim_end_matches(is_space);
    // 괄호 안 부속서 참조 끝(`(별표 3)까지`, `(별표 2)은`)은 뒤에 고아 닫는 괄호가 있어도 그 괄호의 닫는 짝이다.
    if !after_t.starts_with("부터")
        && !after_t.starts_with("내지")
        && wrapped_in_paren(head)
        && wrapped_head_close(lead)
    {
        return Close::Pair;
    }
    // 범위 표기의 양끝(`별표1)부터 3)까지`, `가)부터 다)까지`, `1)내지 3)`)과 범위 조사에
    // 붙은 진짜 괄호(`(첨부 2)부터`, `(1부터 3)까지`)는 겉모습이 같다. 앞에 열린 괄호 수를
    // 세어 가르면 목록 번호가 그 수를 깎아 뒤의 진짜 괄호를 목록으로 오인한다(`1) … 서류(첨부 2)부터`).
    // 그래서 양쪽 다 `Range` 로 두고 뒤에 남는 닫는 괄호 수로 가린다. 괄호 안 범위
    // (`시장(별표1)부터 3)까지 … 포함한다)`)도 바깥 닫는 괄호가 남아 목록으로 갈린다.
    // 범위 조사(`부터`·`내지`)가 앞뒤(공백 허용)에 붙거나, 바로 앞 범위 조사 뒤에 부속서 머리명사가
    // 반복되는 꼴(`별표1)부터 별표3)까지`, `첨부1)부터 첨부3)까지`, `별표1)부터 별표3호)까지`)도 `Range` 로 분류한다.
    // 절 전체 접두사가 아니라 머리명사 바로 앞 구간만 보므로 앞선 범위 뒤의 진짜 괄호(`(별표3)까지`)는 건드리지 않는다.
    let repeated_range_end = after_t.starts_with("까지") && is_repeated_range_lead(lead);
    if after_t.starts_with("부터")
        || after_t.starts_with("내지")
        || ends_with_range_sep(lead)
        || repeated_range_end
    {
        return Close::Range;
    }
    if lead.is_empty() || (lead.len() < before.len() && lead.ends_with(['.', ':'])) {
        return Close::Mark;
    }
    let spaced = s[at + 1..].starts_with(is_space);
    if lead.len() == before.len() && lead.ends_with('(') {
        // `(1) 구청장` 은 목록일 수 있고, `라목(1)(나)`·`(1)의`·`(1)·(2)` 는 괄호로 싼 번호다.
        return if spaced { Close::Spaced } else { Close::Pair };
    }
    if lead.len() < before.len() || lead.ends_with(['[', ',', ';', '·', ')']) {
        return if spaced { Close::Spaced } else { Close::Tight };
    }
    Close::Pair
}

/// `is_maybe` 인 `)` 마다, 그 뒤에서 짝을 못 찾고 남는 닫는 괄호의 수를 센다(위치 순).
/// 이 수가 지금 열린 괄호의 수보다 적지 않으면 그 `)` 가 없어도 짝이 다 맞으므로 목록 번호다.
/// 기본은 `Pair`·`Tight` 만 세고 `Range` 는 세지 않는다(범위 목록이 앞의 진짜 짝을 밀어내지 않게).
/// `Spaced` 판정에서만 `Range` 도 센다. 목록을 품은 괄호가 `)부터` 로 닫히면
/// (`시장(1) 별표 1을 포함한다. 2) 별표 2)부터`) 그 닫는 짝이 있어야 안쪽 목록이 목록으로 갈린다.
fn orphans_after(events: &[(bool, Close)], count_range: bool) -> Vec<usize> {
    // inner[k]: k 부터 읽을 때 같은 깊이에서 처음 만나는 `)` 의 번호. 오른쪽부터 채워 한 번에 끝낸다.
    let n = events.len();
    let mut inner = vec![n; n + 1];
    let mut orphans = vec![0usize; n + 1];
    for k in (0..n).rev() {
        let (open, kind) = events[k];
        if !open {
            inner[k] = k;
            let counted = matches!(kind, Close::Pair | Close::Tight) || (count_range && kind == Close::Range);
            orphans[k] = orphans[k + 1] + usize::from(counted);
        } else if inner[k + 1] < n {
            let next = inner[k + 1] + 1;
            inner[k] = inner[next];
            orphans[k] = orphans[next];
        } else {
            orphans[k] = orphans[k + 1];
        }
    }
    (0..n).filter(|&k| !events[k].0 && events[k].1.is_maybe()).map(|k| orphans[k + 1]).collect()
}

/// 목록 번호에 붙은 `)` 의 위치들.
fn list_mark_closes(s: &str) -> Vec<usize> {
    let mut events: Vec<(bool, Close)> = Vec::new();
    let mut at: Vec<usize> = Vec::new();
    let mut marks = Vec::new();
    for (i, b) in s.bytes().enumerate() {
        match b {
            b'(' => events.push((true, Close::Pair)),
            b')' => match close_kind(s, i) {
                Close::Mark => {
                    marks.push(i);
                    continue;
                }
                kind => events.push((false, kind)),
            },
            _ => continue,
        }
        at.push(i);
    }
    if events.iter().any(|e| e.1.is_maybe()) {
        let mut orphans = orphans_after(&events, false).into_iter();
        let mut orphans_spaced = orphans_after(&events, true).into_iter();
        let mut opened = 0usize;
        for (&(open, kind), &i) in events.iter().zip(&at) {
            if open {
                opened += 1;
            } else if kind.is_maybe() {
                let (o, o_spaced) = (orphans.next(), orphans_spaced.next());
                let o = if kind == Close::Spaced { o_spaced } else { o };
                if o.is_some_and(|o| opened > 0 && o >= opened) {
                    marks.push(i);
                } else {
                    opened = opened.saturating_sub(1);
                }
            } else {
                opened = opened.saturating_sub(1);
            }
        }
        marks.sort_unstable();
    }
    marks
}

/// 짝이 맞는 `( )`·`[ ]`·`「 」`·`『 』` 을 닫힌 차례(안쪽이 바깥보다 먼저)로 돌려준다.
/// 닫는 글자는 같은 종류의 가장 가까운 여는 글자와 짝이 되고, 그 사이에 남은 여는 글자는 짝이 없는 것으로 버린다.
pub(crate) fn scan(s: &str) -> Vec<Bracket> {
    const PAIRS: [(char, char); 4] = [('(', ')'), ('[', ']'), ('「', '」'), ('『', '』')];
    let mut out: Vec<Bracket> = Vec::new();
    if !s.contains(['(', '[', '「', '『']) {
        return out;
    }
    let marks = list_mark_closes(s);
    let mut stack: Vec<(char, usize, Vec<usize>)> = Vec::new();
    let mut opened = [0usize; 4];
    for (i, c) in s.char_indices() {
        if let Some(k) = PAIRS.iter().position(|p| p.0 == c) {
            stack.push((c, i, Vec::new()));
            opened[k] += 1;
        } else if let Some(k) = PAIRS.iter().position(|p| p.1 == c) {
            if opened[k] == 0 || (c == ')' && marks.binary_search(&i).is_ok()) {
                continue;
            }
            let mut inner: Vec<usize> = Vec::new();
            while let Some((open, start, mut children)) = stack.pop() {
                opened[PAIRS.iter().position(|p| p.0 == open).unwrap()] -= 1;
                children.append(&mut inner);
                if open == PAIRS[k].0 {
                    out.push(Bracket { open, start, end: i + c.len_utf8(), depth: 0, children });
                    if let Some(top) = stack.last_mut() {
                        top.2.push(out.len() - 1);
                    }
                    break;
                }
                inner = children;
            }
        }
    }
    // 바깥 괄호가 안쪽보다 뒤에 있으므로 거꾸로 훑으면 깊이가 정해진다.
    for id in (0..out.len()).rev() {
        let d = out[id].depth + 1;
        for ch in out[id].children.clone() {
            out[ch].depth = d;
        }
    }
    out
}

/// 글에서 짝이 맞는 가장 바깥 괄호 구간들. 스택이 비지 않은 자리를 가려낸다.
pub(crate) struct Spans(Vec<(usize, usize)>);

impl Spans {
    pub fn of(s: &str) -> Spans {
        let mut v: Vec<(usize, usize)> = scan(s).iter().filter(|b| b.depth == 0).map(|b| (b.start, b.end)).collect();
        v.sort_unstable();
        Spans(v)
    }

    pub fn contain(&self, pos: usize) -> bool {
        self.0.get(self.0.partition_point(|p| p.1 <= pos)).is_some_and(|p| p.0 < pos)
    }

    /// 가장 바깥 괄호 구간이 정확히 `end` 에서 닫히는지.
    pub fn closes_at(&self, end: usize) -> bool {
        self.0.iter().any(|p| p.1 == end)
    }
}

static ALIAS_RX: LazyLock<Regex> =
    LazyLock::new(|| re(r#"^\s*이하\s*(?:이\s*(?:조|항|장|절)에서\s*)?"?([^"()]{1,30})"?\s*(?:이)?라\s*한다\s*$"#));
static ALIAS_PIECE_RX: LazyLock<Regex> = LazyLock::new(|| re(r"^이하\s.*라\s*(?:고\s*)?(?:한다|함)$"));
static EXCL_RX: LazyLock<Regex> = LazyLock::new(|| re(r"(?:은|는|을|를)?\s*제외(?:한다|하며|한)\s*$"));
static INCL_RX: LazyLock<Regex> = LazyLock::new(|| re(r"(?:을|를)?\s*포함(?:한다|하며|한)\s*$"));
static LIMIT_RX: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:한정(?:한다|된다|함)|(?:만|만을|에만|경우에|때에)\s*해당(?:한다|함)|에\s*한(?:한다|함)|만을?\s*말(?:한다|함))$"));
static DEFINE_RX: LazyLock<Regex> = LazyLock::new(|| re(r"말(?:한다|함)$"));
/// `[ ]` 가운데 수식이나 표의 일부. 걷어 내지 않는다.
static MATH_RX: LazyLock<Regex> = LazyLock::new(|| re(r"[×÷＝=│┌└+＋]|\s[-－\x{ad}]\s"));

/// 괄호 하나의 내용과 갈래. 위치는 넘겨받은 글에서 센 바이트다.
#[derive(Clone)]
pub struct ParenNote {
    pub open: char,
    pub start: usize,
    pub end: usize,
    pub depth: usize,
    /// `exclude`(제외)·`include`(포함)·`limit`(한정)·`define`(뜻풀이)·`alias`(약칭)·`arith`(산술)·`other`(그 밖)
    pub kinds: Vec<&'static str>,
}

/// 이보다 깊은 괄호는 따로 적지 않는다. 내용은 바깥 괄호의 글에 그대로 들어 있다.
const NOTE_DEPTH: usize = 8;

/// 괄호 목록을 출력 값으로 바꾼다. `start`·`end` 는 `s` 에서 센 글자 수로, 괄호 글자까지 포함한다.
pub(crate) fn notes_v(s: &str, notes: &[ParenNote]) -> V {
    let mut at = (0usize, 0usize);
    let mut pos = |byte: usize| {
        // 위치 순으로 오므로 앞에서 센 데부터 이어 센다. 안쪽 괄호 때문에 뒤로 가면 처음부터 센다.
        if byte < at.0 {
            at = (0, 0);
        }
        at = (byte, at.1 + clen(&s[at.0..byte]));
        at.1
    };
    let list = notes.iter().filter(|n| n.depth < NOTE_DEPTH).map(|n| {
        let text = strip(&s[n.start + n.open.len_utf8()..n.end - 1]);
        dict! {
            "open" => V::s(&n.open.to_string()),
            "kinds" => V::strs(&n.kinds),
            "text" => V::s(text),
            "start" => V::i(pos(n.start) as i64),
            "end" => V::i(pos(n.end) as i64),
            "depth" => V::i(n.depth as i64)
        }
    });
    V::List(list.collect())
}

#[derive(Default)]
pub(crate) struct Stripped {
    /// 괄호를 걷어 낸 글
    pub s: String,
    pub aliases: Vec<String>,
    pub excl: Vec<String>,
    pub incl: Vec<String>,
    /// 걷어 냈든 남겼든 짝이 맞는 모든 `( )`·`[ ]`, 위치 순. 수식 자리표시 `[수식]` 은 뺀다.
    pub notes: Vec<ParenNote>,
}

fn push_kind(kinds: &mut Vec<&'static str>, k: &'static str) {
    if !kinds.contains(&k) {
        kinds.push(k);
    }
}

/// 괄호 속 글을 문장·절로 나눠 조각마다 갈래를 붙인다. `…을 포함한다. 이하 같다` 처럼 뒤에 말이 붙어도 알아본다.
fn classify(body: &str, out: &mut Stripped) -> Vec<&'static str> {
    let mut kinds = Vec::new();
    for sent in lexer::sentences(body) {
        for piece in lexer::clauses(&sent) {
            let p = strip(&piece);
            if py::is_match(&EXCL_RX, p) {
                out.excl.push(strip(&py::sub(&EXCL_RX, p, "", 0)).to_string());
                push_kind(&mut kinds, "exclude");
            } else if py::is_match(&INCL_RX, p) {
                out.incl.push(strip(&py::sub(&INCL_RX, p, "", 0)).to_string());
                push_kind(&mut kinds, "include");
            } else if py::is_match(&LIMIT_RX, p) {
                push_kind(&mut kinds, "limit");
            } else if py::is_match(&DEFINE_RX, p) {
                push_kind(&mut kinds, "define");
            } else if py::is_match(&ALIAS_PIECE_RX, p) {
                push_kind(&mut kinds, "alias");
            }
        }
    }
    kinds
}

/// 범위를 고치는 주석인 `[ ]` 인가. `[별표 1]`·`[수식]` 같은 표지와 수식·표의 일부는 글에 남긴다.
fn is_square_note(body: &str) -> bool {
    !py::is_match(&MATH_RX, body)
        && (body.trim_end_matches('.').ends_with(['다', '함', '임']) || body.contains("경우"))
}

/// 괄호를 걷어 내면서 내용을 갈래·위치와 함께 남긴다. `arith` 가 Some 이면 산술 괄호 자리에 ⟦Ek⟧ 를 남긴다.
///
/// 안쪽 높이 1 부터, 같은 높이면 왼쪽부터 한 번씩 평가한다(#910). 깊이와 상관없이 글 길이에 비례한다.
pub(crate) fn strip_brackets(s: &str, mut arith: Option<&mut Vec<String>>) -> Stripped {
    let nodes = scan(s);
    let mut out = Stripped::default();
    if nodes.is_empty() {
        out.s = s.to_string();
        return out;
    }
    let mut height = vec![1usize; nodes.len()];
    for (id, n) in nodes.iter().enumerate() {
        height[id] = 1 + n.children.iter().map(|&c| height[c]).max().unwrap_or(0);
    }
    let mut order: Vec<usize> = (0..nodes.len()).collect();
    order.sort_by_key(|&id| (height[id], nodes[id].start));
    let mut repl: Vec<String> = vec![String::new(); nodes.len()];
    let mut aliases: Vec<(usize, String)> = Vec::new();
    for id in order {
        let node = &nodes[id];
        let w = node.open.len_utf8();
        let mut body = String::new();
        let mut last = node.start + w;
        for &ch in &node.children {
            body.push_str(&s[last..nodes[ch].start]);
            body.push_str(&std::mem::take(&mut repl[ch]));
            last = nodes[ch].end;
        }
        body.push_str(&s[last..node.end - w]);
        let keep = |body: &str| format!("{}{body}{}", &s[node.start..node.start + w], &s[node.end - w..node.end]);
        if matches!(node.open, '「' | '『') {
            repl[id] = keep(&body);
            continue;
        }
        let raw = body;
        let body = strip(&raw);
        if node.open == '[' && body == "수식" {
            repl[id] = keep(&raw);
            continue;
        }
        let mut kinds;
        if let Some(c) = (node.open == '(').then(|| py::search(&ALIAS_RX, body)).flatten() {
            aliases.push((node.start, strip(c.get(1).unwrap().as_str()).to_string()));
            kinds = vec!["alias"];
        } else if node.open == '[' && !is_square_note(body) {
            repl[id] = keep(&raw);
            kinds = vec![];
        } else {
            kinds = classify(body, &mut out);
            if kinds.is_empty() && node.open == '(' && karith::is_arith(body) {
                kinds.push("arith");
                if let Some(a) = arith.as_deref_mut() {
                    a.push(body.to_string());
                    repl[id] = format!("⟦E{}⟧", a.len() - 1);
                }
            }
        }
        if kinds.is_empty() {
            kinds.push("other");
        }
        out.notes.push(ParenNote { open: node.open, start: node.start, end: node.end, depth: node.depth, kinds });
    }
    aliases.sort();
    out.aliases = aliases.into_iter().map(|a| a.1).collect();
    out.notes.sort_by_key(|n| n.start);
    let mut outer: Vec<usize> = (0..nodes.len()).filter(|&id| nodes[id].depth == 0).collect();
    outer.sort_by_key(|&id| nodes[id].start);
    let mut last = 0usize;
    for id in outer {
        out.s.push_str(&s[last..nodes[id].start]);
        out.s.push_str(&repl[id]);
        last = nodes[id].end;
    }
    out.s.push_str(&s[last..]);
    out
}
