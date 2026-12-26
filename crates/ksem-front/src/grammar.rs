//! ksem.py 5~6단계: 어절 → 품사 격자(`_compute_tags`)와 문맥 자유 문법 표(`GRAMMAR`, 기호 번호, 요구 마스크).
use crate::py;
use ksem_earley::{Grammar, Limits, Rule};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::AtomicU64;
use std::sync::LazyLock;

/// 문장층 앞단·파서 세부 구간 누적 타이머 (나노초, `Ordering::Relaxed`).
pub static TAGGING_NS: AtomicU64 = AtomicU64::new(0);
pub static SENT_EARLEY_NS: AtomicU64 = AtomicU64::new(0);
pub static KBEST_EVAL_NS: AtomicU64 = AtomicU64::new(0);

// ================================================================ 5. lex-word
pub const PARTICLES: &[(&str, &str)] = &[
    ("으로부터는", "FROM"), ("으로부터도", "FROM"), ("로부터는", "FROM"), ("로부터도", "FROM"),
    ("에서는", "DAT"), ("에게는", "DAT"), ("으로는", "INS"), ("에서도", "DAT"), ("으로부터", "FROM"),
    ("로부터", "FROM"), ("에게서", "DAT"), ("으로서", "INS"), ("으로써", "INS"), ("이든지", "TOP"), ("든지", "TOP"),
    ("까지는", "UNTIL"), ("까지도", "UNTIL"), ("까지만", "UNTIL"), ("부터는", "FROM"), ("부터도", "FROM"),
    ("에게", "DAT"), ("에서", "DAT"), ("까지", "UNTIL"), ("부터", "FROM"), ("에는", "DAT"), ("에도", "DAT"),
    ("에만", "DAT"), ("으로", "INS"), ("로서", "INS"), ("로써", "INS"), ("로는", "INS"), ("이나", "CONJNO"),
    ("이든", "CONJNO"), ("의", "GEN"), ("을", "OBJ"), ("를", "OBJ"), ("은", "TOP"), ("는", "TOP"), ("도", "TOP"),
    ("만", "TOP"), ("이", "NOM"), ("가", "NOM"), ("에", "DAT"), ("로", "INS"), ("와", "CONJN"), ("과", "CONJN"),
    ("나", "CONJNO"),
];

#[inline]
pub fn batchim(ch: char) -> i32 {
    let o = ch as i64 - 0xAC00;
    if (0..11172).contains(&o) { (o % 28) as i32 } else { -1 }
}

/// 비한글 끝 글자(아라비아 숫자·전각 숫자·괄호/닫음 표지 제외한 한국어 수사 발음 기준)의 받침 값.
/// - `0`: 영(`ㅇ`=21), `1`: 일(`ㄹ`=8), `2`: 이(0), `3`: 삼(`ㅁ`=16), `4`: 사(0),
///   `5`: 오(0), `6`: 육(`ㄱ`=1), `7`: 칠(`ㄹ`=8), `8`: 팔(`ㄹ`=8), `9`: 구(0)
/// - 알파벳 대문자 약어: `L`(엘, 8), `M`(엠, 16), `N`(엔, 4), `R`(알, 8) 등. 판정 불능이면 `-1`.
#[inline]
pub fn batchim_phonetic(ch: char) -> i32 {
    let b = batchim(ch);
    if b >= 0 {
        return b;
    }
    if let Some(d) = py::decimal_value(ch) {
        return match d {
            0 => 21,
            1 | 7 | 8 => 8,
            3 => 16,
            6 => 1,
            _ => 0,
        };
    }
    match ch {
        'L' | 'l' | 'R' | 'r' => 8,
        'M' | 'm' => 16,
        'N' | 'n' => 4,
        _ => -1,
    }
}

#[inline]
fn is_lexical_time_case_noun(stem: &str) -> bool {
    if matches!(
        stem,
        "그때" | "이때" | "한때" | "저때" | "어느때" | "아무때" | "제때"
    ) {
        return true;
    }
    // 관형절 어미(`-한/-된/-할/-될/-는/-은/-던/-을`)가 바로 붙은 `신청한경우` 등은 `CONDW` 전용을 유지하고,
    // `사고경우`·`예외경우` 같은 비관형 복합 명사는 명사(`N`/`TOP`/`DAT`) 대안을 함께 열어 둔다 (#11, #19).
    stem.strip_suffix("경우").is_some_and(|pre| {
        !pre.is_empty() && !pre.ends_with(['한', '된', '할', '될', '는', '은', '던', '을'])
    })
}

#[inline]
fn compound_top_alt(suf: &str) -> bool {
    // `까지는`·`부터는`·`으로부터는`·`로부터는`은 `TOP` 주어로 오분류되지 않도록 `FROM`/`UNTIL`을 유지한다 (#439).
    matches!(suf, "에서는" | "에게는" | "으로는" | "로는" | "에는")
}

#[inline]
fn one(tag: &'static str, w: &str) -> Vec<(&'static str, String)> {
    vec![(tag, w.to_string())]
}

#[inline]
fn is_conjw(w: &str) -> bool {
    matches!(w, "및" | "또는" | "그리고" | "혹은" | "내지" | "및/또는" | "또한")
}

#[inline]
fn is_noun_na(w: &str) -> bool {
    matches!(w, "하나" | "어느하나" | "이와" | "가나" | "보스니아-헤르체고비나" | "보스니아·헤르체고비나")
}

#[inline]
fn is_atomic_noun(w: &str) -> bool {
    matches!(w, "이상" | "이하" | "초과" | "미만" | "중과" | "결과" | "경과" | "마을" | "가을" | "겨울")
}

#[inline]
fn is_convw_exact(w: &str) -> bool {
    matches!(
        w,
        "따라" | "의하여" | "관하여" | "대하여" | "위하여" | "통하여" | "거쳐" | "갈음하여"
            | "포함하여" | "따라서" | "없이" | "관계없이" | "상관없이" | "관련하여는"
            | "관련하여서는" | "관련해서" | "관련해서는" | "이내에" | "협의하여" | "받아"
            | "얻어" | "의거하여" | "기초하여" | "근거하여" | "이외에" | "외에" | "내에"
            | "후에" | "전에" | "전까지" | "이후에" | "동안" | "동안에" | "사이에"
            | "범위에서" | "범위에서는" | "한하여" | "한정하여" | "비추어" | "불과하고"
            | "대해서는" | "대하여는" | "관하여는" | "관해서는" | "의하여는" | "따라서는"
            | "있어서는" | "있어서" | "벗어나" | "지나"
            | "위하여만" | "위하여서만" | "위해서" | "위해서만" | "위해" | "위해만"
            | "대하여만" | "대하여서만" | "대해서" | "대해서만" | "대해" | "대해만"
            | "관하여만" | "관해서만" | "통해" | "통해서" | "있어"
    )
}

#[inline]
fn is_advw_exact(w: &str) -> bool {
    matches!(
        w,
        "즉시" | "미리" | "지체" | "함께" | "더불어" | "아울러" | "나란히" | "달리"
            | "별도로" | "따로" | "직접" | "다시" | "각각" | "모두" | "같이" | "매년"
            | "매월" | "매일" | "지체없이" | "지체 없이" | "반드시" | "우선" | "우선적으로"
            | "최대한" | "성실히" | "공정하게" | "신속히" | "신속하게" | "또한" | "다만" | "하여금"
            | "이미" | "계속" | "계속하여" | "특히" | "항상" | "수시로" | "정기적으로"
            | "적극" | "적극적으로" | "서로" | "상호" | "언제나" | "그러나" | "그러므로"
            | "누구에게나" | "어디서나" | "어디에나" | "어디까지나" | "어느때나" | "얼마나" | "너무나" | "더구나"
    )
}

#[inline]
fn is_adnw_exact(w: &str) -> bool {
    matches!(
        w,
        "한" | "할" | "된" | "될" | "인" | "하는" | "되는" | "받은" | "있는" | "없는"
            | "적은" | "입은" | "남은" | "작은" | "심은" | "잡은" | "묻은" | "검은"
            | "닫은" | "믿은" | "얹은" | "갚은" | "업은" | "담은" | "젖은" | "죽은"
    )
}

#[inline]
fn is_detw_exact(w: &str) -> bool {
    matches!(
        w,
        "그" | "이" | "각" | "해당" | "모든" | "어느" | "다음" | "당해" | "동" | "본"
            | "매" | "전" | "위" | "아래" | "같은" | "다른" | "기타"
    )
}

#[inline]
fn is_adnw_lex(w: &str) -> bool {
    matches!(
        w,
        "따른" | "의한" | "관한" | "대한" | "위한" | "해당하는" | "규정된" | "정하는"
            | "정한" | "새로운" | "필요한" | "일정한" | "적합한" | "정당한" | "상당한"
            | "현저한" | "중대한"
    )
}

#[inline]
fn matches_excw(w: &str) -> bool {
    w.ends_with("불구하고")
        || w.ends_with("제외하고")
        || w.ends_with("제외하고는")
        || w.ends_with("제외하며")
        || w.ends_with("제외한다")
        || w.ends_with("외에")
        || w.ends_with("외에는")
        || w.ends_with("외에도")
        || w.ends_with("아니하고는")
        || w.ends_with("않고는")
}

#[inline]
fn match_condw_strip(w: &str) -> Option<&str> {
    let stem = w
        .strip_suffix("에서도")
        .or_else(|| w.strip_suffix("에는"))
        .or_else(|| w.strip_suffix("에도"))
        .or_else(|| w.strip_suffix("에만"))
        .or_else(|| w.strip_suffix("에"))
        .or_else(|| w.strip_suffix("는"))
        .unwrap_or(w);
    if (stem.ends_with("경우") || stem.ends_with("때")) && !stem.chars().any(py::is_space) {
        Some(stem)
    } else {
        None
    }
}

#[inline]
fn matches_tag_condv(w: &str) -> bool {
    // 있으면·없으면·않으면은 `으면`, 아니하면은 `하면` 접미사에 포함된다.
    w.ends_with("하면")
        || w.ends_with("되면")
        || w.ends_with("으면")
        || w.ends_with("이면")
        || w.ends_with("거든")
        || w.ends_with("려면")
}

#[inline]
fn is_geona_excluded_prev(c: char) -> bool {
    matches!(
        c,
        '선' | '증' | '근' | '퇴' | '제' | '철' | '전' | '검' | '논' | '관' | '구' | '탈' | '과' | '동'
    )
}

#[inline]
fn matches_tag_convw(w: &str) -> bool {
    if w.ends_with("하여")
        || w.ends_with("되어")
        || w.ends_with("하여서")
        || w.ends_with("하고서")
        || w.ends_with("하며")
        || w.ends_with("하면서")
        || w.ends_with("되며")
        || w.ends_with("도록")
        || w.ends_with("하게")
        || w.ends_with("되게")
        || w.ends_with("함으로써")
    {
        return true;
    }
    if let Some(pre) = w.strip_suffix("아니하고") {
        if pre.trim_end_matches(py::is_space).ends_with("하지") {
            return true;
        }
    }
    if let Some(pre) = w.strip_suffix("거나") {
        if pre
            .chars()
            .next_back()
            .is_some_and(|c| !py::is_space(c) && !is_geona_excluded_prev(c))
        {
            return true;
        }
    }
    if let Some(pre) = w.strip_suffix("으나") {
        if pre.chars().next_back().is_some_and(|c| ('가'..='힣').contains(&c)) {
            return true;
        }
    }
    if let Some(pre) = w.strip_suffix("하나") {
        if [
            "아니", "가능", "불가피", "필요", "적합", "상당", "충분", "유효", "명백",
            "타당", "달리", "그러", "정당", "동일", "유사", "불가능", "곤란", "미흡",
        ]
        .iter()
        .any(|s| pre.ends_with(s))
        {
            return true;
        }
    }
    if let Some(pre) = w.strip_suffix('나') {
        if [
            "어긋", "나타", "드러", "만", "떠", "태어", "일어", "벗어", "살아", "되살아",
            "생겨", "지", "끝",
        ]
        .iter()
        .any(|s| pre.ends_with(s))
        {
            return true;
        }
    }
    if let Some(pre) = w.strip_suffix("든지") {
        if pre == "이"
            || pre
                .chars()
                .next_back()
                .is_some_and(|c| matches!(c, '하' | '되' | '있' | '없'))
        {
            return true;
        }
    }
    false
}

#[inline]
fn matches_tag_adnw(w: &str) -> bool {
    // 아니하는은 `하는` 접미사에 포함된다.
    w.ends_with("하려는")
        || w.ends_with("되려는")
        || w.ends_with("으려는")
        || w.ends_with("하는")
        || w.ends_with("되는")
        || w.ends_with("있는")
        || w.ends_with("없는")
        || w.ends_with("받는")
        || w.ends_with("않는")
        || w.ends_with("하던")
        || w.ends_with("되던")
        || w.ends_with("된")
        || w.ends_with("될")
        || w.ends_with("하였던")
        || w.ends_with("아니한")
        || w.ends_with("않은")
}

#[inline]
fn matches_tag_na_adnw(w: &str) -> bool {
    let Some(stem) = w.strip_suffix("나는").or_else(|| w.strip_suffix("나던")) else {
        return false;
    };
    matches!(
        stem,
        "끝" | "지" | "어긋" | "만" | "나타" | "드러" | "일어" | "벗어" | "태어" | "늘어"
            | "불어" | "살아" | "깨어" | "피어" | "솟아" | "생겨" | "물러" | "밀려" | "끌려"
            | "쫓겨" | "빠져" | "흘러" | "새어" | "배어" | "묻어" | "튀어" | "번져" | "퍼져"
            | "거듭" | "생각" | "기억" | "고장" | "사고" | "바닥" | "조각" | "빛" | "소리"
            | "냄새"
    )
}

/// `갖춘`·`마친`·`시킨` 처럼 `하다`·`되다` 가 아닌 용언의 `-ㄴ` 관형형.
/// 받침 ㄴ 으로 끝나는 이름(`기관`·`장관`)이 많아 닫힌 목록으로 둔다.
#[inline]
fn matches_tag_nieun_adnw(w: &str) -> bool {
    const ENDS: &[&str] = &[
        "갖춘", "맞춘", "낮춘", "늦춘", "멈춘", "감춘", "가진", "지닌", "마친", "거친", "끼친", "합친", "해친", "다친", "그친",
        "입힌", "밝힌", "맞힌", "저지른", "치른", "시킨", "일으킨", "벗어난", "태어난", "나타난", "버린", "빌린", "알린",
        "내린", "늘린", "빌려준", "내준", "알려준", "낸", "없앤", "세운", "바꾼", "거둔", "넘긴", "맡긴", "옮긴", "남긴",
        "숨긴", "높인", "줄인", "붙인", "들인", "가져온", "정해진", "정하여진", "이루어진", "주어진", "만들어진",
    ];
    matches!(w, "뺀" | "둔" | "쓴" | "미친" | "만든" | "올린" | "열린") || ENDS.iter().any(|e| w.ends_with(e))
}

/// 받침 ㄹ 로 끝나지만 `-ㄹ` 관형형(`할`·`될`)이 아닌 이름인가: `10일`·`시설`·`비율`·`개발`.
/// 품사 표는 이런 말도 관형형 후보로 내므로 "신청서를 10일 이내에"의 `10일` 이 `신청서를` 을 제 목적어로 가져간다.
/// 용언에도 흔한 끝 글자(`일`·`질`·`실`·`물`·`밀`)는 이름이 분명한 꼴만 받는다.
#[inline]
fn is_rieul_noun(w: &str) -> bool {
    let mut it = w.chars().rev();
    let (Some(last), Some(prev)) = (it.next(), it.next()) else { return false };
    match last {
        '설' | '술' | '결' | '율' | '률' | '별' | '월' | '출' | '절' | '철' | '벌' | '굴' | '발' | '활' | '탈' | '달' | '멸' => true,
        '일' => prev.is_numeric() || prev == '⟧' || matches!(prev, '휴' | '요' | '생' | '준' | '행' | '정' | '작' | '료' | '당' | '제'),
        '질' => matches!(prev, '물' | '품' | '재' | '성' | '수' | '토' | '변'),
        '실' => !matches!(prev, '모' | '계' | '으'),
        '물' => prev != '머',
        '밀' => matches!(prev, '비' | '정'),
        _ => false,
    }
}

/// 이음 어미로 끝난 용언인가. 쉼표가 붙은 `작성하고,`·`두며,` 와 `하되`·`알면서` 를 본다.
/// `신고,`·`보고,` 같은 이름 나열을 용언으로 읽지 않도록 `고,` 앞은 용언 어간 글자만 받는다.
#[inline]
fn matches_tag_link_convw(w: &str) -> bool {
    let base = w.strip_suffix(',').unwrap_or(w);
    if ["하되", "되되", "두되", "적되", "받되", "이되", "으되", "면서"]
        .iter()
        .any(|e| base.ends_with(e))
    {
        return true;
    }
    if base.len() == w.len() || base == "그리고" {
        return false;
    }
    base.ends_with('며')
        || is_convw_exact(base)
        || matches_tag_convw(base)
        || base.strip_suffix('고').and_then(|p| p.chars().next_back()).is_some_and(|c| {
            matches!(
                c,
                '하' | '되' | '두' | '받' | '듣' | '적' | '내' | '니' | '리' | '이' | '우' | '주' | '지' | '찍' | '추' | '치'
                    | '키' | '히' | '긋' | '있' | '없' | '않' | '얻' | '넣' | '놓' | '맺' | '묻'
            )
        })
}

#[inline]
fn is_quote_close(c: char) -> bool {
    matches!(
        c,
        '"' | '\u{201d}' | '\u{2019}' | '\'' | '」' | '』' | '⟩' | '〉' | '》' | '»' | '⟧'
    )
}

#[inline]
fn matches_tag_quote_adnw(w: &str) -> bool {
    w.strip_suffix("이라는")
        .or_else(|| w.strip_suffix("라는"))
        .and_then(|p| p.chars().next_back())
        .is_some_and(is_quote_close)
}

#[inline]
fn is_verb_end(c: char) -> bool {
    matches!(
        c,
        '하' | '되' | '있' | '없' | '받' | '않' | '같' | '많' | '높' | '낮' | '좋' | '넓'
            | '좁' | '얻' | '잃' | '맞' | '갖' | '찾' | '넣' | '놓' | '읽' | '붙' | '맡'
            | '끊' | '쌓' | '앉' | '늦' | '짧' | '얕' | '낡' | '젊' | '늙' | '깊' | '굵'
            | '붉' | '맑' | '밝' | '옳' | '싫' | '씻' | '닦' | '맺' | '찍' | '밟' | '잦'
            | '얇' | '묶' | '넘'
    )
}

/// `승인하였을`·`있을`·`받을` 처럼 `을` 이 목적격 조사가 아니라 어미인가(#50).
/// 받침 ㅆ 으로 끝나는 이름은 없고, `is_verb_end` 의 글자로 끝나는 말 뒤의 `을` 도 어미다.
/// 이름과 헷갈리는 한 글자 어간(`마을`·`실을`)은 넣지 않는다.
fn is_verb_eul(stem: &str) -> bool {
    let last = stem.chars().next_back().unwrap_or(' ');
    batchim(last) == 20 || is_verb_end(last) || matches!(stem, "입" | "믿" | "남" | "들" | "덮" | "막" | "갚")
}

#[inline]
fn is_ambig_suf(suf: &str) -> bool {
    matches!(suf, "이" | "가" | "과" | "와" | "도" | "만" | "로" | "의")
}

/// `ksem._compute_tags(w)`: (품사, 어간) 후보를 (품사, 어간) 순으로 정렬해 돌려준다.
pub fn compute_tags(w: &str) -> Vec<(&'static str, String)> {
    if w == "또한" || w == "그리고" {
        return vec![("ADVW", w.to_string()), ("CONJW", w.to_string())];
    }
    if is_conjw(w) {
        return one("CONJW", w);
    }
    if is_noun_na(w) || is_atomic_noun(w) {
        return one("N", w);
    }
    let box_stripped = w.trim_matches(['│', '┌', '┐', '└', '┘', '├', '┤', '┬', '┴', '┼', '─']);
    if box_stripped != w && is_atomic_noun(box_stripped) {
        return one("N", w);
    }
    if is_convw_exact(w) {
        return one("CONVW", w);
    }
    if is_advw_exact(w) {
        return one("ADVW", w);
    }
    if w == "한" || w == "인" {
        return vec![("ADNW", w.to_string()), ("N", w.to_string())];
    }
    if is_adnw_exact(w) {
        return one("ADNW", w);
    }
    if w == "누구나" {
        return vec![("ADVW", w.to_string()), ("N", w.to_string())];
    }
    if w == "각" {
        return vec![("ADVW", w.to_string()), ("DET", w.to_string())];
    }
    if matches!(w, "전" | "기타" | "아래" | "위" | "이" | "그" | "본" | "다음" | "동") {
        return vec![("DET", w.to_string()), ("N", w.to_string())];
    }
    if matches!(w, "같은" | "다른") {
        return vec![("ADNW", w.to_string()), ("DET", w.to_string())];
    }
    if is_detw_exact(w) {
        return one("DET", w);
    }
    if is_adnw_lex(w) {
        return one("ADNW", w);
    }
    if matches_excw(w) {
        return one("EXCW", w);
    }
    if w == "경우" || w == "때" {
        return vec![("CONDW", w.to_string()), ("CONDW_N", w.to_string())];
    }
    if let Some(stem) = match_condw_strip(w) {
        if is_lexical_time_case_noun(stem) {
            if stem == w {
                return vec![("CONDW", stem.to_string()), ("N", w.to_string())];
            }
            if w.ends_with("에는") {
                let base_stem = &w[..w.len() - '는'.len_utf8()];
                return vec![
                    ("CONDW", stem.to_string()),
                    ("DAT", stem.to_string()),
                    ("TOP", base_stem.to_string()),
                ];
            }
            if w.ends_with('는') {
                let base_stem = &w[..w.len() - '는'.len_utf8()];
                return vec![("CONDW", stem.to_string()), ("TOP", base_stem.to_string())];
            }
            if w.ends_with('에') {
                return vec![("CONDW", stem.to_string()), ("DAT", stem.to_string())];
            }
        }
        return vec![("CONDW", stem.to_string())];
    }
    if matches_tag_condv(w) {
        return one("CONDV", w);
    }
    if matches_tag_convw(w) || matches_tag_link_convw(w) {
        return one("CONVW", w);
    }
    if matches_tag_nieun_adnw(w) || matches_tag_adnw(w) || matches_tag_na_adnw(w) || matches_tag_quote_adnw(w) {
        return one("ADNW", w);
    }
    for &(suf, tag) in PARTICLES {
        if w.len() > suf.len() && w.ends_with(suf) {
            let stem = &w[..w.len() - suf.len()];
            let stem_last = stem.chars().next_back().unwrap();
            let stem_b = batchim(stem_last);
            let stem_pb = batchim_phonetic(stem_last);
            // 받침 없는 어간(한글·숫자) 뒤에는 조사 '과'가, 받침 있는 어간 뒤에는 조사 '와'가 결합할 수 없다 (#441, #11).
            if (suf == "과" && stem_pb == 0) || (suf == "와" && stem_pb > 0) {
                continue;
            }
            if (suf == "은" || suf == "는") && is_verb_end(stem_last) && !stem.ends_with('⟧') {
                return one("ADNW", w);
            }
            if suf == "은" && stem_b == 0 {
                return one("ADNW", w);
            }
            if suf == "을" && !stem.ends_with('⟧') {
                if is_verb_eul(stem) {
                    return one("ADNW", w);
                }
                // 적을(敵을) 이롭게 / 이익이 적을 때
                if stem == "적" {
                    return vec![("ADNW", w.to_string()), ("OBJ", stem.to_string())];
                }
            }
            // '누구든지'는 '모든 사람'을 뜻하는 주제어다. '또는'(CONJNO) 읽기를 함께 내면 뒤 명사와 묶는 쪽이
            // 더 싸서 주체가 사라진다. 나열('사람이든지 법인이든지')에는 두 읽기가 다 필요하다 (#43).
            if suf == "든지" && stem == "누구" {
                return one("TOP", stem);
            }
            if suf == "이든지" || suf == "든지" {
                return vec![("CONJNO", stem.to_string()), ("TOP", stem.to_string())];
            }
            if compound_top_alt(suf) {
                let top_stem = &w[..w.len() - '는'.len_utf8()];
                let mut alts = vec![(tag, stem.to_string()), ("TOP", top_stem.to_string())];
                alts.sort();
                return alts;
            }
            return if is_ambig_suf(suf) {
                if tag <= "N" {
                    vec![(tag, stem.to_string()), ("N", w.to_string())]
                } else {
                    vec![("N", w.to_string()), (tag, stem.to_string())]
                }
            } else {
                vec![(tag, stem.to_string())]
            };
        }
    }
    let Some(last) = w.chars().next_back() else {
        return one("N", w);
    };
    let ge_two = w.chars().nth(1).is_some();
    if ge_two && (matches!(last, '한' | '인' | '던') || batchim(last) == 8) {
        vec![("ADNW", w.to_string()), ("N", w.to_string())]
    } else if ge_two && matches!(last, '여' | '어' | '아' | '게' | '고' | '며') {
        vec![("CONVW", w.to_string()), ("N", w.to_string())]
    } else {
        one("N", w)
    }
}

// ================================================================ 6. 문법 (CFG)
pub const CASES: &[&str] = &[
    "TOP", "NOM", "OBJ", "DAT", "FROM", "UNTIL", "INS", "GEN", "CONJN", "COM", "CONJNO", "CONDW", "B",
];

pub struct Rl {
    pub lhs: String,
    pub rhs: Vec<String>,
    pub sem: String,
}

fn rules() -> Vec<Rl> {
    let mut g: Vec<Rl> = Vec::new();
    let mut r = |lhs: &str, rhs: &[&str], sem: &str| {
        g.push(Rl { lhs: lhs.into(), rhs: rhs.iter().map(|x| x.to_string()).collect(), sem: sem.into() })
    };
    for c in CASES {
        let w = if *c == "B" { "N" } else { c };
        let np = format!("NP_{c}");
        r(&np, &["Pre", w], "np_head");
        r(&np, &["NP_B", "CONJW", &np], "np_conj");
        if *c != "B" {
            let np_h = format!("NP_{c}_H");
            r(&np_h, &["Pre", w], "np_head");
            r(&np, &[&np_h, "CONJW", &np], "np_conj");
        }
        r(&np, &["NP_CONJN", &np], "np_conj2");
        r(&np, &["NP_CONJNO", &np], "np_conj2o");
        r(&np, &["NP_CONJNO", "CONJW", &np], "np_conj");
    }
    r("NP_GEN", &["NP_DAT_H", "CONJW", "NP_GEN"], "np_conj");
    r("NP_OBJ", &["NP_DAT_H", "CONJW", "NP_OBJ"], "np_conj");
    r("NP_B", &["NP_DAT_H", "CONJW", "NP_B"], "np_conj");
    r("NP_GEN", &["NP_UNTIL_H", "CONJW", "NP_GEN"], "np_until_conj");
    r("NP_OBJ", &["NP_UNTIL_H", "CONJW", "NP_OBJ"], "np_until_conj");
    r("NP_B", &["NP_UNTIL_H", "CONJW", "NP_B"], "np_until_conj");
    r("NP_UNTIL", &["NP_FROM_H", "CONJW", "NP_UNTIL"], "np_from_conj");
    r("Pre", &[], "empty");
    r("Pre", &["Pre", "NP_GEN"], "pre_gen");
    r("Pre", &["Pre", "RelCl"], "pre_rel");
    r("Pre", &["Pre", "ADNW"], "pre_adn");
    r("Pre", &["Pre", "DET"], "pre_adn");
    r("Pre", &["Pre", "N"], "pre_n");
    r("Pre", &["Pre", "CONDW_N"], "pre_condn");
    r("NP_B", &["Pre", "CONDW_N"], "np_head_condn");
    r("RelCl0", &["Args", "ADNW"], "relcl");
    r("RelCl", &["Args", "ADNW"], "relcl");
    r("RelCl", &["RelCl0", "CONJW", "RelCl"], "relcl_conj");
    r("Args", &[], "empty");
    r("Args", &["Args", "Arg"], "cons");
    for c in ["OBJ", "DAT", "FROM", "UNTIL", "INS", "NOM", "B"] {
        r("Arg", &[&format!("NP_{c}")], &format!("arg_{c}"));
    }
    r("Arg", &["Adv"], "id");
    r("Arg", &["ADVW"], "advw");
    r("Arg", &["NP_CONJN"], "arg_COM");
    r("Arg", &["NP_COM"], "arg_COM");
    r("Adv0", &["Args", "CONVW"], "adv");
    r("Adv0", &["RelCl", "CONVW"], "adv_rel");
    r("Adv0", &["ADVW"], "advw");
    r("Adv0", &["NP_COM", "ADVW"], "adv_com");
    r("Adv", &["Args", "CONVW"], "adv");
    r("Adv", &["RelCl", "CONVW"], "adv_rel");
    r("Adv", &["NP_COM", "ADVW"], "adv_com");
    r("Adv", &["Adv0", "CONJW", "Adv"], "adv_conj");
    r("Adv", &["Adv0", "CONJW", "ADVW"], "adv_conj");
    r("Adv", &["Adv0", "CONJW", "RelCl"], "adv_conj");
    r("Adv", &["NP_INS_H", "CONJW", "Adv"], "adv_ins_l");
    r("Adv", &["NP_INS_H", "CONJW", "ADVW"], "adv_ins_l");
    r("Adv", &["NP_DAT_H", "CONJW", "Adv"], "adv_dat_l");
    r("Adv", &["NP_DAT_H", "CONJW", "ADVW"], "adv_dat_l");
    r("Adv", &["NP_DAT_H", "CONJW", "NP_INS"], "adv_dat_ins");
    r("Adv", &["NP_INS_H", "CONJW", "NP_DAT"], "adv_ins_dat");
    r("Adv", &["Adv0", "CONJW", "NP_INS"], "adv_ins_r");
    r("Adv", &["Adv0", "CONJW", "NP_DAT"], "adv_dat_r");
    r("Adv", &["NP_CONJNO", "Adv"], "adv_conj2o");
    r("Adv", &["NP_B", "CONJW", "ADVW"], "adv_np_l");
    r("Adv", &["NP_B", "CONJW", "Adv"], "adv_np_l");
    r("Elems", &[], "empty");
    r("Elems", &["Elems", "Elem"], "cons");
    r("Elem", &["NP_TOP"], "subj");
    r("Elem", &["NP_NOM"], "nom");
    r("Elem", &["NP_OBJ"], "obj");
    r("Elem", &["NP_DAT"], "dat");
    r("Elem", &["NP_FROM"], "from");
    r("Elem", &["NP_UNTIL"], "until");
    r("Elem", &["NP_INS"], "ins");
    r("Elem", &["NP_B"], "bare");
    r("Elem", &["NP_CONJN"], "com");
    r("Elem", &["NP_COM"], "com");
    r("Elem", &["NP_CONJNO"], "conjno_elem");
    r("Elem", &["Cond"], "id_elem");
    r("Elem", &["Exc"], "id_elem");
    r("Elem", &["Adv"], "adv_elem");
    r("Elem", &["ADVW"], "advw_elem");
    r("Elem", &["RelCl"], "relcl_elem");
    r("Cond0", &["NP_CONDW"], "cond");
    r("Cond0", &["Args", "CONDV"], "condv");
    r("Cond", &["NP_CONDW"], "cond");
    r("Cond", &["Args", "CONDV"], "condv");
    r("Cond", &["Cond0", "CONJW", "Cond"], "cond_conj");
    r("Cond", &["Adv0", "CONJW", "Cond"], "cond_conj");
    r("Cond", &["NP_B", "CONJW", "Cond"], "cond_conj");
    r("Cond", &["NP_INS_H", "CONJW", "Cond"], "cond_conj");
    r("Exc", &["Args", "EXCW"], "exc");
    r("Exc", &["RelCl", "EXCW"], "exc_rel");
    r("S", &["Elems"], "sentence");
    r("S", &["CONJW", "Elems"], "sentence_conjw");
    r("ITEM", &["NP_B"], "item_np");
    r("ITEM", &["Cond"], "item_cond");
    r("ITEM", &["Elems"], "item_elems");
    g
}

/// 의미 연산 번호(`_sem_op_and_tag`)와 붙는 꼬리표.
pub const OP_EMPTY: u8 = 0;
pub const OP_ID1: u8 = 1;
pub const OP_TAG1: u8 = 2;
pub const OP_TAG2: u8 = 3;
pub const OP_CONS: u8 = 4;
pub const OP_PRE_TAG: u8 = 5;
pub const OP_NP_HEAD: u8 = 6;
pub const OP_NP_CONJ: u8 = 7;
pub const OP_RELCL: u8 = 8;
pub const OP_ADV: u8 = 9;
pub const OP_CONDV: u8 = 10;
pub const OP_EXC: u8 = 11;
pub const OP_ADV_REL: u8 = 12;
pub const OP_EXC_REL: u8 = 13;
pub const OP_ADV_CONJ: u8 = 14;
pub const OP_ADV_INS_L: u8 = 15;
pub const OP_ADV_INS_R: u8 = 16;
pub const OP_COND_CONJ: u8 = 17;
pub const OP_ADV_NP_L: u8 = 18;
pub const OP_ADV_DAT_L: u8 = 19;
pub const OP_ADV_DAT_R: u8 = 20;
pub const OP_ADV_DAT_INS: u8 = 21;
pub const OP_ADV_INS_DAT: u8 = 22;
pub const OP_ID2: u8 = 23;
pub const OP_ADV_COM: u8 = 24;
pub const OP_NP_JOSA_CONJ: u8 = 25;
pub const OP_RELCL_CONJ: u8 = 26;
pub const OP_ADV_CONJ2O: u8 = 27;
/// 딸린 말(`Arg`)로 쓰인 이름 덩이. 글로 바꿔 두어, 묶는 순서만 다른 같은 글이 K-최선 자리를 나눠 차지하지 않게 한다.
pub const OP_ARG_TEXT: u8 = 28;

fn sem_op_and_tag(name: &str) -> (u8, Option<String>) {
    match name {
        "empty" => (OP_EMPTY, None),
        "seq" | "id" | "id_elem" | "adv_elem" | "sentence" => (OP_ID1, None),
        "sentence_conjw" => (OP_ID2, None),
        _ if name.starts_with("arg_") => (OP_ARG_TEXT, Some(name[4..].to_string())),
        "advw" | "advw_elem" | "relcl_elem" => (OP_TAG1, Some("ADV".into())),
        "conjno_elem" => (OP_TAG1, Some("BARE".into())),
        "subj" | "nom" | "obj" | "dat" | "from" | "until" | "ins" | "bare" | "com" | "cond" => {
            (OP_TAG1, Some(name.to_uppercase()))
        }
        _ if name.starts_with("item_") => (OP_TAG1, Some(name.to_string())),
        "np_conj2" => (OP_TAG2, Some("and".into())),
        "np_conj2o" => (OP_TAG2, Some("or".into())),
        "cons" => (OP_CONS, None),
        "pre_gen" => (OP_PRE_TAG, Some("gen".into())),
        "pre_rel" => (OP_PRE_TAG, Some("rel".into())),
        "pre_adn" | "pre_n" | "pre_condn" => (OP_PRE_TAG, Some("adn".into())),
        "np_head" | "np_head_condn" => (OP_NP_HEAD, None),
        "np_conj" => (OP_NP_CONJ, None),
        "np_until_conj" => (OP_NP_JOSA_CONJ, Some("까지".into())),
        "np_from_conj" => (OP_NP_JOSA_CONJ, Some("부터".into())),
        "relcl" => (OP_RELCL, None),
        "relcl_conj" => (OP_RELCL_CONJ, None),
        "adv" => (OP_ADV, None),
        "condv" => (OP_CONDV, None),
        "exc" => (OP_EXC, None),
        "adv_rel" => (OP_ADV_REL, None),
        "exc_rel" => (OP_EXC_REL, None),
        "adv_conj" => (OP_ADV_CONJ, None),
        "adv_ins_l" => (OP_ADV_INS_L, None),
        "adv_ins_r" => (OP_ADV_INS_R, None),
        "adv_dat_l" => (OP_ADV_DAT_L, None),
        "adv_dat_r" => (OP_ADV_DAT_R, None),
        "adv_conj2o" => (OP_ADV_CONJ2O, None),
        "adv_dat_ins" => (OP_ADV_DAT_INS, None),
        "adv_ins_dat" => (OP_ADV_INS_DAT, None),
        "cond_conj" => (OP_COND_CONJ, None),
        "adv_np_l" => (OP_ADV_NP_L, None),
        "adv_com" => (OP_ADV_COM, None),
        _ => panic!("의미 함수 없음: {name}"),
    }
}

fn rule_cost(sem: &str) -> i32 {
    match sem {
        "bare" | "relcl_elem" | "conjno_elem" | "pre_condn" | "np_head_condn" => 2,
        "advw_elem" | "subj" | "nom" | "obj" | "dat" | "from" | "until" | "ins" | "com" | "adv_elem"
        | "id_elem" | "arg_B" | "cond_conj" | "adv_np_l" | "adv_dat_l" | "adv_dat_r" | "adv_dat_ins"
        | "adv_ins_dat" | "relcl_conj" | "adv_conj2o" => 1,
        _ => 0,
    }
}

/// 목적어의 임자를 어디서 살피는 규칙인가.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ObjCheck {
    None,
    /// 딸린 말을 하나 더 모은다(`Args → Args Arg`, `Elems → Elems Elem`).
    Cons,
    /// 딸린 말과 서술어를 묶는다(`RelCl → Args ADNW` 등).
    Pred,
}

/// 목적어를 받지 않는 말인가.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NoObj {
    No,
    Yes,
    /// 목적어가 바로 앞에 있을 때만 받는다.
    UnlessAdjacent,
}

/// 목적어를 받지 않는 `…하다` 의 어간(형용사와 자동사). `제출하다` 따위와 끝 글자로는 가를 수 없어 닫힌 목록으로 둔다.
const NO_OBJ_HADA: &[&str] = &[
    "원활", "부당", "적정", "안전", "명확", "성실", "분명", "적절", "신속", "부실", "현저", "공정", "균등", "건전", "정확",
    "명백", "편리", "심각", "충실", "긴급", "불리", "유리", "과다", "과도", "위험", "용이", "정당", "투명", "적법", "동일",
    "곤란", "가능", "불가능", "적합", "부적합", "상세", "엄격", "엄정", "철저", "공평", "평등", "문란", "완전", "간편",
    "간결", "견고", "청결", "선명", "온전", "타당", "합당", "충분", "불충분", "불편", "쾌적", "다양", "풍부", "균일",
    "유사", "특별", "불투명", "불명확", "부적절", "부적정", "불공정", "불성실", "허술", "소홀", "필요", "불필요", "중요",
    "중대", "상당", "일정", "특수", "해당", "속", "종사", "근무", "재직", "소재", "존재", "발생", "거주", "참석", "출석",
];

/// 용언을 이름으로 바꾼 말인가(`착공하기`·`보직함`·`갖추었음`·`충족하는지`). 이런 말은 제 목적어를 받는다.
pub fn is_verbal_noun(w: &str) -> bool {
    const ENDS: &[&str] = &[
        "하기", "되기", "받기", "않기", "얻기", "막기", "듣기", "돕기", "높이기", "줄이기", "시키기", "추기", "마치기", "거치기",
        "미치기", "리기", "우기", "하지", "되지", "받지", "추지", "치지", "넘지", "두지", "하고자", "받고자", "여야", "해야",
        "아야", "어야", "춰야", "쳐야", "려야", "였음", "었음", "았음", "있음", "없음", "않음", "받음",
        "는지", "은지", "인지", "한지", "할지", "는가", "인가",
    ];
    const HAM_NOUNS: &[&str] = &["포함", "보관함", "우편함", "사서함", "투표함", "군함", "결함"];
    ENDS.iter().any(|e| w.ends_with(e)) || (w.ends_with('함') && !HAM_NOUNS.iter().any(|n| w.ends_with(n)))
}

/// 동작이 아니라 상태·때·자리·근거를 나타내어 목적어를 받지 않는 말.
pub fn no_object(w: &str) -> NoObj {
    if matches!(w, "따라" | "따른" | "따라서" | "따라서는") {
        return NoObj::UnlessAdjacent;
    }
    let closed = matches!(
        w,
        "없이" | "관계없이" | "상관없이" | "의하여" | "의하여는" | "의한" | "의거하여" | "기초하여" | "근거하여" | "비추어"
            | "관하여" | "관하여는" | "관하여만" | "관해서는" | "관해서만" | "관한"
            | "대하여" | "대하여는" | "대하여만" | "대하여서만" | "대해" | "대해만" | "대해서" | "대해서는" | "대해서만" | "대한"
            | "관련하여는" | "관련하여서는" | "관련해서" | "관련해서는" | "한하여" | "해당하는" | "불구하고"
            | "이내에" | "이외에" | "외에" | "내에" | "후에" | "전에" | "전까지" | "이후에" | "동안" | "동안에" | "사이에"
            | "범위에서" | "범위에서는" | "있어" | "있어서" | "있어서는" | "있는" | "없는"
            | "쉽게" | "어렵게" | "크게" | "작게" | "높게" | "낮게" | "적게" | "다르게" | "새롭게" | "자유롭게" | "위태롭게"
    );
    let passive = ["된", "되는", "될", "되어", "되며", "되면", "되도록", "되게", "되던"].iter().any(|s| w.ends_with(s));
    let hada = ["하게", "한", "하여", "하면", "하거나", "하고", "하며", "하도록", "할", "하는", "하던"]
        .iter()
        .any(|e| w.strip_suffix(e).is_some_and(|s| NO_OBJ_HADA.contains(&s)));
    if closed || passive || hada || is_rieul_noun(w) { NoObj::Yes } else { NoObj::No }
}

pub struct Tables {
    pub grammar: Grammar,
    pub sym_id: HashMap<String, usize>,
    pub cost: Vec<i32>,
    pub op: Vec<u8>,
    pub tag: Vec<Option<String>>,
    pub obj_check: Vec<ObjCheck>,
}

pub const K: usize = 12;

pub static TABLES: LazyLock<Tables> = LazyLock::new(build);

fn build() -> Tables {
    let g = rules();
    let nonterm: BTreeSet<&str> = g.iter().map(|r| r.lhs.as_str()).collect();
    let mut terms: BTreeSet<&str> = g.iter().flat_map(|r| r.rhs.iter().map(|x| x.as_str())).filter(|x| !nonterm.contains(x)).collect();
    terms.extend(PARTICLES.iter().map(|p| p.1));
    terms.extend([
        "CONJW", "N", "CONVW", "ADVW", "ADNW", "DET", "EXCW", "CONDW", "CONDW_N", "CONDV", "FROM", "UNTIL", "COM",
    ]);
    let all: Vec<&str> = terms.iter().chain(nonterm.iter()).copied().collect();
    assert!(
        all.len() <= u64::BITS as usize,
        "문법 기호 수({})가 u64 비트마스크 상한(64)을 초과함",
        all.len()
    );
    let sym_id: HashMap<String, usize> = all.iter().enumerate().map(|(i, s)| (s.to_string(), i)).collect();
    // NULLABLE 고정점
    let mut nullable: BTreeSet<&str> = BTreeSet::new();
    loop {
        let mut ch = false;
        for r in &g {
            if !nullable.contains(r.lhs.as_str()) && r.rhs.iter().all(|x| nullable.contains(x.as_str())) {
                nullable.insert(&r.lhs);
                ch = true;
            }
        }
        if !ch {
            break;
        }
    }
    let (mut nt_mask, mut null_mask) = (0u64, 0u64);
    for nt in &nonterm {
        nt_mask |= 1 << sym_id[*nt];
        if nullable.contains(nt) {
            null_mask |= 1 << sym_id[*nt];
        }
    }
    let mk = |req: &dyn Fn(&Rl) -> u64| -> Vec<Rule> {
        g.iter().map(|r| Rule { lhs: sym_id[&r.lhs], rhs: r.rhs.iter().map(|x| sym_id[x]).collect(), req: req(r) }).collect()
    };
    let els = Some(sym_id["Elems"]);
    let args = Some(sym_id["Args"]);
    let limits = Limits { max_len: 128, ..Limits::default() };
    let tmp = Grammar::new(all.len(), nt_mask, null_mask, mk(&|_| 0), els, args, limits).expect("문법");
    let sr = ksem_earley::sym_req(&tmp);
    let grammar = Grammar::new(all.len(), nt_mask, null_mask,
        mk(&|r| r.rhs.iter().fold(0u64, |a, x| a | sr[sym_id[x]])), els, args, limits).expect("문법");
    let mut cost = vec![];
    let mut op = vec![];
    let mut tag = vec![];
    for r in &g {
        cost.push(rule_cost(&r.sem));
        let (o, t) = sem_op_and_tag(&r.sem);
        op.push(o);
        tag.push(t);
    }
    let obj_check = g
        .iter()
        .map(|r| match r.sem.as_str() {
            "cons" => ObjCheck::Cons,
            "relcl" | "adv" | "condv" | "exc" => ObjCheck::Pred,
            _ => ObjCheck::None,
        })
        .collect();
    Tables { grammar, sym_id, cost, op, tag, obj_check }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::py::re;
    use fancy_regex::Regex;

    const CONJW_REF: &[&str] = &["및", "또는", "그리고", "혹은", "내지", "및/또는", "또한"];
    const NOUN_NA_REF: &[&str] = &["하나", "어느하나", "이와", "가나", "보스니아-헤르체고비나", "보스니아·헤르체고비나"];
    const ATOMIC_NOUNS_REF: &[&str] = &["이상", "이하", "초과", "미만", "중과", "결과", "경과", "마을", "가을", "겨울"];
    const CONVW_REF: &[&str] = &[
        "따라", "의하여", "관하여", "대하여", "위하여", "통하여", "거쳐", "갈음하여", "포함하여", "따라서", "없이",
        "관계없이", "상관없이", "관련하여는", "관련하여서는", "관련해서", "관련해서는",
        "이내에", "협의하여", "받아", "얻어", "의거하여", "기초하여", "근거하여", "이외에", "외에", "내에", "후에", "전에",
        "전까지", "이후에", "동안", "동안에", "사이에", "범위에서", "범위에서는", "한하여", "한정하여", "비추어", "불과하고",
        "대해서는", "대하여는", "관하여는", "관해서는", "의하여는", "따라서는", "있어서는", "있어서", "벗어나", "지나",
        "위하여만", "위하여서만", "위해서", "위해서만", "위해", "위해만", "대하여만", "대하여서만", "대해서", "대해서만", "대해", "대해만", "관하여만", "관해서만", "통해", "통해서", "있어",
    ];
    const ADVW_REF: &[&str] = &[
        "즉시", "미리", "지체", "함께", "더불어", "아울러", "나란히", "달리", "별도로", "따로", "직접", "다시", "각각", "모두", "같이", "매년", "매월", "매일",
        "지체없이", "지체 없이", "반드시", "우선", "우선적으로", "최대한", "성실히", "공정하게", "신속히", "신속하게", "또한", "하여금",
        "다만", "다시", "이미", "계속", "계속하여", "특히", "항상", "수시로", "정기적으로", "적극", "적극적으로", "서로", "상호",
        "언제나", "그러나", "그러므로",
        "누구에게나", "어디서나", "어디에나", "어디까지나", "어느때나", "얼마나", "너무나", "더구나",
    ];
    const DETW_REF: &[&str] = &["그", "이", "각", "해당", "모든", "어느", "다음", "당해", "동", "본", "매", "전", "위", "아래", "같은", "다른", "기타"];
    const ADNW_REF: &[&str] = &["따른", "의한", "관한", "대한", "위한", "해당하는", "규정된", "정하는", "정한", "새로운", "필요한", "일정한", "적합한", "정당한", "상당한", "현저한", "중대한"];
    const ADNW_EXACT_REF: &[&str] = &["한", "할", "된", "될", "인", "하는", "되는", "받은", "있는", "없는"];
    const ADN_EUN_EXACT_REF: &[&str] = &["적은", "입은", "남은", "작은", "심은", "잡은", "묻은", "검은", "닫은", "믿은", "얹은", "갚은", "업은", "담은", "젖은", "죽은"];
    const VERB_END_REF: &str = "하되있없받않같많높낮좋넓좁얻잃맞갖찾넣놓읽붙맡끊쌓앉늦짧얕낡젊늙깊굵붉맑밝옳싫씻닦맺찍밟잦얇묶넘";
    const AMBIG_SUF_REF: &[&str] = &["이", "가", "과", "와", "도", "만", "로", "의"];

    static EXCW_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(r"(?:불구하고|제외하고(?:는)?|제외하며|제외한다|외에(?:는|도)?|아니하고는|않고는)$"));
    static CONDW_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:\S*?)(?:경우|때)(?:에는|에도|에만|에|는|에서도)?$"));
    static CONDW_STRIP_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(r"(?:에는|에도|에만|에|는|에서도)$"));
    static TAG_CONDV_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(r"(?:하면|되면|있으면|없으면|으면|이면|거든|려면|아니하면|않으면)$"));
    static TAG_CONVW_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(r"(?:하여|되어|하여서|하고서|하며|하면서|되며|도록|하게|되게|함으로써|하지\s*아니하고|(?<=\S)(?<![선증근퇴제철전검논관구탈과동])거나|[가-힣]+으나|(?:아니|가능|불가피|필요|적합|상당|충분|유효|명백|타당|달리|그러|정당|동일|유사|불가능|곤란|미흡)하나|(?:어긋|나타|드러|만|떠|태어|일어|벗어|살아|되살아|생겨|지|끝)나|(?:하|되|있|없)든지|^이든지)$"));
    static TAG_ADNW_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(r"(?:하려는|되려는|으려는|하는|되는|있는|없는|받는|않는|아니하는|하던|되던|된|될|하였던|아니한|않은)$"));
    static TAG_NA_ADNW_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(
        r"^(?:끝|지|어긋|만|나타|드러|일어|벗어|태어|늘어|불어|살아|깨어|피어|솟아|생겨|물러|밀려|끌려|쫓겨|빠져|흘러|새어|배어|묻어|튀어|번져|퍼져|거듭|생각|기억|고장|사고|바닥|조각|빛|소리|냄새)(?:나는|나던)$"
    ));
    static TAG_QUOTE_ADNW_RX_REF: LazyLock<Regex> = LazyLock::new(|| re("[\"\u{201d}\u{2019}'」』⟩〉》»⟧](?:이라는|라는)$"));
    static TAG_LINK_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(r"(?:(?:하|되|두|적|받|이|으)되|면서),?$"));
    static TAG_LINK_COMMA_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(
        r"(?:며|(?:하여|되어)|하여서|하고서|도록|[하되]게|함으로써|하지\s*아니하고|(?<=\S)(?<![선증근퇴제철전검논관구탈과동])거나|[가-힣]+으나|(?:아니|가능|불가피|필요|적합|상당|충분|유효|명백|타당|달리|그러|정당|동일|유사|불가능|곤란|미흡)하나|(?:어긋|나타|드러|만|떠|태어|일어|벗어|살아|되살아|생겨|지|끝)나|(?:하|되|있|없)든지|^이든지|[하되두받듣적내니리이우주지찍추치키히긋있없않얻넣놓맺묻]고)$"
    ));
    static TAG_NIEUN_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(
        r"(?:[갖맞낮늦멈감]춘|가진|지닌|[마거끼합해다그]친|[입밝맞]힌|저지른|치른|시킨|일으킨|벗어난|태어난|나타난|[버빌알내늘]린|빌려준|내준|알려준|낸|없앤|세운|바꾼|거둔|[넘맡옮남숨]긴|[높줄붙들]인|가져온|정해진|정하여진|이루어진|주어진|만들어진)$|^(?:뺀|둔|쓴|미친|만든|올린|열린)$"
    ));
    static TAG_HAN_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(r"(?:한|인|던)$"));
    static TAG_CONV_SHORT_RX_REF: LazyLock<Regex> = LazyLock::new(|| re(r"(?:여|어|아|게|고|며)$"));

    fn compute_tags_regex_ref(w: &str) -> Vec<(&'static str, String)> {
        if w == "또한" || w == "그리고" {
            return vec![("ADVW", w.to_string()), ("CONJW", w.to_string())];
        }
        if CONJW_REF.contains(&w) { return one("CONJW", w); }
        if NOUN_NA_REF.contains(&w) || ATOMIC_NOUNS_REF.contains(&w) { return one("N", w); }
        let box_stripped = w.trim_matches(['│', '┌', '┐', '└', '┘', '├', '┤', '┬', '┴', '┼', '─']);
        if box_stripped != w && ATOMIC_NOUNS_REF.contains(&box_stripped) {
            return one("N", w);
        }
        if CONVW_REF.contains(&w) { return one("CONVW", w); }
        if ADVW_REF.contains(&w) { return one("ADVW", w); }
        if w == "한" || w == "인" { return vec![("ADNW", w.to_string()), ("N", w.to_string())]; }
        if ADNW_EXACT_REF.contains(&w) || ADN_EUN_EXACT_REF.contains(&w) { return one("ADNW", w); }
        if w == "누구나" { return vec![("ADVW", w.to_string()), ("N", w.to_string())]; }
        if w == "각" { return vec![("ADVW", w.to_string()), ("DET", w.to_string())]; }
        if matches!(w, "전" | "기타" | "아래" | "위" | "이" | "그" | "본" | "다음" | "동") {
            return vec![("DET", w.to_string()), ("N", w.to_string())];
        }
        if matches!(w, "같은" | "다른") {
            return vec![("ADNW", w.to_string()), ("DET", w.to_string())];
        }
        if DETW_REF.contains(&w) { return one("DET", w); }
        if ADNW_REF.contains(&w) { return one("ADNW", w); }
        if py::is_match(&EXCW_RX_REF, w) { return one("EXCW", w); }
        if w == "경우" || w == "때" { return vec![("CONDW", w.to_string()), ("CONDW_N", w.to_string())]; }
        if py::is_match(&CONDW_RX_REF, w) {
            let stripped = py::sub(&CONDW_STRIP_RX_REF, w, "", 0);
            if is_lexical_time_case_noun(&stripped) {
                if stripped == w {
                    return vec![("CONDW", stripped), ("N", w.to_string())];
                }
                if w.ends_with("에는") {
                    let base_stem = &w[..w.len() - '는'.len_utf8()];
                    return vec![
                        ("CONDW", stripped.clone()),
                        ("DAT", stripped),
                        ("TOP", base_stem.to_string()),
                    ];
                }
                if w.ends_with('는') {
                    let base_stem = &w[..w.len() - '는'.len_utf8()];
                    return vec![("CONDW", stripped), ("TOP", base_stem.to_string())];
                }
                if w.ends_with('에') {
                    return vec![("CONDW", stripped.clone()), ("DAT", stripped)];
                }
            }
            return vec![("CONDW", stripped)];
        }
        if py::is_match(&TAG_CONDV_RX_REF, w) { return one("CONDV", w); }
        if py::is_match(&TAG_CONVW_RX_REF, w) || py::is_match(&TAG_LINK_RX_REF, w) { return one("CONVW", w); }
        if let Some(b) = w.strip_suffix(',') {
            if CONVW_REF.contains(&b) || (py::is_match(&TAG_LINK_COMMA_RX_REF, b) && b != "그리고") { return one("CONVW", w); }
        }
        if py::is_match(&TAG_NIEUN_RX_REF, w) { return one("ADNW", w); }
        if py::is_match(&TAG_ADNW_RX_REF, w)
            || py::is_match(&TAG_NA_ADNW_RX_REF, w)
            || py::is_match(&TAG_QUOTE_ADNW_RX_REF, w)
        {
            return one("ADNW", w);
        }
        let mut out: BTreeSet<(&'static str, String)> = BTreeSet::new();
        let wl = py::clen(w);
        let mut broke = false;
        for &(suf, tag) in PARTICLES {
            if wl > py::clen(suf) && w.ends_with(suf) {
                let stem = &w[..w.len() - suf.len()];
                let stem_last = stem.chars().last().unwrap();
                let stem_pb = batchim_phonetic(stem_last);
                if (suf == "과" && stem_pb == 0) || (suf == "와" && stem_pb > 0) {
                    continue;
                }
                if (suf == "은" || suf == "는") && VERB_END_REF.contains(stem_last) && !stem.ends_with('⟧') {
                    return one("ADNW", w);
                }
                if suf == "은" && batchim(stem_last) == 0 {
                    return one("ADNW", w);
                }
                if suf == "을" && !stem.ends_with('⟧') {
                    if batchim(stem_last) == 20
                        || VERB_END_REF.contains(stem_last)
                        || ["입", "믿", "남", "들", "덮", "막", "갚"].contains(&stem)
                    {
                        return one("ADNW", w);
                    }
                    if stem == "적" {
                        return vec![("ADNW", w.to_string()), ("OBJ", stem.to_string())];
                    }
                }
                out.insert((tag, stem.to_string()));
                if (suf == "이든지" || suf == "든지") && w != "누구든지" {
                    out.insert(("CONJNO", stem.to_string()));
                }
                if compound_top_alt(suf) {
                    out.insert(("TOP", w[..w.len() - '는'.len_utf8()].to_string()));
                }
                if AMBIG_SUF_REF.contains(&suf) {
                    out.insert(("N", w.to_string()));
                }
                broke = true;
                break;
            }
        }
        if !broke {
            let Some(last) = w.chars().last() else {
                out.insert(("N", w.to_string()));
                return out.into_iter().collect();
            };
            if wl >= 2 && (py::is_match(&TAG_HAN_RX_REF, w) || batchim(last) == 8) {
                out.insert(("ADNW", w.to_string()));
                out.insert(("N", w.to_string()));
            } else if wl >= 2 && py::is_match(&TAG_CONV_SHORT_RX_REF, w) {
                out.insert(("CONVW", w.to_string()));
                out.insert(("N", w.to_string()));
            } else {
                out.insert(("N", w.to_string()));
            }
        }
        out.into_iter().collect()
    }

    #[test]
    fn compute_tags_dfa_matches_legacy_regex_zero_diff() {
        let mut words: std::collections::HashSet<String> = std::collections::HashSet::new();
        for list in [
            CONJW_REF, NOUN_NA_REF, CONVW_REF, ADVW_REF, DETW_REF, ADNW_REF, ADNW_EXACT_REF, ADN_EUN_EXACT_REF,
        ] {
            for &w in list {
                words.insert(w.to_string());
            }
        }
        let sentences_txt = include_str!("../../../tests/sentences.txt");
        for line in sentences_txt.lines() {
            let clean_line = crate::lexer::clean(line, false);
            for w in py::split_ws(&clean_line) {
                words.insert(w.to_string());
            }
            let lx = crate::lexer::lex_refs(&clean_line, None);
            for w in py::split_ws(&lx.s) {
                words.insert(w.to_string());
            }
        }
        let stems = [
            "", "가", "각", "간", "갈", "감", "갑", "강", "선", "증", "근", "퇴", "제", "철", "전", "검", "논",
            "관", "구", "탈", "과", "동", "주", "하", "되", "있", "없", "받", "않", "같", "높", "낮", "좋",
            "법령", "위원회", "대통령령", "신청인", "행정청", "시설물", "제1항", "⟦R0⟧", "⟦E0⟧",
            "\"기준\"", "”허가”", "’승인’", "'시설'", "「법」", "『영』", "⟨항⟩", "〉호〉", "》목》", "»조»",
            "경우", "때", "때문", "이경우", "그때", "경우에경우", "하지", "하지 ", "배려",
        ];
        let tails = [
            "", "불구하고", "제외하고", "제외하고는", "제외하며", "제외한다", "외에", "외에는", "외에도",
            "아니하고는", "않고는", "경우", "때", "에는", "에도", "에만", "에", "는", "에서도",
            "경우에는", "경우에도", "경우에만", "경우에", "경우는", "경우에서도", "때에는", "때는", "때에서도",
            "하면", "되면", "있으면", "없으면", "으면", "이면", "거든", "려면", "아니하면", "않으면",
            "하여", "되어", "하여서", "하고서", "하며", "하면서", "되며", "도록", "하게", "되게", "함으로써",
            "아니하고", "하지아니하고", "하지 아니하고", "거나", "려는", "하려는", "되려는", "으려는",
            "하는", "되는", "있는", "없는", "받는", "않는", "아니하는", "하던", "되던", "된", "될",
            "하였던", "아니한", "않은", "이라는", "라는", "한", "인", "던", "을", "를", "은", "이", "가",
            "과", "와", "도", "만", "로", "의", "으로", "에서", "에서는", "으로부터", "여", "어", "아", "게", "고", "며",
            "든지", "이든지", "하고,", "하며,", "하여,", "하되", "두되,", "거나,", "으며,", "이고,", "보고,", "신고,", "고,", "따라,",
            "받고,", "그리고,", "면서", "빌려", "고려", "하려", "갖춘", "가진", "마친", "시킨", "기관", "장관", "해진", "정해진", "올린",
        ];
        for s in stems {
            for t in tails {
                let cand = format!("{s}{t}");
                if !cand.is_empty() {
                    words.insert(cand);
                }
            }
        }
        // 한글 음절 받침 0..27 대표 음절 전수 조합
        for offset in 0..56u32 {
            let ch = char::from_u32(0xAC00 + offset).unwrap();
            words.insert(ch.to_string());
            words.insert(format!("법{ch}"));
            words.insert(format!("법{ch}은"));
            words.insert(format!("법{ch}는"));
            words.insert(format!("{ch}거나"));
        }
        assert!(words.len() >= 5_000);
        for w in &words {
            assert_eq!(
                compute_tags(w),
                compute_tags_regex_ref(w),
                "compute_tags 불일치: w={w:?}"
            );
        }
    }

    #[test]
    #[ignore = "50만 고유 어절 대량 전수 벤치마크 및 0-Diff 검증 (--ignored --release)"]
    fn compute_tags_500k_unique_words_zero_diff_and_speedup() {
        let mut words: Vec<String> = Vec::with_capacity(560_000);
        let prefixes = [
            "행정", "재정", "안전", "환경", "국토", "세무", "금융", "교육", "보건", "복지",
            "산업", "통상", "자원", "고용", "노동", "여성", "가족", "문화", "체육", "관광",
            "농림", "축산", "식품", "해양", "수산", "국방", "외교", "통일", "법무", "인사",
            "과학", "기술", "정보", "통신", "중소", "벤처", "소방", "경찰", "특허", "관세",
        ];
        let mids: Vec<char> = (0..320u32).map(|i| char::from_u32(0xAC00 + i * 19).unwrap()).collect();
        let endings = [
            "", "은", "는", "이", "가", "을", "를", "의", "에", "에서", "에서는", "에게", "으로", "로",
            "로서", "로써", "와", "과", "도", "만", "부터", "까지", "이나", "나", "경우에는", "경우에도",
            "때에는", "제외하고는", "불구하고", "하면", "되면", "있으면", "하여", "되어", "함으로써",
            "하지아니하고", "거나", "하는", "되는", "하려는", "아니한", "\"이라는", "」라는", "한", "할", "고", "며",
        ];
        'outer: for p in prefixes {
            for &m1 in &mids {
                for &e in &endings {
                    words.push(format!("{p}{m1}{e}"));
                    if words.len() >= 560_000 {
                        break 'outer;
                    }
                }
            }
        }
        for (i, ch) in (0xAC00u32..0xD7A3).enumerate() {
            if words.len() >= 520_000 {
                break;
            }
            let c = char::from_u32(ch).unwrap();
            words.push(format!("제{i}호{c}{}", endings[i % endings.len()]));
        }
        words.sort();
        words.dedup();
        assert!(words.len() >= 500_000, "고유 어절 수 부족: {}", words.len());

        let t_ref = std::time::Instant::now();
        let mut ref_sum = 0usize;
        for w in &words {
            ref_sum += compute_tags_regex_ref(w).len();
        }
        let d_ref = t_ref.elapsed();

        let t_dfa = std::time::Instant::now();
        let mut dfa_sum = 0usize;
        for w in &words {
            dfa_sum += compute_tags(w).len();
        }
        let d_dfa = t_dfa.elapsed();
        assert_eq!(dfa_sum, ref_sum);

        for w in &words {
            assert_eq!(compute_tags(w), compute_tags_regex_ref(w), "500k 불일치: {w:?}");
        }
        eprintln!(
            "compute_tags 500k unique words ({}): legacy_regex={:.1}ms, static_dfa={:.1}ms, speedup={:.2}x",
            words.len(),
            d_ref.as_secs_f64() * 1000.0,
            d_dfa.as_secs_f64() * 1000.0,
            d_ref.as_secs_f64() / d_dfa.as_secs_f64().max(1e-9),
        );
    }

    #[test]
    fn issue_5_particle_ideunji_and_empty_word_controls() {
        // 양성 대조: 받침 있는 어간 + '이든지'는 '든지'에 가려지지 않고 어간 '사람'과 CONJNO·TOP 대안을 모두 방출한다.
        assert_eq!(
            compute_tags("사람이든지"),
            vec![("CONJNO", "사람".to_string()), ("TOP", "사람".to_string())]
        );
        // '누구든지'는 나열이 아니라 주제어이므로 TOP 하나만 낸다. #5 는 CONJNO 도 정답으로 고정했으나,
        // 그러면 뒤 명사와 '또는'으로 묶여 규범의 주체가 사라진다 (#43).
        assert_eq!(compute_tags("누구든지"), vec![("TOP", "누구".to_string())]);
        assert_eq!(compute_tags("누구든지"), compute_tags_regex_ref("누구든지"));
        // 음성 대조: 어절 자체가 '이든지', '거나', 또는 빈 문자열이어도 패닉/오분류 없이 처리되고 레퍼런스와 일치한다.
        assert_eq!(compute_tags("하든지"), vec![("CONVW", "하든지".to_string())]);
        assert_eq!(compute_tags("이든지"), vec![("CONVW", "이든지".to_string())]);
        assert_eq!(compute_tags("거나"), vec![("CONJNO", "거".to_string())]);
        assert_eq!(compute_tags(""), compute_tags_regex_ref(""));
        assert_eq!(compute_tags("이든지"), compute_tags_regex_ref("이든지"));
        assert_eq!(compute_tags("거나"), compute_tags_regex_ref("거나"));
        // 선행 공백 " 거나"는 레퍼런스 정규식 동작과 일치하며 CONVW 오분류를 방지한다.
        assert_eq!(compute_tags(" 거나"), compute_tags_regex_ref(" 거나"));
        assert!(TABLES.sym_id.len() <= u64::BITS as usize);
    }
}
