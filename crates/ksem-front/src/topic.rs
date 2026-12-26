//! 한 문장 안에서 뒤 절이 앞 절의 주제(은·는)를 이어받는 규칙(#47).
//!
//! `군인등은 진료에 협조하여야 하며, 의료행위를 방해하여서는 아니 된다.` 의 뒤 절은 주체가 비어 있지만 뜻은
//! `군인등` 이다. 틀리게 채우면 없는 의무를 만들어 내므로, 확실한 꼴만 채우고 나머지는 빈 채로 둔다.
//! 채운 IR 에는 `subj_from`(주제가 있던 절 번호)을 붙여 원문에 있던 주체와 구분한다.
use crate::grammar::compute_tags;
use crate::lexer::lex_refs;
use crate::py::{self, re, split_ws, V};
use fancy_regex::Regex;
use std::sync::LazyLock;

/// 행위자로 볼 수 있는 머리말의 끝. 여기 없으면(임기·효과·서류 …) 이어받지 않는다.
static AGENT_RX: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?:장|자|관|청|위원|공무원|직원|임원|교원|의원|회원|조합원|종업원|사원|선원|요원|교직원|인|주|사|감|회|국가|정부|국민|누구|사람",
        r"|시민|주민|농민|어민|군민|도민|면민|거래처|객",
        r"|법원|병원|학원|대학원|기술원|연구원|감사원|감독원|인증원|평가원|진흥원|정보원|개발원|관리원|교육원|연수원|보건원|의료원|조합|단체|기관|부처|부서|관서|관공서|경찰서|소방서|세무서|업체|은행|은행원",
        r"|본부|사업부|집행부|사업소|사무소|연구소|영업소|출장소|보건소|검역소|관리소|상담소|진료소|검사소|관측소|등기소|파출소|교도소|구치소|분소|지소|지구대|본점|지점|지부|팀",
        r"|공단|재단|사업단|추진단|기획단|지원단|조사단|점검단|평가단|자문단|실사단|심사단|검증단|연구단|운영단|관리단|대표단|사절단|선수단|봉사단|감시단|단속단|기동단|대책단|실무단|구조단",
        r"|전담반|점검반|조사반|대책반|실무반|지원반|단속반|기동반|근무반|작업반|상황반|수사반|감시반|통제반|대응반|복구반|구조반|구호반|운영반|관리반",
        r"|기획실|담당실|비서실|상황실|종합상황실|대변인실|감사관실|감사실|법무실|총무실|홍보실|보안실|안전실|관리실|운영실|행정실|지원실|조정실|정책실|심사실|조사실|분석실|전략실|혁신실",
        r"|당사국|회원국|체약국|협약국|가맹국|참가국|수출국|수입국|출신국|상대국|이사국|의장국|주재국|접수국|파견국|사무국|기획국|총무국|행정국|재정국|관리국|운영국|조사국|심사국|감사국|수사국|정보국|보안국|안전국|방재국|우체국|방송국|약국|당국",
        r"|총무과|기획과|행정과|인사과|재무과|회계과|세무과|법무과|민원과|감사과|조사과|수사과|보안과|안전과|관리과|운영과|지원과|지도과|감독과|시설과|건축과|토목과|환경과|위생과|복지과|문화과|교육과|교무과|담당과|소관과|관계과|주무과",
        r"|군수|총리|대통령|선장|경찰|군인|학교|대학|거래소|금고|센터|기업|담당|서기|관리)$"
    ))
});
/// 끝은 같지만 행위자가 아닌 말.
static NOT_AGENT_RX: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?:포장|공장|매장|저장|연장|통장|주장|훈장|인장|대장|현장|시설장|농장|휘장|표장|증서장|게시장|작업장|사업장|도축장|경기장|주차장|영업장|영장|광장",
        r"|투자|출자|융자|하자|문자|전자|이자|격자|의자|상자|숫자|한자|증자|감자|물자",
        r"|정관|보관|이관|주관|소관|신청|요청|시청|청구|공청회|설명회|기회|대회|품평회|승인|확인|할인|원인|날인|부인|용인|공인|요인",
        r"|조사|심사|행사|공사|기사|검사|감사|종사|농사|의사|인사|유사|봉사|답사|수사|군사|제사|복사|고사|등사",
        r"|경감|삭감|마감|주주|거주|이주|발주|수주|상주|우주|제주|음주|납부서|교부서|송부서|배부서|환부서|첨부서|버팀|스팀)$"
    ))
});
/// 위의 말 가운데 홀로 쓰이면 사람이나 기관인 것.
static AGENT_ALONE_RX: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:군|특별|담당|주임)?검사|(?:상임|비상임)?감사|공사|(?:한국|대한)\S*공사|의사|한의사|치과의사|수의사|주주|(?:\S*특별|\S*광역|\S*특별자치)?시청)$",
    )
});

/// 주제가 목적어의 뜻으로 쓰이는 앞 절(`위원은 … 중에서 위촉하며`). 뒤 절의 행위자를 알 수 없다.
static PATIENT_VERB_RX: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:위촉|임명|임용|선임|선출|지명|지정|해임|해촉|파견|선발|채용|고용|추천|선정|구성|제외|포함|배치|호선|겸임|겸직|보임|임면|제청|선거|구분|처벌|면제)(?:하|되)?$",
    )
});

/// 행위자가 주체일 수 없는 뒤 절의 서술어: 피동(`되어야`·`될 수`), 있음·없음, 지정사, 정도를 견주는 말.
static STATE_PRED_RX: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?:되어야|돼야|어져야|아져야|여져야|있어야|없어야|이어야|[^하되]여야|되어서는|돼서는|초과하여야|초과해서는|초과하여서는)\s*(?:한다|합니다|함|아니|안)",
        r"|(?:될|초과할|해당할|이를|미칠|있을|없을|어질|아질)\s*수\s*(?:있|없)|(?:되지|초과하지|해당하지)\s*(?:못한다|못함|아니할\s*수|않을\s*수)"
    ))
});

/// 이·가 로 끝나지만 주격이 아닌 어절.
static NOT_NOM_RX: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"^(?:이|가)$|(?:국가|허가|인가|평가|추가|증가|대가|참가|휴가|단가|전문가|물가|원가|정가|시가|주가|작가|유가|등가|불가|인허가|감정가|저가|고가|염가|부가|여가",
        r"|차이|사이|높이|길이|넓이|깊이|같이|없이|많이|어린이|굳이|더욱이|일일이|틀림없이|종이|나이|놀이|먹이|이이|둘레길이|폐이|유이)$"
    ))
});

/// 제재금을 부과·징수하는 처분 주체가 될 수 있는 머리말의 끝(행정청·법원 등).
/// `장`·`관` 접미사만으로는 조합장·협회장·경찰관까지 처분 주체가 되므로, 실제 처분 주체 꼴만 열거한다.
/// 사업자·신청인 같은 처분 대상 쪽 주제는 뒤 절의 부과 주체가 될 수 없다. 애매한 꼴은 비워 둔다.
static AUTHORITY_RX: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:시장|군수|구청장|청장|처장|서장|장관|도지사|교육감|감사원장|법원장|청|위원회|법원|정부|국가|총리|대통령)$",
    )
});

/// 제재 명칭. 뒤 절에 이 말과 능동 처분 동사가 함께 있으면 처분 주체가 따로 있는 절로 본다.
/// `제재`는 `제재금`·`제재처분`을, `징계`는 `징계처분`을 함께 덮고,
/// `가산금`·`가산세`·`행정처분`도 같은 부류의 정형 제재 명칭이다.
/// 받는 쪽 꼴(`제재처분에 대하여`·`징계처분에 대하여`·`제재처분을 받을`)과
/// 납부 의무(`가산금을 납부하여야`)는 능동 처분 동사 가드에 걸리지 않아 그대로 이어받는다.
static SANCTION_RX: LazyLock<Regex> = LazyLock::new(|| {
    re(r"과태료|과징금|이행강제금|벌금|부담금|범칙금|제재|징계|가산금|가산세|행정처분")
});
/// 능동 처분 동사 꼴. `부과받은`·`부과된`처럼 제재를 받는 쪽 꼴과 `부과에 대하여`·`처분에 대하여` 같은
/// 명사 꼴은 처분 주체의 행위가 아니므로 뺀다. 맨 `처분`을 넣으면 받는 쪽 이의 제기까지 막히므로,
/// `처분할`·`처분을 할`처럼 능동 꼴만 본다. `부과 처분을 할`·`부과처분을 할`도 `처분을 할`에 걸린다.
/// 제재 명칭(`SANCTION_RX` 전건, `제재금`·`제재처분`·`징계처분` 및 `등` 접미 포함)이 목적어 자리에 오고
/// 최대 2단위의 유계 부사어(`즉시`·`서면으로`·`지체 없이` 등, `지체 없이`는 한 단위) 개입 여부와 무관하게
/// 닫힌 처분 동사(`하`·`가하`·`명하`)의 의무·허용·금지·부정·연결·조건·의도·관형·명사 활용형(`할`·`하여야`·`해야`·
/// `하여서는`·`해서는`·`하지`·`하거나`·`하고`·`하고자`·`하며`·`하면서`·`하면`·`하되`·`하여서`·`하여`·`하는`·`한`·
/// `하기`·`함` — 활용형 뒤에는 공백·구두점·문자열 끝 경계를 두어 `통지하여야`·`신청하면서`·`명하기로`·`함께` 같은
/// 다른 동사·부사 접두 오탐을 차단)이 붙으면 처분 주체의 행위다. 닫힌 두 집합의 곱을 한 번에 보므로
/// `징계를 명할`·`행정처분을 가할`·`과태료를 명하여서는`·`과태료등을 명할`·`징계를 명하고`·`징계를 명하며`·
/// `징계를 명한 후`·`징계를 명하는 경우`·`징계를 명하기 전에`·`징계를 명함으로써`·`징계를 지체 없이 서면으로 명하여야` 같은 조합 누락이 없고, `시정명령을 할`·`처벌을 할`·
/// `형을 선고할`·`행정처분을 취소할`처럼 명칭 집합 밖이거나 동사 대안에 없는 꼴과 조사 없는 꼴(`행정처분 명할`)·
/// 사역 꼴(`명하게 할`)·구어 꼴(`명해`·`명해서`)은 그대로 이어받는다.
/// 복합동사는 실재하는 `제재하다`·`징계하다`(`처분하다`는 위 `처분할`이 덮는다)만 본다.
static DISPOSITION_VERB_RX: LazyLock<Regex> = LazyLock::new(|| {
    const ADV_UNIT: &str = r"(?:지체\s+없이|(?![^\s,]*(?:게|기로|다고|라고|고자|도록|거나|하며|하면서|하면|하되|하여서|하고|하여|하는|하기|함에|함에는|함에도|함으로써|함과|을|를),?(?:\s|$))(?![^\s,]+한\s+(?:후|뒤|경우|때|다음|이후|이상|바)(?:에|에는|에도)?,?(?:\s|$))[^\s]+)";
    const DISP_INFL: &str = r"(?:할|하여야|해야|하여서는|해서는|하지|하거나|하고|하고자|하며|하면서|하면|하되|하여서|하여|하는|한|하기|함(?:에(?:는|도)?|으로써|과|은|이|을)?)(?=[\s,.]|$)";
    let adv_gap = format!(r"(?:\s*|\s+{u}(?:\s+{u})?\s+)", u = ADV_UNIT);
    re(&format!(
        concat!(
            r"(?:부과|징수|선고)(?:할|하|함|한)|(?:부과|징수|선고|처분)(?:\s*등)?(?:을|를){adv}{infl}",
            r"|처분{infl}|매길|매겨야",
            r"|납부(?:를|할\s*것을){adv}명{infl}|물릴|물리게|물리는",
            r"|(?:과태료|과징금|이행강제금|벌금|부담금|범칙금|제재금|제재처분|행정처분|징계처분|제재|징계|가산금|가산세)(?:\s*등)?(?:을|를){adv}(?:가|명)?{infl}",
            r"|(?:제재|징계){infl}",
        ),
        adv = adv_gap,
        infl = DISP_INFL,
    ))
});

/// 줄인 꼴로 다시 나올 수 있는 직함의 끝. `서울특별시장` 뒤 절의 `시장의`, `식품의약품안전처장` 뒤 절의
/// `처장의`, `국무총리` 뒤 절의 `총리의`, `국무위원` 뒤 절의 `위원의`, `기획차장` 뒤 절의 `차장의`,
/// `대표이사` 뒤 절의 `이사의`, `상임감사` 뒤 절의 `감사의`, `대법관` 뒤 절의 `법관의`,
/// `헌법재판관` 뒤 절의 `재판관의`, `부장판사` 뒤 절의 `판사의`, `군검사` 뒤 절의 `검사의`,
/// `상임회장` 뒤 절의 `회장의`, `대표사장` 뒤 절의 `사장의`, `경기도지사` 뒤 절의 `지사의`처럼
/// 머리말의 접미사가 직함이면
/// 대상으로 다시 나온 것이다. `공정거래위원회` 뒤 절의 `위원회의 결정`은 자기 결정의 취소로 읽을 수
/// 있어 `위원회`는 여기에 넣지 않는다. `위원`을 넣어도 `위원장` 뒤 절의 `위원에게`는 머리말 접미사가
/// 아니어서 그대로 이어받는다.
static TITLE_RX: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:시장|군수|구청장|청장|처장|서장|장관|차관|도지사|교육감|원장|관장|총재|총장|의장|위원장|이사장|조합장|협회장|본부장|국장|실장|과장|단장|소장|총리|대통령|위원|차장|이사|감사|법관|재판관|판사|검사|회장|사장|지사)$",
    )
});

/// 이어받은 절 표시.
pub(crate) const FROM_KEY: &str = "subj_from";

struct Topic {
    sent: V,
    clause: V,
    subj: String,
    /// 주제에서 `등`을 걷어내고 병렬 접속(`·`·`또는`·`및`·`,`)으로 나눈 실질 행위자 머리말들.
    /// 뒤 절에서 다른 구실(대상·소유격)로 다시 나오는지와 처분 주체 적격을 판정한다.
    heads: Vec<String>,
}

fn str_of<'a>(v: &'a V, k: &str) -> &'a str {
    match v.get(k) {
        Some(V::Str(s)) => s,
        _ => "",
    }
}

fn strs_of<'a>(v: &'a V, k: &str) -> Vec<&'a str> {
    match v.get(k) {
        Some(V::List(xs)) => xs
            .iter()
            .filter_map(|x| {
                if let V::Str(s) = x {
                    Some(s.as_str())
                } else {
                    None
                }
            })
            .collect(),
        _ => vec![],
    }
}

fn irs(r: &V) -> &[V] {
    match r.get("ir") {
        Some(V::List(xs)) => xs,
        _ => &[],
    }
}

/// 장문을 억지로 나눈 조각(번호 1000 이상)인가. 번호 목록의 다른 항목일 수 있어 주고받지 않는다.
fn is_split_piece(r: &V) -> bool {
    matches!(r.get("clause"), Some(V::Int(i)) if i64::try_from(i.clone()).map_or(true, |i| i >= 1000))
}

/// 절에 다른 주어가 드러나 있는가. 문법이 주어를 목적어나 부사어 안에 묶어 두는 일이 있어 어절까지 본다.
fn has_other_subject(ir: &V) -> bool {
    let args = strs_of(ir, "args");
    if args
        .iter()
        .any(|a| a.starts_with("NOM:") || a.starts_with("SUBJ:"))
    {
        return true;
    }
    let nominative = |s: &str| {
        split_ws(s).iter().any(|w| {
            let w = w.trim_matches(['(', ')', '[', ']', ',']);
            w.ends_with(['이', '가'])
                && !py::is_match(&NOT_NOM_RX, w)
                && compute_tags(w).iter().any(|(t, _)| *t == "NOM")
        })
    };
    nominative(str_of(ir, "obj")) || args.iter().any(|a| nominative(a))
}

fn trim_spaced_deung(mut s: &str) -> &str {
    s = s.trim();
    while let Some(rest) = s.strip_suffix("등") {
        let before = rest.trim_end();
        if before.is_empty() || before.len() == rest.len() {
            break;
        }
        s = before;
    }
    s
}

/// 바깥을 한 쌍으로 감싼 `( ... )` 를 벗긴다. `(가 또는 나)를 받은 다` 처럼 중간에 닫히면 그대로 둔다.
fn strip_enclosing_parens(s: &str) -> Option<&str> {
    let s = s.trim();
    if !(s.starts_with('(') && s.ends_with(')')) {
        return None;
    }
    let mut depth = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 && idx + ch.len_utf8() < s.len() {
                    return None;
                }
            }
            _ => {}
        }
    }
    (depth == 0).then(|| &s[1..s.len() - 1])
}

fn split_top_conj(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < s.len() {
        let ch = s[i..].chars().next().unwrap();
        match ch {
            '(' | '[' => {
                depth += 1;
                i += ch.len_utf8();
            }
            ')' | ']' => {
                depth = depth.saturating_sub(1);
                i += ch.len_utf8();
            }
            _ if depth == 0 => {
                if let Some(sep) = [" 또는 ", " 및 ", ", ", " / ", " · "]
                    .into_iter()
                    .find(|sep| s[i..].starts_with(sep))
                {
                    out.push(s[start..i].trim());
                    i += sep.len();
                    start = i;
                    continue;
                }
                i += ch.len_utf8();
            }
            _ => {
                i += ch.len_utf8();
            }
        }
    }
    out.push(s[start..].trim());
    out
}

fn collect_conjunct_phrases<'a>(s: &'a str, out: &mut Vec<&'a str>) {
    let s = trim_spaced_deung(s);
    if let Some(inner) = strip_enclosing_parens(s) {
        for part in split_top_conj(inner) {
            if !part.is_empty() {
                collect_conjunct_phrases(part, out);
            }
        }
        return;
    }
    if s.ends_with(')') {
        let mut depth = 0usize;
        let mut open_idx = None;
        for (idx, ch) in s.char_indices().rev() {
            match ch {
                ')' => depth += 1,
                '(' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        open_idx = Some(idx);
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(idx) = open_idx {
            if idx > 0 && s[..idx].ends_with(char::is_whitespace) {
                collect_conjunct_phrases(&s[idx..], out);
                return;
            }
        }
    }
    let top = split_top_conj(s);
    if top.len() > 1 {
        let first_flat: String = top[0]
            .chars()
            .filter(|c| !matches!(c, '(' | ')' | '[' | ']'))
            .collect();
        let first_words = split_ws(&first_flat);
        // `제1항 / 제2항에 따른 시장`처럼 앞 조각이 참조 자리표시자(`⟦R0⟧`)나 순수 조항 수식뿐이면
        // 전체 구의 수식어 병렬이므로 쪼개지 않고, `제1항에 따른 서류 / 제2항에 따른 시장`·
        // `시 소속 서류 · 군 소속 공무원`처럼 앞 조각 자체가 독립 명사구일 때만 조각별로 나눈다.
        let is_modifier_only = first_words
            .last()
            .is_some_and(|w| w.starts_with('⟦') && w.ends_with('⟧'));
        if !is_modifier_only {
            for part in top {
                if !part.is_empty() {
                    out.push(part);
                }
            }
            return;
        }
    }
    if !s.is_empty() {
        out.push(s);
    }
}

/// 어절 끝의 포괄 접미 `등`과 복수 접미 `들`을 걷어내 실질 머리말을 뽑는다.
/// 한 글자(`등`·`들` 자체)만 남은 경우에는 빈 문자열이 되지 않도록 원래 말을 유지한다.
fn trim_head_suffixes(raw: &str) -> &str {
    let s = raw
        .strip_suffix("등")
        .filter(|h| !h.is_empty())
        .unwrap_or(raw);
    s.strip_suffix("들")
        .filter(|h| !h.is_empty())
        .unwrap_or(s)
}

fn is_agent_head(head: &str, phrase_word_count: usize) -> bool {
    if py::is_match(&NOT_AGENT_RX, head) {
        // `정기 검사` 처럼 꾸미는 말이 붙으면 일의 이름이다. 다만 `관할 시청`·`해당 시청`은
        // 꾸미는 말이 붙어도 기관명이므로 `시청`은 여러 어절이어도 행위자로 본다.
        (phrase_word_count == 1 || head == "시청") && py::is_match(&AGENT_ALONE_RX, head)
    } else {
        py::is_match(&AGENT_RX, head)
    }
}

/// 바깥을 한 쌍으로 감싼 `( ... )`·`[ ... ]` 를 반복해 벗긴다. 중간에 닫히면 그대로 둔다.
fn strip_enclosing_brackets(mut s: &str) -> &str {
    loop {
        s = s.trim();
        let pair = if s.starts_with('(') && s.ends_with(')') {
            Some(('(', ')'))
        } else if s.starts_with('[') && s.ends_with(']') {
            Some(('[', ']'))
        } else {
            None
        };
        let Some((open, close)) = pair else {
            return s;
        };
        let mut depth = 0usize;
        let mut enclosed = true;
        for (idx, ch) in s.char_indices() {
            if ch == open {
                depth += 1;
            } else if ch == close {
                depth -= 1;
                if depth == 0 && idx + ch.len_utf8() < s.len() {
                    enclosed = false;
                    break;
                }
            }
        }
        if enclosed && depth == 0 {
            s = &s[open.len_utf8()..s.len() - close.len_utf8()];
        } else {
            return s;
        }
    }
}

/// 주제의 병렬 머리말을 모두 뽑고, 각 머리말이 행위자 조건을 만족할 때만 돌려준다.
fn agent_heads(subj: &str) -> Option<Vec<String>> {
    let mut phrases = Vec::new();
    collect_conjunct_phrases(subj, &mut phrases);
    if phrases.is_empty() {
        return None;
    }
    let mut heads = Vec::new();
    for phrase in phrases {
        let flat: String = phrase
            .chars()
            .filter(|c| !matches!(c, '(' | ')' | '[' | ']'))
            .collect();
        let flat = glue_sep_whitespace(&flat);
        let mut words = split_ws(&flat);
        if words.last() == Some(&"등") {
            words.pop();
        }
        let last = *words.last()?;
        let word_count = words.len();
        for raw_part in last.split(['·', '/']) {
            let head = trim_head_suffixes(raw_part);
            if head.is_empty() || !is_agent_head(head, word_count) {
                return None;
            }
            heads.push(head.to_string());
        }
    }
    (!heads.is_empty()).then_some(heads)
}

/// 나열을 어디까지 묶었는지만 다른 주체를 같게 보려고 괄호와 이음말 표기를 지운 글.
/// `(국가 및 지방자치단체)` 와 `국가와 지방자치단체` 가 같아진다. 견줄 때만 쓰고 결과에는 넣지 않는다.
fn ungrouped(subj: &str) -> String {
    let s: String = subj.chars().filter(|c| !matches!(c, '(' | ')' | '[' | ']')).collect();
    let words: Vec<&str> = split_ws(&s);
    let mut out = String::new();
    for (i, w) in words.iter().enumerate() {
        if matches!(*w, "및" | "그리고") {
            out.push('&');
        } else if matches!(*w, "또는" | "혹은") {
            out.push('|');
        } else if let Some(stem) = w.strip_suffix(['와', '과']).filter(|x| !x.is_empty() && i + 1 < words.len()) {
            out.push_str(stem);
            out.push('&');
        } else if let Some(stem) = w.strip_suffix("이나").or_else(|| w.strip_suffix('나')).filter(|x| !x.is_empty() && i + 1 < words.len()) {
            out.push_str(stem);
            out.push('|');
        } else {
            out.push_str(w);
            out.push(' ');
        }
    }
    out.replace(" &", "&").replace(" |", "|")
}

/// 이 절에서 뒤 절에 넘길 주제. 원문에 `은`·`는`·`누구든지` 로 드러난 행위자일 때만 넘긴다.
fn topic_of(r: &V) -> Option<Topic> {
    let list = irs(r);
    let first_subj = str_of(list.first()?, "subj");
    let flat = ungrouped(first_subj);
    if first_subj.is_empty()
        || !list.iter().all(|ir| {
            let s = str_of(ir, "subj");
            (s == first_subj || ungrouped(s) == flat) && !has_other_subject(ir)
        })
    {
        return None;
    }
    // 묶음만 다른 동점 읽기 가운데 머리말이 모두 행위자인 첫 읽기를 쓴다.
    let (raw_subj, heads) = list.iter().find_map(|ir| {
        let s = str_of(ir, "subj");
        Some((s, agent_heads(s)?))
    })?;
    let first = &list[0];
    if str_of(first, "obj").is_empty() && py::is_match(&PATIENT_VERB_RX, str_of(first, "verb")) {
        return None;
    }
    let surface_last = split_ws(raw_subj)
        .last()?
        .trim_matches(['(', ')', '[', ']']);
    let lexed = lex_refs(str_of(r, "text"), None).s;
    let marked = split_ws(&lexed).iter().any(|w| {
        w.trim_end_matches(',')
            .strip_prefix(surface_last)
            .is_some_and(|j| matches!(j, "은" | "는") || (surface_last == "누구" && j == "든지"))
    });
    if !marked {
        return None;
    }
    // ⟦Rk⟧ 는 앞 절의 참조 번호라 뒤 절에서는 다른 것을 가리킨다. 원문으로 푼다.
    let refs = strs_of(r, "refs");
    let resolve = |s: &str| {
        refs.iter().enumerate().fold(s.to_string(), |acc, (k, x)| {
            acc.replace(&format!("⟦R{k}⟧"), x)
        })
    };
    let subj = resolve(raw_subj);
    let heads: Vec<String> = heads.into_iter().map(|h| resolve(&h)).collect();
    if subj.contains('⟦') || heads.iter().any(|h| h.contains('⟦')) {
        return None;
    }
    Some(Topic {
        sent: r.get("sent")?.clone(),
        clause: r.get("clause")?.clone(),
        subj,
        heads,
    })
}

const ADVERBIAL_BOUND_HEADS: &[&str] = &[
    "다음", "이후", "후", "뒤", "전", "때", "경우", "바", "이상",
];
const CLAUSE_CASE_SUFFIXES: &[&str] = &["에서", "에게", "으로", "의", "을", "를", "이", "가", "로"];
/// 주제 상속 쪽에서는 다의어(`나머지 반은`·`제1단은` 등) 오탐 위험이 있어 `AGENT_RX`에 넣지 않되,
/// `-에는` 부사어 분절 판정에서는 단독 어절·병렬 조각(`소관 국에는`·`담당 과에는`·`실·국·과에는`·
/// `시·군·구에는`·`시·도에는`·`특별시에는`)으로 쓰일 때 행정 조직 단위 대상을 나타내므로 분절에서 제외한다.
const ORG_UNIT_TARGETS: &[&str] = &[
    "국",
    "과",
    "실",
    "팀",
    "반",
    "단",
    "시",
    "군",
    "구",
    "도",
    "읍",
    "면",
    "동",
    "통",
    "리",
    "특별시",
    "광역시",
    "특별자치시",
    "자치시",
    "특별자치도",
    "자치도",
];
/// 대명사·대상 머리말 뒤에 수량·부분 표현이 끼어 끝 어절이 이 말이 된 `-에는` 구
/// (`그들 모두에는`·`이들 중에는`·`당사자 모두에는`). 앞 어절까지 행위자·대상으로 본다.
const QUANTIFIER_TAIL_WORDS: &[&str] = &[
    "모두",
    "전부",
    "일부",
    "중",
    "대부분",
    "전원",
    "일동",
    "각자",
    "각각",
];

fn is_pronoun_or_honorific_target(no_deung: &str, head: &str) -> bool {
    matches!(no_deung, "이들" | "그들" | "저들")
        || matches!(
            head,
            "자신"
                | "상대방"
                | "상대편"
                | "상대측"
                | "양측"
                | "쌍방"
                | "타방"
                | "자기"
                | "당신"
                | "여러분"
                | "이분"
                | "그분"
                | "저분"
                | "우리"
                | "저희"
        )
}

/// 단일 병렬 조각(`phrase`)의 머리말에 행위자, 1음절 조직 단위, 또는 대명사·호칭 대상(`이들`·`그들`·`저들`·
/// `이분들`·`그분들`·`여러분`·`당신들`·`자신`·`상대방` 등)이 하나라도 들어 있는지 판정한다.
/// 조각 전체 어절 수(`word_count`)를 보존하므로 `정기 검사`(2어절 비-행위자)와 `검사`(1어절 행위자)의 구분이 유지된다.
fn part_has_agent_or_target(raw_part: &str, word_count: usize) -> bool {
    let raw_part = raw_part.trim_matches(',');
    let no_deung = raw_part
        .strip_suffix("등")
        .filter(|h| !h.is_empty())
        .unwrap_or(raw_part);
    let head = trim_head_suffixes(raw_part);
    !head.is_empty()
        && (is_pronoun_or_honorific_target(no_deung, head)
            || ORG_UNIT_TARGETS.contains(&head)
            || is_agent_head(head, word_count))
}

/// `/`·`·` 주위의 공백을 걷어 낸다. `당사자 /서류`·`당사자/ 서류`·`시장 · 군수` 처럼 한쪽에만
/// 공백이 있으면 병렬 조각이 어절 경계에서 갈려 끝 어절 판정에서 빠지기 때문이다.
fn glue_sep_whitespace(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &ch) in chars.iter().enumerate() {
        if py::is_space(ch) {
            let prev = chars[..i].iter().rev().find(|&&c| !py::is_space(c));
            let next = chars[i + 1..].iter().find(|&&c| !py::is_space(c));
            if prev.is_some_and(|&c| matches!(c, '/' | '·'))
                || next.is_some_and(|&c| matches!(c, '/' | '·'))
            {
                continue;
            }
        }
        out.push(ch);
    }
    out
}

fn phrase_has_agent_or_target(phrase: &str) -> bool {
    let phrase = trim_spaced_deung(phrase);
    let unwrapped = strip_enclosing_brackets(phrase);
    if unwrapped.len() < phrase.len() {
        return split_top_conj(unwrapped)
            .into_iter()
            .any(phrase_has_agent_or_target);
    }
    let flat: String = phrase
        .chars()
        .filter(|c| !matches!(c, '(' | ')' | '[' | ']'))
        .collect();
    let flat = glue_sep_whitespace(&flat);
    let mut words = split_ws(&flat);
    if words.last() == Some(&"등") {
        words.pop();
    }
    while words.first().is_some_and(|w| matches!(*w, "," | "·" | "/")) {
        words.remove(0);
    }
    let Some(&last) = words.last() else {
        return false;
    };
    let word_count = words.len();
    if last
        .split(['·', '/'])
        .any(|raw_part| part_has_agent_or_target(raw_part, word_count))
    {
        return true;
    }
    QUANTIFIER_TAIL_WORDS.contains(&trim_head_suffixes(last.trim_matches(',')))
        && word_count >= 2
        && words[..word_count - 1].iter().any(|w| {
            let w = w.trim_matches(',');
            w.split(['·', '/'])
                .any(|raw_part| part_has_agent_or_target(raw_part, word_count))
        })
}

/// `-에는` 어간(`stem`)의 병렬 조각 가운데 하나라도 행위자·대상이면 `true` 를 돌려준다.
/// 다만 `(당사자 또는 관계인)의 신청을 받은 다음에` 를 파서가 `(당사자 또는 (관계인의 신청을 받은 다음에))` 로
/// 묶은 대안 트리처럼 마지막 조각이 관형절을 거느린 시간·상황 의존명사(`다음`·`이후`·`후`·`뒤`·`전`·`때`·
/// `경우`·`바`·`이상`)이고 첫 어절에 관형·논항 격조사가 붙은 경우에는 마지막 조각을 기준으로 판정한다.
fn stem_has_any_agent_or_target(stem: &str) -> bool {
    let parts = split_top_conj(stem);
    if parts.len() > 1 {
        let last_flat: String = parts[parts.len() - 1]
            .chars()
            .filter(|c| !matches!(c, '(' | ')' | '[' | ']'))
            .collect();
        let last_words = split_ws(&last_flat);
        if last_words.len() >= 2
            && last_words
                .last()
                .is_some_and(|w| ADVERBIAL_BOUND_HEADS.contains(w))
            && last_words
                .first()
                .is_some_and(|w| CLAUSE_CASE_SUFFIXES.iter().any(|sfx| w.ends_with(sfx)))
        {
            return phrase_has_agent_or_target(parts[parts.len() - 1]);
        }
    }
    parts.into_iter().any(phrase_has_agent_or_target)
}

/// `lex_refs` 가 걷어 낸 일반 괄호 조각(`kinds == ["other"]`, 예: `(당사자) 또는 서류에는`, `서류(당사자)에는`)이
/// 원문에서 `-에는` 명사구에 직접 붙거나 병렬 접속으로 이어져 있으면서 행위자·대상을 담고 있는지 검사한다.
/// `(제1항의 경우) 그 다음에는`(접속 표지 없음), `서류(당사자가 제출한 서류를 말한다)에는`(`define` 주석),
/// `(당사자) 또는 서류를 제출한 다음에는`(관형절 논항 격조사 개입 + 시간 의존명사)은 오탐하지 않는다.
fn has_stripped_paren_agent_on_eneun(raw_text: &str) -> bool {
    if !raw_text.contains('(') {
        return false;
    }
    let stripped = crate::brackets::strip_brackets(raw_text, None);
    for note in &stripped.notes {
        if note.open != '(' || note.kinds.as_slice() != ["other"] || note.end > raw_text.len() {
            continue;
        }
        let inner = raw_text[note.start + 1..note.end - 1].trim();
        if inner.is_empty() || !stem_has_any_agent_or_target(inner) {
            continue;
        }
        let after_raw = &raw_text[note.end..];
        let after_trim_deung = after_raw.trim_start();
        let after = if let Some(rest_d) = after_trim_deung.strip_prefix("등") {
            if rest_d.starts_with("에는")
                || rest_d.starts_with(char::is_whitespace)
                || rest_d.starts_with([',', '·', '/'])
            {
                rest_d
            } else {
                after_raw
            }
        } else {
            after_raw
        };
        if after.trim_start().starts_with("에는") && after.trim_start() == after.trim_start_matches(' ') && (after_raw.starts_with("에는") || after != after_raw) {
            return true;
        }
        let after_trim = after.trim_start();
        let conj_rest = if let Some(r) = after_trim
            .strip_prefix("또는 ")
            .or_else(|| after_trim.strip_prefix("및 "))
        {
            Some(r)
        } else if let Some(r) = after_trim.strip_prefix([',', '·', '/']) {
            Some(r)
        } else {
            after
                .strip_prefix("와 ")
                .or_else(|| after.strip_prefix("과 "))
                .or_else(|| after.strip_prefix("이나 "))
                .or_else(|| after.strip_prefix("나 "))
        };
        let Some(rest) = conj_rest else {
            continue;
        };
        let rest_clean = crate::brackets::strip_brackets(rest, None).s;
        let words = split_ws(&rest_clean);
        let Some(eneun_idx) = words.iter().position(|w| {
            w.trim_matches(['(', ')', '[', ']', ',', '.', ';'])
                .ends_with("에는")
        }) else {
            continue;
        };
        let eneun_stem = words[eneun_idx]
            .trim_matches(['(', ')', '[', ']', ',', '.', ';'])
            .strip_suffix("에는")
            .unwrap_or("");
        let prior_words = &words[..eneun_idx];
        let has_clausal_arg = prior_words.iter().any(|w| {
            let w = w.trim_matches([',', '(', ')', '[', ']']);
            !matches!(w, "" | "또는" | "및")
                && (CLAUSE_CASE_SUFFIXES.iter().any(|sfx| w.ends_with(sfx))
                    || w.ends_with("은")
                    || w.ends_with("는"))
        });
        if has_clausal_arg {
            continue;
        }
        if !prior_words.is_empty() && ADVERBIAL_BOUND_HEADS.contains(&eneun_stem) {
            continue;
        }
        return true;
    }
    false
}

/// `-에는` 이 `-에`+`-는` 으로 쪼개져 생긴 비-행위자 부사어 분절 주어인가.
/// 격자(`grammar::compute_tags`)는 `에는` 어절에 `DAT` 와 함께 `TOP` 읽기(`…에`)를 내고,
/// 파서는 `다음에는`·`이후에는`·`후에는` 같은 시간·상황 부사어를 `…에`+`는` 주제어로 읽어
/// `subj="…에"` 인 IR을 하나 더 만든다. 원문에 `…에는` 어절이 있고 주어의 끝 어절이 그 `…에`
/// 꼴이며, 끝의 `에` 를 뗀 어간의 병렬 조각(및 `lex_refs` 가 걷어 낸 단일 괄호 병렬 조각) 중
/// 어느 것도 다른 행위자·처분 대상(`당사자`·`본인`·`이들`·`당사자/서류`·`(당사자) 또는 서류`·
/// `관계 본부`·`소관 국` 등)이 아닐 때만 부사어 분절로 보아 주체가 빈 절로 처리한다.
fn is_eneun_split_subject(ir: &V, text: &str, raw_text: &str) -> bool {
    let subj = str_of(ir, "subj");
    let unwrapped = strip_enclosing_brackets(subj);
    let Some(stem_raw) = unwrapped.strip_suffix('에') else {
        return false;
    };
    let words = split_ws(unwrapped);
    let Some(raw_last) = words.last() else {
        return false;
    };
    let last = raw_last.trim_matches(['(', ')', '[', ']']);
    let stem_last = last.strip_suffix('에').unwrap_or("");
    let stem = strip_enclosing_brackets(stem_raw);
    if stem_last.is_empty()
        || stem.is_empty()
        || stem_has_any_agent_or_target(stem)
        || has_stripped_paren_agent_on_eneun(raw_text)
    {
        return false;
    }
    let surface = format!("{last}는");
    split_ws(text)
        .iter()
        .any(|w| w.trim_matches(['(', ')', '[', ']', ',', '.', ';']) == surface)
}

/// 선행 양보 표지(`다만`·`다만,`·`(다만)`·`( 다만, )`·`((다만))`·`[다만]`·`{다만}`·`【다만】`·`"다만"`·
/// `〈다만〉`·`'다만'`·`(다 만)`)로 시작하는 절인가. 괄호·따옴표로 연 경우에는 여는 기호를 반복해
/// 벗겨 낸 뒤 `다만`(사이에 공백 허용)이 오고, 그 뒤에는 선택적 구두점(반각·전각 `,;.:?!`)·공백과
/// 닫는 기호만 남아야 한다 (`(다만 사유…)` 같은 서술 문구는 표지로 보지 않는다).
/// `lex_refs` 는 괄호를 걷어 내므로 괄호가 남은 원문(`raw_text`)과 걷어 낸 글(`text`)을
/// 모두 본다(원문의 `(다만)` 과 괄호 뒤에 드러난 `다만` 을 둘 다 잡는다).
fn starts_with_daman(text: &str) -> bool {
    const OPEN: &[char] = &[
        '(', '[', '{', '【', '〈', '《', '「', '『', '"', '\'', '‘', '“',
    ];
    const CLOSE: &[char] = &[
        ')', ']', '}', '】', '〉', '》', '」', '』', '"', '\'', '’', '”',
    ];
    let mut cur = text.trim_start();
    let mut opened = false;
    while let Some(next) = cur.strip_prefix(|c: char| OPEN.contains(&c)) {
        opened = true;
        cur = next.trim_start();
    }
    if !opened {
        return cur.starts_with("다만");
    }
    // 괄호 안에서는 `다 만` 처럼 사이에 공백이 낀 꼴도 표지다. 닫는 기호가 바로
    // 따라야 하므로 `(다 만원)`·`(다 만 사유…)` 같은 서술 문구는 걸리지 않는다.
    let Some(rest) = cur.strip_prefix('다') else {
        return false;
    };
    let Some(rest) = rest.trim_start().strip_prefix('만') else {
        return false;
    };
    let rest = rest.trim_start_matches(|c: char| {
        matches!(
            c,
            ',' | ';' | '.' | ':' | '?' | '!' | '，' | '；' | '．' | '：' | '？' | '！'
        ) || c.is_whitespace()
    });
    rest.starts_with(|c: char| CLOSE.contains(&c))
}

/// 주체가 비었고 행위자를 주체로 받을 수 있는 규범 절인가.
fn accepts(r: &V, topic: &Topic) -> bool {
    let list = irs(r);
    let raw_text = str_of(r, "text");
    let text = lex_refs(raw_text, None).s;
    // `사업자는 …하여야 하며, …하지 아니하는 사업자에 대하여는 …회수할 수 있다`: 주제가 대상으로 바뀌면 행위자가 다르다.
    // 소유격(`위원의 직무를 정지할 수 있다`, `시장의 승인을 받아야 한다`), 복합·공동격(`사업자로부터`, `시장과 협의`),
    // 줄인 직함(`서울특별시장은 … 시장의 승인을 받아야 한다`), `위원 본인의 직무` 같은 본인 소유격도 같은 부류다.
    // `위원 등`·`시장·군수`·`(위원장 또는 위원)` 도 어느 한 머리말이 대상으로 다시 나오면 비워 둔다.
    let glued_text = glue_sep_whitespace(&text);
    let text_words = split_ws(&glued_text);
    let becomes_target = text_words.iter().enumerate().any(|(wi, w)| {
        let w = w.trim_matches(['(', ')', '[', ']']).trim_end_matches(',');
        [
            "으로부터",
            "로부터",
            "에게는",
            "에게서",
            "에게도",
            "에게",
            "에는",
            "으로",
            "에",
            "을",
            "를",
            "로",
            "의",
            "과",
            "와",
        ]
        .iter()
        .any(|j| {
            let Some(raw_stem) = w.strip_suffix(j) else {
                return false;
            };
            let stem = if raw_stem == "등" && wi > 0 {
                text_words[wi - 1]
                    .trim_matches(['(', ')', '[', ']'])
                    .trim_end_matches(',')
            } else {
                raw_stem
            };
            let allow_pronoun_target = !matches!(*j, "에" | "을" | "를" | "으로" | "로");
            stem.split(['·', '/']).any(|raw_part| {
                let raw_part = raw_part.trim_matches(',');
                let no_deung = raw_part
                    .strip_suffix("등")
                    .filter(|h| !h.is_empty())
                    .unwrap_or(raw_part);
                let part = trim_head_suffixes(raw_part);
                (allow_pronoun_target
                    && (matches!(part, "본인" | "자신" | "자기")
                        || (*j != "의" && is_pronoun_or_honorific_target(no_deung, part))))
                    || topic.heads.iter().any(|h| {
                        part == h
                            || (part.chars().count() >= 2
                                && h.len() > part.len()
                                && h.ends_with(part)
                                && py::is_match(&TITLE_RX, part))
                    })
            })
        })
    });
    // `사업자는 신고하여야 하며, 신고하지 아니한 경우에는 과태료를 부과할 수 있다`: 부과 주체는 행정청이다.
    // 모든 머리말이 처분 주체(시장·장관 등)가 될 수 있을 때만 이어받는다.
    let disposition_by_other = py::is_match(&SANCTION_RX, &text)
        && py::is_match(&DISPOSITION_VERB_RX, &text)
        && !topic.heads.iter().all(|h| py::is_match(&AUTHORITY_RX, h));
    matches!(
        str_of(r, "mod"),
        "OBL" | "PERM" | "PERM_NEG" | "PROH" | "NOPOWER"
    ) && !list.is_empty()
        && list.iter().all(|ir| {
            (str_of(ir, "subj").is_empty() || is_eneun_split_subject(ir, &text, raw_text))
                && !has_other_subject(ir)
        })
        && !becomes_target
        && !disposition_by_other
        && !starts_with_daman(&raw_text)
        && !starts_with_daman(&text)
        && !py::is_match(&STATE_PRED_RX, &text)
}

/// `analyze.rs` 1차 dedup 과 동일한 8개 의미 필드(`mod`, `subj`, `obj`, `verb`, `conds`, `excs`, `args`, `deleg`)의
/// 무손실 JSON 배열 키를 만든다. `inherit` 가 `subj` 를 채운 뒤 완전히 같아지는 동점 후보만 첫 순서를 유지한 채 접는다.
const IR_DEDUP_FIELDS: [&str; 8] = [
    "mod", "subj", "obj", "verb", "conds", "excs", "args", "deleg",
];

fn ir_dedup_key(ir: &V) -> String {
    let mut out = String::from("[");
    for (i, field) in IR_DEDUP_FIELDS.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        match ir.get(field) {
            Some(v) => v.dumps(&mut out),
            None => out.push_str("null"),
        }
    }
    out.push(']');
    out
}

/// 절 결과를 원문 차례로 훑어, 같은 문장 앞 절의 주제를 주체가 빈 규범 절에 채운다.
pub(crate) fn inherit(recs: &mut [V]) {
    let mut carry: Option<Topic> = None;
    for r in recs.iter_mut() {
        if carry
            .as_ref()
            .is_some_and(|t| r.get("sent") != Some(&t.sent))
        {
            carry = None;
        }
        if r.get("ok") != Some(&V::Bool(true)) || is_split_piece(r) {
            carry = None;
            continue;
        }
        let raw_text = str_of(r, "text");
        let text = lex_refs(raw_text, None).s;
        let own = irs(r).iter().any(|ir| {
            (!str_of(ir, "subj").is_empty() && !is_eneun_split_subject(ir, &text, raw_text))
                || has_other_subject(ir)
        });
        if own {
            // 이 절에 제 주어가 있으면 그 뒤로는 앞의 주제가 이어진다고 볼 수 없다.
            carry = topic_of(r);
            continue;
        }
        let Some(t) = &carry else { continue };
        if !accepts(r, t) {
            continue;
        }
        let mut new_readings = None;
        if let V::Dict(kvs) = r {
            if let Some((_, V::List(list))) = kvs.iter_mut().find(|(k, _)| k == "ir") {
                for ir in list.iter_mut() {
                    ir.set("subj", V::s(&t.subj));
                    ir.set(FROM_KEY, t.clause.clone());
                }
                let mut seen = std::collections::HashSet::with_capacity(list.len());
                list.retain(|ir| seen.insert(ir_dedup_key(ir)));
                new_readings = Some(list.len() as i64);
            }
        }
        if let Some(n) = new_readings {
            r.set("readings", V::i(n));
        }
    }
}
