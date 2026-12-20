//! 워크스페이스 공용 경량 Rust 토큰 스트림 정규화 SHA-256 해시 생성기 (build.rs 및 런타임 공유 모듈, #20, #26).

use std::fs;
use std::path::{Path, PathBuf};

#[allow(dead_code)]
pub fn hash_str(s: &str, prefix: &str) -> String {
    let mut hasher = Sha256State::new();
    hasher.update(b"klaw-buildsig-str-sha256-v2\0");
    update_len_prefixed(&mut hasher, prefix.as_bytes());
    update_len_prefixed(&mut hasher, s.as_bytes());
    let hex = hasher.finalize_hex();
    format!("{prefix}_{}", &hex[..32])
}

#[allow(dead_code)]
pub fn hash_raw_files(base: &Path, files: &[&str], prefix: &str) -> String {
    if files.is_empty() {
        panic!(
            "buildsig: empty raw file list for prefix {prefix} under {}",
            base.display()
        );
    }
    let mut hasher = Sha256State::new();
    hasher.update(b"klaw-buildsig-raw-files-sha256-v2\0");
    update_len_prefixed(&mut hasher, prefix.as_bytes());
    for rel in files {
        let p = base.join(rel);
        println!("cargo:rerun-if-changed={}", p.display());
        let bytes = fs::read(&p)
            .unwrap_or_else(|e| panic!("buildsig: failed to read raw file {}: {e}", p.display()));
        let norm_bytes = normalize_text_crlf_if_utf8(&bytes);
        let rel_norm = rel_posix(Path::new(rel));
        update_len_prefixed(&mut hasher, rel_norm.as_bytes());
        hasher.update(&[0u8]);
        update_len_prefixed(&mut hasher, &norm_bytes);
        hasher.update(&[0xffu8]);
    }
    let hex = hasher.finalize_hex();
    format!("{prefix}_{}", &hex[..32])
}

#[allow(dead_code)]
pub fn hash_files(base: &Path, files: &[&str], prefix: &str) -> String {
    if files.is_empty() {
        panic!(
            "buildsig: empty file list for prefix {prefix} under {}",
            base.display()
        );
    }
    let mut hasher = Sha256State::new();
    hasher.update(b"klaw-buildsig-files-sha256-v2\0");
    update_len_prefixed(&mut hasher, prefix.as_bytes());
    for rel in files {
        let p = base.join(rel);
        println!("cargo:rerun-if-changed={}", p.display());
        let src = fs::read_to_string(&p)
            .unwrap_or_else(|e| panic!("buildsig: failed to read {}: {e}", p.display()));
        let rel_norm = rel_posix(Path::new(rel));
        let norm = if rel_norm.ends_with(".toml") || rel_norm.ends_with(".lock") {
            strip_toml_comments(&src)
        } else {
            normalize_rust_tokens(&src)
        };
        update_len_prefixed(&mut hasher, rel_norm.as_bytes());
        hasher.update(&[0u8]);
        update_len_prefixed(&mut hasher, norm.as_bytes());
        hasher.update(&[0xffu8]);
    }
    let hex = hasher.finalize_hex();
    format!("{prefix}_{}", &hex[..32])
}

fn update_len_prefixed(hasher: &mut Sha256State, data: &[u8]) {
    hasher.update(&(data.len() as u64).to_le_bytes());
    hasher.update(data);
}

/// UTF-8 텍스트 데이터(NUL 미포함)는 Windows/Linux 체크아웃 줄바꿈 차이(`CRLF` vs `LF`)에
/// 해시가 흔들리지 않도록 `LF`로 정규화한다 (`INV-06`, #26).
#[allow(dead_code)]
pub fn normalize_text_crlf_if_utf8(bytes: &[u8]) -> Vec<u8> {
    if !bytes.contains(&0u8) && std::str::from_utf8(bytes).is_ok() {
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                out.push(b'\n');
                i += 2;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        out
    } else {
        bytes.to_vec()
    }
}

#[allow(dead_code)]
pub fn collect_rs_rel(base: &Path, dir_rel: &str, exclude_rels: &[&str]) -> Vec<String> {
    let root_dir = base.join(dir_rel);
    println!("cargo:rerun-if-changed={}", root_dir.display());
    let mut paths = Vec::new();
    collect_rs_files(&root_dir, &mut paths);
    let mut rels: Vec<String> = paths
        .into_iter()
        .map(|p| {
            let rel = p.strip_prefix(base).unwrap_or_else(|e| {
                panic!(
                    "buildsig: {} is not under {}: {e}",
                    p.display(),
                    base.display()
                )
            });
            rel_posix(rel)
        })
        .filter(|rel| !exclude_rels.contains(&rel.as_str()))
        .collect();
    rels.sort();
    rels.dedup();
    if rels.is_empty() {
        panic!(
            "buildsig: no Rust source files found under {}",
            root_dir.display()
        );
    }
    rels
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let rd = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("buildsig: failed to read directory {}: {e}", dir.display()));
    for ent in rd {
        let ent = ent.unwrap_or_else(|e| {
            panic!("buildsig: directory entry error in {}: {e}", dir.display())
        });
        let p = ent.path();
        if p.is_dir() {
            println!("cargo:rerun-if-changed={}", p.display());
            collect_rs_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

#[allow(dead_code)]
pub fn strip_rust_for_hash(src: &str) -> String {
    normalize_rust_tokens(src)
}

fn rel_posix(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// TOML/Cargo.lock 주석 및 줄 단위 외곽 공백 정규화기 (#26).
/// 단일·다중 줄 문자열(`"..."`, `'...'`, `"""..."""`, `'''...'''`) 내부 공백·개행·`#` 문자는
/// 무손실 보존하고, 문자열 바깥의 `#` 주석(인라인 포함)·`CRLF -> LF`·빈 줄·줄 앞뒤 공백을 제거한다.
/// (줄 내부 토큰 간 공백 `a = 1` vs `a=1` 은 보수적으로 유지하여 과소 무효화 0건을 보장한다.)
#[allow(dead_code)]
pub fn strip_toml_comments(src: &str) -> String {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let norm_lf = src.replace("\r\n", "\n");
    let bytes = norm_lf.as_bytes();
    let mut cleaned = String::with_capacity(norm_lf.len());
    let mut i = 0usize;
    let mut line_buf = String::new();
    let mut in_multiline = false;

    let flush_line = |line: &mut String, out: &mut String, keep_raw_ws: bool| {
        if keep_raw_ws {
            out.push_str(line);
            out.push('\n');
        } else {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                out.push_str(trimmed);
                out.push('\n');
            }
        }
        line.clear();
    };

    while i < bytes.len() {
        // """ ... """ 다중 줄 기본 문자열
        if bytes[i..].starts_with(b"\"\"\"") {
            line_buf.push_str("\"\"\"");
            i += 3;
            in_multiline = true;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    let ch = norm_lf[i..].chars().next().unwrap();
                    line_buf.push(ch);
                    i += ch.len_utf8();
                    if i < bytes.len() {
                        let next_ch = norm_lf[i..].chars().next().unwrap();
                        if next_ch == '\n' {
                            flush_line(&mut line_buf, &mut cleaned, true);
                        } else {
                            line_buf.push(next_ch);
                        }
                        i += next_ch.len_utf8();
                    }
                    continue;
                }
                if bytes[i..].starts_with(b"\"\"\"") {
                    while i + 3 < bytes.len() && bytes[i + 3] == b'"' {
                        line_buf.push('"');
                        i += 1;
                    }
                    line_buf.push_str("\"\"\"");
                    i += 3;
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    flush_line(&mut line_buf, &mut cleaned, true);
                    i += 1;
                } else {
                    let ch = norm_lf[i..].chars().next().unwrap();
                    line_buf.push(ch);
                    i += ch.len_utf8();
                }
            }
            if !closed {
                return format!("RAW\0{norm_lf}");
            }
            continue;
        }

        // ''' ... ''' 다중 줄 리터럴 문자열
        if bytes[i..].starts_with(b"'''") {
            line_buf.push_str("'''");
            i += 3;
            in_multiline = true;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i..].starts_with(b"'''") {
                    while i + 3 < bytes.len() && bytes[i + 3] == b'\'' {
                        line_buf.push('\'');
                        i += 1;
                    }
                    line_buf.push_str("'''");
                    i += 3;
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    flush_line(&mut line_buf, &mut cleaned, true);
                    i += 1;
                } else {
                    let ch = norm_lf[i..].chars().next().unwrap();
                    line_buf.push(ch);
                    i += ch.len_utf8();
                }
            }
            if !closed {
                return format!("RAW\0{norm_lf}");
            }
            continue;
        }

        // "..." 단일 줄 기본 문자열
        if bytes[i] == b'"' {
            line_buf.push('"');
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    line_buf.push('\\');
                    i += 1;
                    if i >= bytes.len() {
                        return format!("RAW\0{norm_lf}");
                    }
                    let ch = norm_lf[i..].chars().next().unwrap();
                    line_buf.push(ch);
                    i += ch.len_utf8();
                } else if bytes[i] == b'"' {
                    line_buf.push('"');
                    i += 1;
                    closed = true;
                    break;
                } else if bytes[i] == b'\n' {
                    return format!("RAW\0{norm_lf}");
                } else {
                    let ch = norm_lf[i..].chars().next().unwrap();
                    line_buf.push(ch);
                    i += ch.len_utf8();
                }
            }
            if !closed {
                return format!("RAW\0{norm_lf}");
            }
            continue;
        }

        // '...' 단일 줄 리터럴 문자열
        if bytes[i] == b'\'' {
            line_buf.push('\'');
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    line_buf.push('\'');
                    i += 1;
                    closed = true;
                    break;
                } else if bytes[i] == b'\n' {
                    return format!("RAW\0{norm_lf}");
                } else {
                    let ch = norm_lf[i..].chars().next().unwrap();
                    line_buf.push(ch);
                    i += ch.len_utf8();
                }
            }
            if !closed {
                return format!("RAW\0{norm_lf}");
            }
            continue;
        }

        // 문자열 바깥 주석
        if bytes[i] == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if bytes[i] == b'\n' {
            flush_line(&mut line_buf, &mut cleaned, in_multiline);
            in_multiline = false;
            i += 1;
            continue;
        }

        let ch = norm_lf[i..].chars().next().unwrap();
        line_buf.push(ch);
        i += ch.len_utf8();
    }
    if !line_buf.is_empty() {
        flush_line(&mut line_buf, &mut cleaned, in_multiline);
    }
    cleaned
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tok<'a> {
    Ident(&'a str),
    Punct(&'a str),
    Literal(&'a str),
}

impl<'a> Tok<'a> {
    fn as_str(self) -> &'a str {
        match self {
            Tok::Ident(s) | Tok::Punct(s) | Tok::Literal(s) => s,
        }
    }
}

/// 주석·비의미 공백·`#[cfg(test)]`/`#[cfg(all(test, ...))]` 아이템을 토큰 단위로 제거하고,
/// 토큰 경계를 단일 공백으로 분리해 직렬화한다. 토큰화 불가 시 원문 바이트로 폴백한다.
#[allow(dead_code)]
pub fn normalize_rust_tokens(src: &str) -> String {
    let Ok(tokens) = lex_rust_tokens(src) else {
        return format!("RAW\0{src}");
    };
    let Ok(filtered) = filter_cfg_test_tokens(&tokens) else {
        return format!("RAW\0{src}");
    };
    let mut out = String::with_capacity(src.len());
    for (idx, tok) in filtered.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        out.push_str(tok.as_str());
    }
    out
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_is_ident_byte(bytes: &[u8], i: usize) -> bool {
    if i == 0 {
        return false;
    }
    let b = bytes[i - 1];
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn lex_rust_tokens(src: &str) -> Result<Vec<Tok<'_>>, ()> {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        // 줄 주석 //
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // 중첩 블록 주석 /* ... */
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1i32;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth != 0 {
                return Err(());
            }
            continue;
        }

        // 원시 문자열: r"...", r#"..."#, br#"..."#, cr#"..."#
        if !prev_is_ident_byte(bytes, i) {
            if let Some(end) = match_raw_string(bytes, i)? {
                out.push(Tok::Literal(&src[i..end]));
                i = end;
                continue;
            }
        }

        // 바이트 문자 리터럴: b'...'
        if !prev_is_ident_byte(bytes, i)
            && bytes[i] == b'b'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'\''
        {
            let end = match_char_literal(bytes, i + 1).ok_or(())?;
            out.push(Tok::Literal(&src[i..end]));
            i = end;
            continue;
        }

        // 일반 문자열 / 바이트 문자열 / C 문자열: "...", b"...", c"..."
        if bytes[i] == b'"'
            || (!prev_is_ident_byte(bytes, i)
                && (bytes[i] == b'b' || bytes[i] == b'c')
                && i + 1 < bytes.len()
                && bytes[i + 1] == b'"')
        {
            let start = i;
            if bytes[i] != b'"' {
                i += 1;
            }
            i += 1; // 여는 "
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i >= bytes.len() {
                        return Err(());
                    }
                    let ch = src[i..].chars().next().ok_or(())?;
                    i += ch.len_utf8();
                } else if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                } else {
                    let ch = src[i..].chars().next().ok_or(())?;
                    i += ch.len_utf8();
                }
            }
            if !closed {
                return Err(());
            }
            out.push(Tok::Literal(&src[start..i]));
            continue;
        }

        // 문자 리터럴 vs 라이프타임 ('a, 'static, '_)
        if bytes[i] == b'\'' {
            if let Some(end) = match_char_literal(bytes, i) {
                out.push(Tok::Literal(&src[i..end]));
                i = end;
                continue;
            }
            if let Some(ch) = src[i + 1..].chars().next() {
                if ch.is_alphabetic() || ch == '_' {
                    let mut j = i + 1 + ch.len_utf8();
                    while j < bytes.len() {
                        let c = src[j..].chars().next().unwrap();
                        if is_ident_char(c) {
                            j += c.len_utf8();
                        } else {
                            break;
                        }
                    }
                    out.push(Tok::Literal(&src[i..j]));
                    i = j;
                    continue;
                }
            }
            out.push(Tok::Punct("'"));
            i += 1;
            continue;
        }

        let ch = src[i..].chars().next().ok_or(())?;
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }

        if is_ident_char(ch) {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = src[i..].chars().next().unwrap();
                if is_ident_char(c) {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            out.push(Tok::Ident(&src[start..i]));
            continue;
        }

        // 다중 문자 Rust 연산자 (최장 일치)
        let rem = &src[i..];
        let multi = [
            "<<=", ">>=", "..=", "...", "&&", "||", "<<", ">>", "<=", ">=", "==", "!=", "->", "=>",
            "::", "..", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
        ];
        let mut matched_op = None;
        for op in multi {
            if rem.starts_with(op) {
                matched_op = Some(op);
                break;
            }
        }
        if let Some(op) = matched_op {
            out.push(Tok::Punct(op));
            i += op.len();
        } else {
            let len = ch.len_utf8();
            out.push(Tok::Punct(&src[i..i + len]));
            i += len;
        }
    }
    Ok(out)
}

fn match_raw_string(bytes: &[u8], i: usize) -> Result<Option<usize>, ()> {
    let mut j = i;
    if bytes[j] == b'b' || bytes[j] == b'c' {
        j += 1;
        if j >= bytes.len() {
            return Ok(None);
        }
    }
    if bytes[j] != b'r' {
        return Ok(None);
    }
    j += 1;
    let mut hashes = 0usize;
    while j < bytes.len() && bytes[j] == b'#' {
        hashes += 1;
        j += 1;
    }
    if j >= bytes.len() || bytes[j] != b'"' {
        return Ok(None);
    }
    j += 1;
    while j < bytes.len() {
        if bytes[j] == b'"' {
            let mut ok = true;
            for k in 0..hashes {
                if j + 1 + k >= bytes.len() || bytes[j + 1 + k] != b'#' {
                    ok = false;
                    break;
                }
            }
            if ok {
                return Ok(Some(j + 1 + hashes));
            }
        }
        j += 1;
    }
    Err(())
}

fn match_char_literal(bytes: &[u8], i: usize) -> Option<usize> {
    if i + 2 >= bytes.len() {
        return None;
    }
    if bytes[i + 1] == b'\\' {
        let mut j = i + 2;
        while j < bytes.len() && j <= i + 16 {
            if bytes[j] == b'\'' {
                return Some(j + 1);
            }
            if bytes[j] == b'\n' || bytes[j] == b'\r' {
                return None;
            }
            j += 1;
        }
        None
    } else {
        let s = std::str::from_utf8(&bytes[i + 1..]).ok()?;
        let ch = s.chars().next()?;
        if ch == '\'' || ch == '\n' || ch == '\r' {
            return None;
        }
        let after = i + 1 + ch.len_utf8();
        if after < bytes.len() && bytes[after] == b'\'' {
            Some(after + 1)
        } else {
            None
        }
    }
}

fn filter_cfg_test_tokens<'a>(tokens: &[Tok<'a>]) -> Result<Vec<Tok<'a>>, ()> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0usize;
    while i < tokens.len() {
        // 연속된 외부 속성 묶음(`#[derive(...)] #[cfg(test)] ...`) 전체를 한 단위로 검사한다.
        if let Some(first_end) = match_outer_attr(tokens, i)? {
            let mut attrs = vec![(i, first_end)];
            let mut j = first_end;
            while let Some(next_end) = match_outer_attr(tokens, j)? {
                attrs.push((j, next_end));
                j = next_end;
            }
            let any_test_cfg = attrs
                .iter()
                .any(|&(s, e)| is_test_only_cfg(&tokens[s + 2..e - 1]));
            if any_test_cfg {
                i = skip_annotated_item(tokens, j)?;
                continue;
            }
        }
        out.push(tokens[i]);
        i += 1;
    }
    Ok(out)
}

/// `#[ ... ]` 외부 속성(단 `#![ ... ]` 크레이트 내부 속성은 제외)의 끝 인덱스를 반환한다.
fn match_outer_attr(tokens: &[Tok<'_>], i: usize) -> Result<Option<usize>, ()> {
    if i + 2 >= tokens.len() {
        return Ok(None);
    }
    if tokens[i] != Tok::Punct("#") || tokens[i + 1] != Tok::Punct("[") {
        return Ok(None);
    }
    let mut depth = 0i32;
    let mut j = i + 1;
    while j < tokens.len() {
        match tokens[j] {
            Tok::Punct("[") => depth += 1,
            Tok::Punct("]") => {
                depth -= 1;
                if depth == 0 {
                    return Ok(Some(j + 1));
                }
            }
            _ => {}
        }
        j += 1;
    }
    Err(())
}

/// `cfg(test)` 또는 `cfg(all(..., test, ...))` 처럼 비-test 빌드에서 항상 비활성인 조건만 참을 반환한다.
fn is_test_only_cfg(inner: &[Tok<'_>]) -> bool {
    if inner.len() < 4 {
        return false;
    }
    if inner[0] != Tok::Ident("cfg")
        || inner[1] != Tok::Punct("(")
        || inner[inner.len() - 1] != Tok::Punct(")")
    {
        return false;
    }
    let args = &inner[2..inner.len() - 1];
    if args == [Tok::Ident("test")] {
        return true;
    }
    if args.len() >= 4
        && args[0] == Tok::Ident("all")
        && args[1] == Tok::Punct("(")
        && args[args.len() - 1] == Tok::Punct(")")
    {
        let all_inner = &args[2..args.len() - 1];
        let mut depth = 0i32;
        for slice in all_inner.split(|t| match t {
            Tok::Punct("(") => {
                depth += 1;
                false
            }
            Tok::Punct(")") => {
                depth -= 1;
                false
            }
            Tok::Punct(",") if depth == 0 => true,
            _ => false,
        }) {
            if slice == [Tok::Ident("test")] {
                return true;
            }
        }
    }
    false
}

fn is_top_item_keyword(tok: Tok<'_>) -> bool {
    matches!(
        tok,
        Tok::Ident("fn")
            | Tok::Ident("mod")
            | Tok::Ident("struct")
            | Tok::Ident("enum")
            | Tok::Ident("union")
            | Tok::Ident("trait")
            | Tok::Ident("impl")
            | Tok::Ident("type")
            | Tok::Ident("const")
            | Tok::Ident("static")
            | Tok::Ident("use")
            | Tok::Ident("extern")
            | Tok::Ident("macro_rules")
    )
}

fn skip_annotated_item(tokens: &[Tok<'_>], start: usize) -> Result<usize, ()> {
    let mut j = start;
    // 가시성 수식어 `pub` 또는 `pub(...)` 건너뛰기
    if j < tokens.len() && tokens[j] == Tok::Ident("pub") {
        j += 1;
        if j < tokens.len() && tokens[j] == Tok::Punct("(") {
            let mut d = 0i32;
            while j < tokens.len() {
                match tokens[j] {
                    Tok::Punct("(") => d += 1,
                    Tok::Punct(")") => {
                        d -= 1;
                        if d == 0 {
                            j += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
        }
    }
    // 함수/아이템 수식어 건너뛰기 (`default`, `async`, `unsafe`, `extern "..."`)
    while j < tokens.len() {
        match tokens[j] {
            Tok::Ident("default") | Tok::Ident("async") => j += 1,
            Tok::Ident("unsafe") => j += 1,
            Tok::Ident("extern") => {
                if matches!(tokens.get(j + 1), Some(Tok::Ident("crate"))) {
                    break;
                }
                j += 1;
                if j < tokens.len() && matches!(tokens[j], Tok::Literal(_)) {
                    j += 1;
                }
            }
            _ => break,
        }
    }
    if j >= tokens.len() {
        return Err(());
    }

    let is_const_block =
        tokens[j] == Tok::Ident("const") && tokens.get(j + 1) == Some(&Tok::Punct("{"));
    let is_item_kw = is_top_item_keyword(tokens[j]) && !is_const_block;

    // `let` 구문과 `const` 상수 선언(`const fn`/`const { ... }` 제외) 등은 반드시 최상위 `;` 에서 끝난다.
    let must_end_with_semi = match tokens[j] {
        Tok::Ident("use") | Tok::Ident("type") | Tok::Ident("static") | Tok::Ident("let") => true,
        Tok::Ident("extern") if tokens.get(j + 1) == Some(&Tok::Ident("crate")) => true,
        Tok::Ident("const") => {
            let next = tokens.get(j + 1).copied();
            !matches!(
                next,
                Some(Tok::Ident("fn"))
                    | Some(Tok::Ident("unsafe"))
                    | Some(Tok::Ident("async"))
                    | Some(Tok::Ident("extern"))
                    | Some(Tok::Punct("{"))
            )
        }
        _ => false,
    };
    let is_macro_rules = tokens[j] == Tok::Ident("macro_rules");

    let mut paren = 0i32;
    let mut bracket = 0i32;
    let mut brace = 0i32;
    let mut angle = 0i32;
    // 최상위(angle == 0) 제어문/가드(`if`/`while`/`match`/`loop`/`return`/`break`),
    // 초기화식·판별자(`=`; 단 `type` 별칭의 우변은 타입이므로 제외), 매치 암(`=>`)에 진입한 뒤에는
    // 맨 `<` / `<<` 가 제네릭이 아니라 비교·시프트 연산자이므로 터보피시(`::<...>`)만 제네릭으로 센다.
    let is_type_alias = tokens[j] == Tok::Ident("type");
    let mut in_expr = false;
    let mut k = j;
    while k < tokens.len() {
        match tokens[k] {
            Tok::Punct("(") => paren += 1,
            Tok::Punct(")") => {
                paren -= 1;
                if paren < 0 {
                    return Err(());
                }
            }
            Tok::Punct("[") => bracket += 1,
            Tok::Punct("]") => {
                bracket -= 1;
                if bracket < 0 {
                    return Err(());
                }
            }
            Tok::Punct("{") => {
                // 각도 괄호 안의 const 제네릭 인자(`Foo<{1+2}, u8>`)일 수 있으므로
                // `{`에서 각도 추적을 초기화하지 않는다.
                brace += 1;
            }
            Tok::Punct("}") => {
                if brace == 0
                    && paren == 0
                    && bracket == 0
                    && angle == 0
                    && !must_end_with_semi
                    && !is_item_kw
                {
                    // 후행 쉼표 없이 닫는 중괄호 직전에 끝나는 구조체 필드·열거형 변형·매치 암:
                    // 바깥 컨테이너의 `}` 는 소비하지 않고 반환한다.
                    return Ok(k);
                }
                brace -= 1;
                if brace < 0 {
                    return Err(());
                }
                if !must_end_with_semi && brace == 0 && paren == 0 && bracket == 0 && angle == 0 {
                    if is_macro_rules && tokens.get(k + 1) == Some(&Tok::Punct(";")) {
                        return Ok(k + 2);
                    }
                    if !is_item_kw {
                        // 비아이템 블록이 닫힌 뒤 `else` 가지나 후행 메서드/연산(`.`·`?`·`as`·순수 이항 연산자 등,
                        // 단 다음 문/꼬리식/패턴의 선두가 될 수 있는 `-`·`*`·`&`·`|`·`!`·`<` 는 제외)이 이어지면
                        // 식이 끝나지 않았으므로 계속 건너뛴다 (`INV-06`, #26).
                        if matches!(
                            tokens.get(k + 1),
                            Some(
                                Tok::Ident("else" | "as")
                                    | Tok::Punct(
                                        "."
                                            | "?"
                                            | "=>"
                                            | "+"
                                            | "/"
                                            | "%"
                                            | "^"
                                            | "=="
                                            | "!="
                                            | "<="
                                            | ">="
                                            | ">"
                                            | ">>"
                                            | "+="
                                            | "-="
                                            | "*="
                                            | "/="
                                            | "%="
                                            | "&="
                                            | "|="
                                            | "^="
                                            | "<<="
                                            | ">>="
                                    )
                            )
                        ) {
                            in_expr = true;
                            k += 1;
                            continue;
                        }
                        if tokens.get(k + 1) == Some(&Tok::Punct(",")) {
                            return Ok(k + 2);
                        }
                    }
                    return Ok(k + 1);
                }
            }
            Tok::Ident("if" | "while" | "match" | "loop" | "return" | "break")
                if !is_item_kw && paren == 0 && bracket == 0 && brace == 0 && angle == 0 =>
            {
                in_expr = true;
            }
            Tok::Punct("=>") if paren == 0 && bracket == 0 && brace == 0 => {
                angle = 0;
                in_expr = true;
            }
            // `=`는 `angle > 0` 인 연관 타입 바인딩(`Foo<A = u8, B = u16>`)에서는 그대로 통과하고,
            // 최상위(`angle == 0`) 초기화식·열거형 판별자에서만 표현식 모드로 전환한다.
            Tok::Punct("=")
                if !is_type_alias && paren == 0 && bracket == 0 && brace == 0 && angle == 0 =>
            {
                in_expr = true;
            }
            Tok::Punct("<")
                if paren == 0
                    && bracket == 0
                    && brace == 0
                    && (!in_expr
                        || angle > 0
                        || (k > j && tokens.get(k - 1) == Some(&Tok::Punct("::")))) =>
            {
                angle += 1;
            }
            Tok::Punct("<<")
                if paren == 0
                    && bracket == 0
                    && brace == 0
                    && (!in_expr
                        || angle > 0
                        || (k > j && tokens.get(k - 1) == Some(&Tok::Punct("::")))) =>
            {
                angle += 2;
            }
            Tok::Punct(">") if paren == 0 && bracket == 0 && brace == 0 && angle > 0 => {
                angle -= 1;
            }
            Tok::Punct(">>") if paren == 0 && bracket == 0 && brace == 0 && angle > 0 => {
                angle = (angle - 2).max(0);
            }
            Tok::Punct(",")
                if !is_item_kw && paren == 0 && bracket == 0 && brace == 0 && angle == 0 =>
            {
                return Ok(k + 1);
            }
            Tok::Punct(";") if paren == 0 && bracket == 0 && brace == 0 => {
                return Ok(k + 1);
            }
            _ => {}
        }
        k += 1;
    }
    Err(())
}

/// 외부 의존성 없는 표준 FIPS 180-4 SHA-256 구현 (`build.rs` 전용).
struct Sha256State {
    h: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256State {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    fn new() -> Self {
        Self {
            h: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn compress(h: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (dst, chunk) in w[..16].iter_mut().zip(block.as_chunks::<4>().0) {
            *dst = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
        for (&wi, &ki) in w.iter().zip(Self::K.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(ki)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            if data.len() < need {
                self.buf[self.buf_len..self.buf_len + data.len()].copy_from_slice(data);
                self.buf_len += data.len();
                return;
            }
            self.buf[self.buf_len..64].copy_from_slice(&data[..need]);
            let block = self.buf;
            Self::compress(&mut self.h, &block);
            self.buf_len = 0;
            data = &data[need..];
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            Self::compress(&mut self.h, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            Self::compress(&mut self.h, &block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        Self::compress(&mut self.h, &block);

        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(64);
        for word in self.h {
            for byte in word.to_be_bytes() {
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0x0f) as usize] as char);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inv10_cfg_test_generic_and_const_generic_fields_strip_completely() {
        // 연관 타입 바인딩(`A = u8, B = u16`)의 쉼표에서 절단되지 않아야 한다.
        let assoc_a = "pub struct S { pub a: u32, #[cfg(test)] pub t: Foo<A = u8, B = u16>, pub b: u8 }\npub fn f() -> u32 { 1 }";
        let assoc_b = "pub struct S { pub a: u32, #[cfg(test)] pub t: Foo<A = u16, B = u99>, pub b: u8 }\npub fn f() -> u32 { 1 }";
        let assoc_prod = "pub struct S { pub a: u32, #[cfg(test)] pub t: Foo<A = u8, B = u16>, pub b: u16 }\npub fn f() -> u32 { 1 }";
        assert_eq!(
            strip_rust_for_hash(assoc_a),
            strip_rust_for_hash(assoc_b),
            "#[cfg(test)] associated-type binding field must strip without leaking tokens after its comma"
        );
        assert!(!strip_rust_for_hash(assoc_a).contains("u99"));
        assert_ne!(
            strip_rust_for_hash(assoc_a),
            strip_rust_for_hash(assoc_prod),
            "production change after the stripped field must still change the normalized tokens"
        );

        // const 제네릭 인자(`Foo<{1+2}, u8>`)의 중괄호 뒤 쉼표에서 절단되지 않아야 한다.
        let const_a = "pub struct S { pub a: u32, #[cfg(test)] pub t: Foo<{1+2}, u8>, pub b: u8 }\npub fn f() -> u32 { 1 }";
        let const_b = "pub struct S { pub a: u32, #[cfg(test)] pub t: Foo<{3+4}, u99>, pub b: u8 }\npub fn f() -> u32 { 1 }";
        assert_eq!(
            strip_rust_for_hash(const_a),
            strip_rust_for_hash(const_b),
            "#[cfg(test)] const-generic field must strip without leaking tokens after its brace argument"
        );
        assert!(!strip_rust_for_hash(const_a).contains("u99"));

        // 매치 암 가드·본문 비교(`<`)와 `#[cfg(test)] if a < b { ... }` 문이 뒤따르는 프로덕션 토큰을 삼키면 안 된다(INV-05/06/10).
        let arm_t1 = "pub fn f(x: u8) -> u8 { match x { #[cfg(test)] y if y < 10 => 1, _ => 2 } }";
        let arm_t2 = "pub fn f(x: u8) -> u8 { match x { #[cfg(test)] y if y < 99 => 77, _ => 2 } }";
        let arm_p2 = "pub fn f(x: u8) -> u8 { match x { #[cfg(test)] y if y < 10 => 1, _ => 3 } }";
        let arm_clean = "pub fn f(x: u8) -> u8 { match x { _ => 2 } }";
        assert_eq!(strip_rust_for_hash(arm_t1), strip_rust_for_hash(arm_clean));
        assert_eq!(strip_rust_for_hash(arm_t1), strip_rust_for_hash(arm_t2));
        assert_ne!(
            strip_rust_for_hash(arm_t1),
            strip_rust_for_hash(arm_p2),
            "production match arm after #[cfg(test)] guard `<` must never be swallowed"
        );

        let rhs_cmp_a = "pub fn g(x: u8) -> bool { match x { #[cfg(test)] y => y < 10, _ => false } }";
        let rhs_cmp_b = "pub fn g(x: u8) -> bool { match x { #[cfg(test)] y => y < 10, _ => true } }";
        assert_ne!(strip_rust_for_hash(rhs_cmp_a), strip_rust_for_hash(rhs_cmp_b));

        let if_stmt_a = "pub fn h() -> u8 { #[cfg(test)] if 1 < 2 { side(); } 2 }";
        let if_stmt_b = "pub fn h() -> u8 { #[cfg(test)] if 1 < 2 { side(); } 3 }";
        let if_stmt_clean = "pub fn h() -> u8 { 2 }";
        assert_eq!(strip_rust_for_hash(if_stmt_a), strip_rust_for_hash(if_stmt_clean));
        assert_ne!(
            strip_rust_for_hash(if_stmt_a),
            strip_rust_for_hash(if_stmt_b),
            "trailing production expression after #[cfg(test)] `if 1 < 2 {{ ... }}` must remain hashed"
        );

        let disc_a = "#[repr(isize)] pub enum E { #[cfg(test)] A = (1 < 2) as isize, B = 2 }";
        let disc_b = "#[repr(isize)] pub enum E { #[cfg(test)] A = (1 < 2) as isize, B = 3 }";
        assert_ne!(strip_rust_for_hash(disc_a), strip_rust_for_hash(disc_b));

        // `#[cfg(test)]` 매치 암·`if-else` 문·`let` 구문의 `else` 가지 및 후행 `.`/`?` 연산이 누수되지 않고,
        // 뒤따르는 프로덕션 토큰(단항 `-1` 꼬리식 포함)은 그대로 해시에 반영되어야 한다 (`INV-06`/`INV-10`).
        let arm_else_1 = "pub fn f(x: u8) -> u8 { match x { #[cfg(test)] y => if y < 10 { 1 } else { 2 }, _ => 3 } }";
        let arm_else_2 = "pub fn f(x: u8) -> u8 { match x { #[cfg(test)] y => if y < 10 { 1 } else if y < 20 { 88 } else { 99 }, _ => 3 } }";
        let arm_else_prod = "pub fn f(x: u8) -> u8 { match x { #[cfg(test)] y => if y < 10 { 1 } else { 2 }, _ => 4 } }";
        let arm_else_clean = "pub fn f(x: u8) -> u8 { match x { _ => 3 } }";
        assert_eq!(strip_rust_for_hash(arm_else_1), strip_rust_for_hash(arm_else_clean));
        assert_eq!(strip_rust_for_hash(arm_else_1), strip_rust_for_hash(arm_else_2));
        assert_ne!(strip_rust_for_hash(arm_else_1), strip_rust_for_hash(arm_else_prod));

        let stmt_else_1 = "pub fn h() -> u8 { #[cfg(test)] if 1 < 2 { a(); } else { b(); } 2 }";
        let stmt_else_2 = "pub fn h() -> u8 { #[cfg(test)] if 1 < 2 { a(); } else { c(); } 2 }";
        let stmt_else_prod = "pub fn h() -> u8 { #[cfg(test)] if 1 < 2 { a(); } else { b(); } 3 }";
        assert_eq!(strip_rust_for_hash(stmt_else_1), strip_rust_for_hash(if_stmt_clean));
        assert_eq!(strip_rust_for_hash(stmt_else_1), strip_rust_for_hash(stmt_else_2));
        assert_ne!(strip_rust_for_hash(stmt_else_1), strip_rust_for_hash(stmt_else_prod));

        // 블록 직후 단항 연산자(`-1`, `*p`, `&x`)로 시작하는 프로덕션 꼬리식은 절대 삼키면 안 된다.
        let neg_tail_1 = "pub fn h() -> i32 { #[cfg(test)] if 1 < 2 { a(); } else { b(); } -1 }";
        let neg_tail_2 = "pub fn h() -> i32 { #[cfg(test)] if 1 < 2 { a(); } else { b(); } -2 }";
        assert_ne!(strip_rust_for_hash(neg_tail_1), strip_rust_for_hash(neg_tail_2));

        let let_else_1 = "pub fn l() -> u8 { #[cfg(test)] let v = if true { 1 } else { 2 }; 2 }";
        let let_else_2 = "pub fn l() -> u8 { #[cfg(test)] let v: Vec<u8> = if 1 < 2 { vec![1] } else { vec![99] }; 2 }";
        let let_else_prod = "pub fn l() -> u8 { #[cfg(test)] let v = if true { 1 } else { 2 }; 3 }";
        let let_else_clean = "pub fn l() -> u8 { 2 }";
        assert_eq!(strip_rust_for_hash(let_else_1), strip_rust_for_hash(let_else_clean));
        assert_eq!(strip_rust_for_hash(let_else_1), strip_rust_for_hash(let_else_2));
        assert_ne!(strip_rust_for_hash(let_else_1), strip_rust_for_hash(let_else_prod));

        let postfix_1 = "pub fn p(x: u8) -> Result<u8, ()> { #[cfg(test)] if x < 2 { Ok(1u8) } else { Err(()) }?.checked_add(1); Ok(2) }";
        let postfix_2 = "pub fn p(x: u8) -> Result<u8, ()> { #[cfg(test)] if x < 2 { Ok(9u8) } else { Err(()) }?.checked_add(99); Ok(2) }";
        let postfix_prod = "pub fn p(x: u8) -> Result<u8, ()> { #[cfg(test)] if x < 2 { Ok(1u8) } else { Err(()) }?.checked_add(1); Ok(3) }";
        assert_eq!(strip_rust_for_hash(postfix_1), strip_rust_for_hash(postfix_2));
        assert_ne!(strip_rust_for_hash(postfix_1), strip_rust_for_hash(postfix_prod));
    }
}
