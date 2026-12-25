//! `klaw.spec.v1.sentence_ir` 스트림 방출·검증 및 단위 보존(`Conservation`) 강제 계층.
//!
//! - 입력 계약: `klaw.spec.v1.ast` (`StreamHeader` + `AstUnit` JSONL)
//! - 출력 계약: `klaw.spec.v1.sentence_ir` (`StreamHeader` + `ClauseParseResult` JSONL)
//! - 보존 등식(`INV-02`):
//!   1. 입력 단위 보존: `units.input == units.ok + units.failed + units.skipped` (`units.input == ast_header.expected_rows`)
//!   2. 출력 절 보존: `clauses.input == clauses.ok + clauses.failed + clauses.skipped` (`clauses.input == ir_header.expected_rows`)
//! - 공허 통과 차단(`INV-03`): 0건 스트림 거부, `ParsedReadings`의 빈 `readings` 및 빈 필수 문자열 거부.

use crate::analyze;
use crate::kterm;
use crate::lexer::clean;
use crate::py::V;
use klaw_spec::{
    AstUnit, ClauseParseResult, ClauseReading, Conservation, ConservationError, Lifecycle,
    ScopeEnvelope, StreamHeader, UnitCoord,
};
use rayon::prelude::*;
use std::collections::HashSet;
use std::fmt;
use std::io::{BufRead, BufReader, Write};

pub const AST_SCHEMA_ID: &str = "klaw.spec.v1.ast";
pub const SENTENCE_IR_SCHEMA_ID: &str = "klaw.spec.v1.sentence_ir";
pub const SENTENCE_IR_PRODUCER: &str = "ksem-front";
const PREALLOC_CAP: usize = 4096;

/// 단위(AstUnit) 및 절(ClauseParseResult) 이중 보존 집계 리포트.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SentenceIrReport {
    pub units: Conservation,
    pub clauses: Conservation,
}

impl SentenceIrReport {
    pub fn validate(&self) -> Result<(), SentenceIrError> {
        if self.units.input == 0 || self.clauses.input == 0 {
            return Err(SentenceIrError::EmptyStream);
        }
        self.units
            .validate()
            .map_err(|source| SentenceIrError::Conservation {
                level: "units",
                source,
            })?;
        self.clauses
            .validate()
            .map_err(|source| SentenceIrError::Conservation {
                level: "clauses",
                source,
            })?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitOutcome {
    Parsed,
    Failed,
    Skipped,
}

#[derive(Debug)]
pub enum SentenceIrError {
    Io(std::io::Error),
    MissingHeader,
    EmptyStream,
    EmptyProducer,
    BlankLine {
        line: usize,
    },
    InvalidUtf8 {
        line: usize,
    },
    InvalidHeaderJson {
        line: usize,
        message: String,
    },
    InvalidRowJson {
        line: usize,
        message: String,
    },
    UnexpectedSchemaId {
        expected: &'static str,
        actual: String,
    },
    RowCountMismatch {
        schema_id: String,
        expected: u64,
        actual: u64,
    },
    UnitCountMismatch {
        expected: u64,
        actual: u64,
    },
    InvalidEnvelope {
        line: usize,
        coord: String,
        reason: String,
    },
    InvalidUnitCoord {
        line: usize,
        reason: String,
    },
    DuplicateUnitCoord {
        line: usize,
        coord: String,
    },
    VacuousParsedReadings {
        line: usize,
        coord: String,
        clause_index: u32,
        reason: &'static str,
    },
    DuplicateReadingId {
        line: usize,
        coord: String,
        clause_index: u32,
        reading_id: String,
    },
    NonContiguousClauseIndex {
        line: usize,
        coord: String,
        clause_index: u32,
    },
    ClauseIndexOverflow {
        line: usize,
        coord: String,
    },
    CounterOverflow {
        field: &'static str,
    },
    /// `--require-all-parsed` 위반: 파싱되지 않은(failed + skipped) 단위·절 수.
    /// 기존 공개 variant 이름과 필드 구성을 유지해 다운스트림 소스 호환을 깨지 않는다.
    FormalizationFailuresPresent {
        failed_units: u64,
        failed_clauses: u64,
    },
    ThreadPool(String),
    Conservation {
        level: &'static str,
        source: ConservationError,
    },
}

impl fmt::Display for SentenceIrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O 오류: {e}"),
            Self::MissingHeader => write!(f, "JSONL 첫 줄 StreamHeader 가 없습니다"),
            Self::EmptyStream => write!(f, "공허 스트림(expected_rows == 0)은 허용되지 않습니다"),
            Self::EmptyProducer => write!(f, "StreamHeader.producer 가 비어 있습니다"),
            Self::BlankLine { line } => write!(f, "줄 {line}: 빈 줄은 허용되지 않습니다"),
            Self::InvalidUtf8 { line } => write!(f, "줄 {line}: 유효한 UTF-8 이 아닙니다"),
            Self::InvalidHeaderJson { line, message } => {
                write!(f, "줄 {line}: StreamHeader JSON 파싱 실패: {message}")
            }
            Self::InvalidRowJson { line, message } => {
                write!(f, "줄 {line}: 레코드 JSON 파싱 실패: {message}")
            }
            Self::UnexpectedSchemaId { expected, actual } => write!(
                f,
                "StreamHeader.schema_id 불일치: 기대값 {expected:?}, 실제값 {actual:?}"
            ),
            Self::RowCountMismatch {
                schema_id,
                expected,
                actual,
            } => write!(
                f,
                "{schema_id} 행 수 불일치: StreamHeader.expected_rows={expected}, 실제 행 수={actual}"
            ),
            Self::UnitCountMismatch { expected, actual } => write!(
                f,
                "단위 수 불일치: 기대 단위 수={expected}, 실제 단위 수={actual}"
            ),
            Self::InvalidEnvelope {
                line,
                coord,
                reason,
            } => write!(f, "줄 {line} ({coord}): ScopeEnvelope 검증 실패: {reason}"),
            Self::InvalidUnitCoord { line, reason } => {
                write!(f, "줄 {line}: UnitCoord 검증 실패: {reason}")
            }
            Self::VacuousParsedReadings {
                line,
                coord,
                clause_index,
                reason,
            } => write!(
                f,
                "줄 {line} ({coord}#{clause_index}): 공허 ParsedReadings 감지: {reason}"
            ),
            Self::DuplicateReadingId {
                line,
                coord,
                clause_index,
                reading_id,
            } => write!(
                f,
                "줄 {line} ({coord}#{clause_index}): 중복 reading_id {reading_id:?}"
            ),
            Self::DuplicateUnitCoord { line, coord } => {
                write!(f, "줄 {line} ({coord}): 중복 UnitCoord")
            }
            Self::NonContiguousClauseIndex {
                line,
                coord,
                clause_index,
            } => write!(
                f,
                "줄 {line} ({coord}): 연속되지 않은 clause_index={clause_index}"
            ),
            Self::ClauseIndexOverflow { line, coord } => {
                write!(f, "줄 {line} ({coord}): clause_index 가 u32 상한을 초과했습니다")
            }
            Self::CounterOverflow { field } => {
                write!(f, "보존 계수기 오버플로: {field}")
            }
            Self::FormalizationFailuresPresent {
                failed_units,
                failed_clauses,
            } => write!(
                f,
                "모든 단위·절이 파싱되지 않았습니다(--require-all-parsed): failed_units={failed_units}, failed_clauses={failed_clauses}"
            ),
            Self::ThreadPool(msg) => write!(f, "스레드 풀 생성 실패: {msg}"),
            Self::Conservation { level, source } => {
                write!(f, "{level} 보존 등식 위반: {source}")
            }
        }
    }
}

impl std::error::Error for SentenceIrError {}

impl From<std::io::Error> for SentenceIrError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub fn format_coord(coord: &UnitCoord) -> String {
    let UnitCoord(doc, art, para, item, sub) = coord;
    let mut out = format!("{}:{}", doc.raw_id, art);
    if let Some(p) = para {
        out.push_str(&format!(" 제{p}항"));
    }
    if let Some(i) = item {
        out.push_str(&format!(" 제{i}호"));
    }
    if let Some(s) = sub {
        out.push_str(&format!(" {s}목"));
    }
    out
}

/// `UnitCoord`의 전체 필드(`corpus`/`mst`/`eff_date` 포함) 기준 고유 식별 키.
fn coord_identity_key(coord: &UnitCoord) -> String {
    serde_json::to_string(coord).unwrap_or_else(|_| format_coord(coord))
}

pub fn validate_unit_coord(line: usize, coord: &UnitCoord) -> Result<(), SentenceIrError> {
    let UnitCoord(doc, art, para, item, sub) = coord;
    if doc.raw_id.trim().is_empty() {
        return Err(SentenceIrError::InvalidUnitCoord {
            line,
            reason: "DocUid.raw_id 가 비어 있습니다".into(),
        });
    }
    if doc.mst.trim().is_empty() {
        return Err(SentenceIrError::InvalidUnitCoord {
            line,
            reason: "DocUid.mst 가 비어 있습니다".into(),
        });
    }
    if art.trim().is_empty() {
        return Err(SentenceIrError::InvalidUnitCoord {
            line,
            reason: "ArtCode 가 비어 있습니다".into(),
        });
    }
    if *para == Some(0) {
        return Err(SentenceIrError::InvalidUnitCoord {
            line,
            reason: "ParaNo 는 1 이상이어야 합니다(0 불가)".into(),
        });
    }
    if item.as_deref().is_some_and(|s| s.trim().is_empty()) {
        return Err(SentenceIrError::InvalidUnitCoord {
            line,
            reason: "ItemCode 가 빈 문자열입니다".into(),
        });
    }
    if sub.as_deref().is_some_and(|s| s.trim().is_empty()) {
        return Err(SentenceIrError::InvalidUnitCoord {
            line,
            reason: "SubCode 가 빈 문자열입니다".into(),
        });
    }
    if item.is_none() && sub.is_some() {
        return Err(SentenceIrError::InvalidUnitCoord {
            line,
            reason: "상위 호(ItemCode) 없이 목(SubCode)만 지정될 수 없습니다".into(),
        });
    }
    Ok(())
}

fn validate_envelope(
    line: usize,
    coord: &UnitCoord,
    env: &ScopeEnvelope,
) -> Result<(), SentenceIrError> {
    env.validate().map_err(|reason| SentenceIrError::InvalidEnvelope {
        line,
        coord: format_coord(coord),
        reason,
    })
}

fn read_strict_line<B: BufRead>(
    reader: &mut B,
    raw: &mut Vec<u8>,
    line_no: &mut usize,
) -> Result<Option<String>, SentenceIrError> {
    raw.clear();
    let n = reader.read_until(b'\n', raw)?;
    if n == 0 {
        return Ok(None);
    }
    *line_no += 1;
    if raw.last() == Some(&b'\n') {
        raw.pop();
        if raw.last() == Some(&b'\r') {
            raw.pop();
        }
    }
    let s = String::from_utf8(raw.clone())
        .map_err(|_| SentenceIrError::InvalidUtf8 { line: *line_no })?;
    if s.trim().is_empty() {
        return Err(SentenceIrError::BlankLine { line: *line_no });
    }
    Ok(Some(s))
}

fn validate_header(
    header: &StreamHeader,
    expected_schema_id: &'static str,
) -> Result<(), SentenceIrError> {
    if header.schema_id != expected_schema_id {
        return Err(SentenceIrError::UnexpectedSchemaId {
            expected: expected_schema_id,
            actual: header.schema_id.clone(),
        });
    }
    if header.producer.trim().is_empty() {
        return Err(SentenceIrError::EmptyProducer);
    }
    if header.expected_rows == 0 {
        return Err(SentenceIrError::EmptyStream);
    }
    Ok(())
}

/// `klaw.spec.v1.ast` JSONL 스트림을 읽고 헤더·행 수·봉투·좌표를 검증한다.
pub fn read_ast_units_reader<B: BufRead>(
    mut reader: B,
) -> Result<(StreamHeader, Vec<AstUnit>), SentenceIrError> {
    let mut raw = Vec::new();
    let mut line_no = 0usize;
    let Some(header_line) = read_strict_line(&mut reader, &mut raw, &mut line_no)? else {
        return Err(SentenceIrError::MissingHeader);
    };
    let header: StreamHeader = serde_json::from_str(&header_line).map_err(|e| {
        SentenceIrError::InvalidHeaderJson {
            line: line_no,
            message: e.to_string(),
        }
    })?;
    validate_header(&header, AST_SCHEMA_ID)?;

    let cap = usize::try_from(header.expected_rows)
        .unwrap_or(PREALLOC_CAP)
        .min(PREALLOC_CAP);
    let mut units = Vec::with_capacity(cap);
    let mut seen_coords: HashSet<String> = HashSet::with_capacity(cap);
    while let Some(line) = read_strict_line(&mut reader, &mut raw, &mut line_no)? {
        let unit: AstUnit =
            serde_json::from_str(&line).map_err(|e| SentenceIrError::InvalidRowJson {
                line: line_no,
                message: e.to_string(),
            })?;
        validate_unit_coord(line_no, &unit.coord)?;
        validate_envelope(line_no, &unit.coord, &unit.envelope)?;
        if !seen_coords.insert(coord_identity_key(&unit.coord)) {
            return Err(SentenceIrError::DuplicateUnitCoord {
                line: line_no,
                coord: format_coord(&unit.coord),
            });
        }
        units.push(unit);
    }

    let actual = u64::try_from(units.len()).map_err(|_| SentenceIrError::CounterOverflow {
        field: "ast.actual_rows",
    })?;
    if actual != header.expected_rows {
        return Err(SentenceIrError::RowCountMismatch {
            schema_id: header.schema_id,
            expected: header.expected_rows,
            actual,
        });
    }
    Ok((header, units))
}

pub fn read_ast_units_jsonl(input: &str) -> Result<(StreamHeader, Vec<AstUnit>), SentenceIrError> {
    read_ast_units_reader(BufReader::new(input.as_bytes()))
}

fn v_str(v: Option<&V>) -> Option<&str> {
    match v {
        Some(V::Str(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn v_str_list(v: Option<&V>) -> Vec<String> {
    let Some(V::List(xs)) = v else {
        return Vec::new();
    };
    xs.iter()
        .filter_map(|x| match x {
            V::Str(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            _ => None,
        })
        .collect()
}

fn summarize_item_dict(ir: &V) -> Option<String> {
    if let Some(np) = v_str(ir.get("np")).map(str::trim).filter(|s| !s.is_empty()) {
        return Some(np.to_string());
    }
    if let Some(cd) = v_str(ir.get("cond")).map(str::trim).filter(|s| !s.is_empty()) {
        return Some(cd.to_string());
    }
    let elems = v_str_list(ir.get("elems"));
    if !elems.is_empty() {
        return Some(elems.join(" "));
    }
    let refs = v_str_list(ir.get("refs"));
    if !refs.is_empty() {
        return Some(refs.join(", "));
    }
    None
}

fn ir_dict_to_clause_reading(
    r_idx: usize,
    fallback_modality: &str,
    fallback_text: &str,
    ir: &V,
) -> Option<ClauseReading> {
    let reading_id = format!("r{r_idx}");
    let modality_raw = v_str(ir.get("mod"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let fm = fallback_modality.trim();
            (!fm.is_empty()).then_some(fm)
        })
        .unwrap_or("DECL");
    let modality = modality_raw.to_string();
    let fb = fallback_text.trim();

    match modality_raw {
        "DEF" => {
            let term = v_str(ir.get("term"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let body = v_str(ir.get("body"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| (!fb.is_empty()).then(|| fb.to_string()))?;
            Some(ClauseReading {
                reading_id,
                modality,
                subject: term,
                condition: None,
                consequence: body,
            })
        }
        "HEADING" => {
            let text = v_str(ir.get("text"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| (!fb.is_empty()).then_some(fb))?;
            Some(ClauseReading {
                reading_id,
                modality,
                subject: None,
                condition: None,
                consequence: text.to_string(),
            })
        }
        "ITEMS" => {
            let mut parts = Vec::new();
            if let Some(V::List(groups)) = ir.get("items") {
                for (g_idx, grp) in groups.iter().enumerate() {
                    let first = match grp {
                        V::List(xs) => xs.first(),
                        d @ V::Dict(_) => Some(d),
                        _ => None,
                    };
                    if let Some(summary) = first.and_then(summarize_item_dict) {
                        parts.push(format!("{}: {summary}", g_idx + 1));
                    }
                }
            }
            let consequence = if !parts.is_empty() {
                parts.join("; ")
            } else if !fb.is_empty() {
                fb.to_string()
            } else {
                return None;
            };
            Some(ClauseReading {
                reading_id,
                modality,
                subject: None,
                condition: None,
                consequence,
            })
        }
        "ITEM" => {
            let cond = v_str(ir.get("cond"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let consequence = summarize_item_dict(ir)
                .or_else(|| (!fb.is_empty()).then(|| fb.to_string()))?;
            Some(ClauseReading {
                reading_id,
                modality,
                subject: None,
                condition: cond,
                consequence,
            })
        }
        _ => {
            // 이어받은 주체(#47)는 v1 에 구분할 칸이 없으므로 싣지 않는다. 원문에 있던 주체만 내보낸다.
            let subject = v_str(ir.get("subj").filter(|_| ir.get(crate::topic::FROM_KEY).is_none()))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let conds = v_str_list(ir.get("conds"));
            let excs = v_str_list(ir.get("excs"));
            let condition = match (conds.is_empty(), excs.is_empty()) {
                (true, true) => None,
                (false, true) => Some(conds.join(" ∧ ")),
                (true, false) => Some(format!("NOT({})", excs.join(" ∨ "))),
                (false, false) => Some(format!(
                    "{} ∧ NOT({})",
                    conds.join(" ∧ "),
                    excs.join(" ∨ ")
                )),
            };

            let mut pieces = v_str_list(ir.get("args"));
            if let Some(obj) = v_str(ir.get("obj")).map(str::trim).filter(|s| !s.is_empty()) {
                pieces.push(obj.to_string());
            }
            let verb = v_str(ir.get("verb"))
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(deleg) = v_str(ir.get("deleg"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let already_present = pieces.iter().any(|p| p.contains(deleg))
                    || verb.is_some_and(|vb| vb.contains(deleg));
                if !already_present {
                    pieces.push(format!("DELEG:{deleg}"));
                }
            }
            if let Some(vb) = verb {
                pieces.push(vb.to_string());
                if matches!(ir.get("caus"), Some(V::Bool(true))) {
                    // 시키는 꼴은 스키마에 칸이 없으므로 글에 드러낸다(#49).
                    pieces.push("(하게 함)".to_string());
                }
            }
            let consequence = if !pieces.is_empty() {
                pieces.join(" ")
            } else if !fb.is_empty() {
                fb.to_string()
            } else {
                return None;
            };
            Some(ClauseReading {
                reading_id,
                modality,
                subject,
                condition,
                consequence,
            })
        }
    }
}

fn build_failure_diagnostic(res: &V, fallback_text: &str) -> (String, String) {
    let reason_code = v_str(res.get("reason"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("formalization_failed")
        .to_string();

    let mut details = Vec::new();
    if let Some(rule) = v_str(res.get("rule")).map(str::trim).filter(|s| !s.is_empty()) {
        details.push(format!("rule={rule}"));
    }
    if let Some(at) = v_str(res.get("at")).map(str::trim).filter(|s| !s.is_empty()) {
        details.push(format!("at={at}"));
    }
    if let Some(tail) = v_str(res.get("tail")).map(str::trim).filter(|s| !s.is_empty()) {
        details.push(format!("tail={tail}"));
    }
    if let Some(V::Int(words)) = res.get("words") {
        details.push(format!("words={words}"));
    }
    let text_preview = v_str(res.get("text"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_text.trim());
    if !text_preview.is_empty() {
        let clipped: String = text_preview.chars().take(80).collect();
        details.push(format!("text={clipped}"));
    }
    let diagnostic = if details.is_empty() {
        format!("reason={reason_code}")
    } else {
        details.join("; ")
    };
    (reason_code, diagnostic)
}

fn clause_dict_to_result(
    coord: UnitCoord,
    clause_index: u32,
    ok: bool,
    res: &V,
    fallback_text: &str,
) -> ClauseParseResult {
    if !ok {
        let (reason_code, diagnostic) = build_failure_diagnostic(res, fallback_text);
        return ClauseParseResult::FormalizationFailed {
            coord,
            clause_index,
            reason_code,
            diagnostic,
        };
    }

    let fallback_mod = v_str(res.get("mod"))
        .or_else(|| v_str(res.get("rule")))
        .unwrap_or("DECL");
    let clause_text = v_str(res.get("text")).unwrap_or(fallback_text);
    let mut readings = Vec::new();
    if let Some(V::List(irs)) = res.get("ir") {
        for (idx, ir_v) in irs.iter().enumerate() {
            if let Some(reading) =
                ir_dict_to_clause_reading(idx, fallback_mod, clause_text, ir_v)
            {
                readings.push(reading);
            }
        }
    }

    if readings.is_empty() {
        return ClauseParseResult::FormalizationFailed {
            coord,
            clause_index,
            reason_code: "empty_readings".to_string(),
            diagnostic: format!("ok=true 이지만 유효한 ClauseReading 이 0건입니다 (text={clause_text})"),
        };
    }

    ClauseParseResult::ParsedReadings {
        coord,
        clause_index,
        readings,
    }
}

/// 단일 `AstUnit`을 1개 이상의 `ClauseParseResult` 행으로 결정론적으로 변환한다.
pub fn parse_ast_unit_with_table(
    unit: &AstUnit,
    table: &kterm::TermTable,
) -> Result<Vec<ClauseParseResult>, SentenceIrError> {
    parse_ast_unit_indexed(1, unit, table).map(|(_, rows)| rows)
}

/// `[수식]` 자리표시자 전용 텍스트인지 판정한다.
/// 끝 문장부호(`[수식]:`, `[수식];`)와 괄호 감싸기(`([수식])`) 변형도 포함하되,
/// `[수식]에 따라 산정한다`처럼 규범 텍스트 일부로 쓰인 경우는 거짓을 돌려준다.
fn is_formula_placeholder_only(cleaned: &str) -> bool {
    let mut s = cleaned.trim();
    loop {
        let before = s;
        s = s
            .trim()
            .trim_end_matches([':', '：', ';', '.', ',', '。', '、'])
            .trim();
        if let Some(inner) = s.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
            s = inner;
        }
        if s == before {
            break;
        }
    }
    !s.is_empty() && crate::py::is_match(&crate::lexer::FORMULA_ONLY, s)
}

fn parse_ast_unit_indexed(
    line: usize,
    unit: &AstUnit,
    table: &kterm::TermTable,
) -> Result<(UnitOutcome, Vec<ClauseParseResult>), SentenceIrError> {
    validate_unit_coord(line, &unit.coord)?;
    validate_envelope(line, &unit.coord, &unit.envelope)?;

    // 봉투 스킵 계약: `is_context_skeleton=true`, `Lifecycle::Deleted`, `norm_semantic_enabled=false`만 제외한다.
    // `Live`/`Future`/`Expired` 단위는 `norm_semantic_enabled`가 단일 파싱 게이트다(시효 구분이 필요한 소비자는 `coord`로 원본 `AstUnit` 봉투와 조인).
    if unit.envelope.is_context_skeleton {
        return Ok((
            UnitOutcome::Skipped,
            vec![ClauseParseResult::SkippedByEnvelope {
                coord: unit.coord.clone(),
                clause_index: 0,
                envelope_reason: "is_context_skeleton=true".to_string(),
            }],
        ));
    }
    if unit.envelope.lifecycle == Lifecycle::Deleted {
        return Ok((
            UnitOutcome::Skipped,
            vec![ClauseParseResult::SkippedByEnvelope {
                coord: unit.coord.clone(),
                clause_index: 0,
                envelope_reason: "lifecycle=deleted".to_string(),
            }],
        ));
    }
    if !unit.envelope.norm_semantic_enabled {
        return Ok((
            UnitOutcome::Skipped,
            vec![ClauseParseResult::SkippedByEnvelope {
                coord: unit.coord.clone(),
                clause_index: 0,
                envelope_reason: "norm_semantic_enabled=false".to_string(),
            }],
        ));
    }

    let is_item_unit = unit.coord.3.is_some();
    let is_article_root = unit.coord.2.is_none() && !is_item_unit;
    let cleaned = clean(&unit.text, is_article_root);

    if cleaned.is_empty() {
        return Ok((
            UnitOutcome::Skipped,
            vec![ClauseParseResult::SkippedByEnvelope {
                coord: unit.coord.clone(),
                clause_index: 0,
                envelope_reason: "empty_after_clean".to_string(),
            }],
        ));
    }
    if cleaned == "삭제" || analyze::is_deleted_only(&cleaned) {
        return Ok((
            UnitOutcome::Skipped,
            vec![ClauseParseResult::SkippedByEnvelope {
                coord: unit.coord.clone(),
                clause_index: 0,
                envelope_reason: "deleted_clause_text".to_string(),
            }],
        ));
    }

    // 호·목 단위를 포함한 `[수식]` 자리표시자 전용 텍스트는 비규범 수식으로 스킵해
    // `parsed_readings(modality=ITEM, consequence="[수식]: / ([수식])")` 같은 공허한 읽기를 만들지 않는다.
    if is_formula_placeholder_only(&cleaned) {
        return Ok((
            UnitOutcome::Skipped,
            vec![ClauseParseResult::SkippedByEnvelope {
                coord: unit.coord.clone(),
                clause_index: 0,
                envelope_reason: "non_normative_formula_or_table".to_string(),
            }],
        ));
    }

    let mut rows = Vec::new();
    if is_item_unit {
        let (ok, res) = analyze::analyze_cleaned_item_with_table(&cleaned, table);
        rows.push(clause_dict_to_result(
            unit.coord.clone(),
            0,
            ok,
            &res,
            &cleaned,
        ));
        if let Some(V::List(extras)) = res.get("extra_clauses") {
            for (k, extra) in extras.iter().enumerate() {
                let c_idx = u32::try_from(k + 1).map_err(|_| {
                    SentenceIrError::ClauseIndexOverflow {
                        line,
                        coord: format_coord(&unit.coord),
                    }
                })?;
                let extra_ok = !matches!(extra.get("ok"), Some(V::Bool(false)));
                rows.push(clause_dict_to_result(
                    unit.coord.clone(),
                    c_idx,
                    extra_ok,
                    extra,
                    &cleaned,
                ));
            }
        }
    } else {
        let clause_dicts = analyze::analyze_cleaned_text_with_table(&cleaned, table);
        if clause_dicts.is_empty() {
            return Ok((
                UnitOutcome::Skipped,
                vec![ClauseParseResult::SkippedByEnvelope {
                    coord: unit.coord.clone(),
                    clause_index: 0,
                    envelope_reason: "non_normative_formula_or_table".to_string(),
                }],
            ));
        }
        for (idx, c_dict) in clause_dicts.iter().enumerate() {
            let c_idx = u32::try_from(idx).map_err(|_| SentenceIrError::ClauseIndexOverflow {
                line,
                coord: format_coord(&unit.coord),
            })?;
            let ok = matches!(c_dict.get("ok"), Some(V::Bool(true)));
            rows.push(clause_dict_to_result(
                unit.coord.clone(),
                c_idx,
                ok,
                c_dict,
                &cleaned,
            ));
        }
    }

    let outcome = classify_unit_group(&rows);
    Ok((outcome, rows))
}

fn classify_unit_group(group: &[ClauseParseResult]) -> UnitOutcome {
    if group
        .iter()
        .all(|r| matches!(r, ClauseParseResult::SkippedByEnvelope { .. }))
    {
        UnitOutcome::Skipped
    } else if group
        .iter()
        .any(|r| matches!(r, ClauseParseResult::FormalizationFailed { .. }))
    {
        UnitOutcome::Failed
    } else {
        UnitOutcome::Parsed
    }
}

fn add_u64(acc: &mut u64, delta: u64, field: &'static str) -> Result<(), SentenceIrError> {
    *acc = acc
        .checked_add(delta)
        .ok_or(SentenceIrError::CounterOverflow { field })?;
    Ok(())
}

/// `AstUnit` 슬라이스를 기본 용어표로 파싱하고 이중 보존 등식(`units`, `clauses`)을 검증한다.
pub fn parse_ast_units(
    units: &[AstUnit],
) -> Result<(Vec<ClauseParseResult>, SentenceIrReport), SentenceIrError> {
    parse_ast_units_with_jobs(units, &kterm::TABLE, 1)
}

pub fn parse_ast_units_with_table(
    units: &[AstUnit],
    table: &kterm::TermTable,
) -> Result<(Vec<ClauseParseResult>, SentenceIrReport), SentenceIrError> {
    parse_ast_units_with_jobs(units, table, 1)
}

pub fn parse_ast_units_with_jobs(
    units: &[AstUnit],
    table: &kterm::TermTable,
    jobs: usize,
) -> Result<(Vec<ClauseParseResult>, SentenceIrReport), SentenceIrError> {
    if units.is_empty() {
        return Err(SentenceIrError::EmptyStream);
    }

    let mut seen_coords: HashSet<String> = HashSet::with_capacity(units.len().min(PREALLOC_CAP));
    for (idx, u) in units.iter().enumerate() {
        if !seen_coords.insert(coord_identity_key(&u.coord)) {
            return Err(SentenceIrError::DuplicateUnitCoord {
                line: idx + 2,
                coord: format_coord(&u.coord),
            });
        }
    }

    let per_unit: Vec<(UnitOutcome, Vec<ClauseParseResult>)> = if jobs <= 1 {
        units
            .iter()
            .enumerate()
            .map(|(idx, u)| parse_ast_unit_indexed(idx + 2, u, table))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(jobs)
            .build()
            .map_err(|e| SentenceIrError::ThreadPool(e.to_string()))?;
        pool.install(|| {
            units
                .par_iter()
                .enumerate()
                .map(|(idx, u)| parse_ast_unit_indexed(idx + 2, u, table))
                .collect::<Result<Vec<_>, _>>()
        })?
    };

    let input_units = u64::try_from(units.len()).map_err(|_| SentenceIrError::CounterOverflow {
        field: "units.input",
    })?;
    let mut unit_cons = Conservation {
        input: input_units,
        ok: 0,
        failed: 0,
        skipped: 0,
    };
    let mut all_rows = Vec::with_capacity(units.len());

    for (outcome, rows) in per_unit {
        match outcome {
            UnitOutcome::Parsed => add_u64(&mut unit_cons.ok, 1, "units.ok")?,
            UnitOutcome::Failed => add_u64(&mut unit_cons.failed, 1, "units.failed")?,
            UnitOutcome::Skipped => add_u64(&mut unit_cons.skipped, 1, "units.skipped")?,
        }
        all_rows.extend(rows);
    }

    let verified = verify_sentence_ir_rows(&all_rows)?;
    if verified.units != unit_cons {
        return Err(SentenceIrError::UnitCountMismatch {
            expected: unit_cons.input,
            actual: verified.units.input,
        });
    }
    verified.validate()?;
    Ok((all_rows, verified))
}

fn row_coord_and_index(row: &ClauseParseResult) -> (&UnitCoord, u32) {
    match row {
        ClauseParseResult::ParsedReadings {
            coord,
            clause_index,
            ..
        }
        | ClauseParseResult::FormalizationFailed {
            coord,
            clause_index,
            ..
        }
        | ClauseParseResult::SkippedByEnvelope {
            coord,
            clause_index,
            ..
        } => (coord, *clause_index),
    }
}

/// `ClauseParseResult` 행 배열의 불변식(비공허, 좌표, 연속 `clause_index`, 단위·절 보존 등식)을 검증한다.
pub fn verify_sentence_ir_rows(
    rows: &[ClauseParseResult],
) -> Result<SentenceIrReport, SentenceIrError> {
    if rows.is_empty() {
        return Err(SentenceIrError::EmptyStream);
    }

    let total_clauses = u64::try_from(rows.len()).map_err(|_| SentenceIrError::CounterOverflow {
        field: "clauses.input",
    })?;
    let mut clause_cons = Conservation {
        input: total_clauses,
        ok: 0,
        failed: 0,
        skipped: 0,
    };
    let mut unit_cons = Conservation {
        input: 0,
        ok: 0,
        failed: 0,
        skipped: 0,
    };

    let mut group_start: usize = 0;
    let mut seen_coords: HashSet<String> = HashSet::new();
    for (idx, row) in rows.iter().enumerate() {
        let line = idx + 2;
        let (coord, clause_index) = row_coord_and_index(row);
        validate_unit_coord(line, coord)?;

        if idx == 0 {
            if clause_index != 0 {
                return Err(SentenceIrError::NonContiguousClauseIndex {
                    line,
                    coord: format_coord(coord),
                    clause_index,
                });
            }
            seen_coords.insert(coord_identity_key(coord));
        } else {
            let (prev_coord, prev_idx) = row_coord_and_index(&rows[idx - 1]);
            if clause_index == 0 {
                if !seen_coords.insert(coord_identity_key(coord)) {
                    return Err(SentenceIrError::DuplicateUnitCoord {
                        line,
                        coord: format_coord(coord),
                    });
                }
                let outcome = classify_unit_group(&rows[group_start..idx]);
                add_u64(&mut unit_cons.input, 1, "units.input")?;
                match outcome {
                    UnitOutcome::Parsed => add_u64(&mut unit_cons.ok, 1, "units.ok")?,
                    UnitOutcome::Failed => add_u64(&mut unit_cons.failed, 1, "units.failed")?,
                    UnitOutcome::Skipped => add_u64(&mut unit_cons.skipped, 1, "units.skipped")?,
                }
                group_start = idx;
            } else {
                let expected_next = prev_idx.checked_add(1);
                if coord != prev_coord || Some(clause_index) != expected_next {
                    return Err(SentenceIrError::NonContiguousClauseIndex {
                        line,
                        coord: format_coord(coord),
                        clause_index,
                    });
                }
            }
        }

        match row {
            ClauseParseResult::ParsedReadings { readings, .. } => {
                if readings.is_empty() {
                    return Err(SentenceIrError::VacuousParsedReadings {
                        line,
                        coord: format_coord(coord),
                        clause_index,
                        reason: "readings 배열이 비어 있습니다",
                    });
                }
                let mut seen_ids = HashSet::with_capacity(readings.len());
                for r in readings {
                    if r.reading_id.trim().is_empty() {
                        return Err(SentenceIrError::VacuousParsedReadings {
                            line,
                            coord: format_coord(coord),
                            clause_index,
                            reason: "ClauseReading.reading_id 가 비어 있습니다",
                        });
                    }
                    if !seen_ids.insert(r.reading_id.as_str()) {
                        return Err(SentenceIrError::DuplicateReadingId {
                            line,
                            coord: format_coord(coord),
                            clause_index,
                            reading_id: r.reading_id.clone(),
                        });
                    }
                    if r.modality.trim().is_empty() {
                        return Err(SentenceIrError::VacuousParsedReadings {
                            line,
                            coord: format_coord(coord),
                            clause_index,
                            reason: "ClauseReading.modality 가 비어 있습니다",
                        });
                    }
                    if r.consequence.trim().is_empty() {
                        return Err(SentenceIrError::VacuousParsedReadings {
                            line,
                            coord: format_coord(coord),
                            clause_index,
                            reason: "ClauseReading.consequence 가 비어 있습니다",
                        });
                    }
                }
                add_u64(&mut clause_cons.ok, 1, "clauses.ok")?;
            }
            ClauseParseResult::FormalizationFailed {
                reason_code,
                diagnostic,
                ..
            } => {
                if reason_code.trim().is_empty() || diagnostic.trim().is_empty() {
                    return Err(SentenceIrError::InvalidRowJson {
                        line,
                        message: "FormalizationFailed 의 reason_code 또는 diagnostic 이 비어 있습니다"
                            .into(),
                    });
                }
                add_u64(&mut clause_cons.failed, 1, "clauses.failed")?;
            }
            ClauseParseResult::SkippedByEnvelope {
                envelope_reason, ..
            } => {
                if envelope_reason.trim().is_empty() {
                    return Err(SentenceIrError::InvalidRowJson {
                        line,
                        message: "SkippedByEnvelope 의 envelope_reason 이 비어 있습니다".into(),
                    });
                }
                add_u64(&mut clause_cons.skipped, 1, "clauses.skipped")?;
            }
        }
    }

    let last_outcome = classify_unit_group(&rows[group_start..]);
    add_u64(&mut unit_cons.input, 1, "units.input")?;
    match last_outcome {
        UnitOutcome::Parsed => add_u64(&mut unit_cons.ok, 1, "units.ok")?,
        UnitOutcome::Failed => add_u64(&mut unit_cons.failed, 1, "units.failed")?,
        UnitOutcome::Skipped => add_u64(&mut unit_cons.skipped, 1, "units.skipped")?,
    }

    let report = SentenceIrReport {
        units: unit_cons,
        clauses: clause_cons,
    };
    report.validate()?;
    Ok(report)
}

/// 보존 등식과 비공허 불변식을 검증한 뒤 `klaw.spec.v1.sentence_ir` JSONL 스트림을 기록한다.
pub fn write_sentence_ir_jsonl<W: Write>(
    writer: &mut W,
    producer: &str,
    rows: &[ClauseParseResult],
    expected_units: Option<u64>,
) -> Result<SentenceIrReport, SentenceIrError> {
    if producer.trim().is_empty() {
        return Err(SentenceIrError::EmptyProducer);
    }
    let report = verify_sentence_ir_rows(rows)?;
    if let Some(exp_u) = expected_units {
        if report.units.input != exp_u {
            return Err(SentenceIrError::UnitCountMismatch {
                expected: exp_u,
                actual: report.units.input,
            });
        }
    }

    let header = StreamHeader {
        schema_id: SENTENCE_IR_SCHEMA_ID.to_string(),
        producer: producer.to_string(),
        expected_rows: report.clauses.input,
    };
    serde_json::to_writer(&mut *writer, &header).map_err(|e| {
        SentenceIrError::InvalidHeaderJson {
            line: 1,
            message: e.to_string(),
        }
    })?;
    writer.write_all(b"\n")?;
    for (idx, row) in rows.iter().enumerate() {
        serde_json::to_writer(&mut *writer, row).map_err(|e| SentenceIrError::InvalidRowJson {
            line: idx + 2,
            message: e.to_string(),
        })?;
        writer.write_all(b"\n")?;
    }
    Ok(report)
}

/// `klaw.spec.v1.sentence_ir` JSONL 스트림을 읽고 헤더·행 수·보존 등식을 검증한다.
pub fn read_sentence_ir_reader<B: BufRead>(
    mut reader: B,
) -> Result<(StreamHeader, Vec<ClauseParseResult>, SentenceIrReport), SentenceIrError> {
    let mut raw = Vec::new();
    let mut line_no = 0usize;
    let Some(header_line) = read_strict_line(&mut reader, &mut raw, &mut line_no)? else {
        return Err(SentenceIrError::MissingHeader);
    };
    let header: StreamHeader = serde_json::from_str(&header_line).map_err(|e| {
        SentenceIrError::InvalidHeaderJson {
            line: line_no,
            message: e.to_string(),
        }
    })?;
    validate_header(&header, SENTENCE_IR_SCHEMA_ID)?;

    let cap = usize::try_from(header.expected_rows)
        .unwrap_or(PREALLOC_CAP)
        .min(PREALLOC_CAP);
    let mut rows = Vec::with_capacity(cap);
    while let Some(line) = read_strict_line(&mut reader, &mut raw, &mut line_no)? {
        let row: ClauseParseResult = serde_json::from_str(&line).map_err(|e| {
            SentenceIrError::InvalidRowJson {
                line: line_no,
                message: e.to_string(),
            }
        })?;
        rows.push(row);
    }

    let actual = u64::try_from(rows.len()).map_err(|_| SentenceIrError::CounterOverflow {
        field: "sentence_ir.actual_rows",
    })?;
    if actual != header.expected_rows {
        return Err(SentenceIrError::RowCountMismatch {
            schema_id: header.schema_id,
            expected: header.expected_rows,
            actual,
        });
    }

    let report = verify_sentence_ir_rows(&rows)?;
    Ok((header, rows, report))
}

pub fn read_sentence_ir_jsonl(
    input: &str,
) -> Result<(StreamHeader, Vec<ClauseParseResult>, SentenceIrReport), SentenceIrError> {
    read_sentence_ir_reader(BufReader::new(input.as_bytes()))
}

/// `--require-all-parsed` 계약: 보존 등식과 0건 스트림을 먼저 검증한 뒤 failed·skipped 없이
/// 모든 단위·절이 `ParsedReadings`여야 한다. 단독 호출도 0건·손상 리포트를 공허 통과시키지 않는다 (INV-03).
pub fn ensure_all_parsed(report: &SentenceIrReport) -> Result<(), SentenceIrError> {
    report.validate()?;
    let failed_units = report
        .units
        .failed
        .checked_add(report.units.skipped)
        .ok_or(SentenceIrError::CounterOverflow {
            field: "units.failed+skipped",
        })?;
    let failed_clauses = report
        .clauses
        .failed
        .checked_add(report.clauses.skipped)
        .ok_or(SentenceIrError::CounterOverflow {
            field: "clauses.failed+skipped",
        })?;
    if failed_units > 0 || failed_clauses > 0 {
        return Err(SentenceIrError::FormalizationFailuresPresent {
            failed_units,
            failed_clauses,
        });
    }
    Ok(())
}

/// `klaw.spec.v1.ast` 입력 스트림을 읽어 `klaw.spec.v1.sentence_ir` 스트림으로 변환·검증·방출한다.
pub fn emit_sentence_ir_stream<B: BufRead, W: Write>(
    reader: B,
    writer: &mut W,
    producer: &str,
    jobs: usize,
    require_all_parsed: bool,
) -> Result<SentenceIrReport, SentenceIrError> {
    let (ast_header, units) = read_ast_units_reader(reader)?;
    let (rows, report) = parse_ast_units_with_jobs(&units, &kterm::TABLE, jobs)?;
    if report.units.input != ast_header.expected_rows {
        return Err(SentenceIrError::UnitCountMismatch {
            expected: ast_header.expected_rows,
            actual: report.units.input,
        });
    }
    if require_all_parsed {
        ensure_all_parsed(&report)?;
    }
    write_sentence_ir_jsonl(writer, producer, &rows, Some(ast_header.expected_rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use klaw_spec::{CalendarDate, CorpusKind, DocRole, DocUid, ValidWindow};

    fn sample_doc() -> DocUid {
        DocUid {
            corpus: CorpusKind::Law,
            raw_id: "001706".to_string(),
            mst: "253527".to_string(),
            eff_date: CalendarDate::new(2026, 1, 1).unwrap(),
        }
    }

    fn live_envelope() -> ScopeEnvelope {
        ScopeEnvelope {
            lifecycle: Lifecycle::Live,
            doc_role: DocRole::PrimaryNorm,
            hierarchy_level: 2,
            norm_semantic_enabled: true,
            is_context_skeleton: false,
            valid_window: ValidWindow {
                from: CalendarDate::new(2026, 1, 1).unwrap(),
                to: None,
            },
        }
    }

    fn mk_unit(
        art: &str,
        para: Option<u32>,
        item: Option<&str>,
        sub: Option<&str>,
        text: &str,
        envelope: ScopeEnvelope,
    ) -> AstUnit {
        AstUnit {
            coord: UnitCoord(
                sample_doc(),
                art.to_string(),
                para,
                item.map(str::to_string),
                sub.map(str::to_string),
            ),
            heading: None,
            text: text.to_string(),
            envelope,
        }
    }

    #[test]
    fn golden_vector_sentence_ir_roundtrips_and_conserves_counts() {
        let vector = concat!(
            r#"{"schema_id": "klaw.spec.v1.sentence_ir", "producer": "klaw-spec-test", "expected_rows": 3}"#,
            "\n",
            r#"{"status": "parsed_readings", "coord": [{"corpus": "law", "raw_id": "001706", "mst": "253527", "eff_date": "2026-01-01"}, "제1조", 1, null, null], "clause_index": 0, "readings": [{"reading_id": "r0", "modality": "obligation", "subject": "행정기관", "condition": null, "consequence": "신고를 수리하여야 한다"}]}"#,
            "\n",
            r#"{"status": "formalization_failed", "coord": [{"corpus": "law", "raw_id": "001706", "mst": "253527", "eff_date": "2026-01-01"}, "제2조", 1, "1", null], "clause_index": 0, "reason_code": "unsupported_quantifier", "diagnostic": "nested quantifier not yet lowered"}"#,
            "\n",
            r#"{"status": "skipped_by_envelope", "coord": [{"corpus": "law", "raw_id": "001706", "mst": "253527", "eff_date": "2026-01-01"}, "제2조", 1, "1", null], "clause_index": 1, "envelope_reason": "is_context_skeleton=true"}"#,
            "\n"
        );
        let (header, rows, report) = read_sentence_ir_jsonl(vector).unwrap();
        assert_eq!(header.schema_id, SENTENCE_IR_SCHEMA_ID);
        assert_eq!(header.expected_rows, 3);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            report.clauses,
            Conservation {
                input: 3,
                ok: 1,
                failed: 1,
                skipped: 1,
            }
        );
        assert_eq!(
            report.units,
            Conservation {
                input: 2,
                ok: 1,
                failed: 1,
                skipped: 0,
            }
        );

        let mut out = Vec::new();
        let report2 = write_sentence_ir_jsonl(&mut out, &header.producer, &rows, Some(2)).unwrap();
        assert_eq!(report, report2);
        let (_, rows2, report3) =
            read_sentence_ir_jsonl(std::str::from_utf8(&out).unwrap()).unwrap();
        assert_eq!(rows, rows2);
        assert_eq!(report, report3);
    }

    #[test]
    fn mixed_units_preserve_unit_and_clause_conservation_and_job_determinism() {
        let mut skel_env = live_envelope();
        skel_env.is_context_skeleton = true;

        let mut del_env = live_envelope();
        del_env.lifecycle = Lifecycle::Deleted;

        let mut no_sem_env = live_envelope();
        no_sem_env.norm_semantic_enabled = false;

        let units = vec![
            // 1) 2개 절(본문 + 단서)로 나뉘는 정상 항 -> Parsed (clauses +2)
            mk_unit(
                "제1조",
                Some(1),
                None,
                None,
                "신청인은 서류를 제출하여야 한다. 다만, 긴급한 경우에는 생략할 수 있다.",
                live_envelope(),
            ),
            // 2) 호(item) 정상 파싱 -> Parsed (clauses +1)
            mk_unit("제1조", Some(1), Some("1"), None, "상호 또는 대표자의 변경", live_envelope()),
            // 3) 절단된 불완전 문장 -> Failed (clauses +1)
            mk_unit(
                "제2조",
                Some(1),
                None,
                None,
                "질병관리청장이 인정하는 경우 이를 조정할 수 있",
                live_envelope(),
            ),
            // 4) 문맥 골격 봉투 -> Skipped (clauses +1)
            mk_unit(
                "제3조",
                Some(1),
                None,
                None,
                "시장은 허가를 취소할 수 있다.",
                skel_env,
            ),
            // 5) 삭제 상태 봉투 -> Skipped (clauses +1)
            mk_unit("제4조", None, None, None, "제4조 삭제", del_env),
            // 6) norm_semantic_enabled=false 봉투 -> Skipped (clauses +1)
            mk_unit("제5조", None, None, None, "보조 참고 문장이다.", no_sem_env),
            // 7) 본문이 [수식] 전용이어서 clean 뒤 규범 절이 0개인 단위 -> 침묵 탈락 대신 Skipped (clauses +1)
            mk_unit("제6조", Some(1), None, None, "[수식]", live_envelope()),
        ];

        let mut ast_buf = Vec::new();
        let ast_header = StreamHeader {
            schema_id: AST_SCHEMA_ID.to_string(),
            producer: "unit-test".to_string(),
            expected_rows: units.len() as u64,
        };
        serde_json::to_writer(&mut ast_buf, &ast_header).unwrap();
        ast_buf.push(b'\n');
        for u in &units {
            serde_json::to_writer(&mut ast_buf, u).unwrap();
            ast_buf.push(b'\n');
        }

        let mut out_j1 = Vec::new();
        let rep1 = emit_sentence_ir_stream(
            BufReader::new(ast_buf.as_slice()),
            &mut out_j1,
            SENTENCE_IR_PRODUCER,
            1,
            false,
        )
        .unwrap();

        let mut out_j4 = Vec::new();
        let rep4 = emit_sentence_ir_stream(
            BufReader::new(ast_buf.as_slice()),
            &mut out_j4,
            SENTENCE_IR_PRODUCER,
            4,
            false,
        )
        .unwrap();

        // 병렬 스레드 수와 무관하게 바이트 단위 100% 동일해야 한다 (INV-06).
        assert_eq!(out_j1, out_j4);
        assert_eq!(rep1, rep4);
        assert_eq!(
            rep1.units,
            Conservation {
                input: 7,
                ok: 2,
                failed: 1,
                skipped: 4,
            }
        );
        assert_eq!(
            rep1.clauses,
            Conservation {
                input: 8,
                ok: 3,
                failed: 1,
                skipped: 4,
            }
        );
    }

    #[test]
    fn negative_controls_reject_missing_header_truncation_and_vacuous_rows() {
        // 1) 빈 스트림 / 헤더 누락 거부
        assert!(matches!(
            read_sentence_ir_jsonl(""),
            Err(SentenceIrError::MissingHeader)
        ));

        // 2) expected_rows == 0 공허 통과 거부 (INV-03)
        let zero_hdr =
            "{\"schema_id\":\"klaw.spec.v1.sentence_ir\",\"producer\":\"ksem-front\",\"expected_rows\":0}\n";
        assert!(matches!(
            read_sentence_ir_jsonl(zero_hdr),
            Err(SentenceIrError::EmptyStream)
        ));

        // 3) 행 누락(expected_rows=2, 실제 1행) 거부 (INV-02)
        let truncated = concat!(
            "{\"schema_id\":\"klaw.spec.v1.sentence_ir\",\"producer\":\"ksem-front\",\"expected_rows\":2}\n",
            "{\"status\":\"skipped_by_envelope\",\"coord\":[{\"corpus\":\"law\",\"raw_id\":\"1\",\"mst\":\"1\",\"eff_date\":\"2026-01-01\"},\"제1조\",null,null,null],\"clause_index\":0,\"envelope_reason\":\"lifecycle=deleted\"}\n"
        );
        assert!(matches!(
            read_sentence_ir_jsonl(truncated),
            Err(SentenceIrError::RowCountMismatch {
                expected: 2,
                actual: 1,
                ..
            })
        ));

        // 4) ParsedReadings 의 빈 readings 배열 거부 (INV-03)
        let vacuous = concat!(
            "{\"schema_id\":\"klaw.spec.v1.sentence_ir\",\"producer\":\"ksem-front\",\"expected_rows\":1}\n",
            "{\"status\":\"parsed_readings\",\"coord\":[{\"corpus\":\"law\",\"raw_id\":\"1\",\"mst\":\"1\",\"eff_date\":\"2026-01-01\"},\"제1조\",null,null,null],\"clause_index\":0,\"readings\":[]}\n"
        );
        assert!(matches!(
            read_sentence_ir_jsonl(vacuous),
            Err(SentenceIrError::VacuousParsedReadings { .. })
        ));

        // 5) clause_index 0 누락(첫 행이 clause_index=1) 거부
        let bad_idx = concat!(
            "{\"schema_id\":\"klaw.spec.v1.sentence_ir\",\"producer\":\"ksem-front\",\"expected_rows\":1}\n",
            "{\"status\":\"skipped_by_envelope\",\"coord\":[{\"corpus\":\"law\",\"raw_id\":\"1\",\"mst\":\"1\",\"eff_date\":\"2026-01-01\"},\"제1조\",null,null,null],\"clause_index\":1,\"envelope_reason\":\"lifecycle=deleted\"}\n"
        );
        assert!(matches!(
            read_sentence_ir_jsonl(bad_idx),
            Err(SentenceIrError::NonContiguousClauseIndex { .. })
        ));

        // 6) 상위 호(item) 없이 목(sub)만 있는 손상 UnitCoord 거부
        let bad_coord = mk_unit("제1조", Some(1), None, Some("가"), "본문", live_envelope());
        assert!(matches!(
            parse_ast_units(&[bad_coord]),
            Err(SentenceIrError::InvalidUnitCoord { .. })
        ));

        // 7) 무효 ScopeEnvelope (hierarchy_level > 9) 거부 (INV-04)
        let mut bad_env = live_envelope();
        bad_env.hierarchy_level = 12;
        let bad_env_unit = mk_unit("제1조", None, None, None, "본문", bad_env);
        assert!(matches!(
            parse_ast_units(&[bad_env_unit]),
            Err(SentenceIrError::InvalidEnvelope { .. })
        ));
    }

    #[test]
    fn lifecycle_future_and_expired_follow_norm_semantic_enabled_gate() {
        for lc in [Lifecycle::Future, Lifecycle::Expired] {
            let mut on_env = live_envelope();
            on_env.lifecycle = lc;
            on_env.norm_semantic_enabled = true;
            let (rows_on, rep_on) =
                parse_ast_units(&[mk_unit("제1조", None, None, None, "본문은 유효하다.", on_env)])
                    .unwrap();
            assert_eq!(rep_on.units.skipped, 0);
            assert!(!matches!(rows_on[0], ClauseParseResult::SkippedByEnvelope { .. }));

            let mut off_env = live_envelope();
            off_env.lifecycle = lc;
            off_env.norm_semantic_enabled = false;
            let (rows_off, rep_off) =
                parse_ast_units(&[mk_unit("제1조", None, None, None, "본문은 유효하다.", off_env)])
                    .unwrap();
            assert_eq!(rep_off.units.skipped, 1);
            assert!(matches!(
                &rows_off[0],
                ClauseParseResult::SkippedByEnvelope { envelope_reason, .. }
                    if envelope_reason == "norm_semantic_enabled=false"
            ));
        }
    }

    #[test]
    fn duplicate_unit_coord_is_rejected_at_input_parse_and_verify() {
        let u1 = mk_unit("제1조", None, None, None, "갑은 을에게 지급한다.", live_envelope());
        let u2 = mk_unit("제1조", None, None, None, "다른 본문이다.", live_envelope());
        assert!(matches!(
            parse_ast_units(&[u1.clone(), u2.clone()]),
            Err(SentenceIrError::DuplicateUnitCoord { line: 3, .. })
        ));
        let ast_jsonl = format!(
            "{header}\n{r1}\n{r2}\n",
            header = r#"{"schema_id":"klaw.spec.v1.ast","producer":"test","expected_rows":2}"#,
            r1 = serde_json::to_string(&u1).unwrap(),
            r2 = serde_json::to_string(&u2).unwrap(),
        );
        assert!(matches!(
            read_ast_units_jsonl(&ast_jsonl),
            Err(SentenceIrError::DuplicateUnitCoord { line: 3, .. })
        ));
        let dup_ir = concat!(
            r#"{"schema_id":"klaw.spec.v1.sentence_ir","producer":"ksem-front","expected_rows":2}"#,
            "
",
            r#"{"status":"skipped_by_envelope","coord":[{"corpus":"law","raw_id":"1","mst":"1","eff_date":"2026-01-01"},"제1조",null,null,null],"clause_index":0,"envelope_reason":"lifecycle=deleted"}"#,
            "
",
            r#"{"status":"skipped_by_envelope","coord":[{"corpus":"law","raw_id":"1","mst":"1","eff_date":"2026-01-01"},"제1조",null,null,null],"clause_index":0,"envelope_reason":"lifecycle=deleted"}"#,
            "
",
        );
        assert!(matches!(
            read_sentence_ir_jsonl(dup_ir),
            Err(SentenceIrError::DuplicateUnitCoord { line: 3, .. })
        ));
        let mut other_ver = mk_unit("제1조", None, None, None, "갑은 을에게 지급한다.", live_envelope());
        other_ver.coord.0.mst = "2".to_string();
        assert_eq!(parse_ast_units(&[u1, other_ver]).unwrap().1.units.input, 2);
    }

    #[test]
    fn item_formula_only_text_is_skipped_like_non_item_units() {
        let units = vec![
            mk_unit("제1조", Some(1), Some("1"), None, "[수식]", live_envelope()),
            mk_unit("제2조", Some(1), None, None, "[수식]", live_envelope()),
            mk_unit("제3조", Some(1), Some("1"), None, "[수식].", live_envelope()),
            mk_unit("제4조", Some(1), Some("1"), None, "[수식]:", live_envelope()),
            mk_unit("제5조", Some(1), Some("1"), None, "([수식])", live_envelope()),
            mk_unit("제6조", Some(1), None, None, "[수식]:", live_envelope()),
            mk_unit("제7조", Some(1), Some("1"), None, "[수식];", live_envelope()),
            mk_unit(
                "제8조",
                Some(1),
                Some("1"),
                None,
                "상호 또는 대표자의 변경",
                live_envelope(),
            ),
            mk_unit(
                "제9조",
                Some(1),
                Some("1"),
                None,
                "[수식]에 따라 산정한다",
                live_envelope(),
            ),
        ];
        let (rows, report) = parse_ast_units(&units).unwrap();
        let reason_of = |art: &str| -> Option<String> {
            rows.iter().find_map(|r| match r {
                ClauseParseResult::SkippedByEnvelope {
                    coord,
                    envelope_reason,
                    ..
                } if coord.1 == art => Some(envelope_reason.clone()),
                _ => None,
            })
        };
        let readings_of = |art: &str| -> &[ClauseReading] {
            match rows
                .iter()
                .find(|r| matches!(r, ClauseParseResult::ParsedReadings { coord, .. } if coord.1 == art))
            {
                Some(ClauseParseResult::ParsedReadings { readings, .. }) => readings,
                other => panic!("{art}: ParsedReadings 가 아님: {other:?}"),
            }
        };

        // item `[수식]` 전용 텍스트(문장부호·괄호 변형 포함)와 비-item 변형은 모두
        // 같은 비규범 수식 스킵으로 보존하고 공허 읽기를 만들지 않는다 (INV-03, INV-10).
        for art in ["제1조", "제2조", "제3조", "제4조", "제5조", "제6조", "제7조"] {
            assert_eq!(
                reason_of(art).as_deref(),
                Some("non_normative_formula_or_table"),
                "{art}"
            );
        }
        assert_eq!(
            report.units,
            Conservation {
                input: 9,
                ok: 2,
                failed: 0,
                skipped: 7,
            }
        );

        // 음성 대조 1: 실제 호·목 텍스트는 ITEM 읽기로 파싱되고 "[수식]" 같은 공허 읽기를 만들지 않는다.
        let readings = readings_of("제8조");
        assert!(!readings.is_empty());
        assert!(
            readings.iter().all(|r| r.modality == "ITEM"),
            "readings={readings:?}"
        );
        assert!(
            readings.iter().all(|r| r.consequence != "[수식]"),
            "readings={readings:?}"
        );

        // 음성 대조 2: `[수식]` 을 부분 포함한 규범 텍스트는 스킵되지 않고 읽기로 파싱된다.
        let partial = readings_of("제9조");
        assert!(!partial.is_empty(), "제9조 readings 없음");
        assert!(
            partial.iter().all(|r| r.modality == "DECL"),
            "readings={partial:?}"
        );
        assert!(
            partial.iter().any(|r| r.consequence.contains("산정")),
            "readings={partial:?}"
        );
    }

    #[test]
    fn item_formula_only_variants_are_skipped_and_partial_text_is_not() {
        // 양성 대조: 괄호·콜론 변형도 `[수식]` 전용 텍스트로 스킵한다.
        for (idx, text) in ["[수식]:", "([수식])", "([수식]):", "[수식]：", "([수식] [수식])"]
            .into_iter()
            .enumerate()
        {
            let unit = mk_unit(
                &format!("제{}조", idx + 1),
                Some(1),
                Some("1"),
                None,
                text,
                live_envelope(),
            );
            let (rows, report) = parse_ast_units(&[unit]).unwrap();
            assert_eq!(report.units.skipped, 1, "{text}");
            assert!(
                matches!(
                    &rows[0],
                    ClauseParseResult::SkippedByEnvelope { envelope_reason, .. }
                        if envelope_reason == "non_normative_formula_or_table"
                ),
                "{text}: {rows:?}"
            );
        }

        // 음성 대조: 부분 포함 규범 텍스트와 단위 주석이 붙은 텍스트는 스킵하지 않는다.
        for (idx, text) in [
            "[수식]에 따라 산정한다.",
            "다음 각 호의 [수식]",
            "[수식] (단위: 원)",
            "([수식]에 따라 산정한다)",
        ]
        .into_iter()
        .enumerate()
        {
            let unit = mk_unit(
                &format!("제{}조", idx + 11),
                Some(1),
                Some("1"),
                None,
                text,
                live_envelope(),
            );
            let (rows, report) = parse_ast_units(&[unit]).unwrap();
            assert_eq!(report.units.skipped, 0, "{text}");
            assert!(
                !matches!(rows[0], ClauseParseResult::SkippedByEnvelope { .. }),
                "{text}: {rows:?}"
            );
        }
    }

    #[test]
    fn require_all_parsed_rejects_skipped_units_and_clauses() {
        let mut del_env = live_envelope();
        del_env.lifecycle = Lifecycle::Deleted;
        let skipped_unit = mk_unit("제1조", None, None, None, "제1조 삭제", del_env);
        let mut ast_buf = Vec::new();
        let header = StreamHeader {
            schema_id: AST_SCHEMA_ID.to_string(),
            producer: "unit-test".to_string(),
            expected_rows: 1,
        };
        serde_json::to_writer(&mut ast_buf, &header).unwrap();
        ast_buf.push(b'\n');
        serde_json::to_writer(&mut ast_buf, &skipped_unit).unwrap();
        ast_buf.push(b'\n');

        // 기본 모드: 전부 스킵인 스트림도 보존 등식을 지켜 통과한다.
        let mut out = Vec::new();
        let rep = emit_sentence_ir_stream(
            BufReader::new(ast_buf.as_slice()),
            &mut out,
            SENTENCE_IR_PRODUCER,
            1,
            false,
        )
        .unwrap();
        assert_eq!(
            rep.units,
            Conservation {
                input: 1,
                ok: 0,
                failed: 0,
                skipped: 1,
            }
        );

        // --require-all-parsed: failed==0 이어도 skipped>0 이면 거부(출력 0바이트)
        let mut out_strict = Vec::new();
        assert!(matches!(
            emit_sentence_ir_stream(
                BufReader::new(ast_buf.as_slice()),
                &mut out_strict,
                SENTENCE_IR_PRODUCER,
                1,
                true
            ),
            Err(SentenceIrError::FormalizationFailuresPresent {
                failed_units: 1,
                failed_clauses: 1,
            })
        ));
        assert!(out_strict.is_empty());

        // 절 단위 스킵(parsed + skipped 혼합)도 ensure_all_parsed 가 거부한다.
        let mixed = SentenceIrReport {
            units: Conservation {
                input: 1,
                ok: 1,
                failed: 0,
                skipped: 0,
            },
            clauses: Conservation {
                input: 2,
                ok: 1,
                failed: 0,
                skipped: 1,
            },
        };
        assert!(matches!(
            ensure_all_parsed(&mixed),
            Err(SentenceIrError::FormalizationFailuresPresent {
                failed_units: 0,
                failed_clauses: 1,
            })
        ));

        // 음성 대조: 전부 파싱된 리포트와 AST 는 통과한다.
        let all_ok_report = SentenceIrReport {
            units: Conservation {
                input: 1,
                ok: 1,
                failed: 0,
                skipped: 0,
            },
            clauses: Conservation {
                input: 1,
                ok: 1,
                failed: 0,
                skipped: 0,
            },
        };
        assert!(ensure_all_parsed(&all_ok_report).is_ok());
        let live_only = vec![mk_unit(
            "제2조",
            Some(1),
            None,
            None,
            "시장은 허가를 취소할 수 있다.",
            live_envelope(),
        )];
        let (_, rep_live) = parse_ast_units(&live_only).unwrap();
        assert!(ensure_all_parsed(&rep_live).is_ok());
    }

    #[test]
    fn ensure_all_parsed_rejects_zero_and_broken_reports() {
        // 0건 스트림은 failed·skipped 가 모두 0이어도 공허 통과하지 않는다 (INV-03).
        let zero = SentenceIrReport {
            units: Conservation {
                input: 0,
                ok: 0,
                failed: 0,
                skipped: 0,
            },
            clauses: Conservation {
                input: 0,
                ok: 0,
                failed: 0,
                skipped: 0,
            },
        };
        assert!(matches!(
            ensure_all_parsed(&zero),
            Err(SentenceIrError::EmptyStream)
        ));

        // 단위 입력이 있어도 절 입력이 0건이면 여전히 공허 통과할 수 없다 (INV-03).
        let zero_clauses = SentenceIrReport {
            units: Conservation {
                input: 1,
                ok: 1,
                failed: 0,
                skipped: 0,
            },
            clauses: Conservation {
                input: 0,
                ok: 0,
                failed: 0,
                skipped: 0,
            },
        };
        assert!(matches!(
            ensure_all_parsed(&zero_clauses),
            Err(SentenceIrError::EmptyStream)
        ));

        // 보존 등식이 깨진 리포트도 Ok 로 통과하지 않는다 (INV-02).
        let broken_units = SentenceIrReport {
            units: Conservation {
                input: 2,
                ok: 1,
                failed: 0,
                skipped: 0,
            },
            clauses: Conservation {
                input: 1,
                ok: 1,
                failed: 0,
                skipped: 0,
            },
        };
        assert!(matches!(
            ensure_all_parsed(&broken_units),
            Err(SentenceIrError::Conservation {
                level: "units",
                ..
            })
        ));
        let broken_clauses = SentenceIrReport {
            units: Conservation {
                input: 1,
                ok: 1,
                failed: 0,
                skipped: 0,
            },
            clauses: Conservation {
                input: 2,
                ok: 1,
                failed: 0,
                skipped: 0,
            },
        };
        assert!(matches!(
            ensure_all_parsed(&broken_clauses),
            Err(SentenceIrError::Conservation {
                level: "clauses",
                ..
            })
        ));
    }

    #[test]
    fn ensure_all_parsed_rejects_empty_and_formula_partial_text_is_not_skipped() {
        // 0건 리포트는 단독 호출 시에도 거부되어야 한다.
        let empty = SentenceIrReport {
            units: Conservation { input: 0, ok: 0, failed: 0, skipped: 0 },
            clauses: Conservation { input: 0, ok: 0, failed: 0, skipped: 0 },
        };
        assert!(matches!(ensure_all_parsed(&empty), Err(SentenceIrError::EmptyStream)));

        // 부분 포함 규범 텍스트는 스킵되지 않아야 한다.
        let u_norm = mk_unit("제1조", Some(1), Some("1"), None, "[수식]에 따라 산정한다.", live_envelope());
        let (rows, rep) = parse_ast_units(&[u_norm]).unwrap();
        assert_eq!(rep.units.skipped, 0);
        assert!(!matches!(rows[0], ClauseParseResult::SkippedByEnvelope { .. }));
    }
}
