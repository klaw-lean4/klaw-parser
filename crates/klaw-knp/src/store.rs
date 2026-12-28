//! 명사구 캐시 공유 저장소 (#244).
//!
//! `ksem/knp.py` 의 `_Store` 와 같은 SQLite 파일·테이블(`kv(ns, k, v) WITHOUT ROWID`)을 쓴다.
//! 두 층으로 나눈다.
//! - 형태소 층(`rm<hash>`): `(body, n_refs, pfx)` → `{"u": [["N", "..."], ...] | null}`
//! - 문법 층(`rg<hash>`): `[["N", "..."], ...]` → `Res` JSON
//! 문법만 바뀌면 형태소 층 캐시는 그대로 쓰고 문법 층만 다시 계산한다.

use crate::kiwi::KIWI_LIB_VERSION;
use crate::np::{Res, K};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[path = "../../buildsig.rs"]
mod buildsig;

static FP_ERR_SEQ: AtomicU64 = AtomicU64::new(0);

/// `namespaces_with_lib` 비실패 래퍼가 libkiwi 읽기 실패를 격리할 때 쓰는 고유 표식.
/// 호출마다 달라 미지정(`None`)·다른 실행의 캐시와의 충돌을 막지만, 반복 호출 시
/// 격리 이름공간이 정리 상한까지 누적된다(문서화된 트레이드오프).
fn unique_fp_err_tag(prefix: &str, kind: std::io::ErrorKind) -> String {
    let seq = FP_ERR_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}:{kind:?}:{}:{seq}:{nanos}", std::process::id())
}

/// 모델 지문 내부의 I/O 오류를 `(표식 종류, 위치, 오류 종류)` 기반의 결정론적 격리 표식으로 바꾼다 (#26).
/// 같은 상태에서는 항상 같은 값이 나오고(INV-06), 성공한 64-hex SHA-256과는 접두사가 달라 충돌하지 않는다.
fn fp_err_tag(prefix: &str, loc: &str, kind: std::io::ErrorKind) -> String {
    format!(
        "{prefix}:{kind:?}:{}",
        sha_full(&[prefix, loc, &format!("{kind:?}")])
    )
}

const FLUSH_BATCH: usize = 512;
pub const MAX_ROWS: i64 = 400_000;
pub const MAX_STORE_BYTES: i64 = 256 * 1024 * 1024;
pub const MAX_CACHE_KEY_BYTES: usize = 163_840;
pub const MAX_CACHE_VAL_BYTES: usize = 262_144;
pub const CACHE_BUSY_TIMEOUT_SECS: u64 = 5;

/// 전체 SHA-256(hex). 파일 내용·값 지문에 쓴다. 앞 8바이트만 쓰면 서로 다른 내용이 같은 지문이
/// 될 수 있어(생일 한계) 캐시 이름공간이 다른 모델을 같은 판으로 보게 된다(#815).
fn sha_full(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0u8]);
    }
    let d = h.finalize();
    let mut s = String::with_capacity(64);
    for b in d {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

/// 캐시 값과 열쇠를 묶는 서명. 값만 보고 판단할 수 없는 것(다른 판·다른 도구가 쓴 값, 손상,
/// 단위 종류나 경계가 어긋난 값)을 배제한다. 이 서명이 맞으면 이 소스(이름공간에 해시됨)가
/// 그 열쇠로 쓴 값이므로, 단위 열과 본문의 대응은 이 판이 만들 때 이미 지켜졌다는 뜻이다.
/// 서명이 없거나 다르면 캐시 없음으로 보고 다시 계산한다(#815).
fn value_sig(ns: &str, k: &str, v: &str) -> String {
    sha_full(&["kv1", ns, k, v])
}

/// 저장된 값의 서명을 검사하고, 맞으면 파싱한 값(`sig` 칸을 뺀 것)을 돌려준다. 값에서 `sig` 칸을
/// 빼고 다시 적은 글자열로 서명을 계산해 견준다. 서명 칸은 언제나 마지막에 붙으므로(serde_json 의
/// 순서 보존) 다시 적은 글자열이 저장할 때의 글자열과 같다. 검사에서 파싱한 값을 함께 돌려줘
/// 적중 경로에서 같은 JSON 을 두 번 파싱하지 않는다.
fn verify_sig(ns: &str, k: &str, raw: &str) -> Option<serde_json::Value> {
    let Ok(serde_json::Value::Object(mut m)) = serde_json::from_str(raw) else {
        return None;
    };
    let Some(serde_json::Value::String(sig)) = m.remove("sig") else {
        return None;
    };
    let unsigned = serde_json::to_string(&serde_json::Value::Object(m.clone())).ok()?;
    if value_sig(ns, k, &unsigned) != sig {
        return None;
    }
    Some(serde_json::Value::Object(m))
}

/// 공용 `crates/buildsig.rs` 토큰 정규화기를 단일 진실 공급원(SSOT)으로 공유한다 (`INV-06`, #26).
fn strip_rust_for_hash(src: &str) -> String {
    buildsig::strip_rust_for_hash(src)
}

/// 형태소 층·문법 층 이름공간 (#20, #26).
/// - 주석·공백·`#[cfg(test)]` 변경이 캐시를 깨지 않도록 공용 `crates/buildsig.rs` 정규화 해시 사용
/// - 정규화기 자체(`crates/buildsig.rs`) 코드가 바뀌어도 이름공간이 함께 갱신되도록 포함
/// - `libkiwi_sha`가 주어지면 `rm`에 동적 라이브러리 내용 SHA-256을 포함
#[cfg(test)]
fn namespaces_for_src(model_fp: &str, kiwi_src: &str, np_src: &str) -> (String, String) {
    namespaces_for_src_with_lib(model_fp, "", kiwi_src, np_src)
}

fn namespaces_for_src_with_lib(
    model_fp: &str,
    libkiwi_sha: &str,
    kiwi_src: &str,
    np_src: &str,
) -> (String, String) {
    let morph_src = match np_src.split_once("// ── CYK") {
        Some((a, _)) => a,
        None => np_src,
    };
    let buildsig_norm = strip_rust_for_hash(include_str!("../../buildsig.rs"));
    let kiwi_norm = strip_rust_for_hash(kiwi_src);
    let morph_norm = strip_rust_for_hash(morph_src);
    let np_norm = strip_rust_for_hash(np_src);
    let morph = sha_full(&[
        "rmorph",
        KIWI_LIB_VERSION,
        libkiwi_sha,
        model_fp,
        &buildsig_norm,
        &kiwi_norm,
        &morph_norm,
    ]);
    let gram = sha_full(&["rgram", &buildsig_norm, &np_norm]);
    (format!("rm{morph}"), format!("rg{gram}"))
}

fn hash_file_sha256(p: &Path) -> Result<String, std::io::Error> {
    use std::io::Read;
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[0..n]);
    }
    let d = h.finalize();
    let mut s = String::with_capacity(64);
    for b in d {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    Ok(s)
}

fn digest_or_fp_err(p: &Path, rel_loc: &str) -> String {
    match hash_file_sha256(p) {
        Ok(d) => d,
        Err(e) => fp_err_tag("io_err", rel_loc, e.kind()),
    }
}

fn collect_model_entries(
    base: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<(String, u64, String)>,
    seen: &mut std::collections::HashSet<PathBuf>,
) {
    // 깊이 상한은 스택을 지키기 위한 안전장치일 뿐이다. 지문은 실제 폴더 깊이만큼 내려간다.
    // 상한에 걸리면 표식을 남겨, 다 보지 못한 지문이 깊은 파일까지 본 지문과 같아지지 않게 한다.
    let rel = path_key(dir.strip_prefix(base).unwrap_or(dir));
    if depth > 256 {
        out.push((format!("{rel}/__depth_cap"), 0, "depth_cap".to_string()));
        return;
    }
    let rd = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) => {
            let tag = fp_err_tag("dir_err", &rel, e.kind());
            out.push((rel, 0, tag));
            return;
        }
    };
    let mut raw_entries = Vec::new();
    let mut entry_errs = Vec::new();
    let mut n_ent = 0usize;
    for ent_res in rd {
        n_ent += 1;
        match ent_res {
            Ok(e) => raw_entries.push(e),
            Err(err) => entry_errs.push(err.kind()),
        }
    }
    // `read_dir` 오류 항목도 오류 종류 문자열 기준으로 정렬한 뒤 순번을 부여해 파일시스템 반환 순서 의존을 없앤다.
    entry_errs.sort_by_key(|k| format!("{k:?}"));
    for (idx, kind) in entry_errs.into_iter().enumerate() {
        let loc = format!("{rel}/__entry_err_{idx}");
        let tag = fp_err_tag("entry_err", &loc, kind);
        out.push((loc, 0, tag));
    }
    // 파일시스템 `read_dir` 반환 순서에 따라 형제 심볼릭 링크 별칭의 `seen` 선점 여부가 흔들리지 않도록
    // 파일명 원시 바이트 기준으로 결정론적 정렬 후 재귀 순회한다 (`INV-06`, #26).
    raw_entries.sort_by(|a, b| {
        a.file_name()
            .as_encoded_bytes()
            .cmp(b.file_name().as_encoded_bytes())
    });
    for e in raw_entries {
        let p = e.path();
        let erel = e_ref_join(&rel, &p);
        let lm = match std::fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(err) => {
                let tag = fp_err_tag("stat_err", &erel, err.kind());
                out.push((erel, 0, tag));
                continue;
            }
        };
        let is_link = lm.file_type().is_symlink();
        let md = std::fs::metadata(&p); // 링크는 대상 메타데이터
        if is_link {
            // 심볼릭 링크 대상 경로 문자열(절대 경로 포함)을 지문에 넣지 않고,
            // 풀어낸 실제 파일·폴더 내용 해시와 순환 여부만 반영해 모델 이동 불변성을 유지한다 (#26).
            match &md {
                Ok(emd) if emd.is_dir() => match std::fs::canonicalize(&p) {
                    Ok(c) => {
                        if seen.insert(c) {
                            collect_model_entries(base, &p, depth + 1, out, seen);
                        } else {
                            out.push((erel, 0, "dir_link_loop".to_string()));
                        }
                    }
                    Err(err) => out.push((
                        erel.clone(),
                        0,
                        fp_err_tag("dir_link_err", &erel, err.kind()),
                    )),
                },
                Ok(emd) if emd.is_file() => {
                    let digest = digest_or_fp_err(&p, &erel);
                    out.push((erel, emd.len(), digest));
                }
                _ => {
                    out.push((erel, 0, "broken".to_string()));
                }
            }
            continue;
        }
        match md {
            Ok(emd) if emd.is_dir() => match std::fs::canonicalize(&p) {
                Ok(c) => {
                    if seen.insert(c) {
                        collect_model_entries(base, &p, depth + 1, out, seen);
                    } else {
                        out.push((erel, 0, "dir_loop".to_string()));
                    }
                }
                _ => collect_model_entries(base, &p, depth + 1, out, seen),
            },
            Ok(emd) if emd.is_file() => {
                let digest = digest_or_fp_err(&p, &erel);
                out.push((erel, emd.len(), digest));
            }
            _ => out.push((erel, 0, "broken".to_string())),
        }
    }
    if n_ent == 0 {
        out.push((format!("{rel}/__empty"), 0, "empty_dir".to_string()));
    }
}

fn e_ref_join(rel_dir: &str, p: &Path) -> String {
    let name = p.file_name().map(name_key).unwrap_or_default();
    if rel_dir.is_empty() {
        name
    } else {
        format!("{rel_dir}/{name}")
    }
}

/// 이름 하나를 지문에 넣을 수 있는 글자열로 바꾼다. 손실 변환(`to_string_lossy`)은 서로 다른
/// 이름(비UTF-8 바이트, 역슬래시가 든 이름)을 같은 글자열로 만들고, 역슬래시를 `/` 로 바꾸면
/// 이름 속 글자와 폴더 경계가 구분되지 않는다. 그래서 지문이 다른 모델을 같은 판으로 본다(#815).
/// 안전한 ASCII 만 그대로 쓰고 나머지 바이트는 `%XX` 로 적어 경계를 확실히 한다.
fn name_key(s: &std::ffi::OsStr) -> String {
    let mut o = String::with_capacity(s.len());
    for &b in s.as_encoded_bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'/' => {
                o.push(b as char)
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut o, "%{b:02x}");
            }
        }
    }
    o
}

fn path_key(p: &Path) -> String {
    let parts: Vec<String> = p.components().map(|c| name_key(c.as_os_str())).collect();
    parts.join("/")
}

/// 모델 지문은 절대 경로·mtime·심볼릭 링크 대상 경로 문자열을 배제하고
/// 상대 구조·바이트 길이·내용 SHA-256 만 반영한다 (#20, #26).
/// 비UTF-8 `Path` 도 손실 변환(`to_string_lossy`) 없이 원시 바이트 인코딩(`path_key`)으로 처리한다.
/// 읽기 실패 같은 I/O 오류는 `(경로, 오류 종류)` 기반 결정론적 격리 표식(`fp_err_tag`)으로
/// 반영해 같은 상태에서는 호출마다 같은 지문·이름공간이 나온다(INV-06).
fn model_fingerprint(model_path: &Path) -> String {
    let p = model_path;
    let pkey = path_key(p);
    let Ok(md) = std::fs::metadata(p) else {
        return format!("missing_model:{}", sha_full(&["missing_model", &pkey]));
    };
    if md.is_file() {
        let digest = digest_or_fp_err(p, "");
        return format!("f:{}:{digest}", md.len());
    }
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Ok(c) = std::fs::canonicalize(p) {
        seen.insert(c);
    }
    collect_model_entries(p, p, 0, &mut entries, &mut seen);
    if entries.is_empty() {
        return format!("empty_model:{}", sha_full(&["empty_model", &pkey]));
    }
    entries.sort_by(|a, b| (&a.0, a.1, &a.2).cmp(&(&b.0, b.1, &b.2)));
    let mut fp = String::from("d");
    for (n, len, dg) in entries {
        fp.push_str(&format!("|{n}:{len}:{dg}"));
    }
    fp
}

/// `libkiwi` 바이너리 해시를 생략(`None`)하고 모델·소스 정규화 해시만으로 이름공간을 계산한다.
/// 주의: 실제 `libkiwi`를 동적 적재하는 프로덕션 경로에서는 반드시 [`try_namespaces_with_lib`] 또는
/// [`Store::open_with_lib`] / [`Store::open_default_with_lib`]을 사용해야 한다 (#26).
pub fn namespaces(model_path: impl AsRef<Path>) -> (String, String) {
    namespaces_with_lib(model_path, None)
}

/// 경로 구분자(`/`, `\`)나 루트가 없는 단독 라이브러리 파일명(`libkiwi.so`, `libkiwi.dylib` 등)인지 판정한다.
pub(crate) fn is_bare_library_name(p: &Path) -> bool {
    if p.is_absolute() {
        return false;
    }
    let bytes = p.as_os_str().as_encoded_bytes();
    !bytes.is_empty() && !bytes.contains(&b'/') && !bytes.contains(&b'\\')
}

/// 단독 라이브러리 파일명을 OS 동적 로더(`dlopen`/`LoadLibraryW`)로 실제 적재한 뒤
/// 매핑된 심볼 주소(`dladdr`/`GetModuleHandleExW`)에서 확정된 디스크 파일 경로를 얻는다 (#26).
/// 사용자 공간 디렉터리 추측(`/etc/ld.so.cache`·`DT_RPATH`/`DT_RUNPATH`·아키텍처 불일치 위험)을
/// 전혀 하지 않으며, 실제 적재 경로를 확정할 수 없으면 즉시 `Err`를 반환한다 (`INV-05`, `INV-06`).
fn resolve_bare_library_via_os_loader(
    bare_lib: &Path,
    symbol_nul: &[u8],
) -> Result<PathBuf, String> {
    unsafe {
        let lib = libloading::Library::new(bare_lib).map_err(|e| {
            format!(
                "단독 파일명 라이브러리를 OS 동적 로더로 적재할 수 없어 실제 경로를 확정하지 못함 ({}): {}",
                bare_lib.display(),
                crate::kiwi::format_libloading_error(&e)
            )
        })?;
        let sym: libloading::Symbol<*const std::ffi::c_void> = lib.get(symbol_nul).map_err(|e| {
            format!(
                "적재된 라이브러리에서 심볼을 찾을 수 없어 경로를 확정하지 못함 ({}): {}",
                bare_lib.display(),
                crate::kiwi::format_libloading_error(&e)
            )
        })?;
        let resolved = crate::kiwi::loaded_library_path_from_sym(*sym).ok_or_else(|| {
            format!(
                "OS 동적 로더가 적재한 바이너리의 파일 경로를 심볼 주소에서 확정하지 못함 ({})",
                bare_lib.display()
            )
        })?;
        if is_bare_library_name(&resolved) || !resolved.is_file() {
            return Err(format!(
                "확정된 적재 경로가 유효한 디스크 파일이 아님 ({} -> {})",
                bare_lib.display(),
                resolved.display()
            ));
        }
        Ok(resolved)
    }
}

fn try_resolve_and_hash_libkiwi(lib_path: &Path) -> Result<String, String> {
    if !is_bare_library_name(lib_path) {
        return hash_file_sha256(lib_path).map_err(|e| {
            format!(
                "libkiwi 바이너리를 해싱할 수 없습니다 ({}): {e}",
                lib_path.display()
            )
        });
    }
    let resolved = resolve_bare_library_via_os_loader(lib_path, b"kiwi_version\0")?;
    hash_file_sha256(&resolved).map_err(|e| {
        format!(
            "적재 확정된 libkiwi 바이너리를 해싱할 수 없습니다 ({}): {e}",
            resolved.display()
        )
    })
}

/// `libkiwi` 동적 라이브러리 바이너리 내용 SHA-256 을 `rm` 에 포함해 이름공간을 계산하며,
/// 지정된 `libkiwi_path` 의 실제 적재 바이너리 경로를 확정하거나 읽을 수 없으면 `Err`를 반환한다 (#26).
pub fn try_namespaces_with_lib(
    model_path: impl AsRef<Path>,
    libkiwi_path: Option<&Path>,
) -> Result<(String, String), String> {
    let fp = model_fingerprint(model_path.as_ref());
    let lib_sha = match libkiwi_path {
        Some(p) => try_resolve_and_hash_libkiwi(p)?,
        None => String::new(),
    };
    Ok(namespaces_for_src_with_lib(
        &fp,
        &lib_sha,
        include_str!("kiwi.rs"),
        include_str!("np.rs"),
    ))
}

/// `libkiwi` 동적 라이브러리 바이너리 내용 SHA-256 을 `rm` 에 포함해 이름공간을 계산하는 비실패 래퍼 (#20, #26).
/// 주의: `libkiwi_path` 해싱 실패 시 상수 센티널 대신 호출마다 고유한 격리 태그를 섞어 미지정(`None`) 및
/// 타 실행 캐시와의 충돌(과소 무효화)을 막으므로, 읽기 실패 상태에서 반복 호출하면 격리 이름공간이
/// 행/용량 정리 상한 전까지 누적된다. 실패를 즉시 오류로 처리하려면 [`try_namespaces_with_lib`] 또는
/// [`Store::open_with_lib`]을 사용한다. 모델 지문 내부의 I/O 오류 표식은 결정론적이라 호출마다 달라지지 않는다.
pub fn namespaces_with_lib(
    model_path: impl AsRef<Path>,
    libkiwi_path: Option<&Path>,
) -> (String, String) {
    let fp = model_fingerprint(model_path.as_ref());
    let lib_sha = match libkiwi_path {
        Some(p) => try_resolve_and_hash_libkiwi(p)
            .unwrap_or_else(|_| unique_fp_err_tag("unreadable_lib", std::io::ErrorKind::NotFound)),
        None => String::new(),
    };
    namespaces_for_src_with_lib(
        &fp,
        &lib_sha,
        include_str!("kiwi.rs"),
        include_str!("np.rs"),
    )
}

/// `KLAW_KNP_CACHE` 의 끄는 값인가. 대소문자를 가리지 않는다(#903: `false` 가 상대 경로 `false` 가 됐다).
fn is_cache_off_token(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "" | "off" | "0" | "none" | "false" | "no" | "n" | "f" | "disabled" | "disable"
    )
}

/// 공유 캐시 경로. `KLAW_KNP_CACHE` 가 있으면 그것(빈값/off/0/none/false 등이면 끔),
/// 없으면 `XDG_CACHE_HOME` 또는 `$HOME/.cache` 아래 `klaw/knp.sqlite`.
/// 환경변수 값은 UTF-8 이 아니어도 그대로 경로로 받는다(없는 것으로 보고 다른 곳에 쓰지 않는다).
pub fn default_store_path() -> Option<PathBuf> {
    if let Some(v) = std::env::var_os("KLAW_KNP_CACHE") {
        if let Some(s) = v.to_str() {
            if is_cache_off_token(s) {
                return None;
            }
            return Some(PathBuf::from(s));
        }
        return Some(PathBuf::from(v));
    }
    let xdg = std::env::var("XDG_CACHE_HOME").ok();
    let home = std::env::var("HOME").ok();
    default_store_path_for(None, xdg.as_deref(), home.as_deref())
}

/// `default_store_path` 의 환경변수 없는 계산.
/// - `KLAW_KNP_CACHE` 는 앞뒤 공백을 조용히 자르지 않는다. 자르면 사용자가 적은 경로와 다른 곳에
///   캐시를 쓰거나 반대로 꺼진 줄 모르게 된다(#815).
/// - 상대 경로 `XDG_CACHE_HOME` 은 XDG 규격대로 무시하고, 상대 경로 `HOME` 도 작업 디렉터리에 따라
///   캐시 위치가 달라지지 않게 받지 않는다(#815).
pub fn default_store_path_for(
    knp_cache: Option<&str>,
    xdg: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    if let Some(p) = knp_cache {
        if is_cache_off_token(p) {
            return None;
        }
        return Some(PathBuf::from(p));
    }
    if let Some(xdg) = xdg {
        // XDG 규격: 상대 경로는 무시한다. 그대로 쓰면 작업 디렉터리에 따라 캐시 위치가 달라진다.
        if !xdg.is_empty() && Path::new(xdg).is_absolute() {
            return Some(PathBuf::from(xdg).join("klaw").join("knp.sqlite"));
        }
    }
    let home = home?;
    if home.is_empty() || !Path::new(home).is_absolute() {
        return None;
    }
    Some(
        PathBuf::from(home)
            .join(".cache")
            .join("klaw")
            .join("knp.sqlite"),
    )
}

pub struct Store {
    conn: Connection,
    ns_morph: String,
    ns_gram: String,
    pending: BTreeMap<(String, String), String>,
    max_rows: i64,
    max_bytes: i64,
    broken: Option<String>,
}

impl Store {
    /// `libkiwi` 바이너리 해시를 생략(`None`)하고 공유 캐시를 연다.
    /// 주의: 실제 `libkiwi`를 적재하는 경로에서는 과소 무효화 방지를 위해 반드시 [`Store::open_with_lib`]을 사용한다 (#26).
    pub fn open(path: &Path, model_path: impl AsRef<Path>) -> Result<Store, String> {
        Self::open_with_lib(path, model_path, None)
    }

    /// `libkiwi_path`가 `Some`으로 주어졌을 때 실제 적재 바이너리를 찾거나 해싱할 수 없으면
    /// 상수 센티널로 캐시를 여는 대신 즉시 `Err`를 반환해 과소 무효화를 원천 차단한다 (`INV-06`, #26).
    pub fn open_with_lib(
        path: &Path,
        model_path: impl AsRef<Path>,
        libkiwi_path: Option<&Path>,
    ) -> Result<Store, String> {
        let (ns_morph, ns_gram) = try_namespaces_with_lib(model_path, libkiwi_path)?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        conn.busy_timeout(Duration::from_secs(CACHE_BUSY_TIMEOUT_SECS))
            .map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS kv (
                 ns TEXT NOT NULL,
                 k TEXT NOT NULL,
                 v TEXT NOT NULL,
                 PRIMARY KEY (ns, k)
             ) WITHOUT ROWID;",
        )
        .map_err(|e| e.to_string())?;
        let mut st = Store {
            conn,
            ns_morph,
            ns_gram,
            pending: BTreeMap::new(),
            max_rows: MAX_ROWS,
            max_bytes: MAX_STORE_BYTES,
            broken: None,
        };
        if let Err(e) = st.trim_rows() {
            st.degrade(format!("캐시 정리 실패({e})"));
        }
        Ok(st)
    }

    /// 시험 전용 상한 조정(운영 공개 API 비노출). 작은 상한으로 실행 중 `flush` 행·바이트 정리를 검증한다.
    #[cfg(test)]
    fn set_limits(&mut self, max_rows: i64, max_bytes: i64) -> Result<(), String> {
        self.max_rows = max_rows.max(1);
        self.max_bytes = max_bytes.max(1);
        self.trim_limits_to(self.max_rows, self.max_bytes)
    }

    /// `libkiwi` 해시를 생략(`None`)한 기본 경로 캐시 열기. 동적 적재 경로에서는 [`Store::open_default_with_lib`]을 사용한다 (#26).
    pub fn open_default(model_path: impl AsRef<Path>) -> Option<Store> {
        Self::open_default_with_lib(model_path, None)
    }

    pub fn open_default_with_lib(
        model_path: impl AsRef<Path>,
        libkiwi_path: Option<&Path>,
    ) -> Option<Store> {
        let path = default_store_path()?;
        match Store::open_with_lib(&path, model_path, libkiwi_path) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("[주의] 명사구 캐시를 열 수 없어 캐시 없이 계산합니다: {e}");
                None
            }
        }
    }

    fn degrade(&mut self, why: String) {
        if self.broken.is_none() {
            eprintln!("[주의] 명사구 캐시를 더 쓰지 않습니다: {why}");
            self.broken = Some(why);
        }
        self.pending.clear();
    }

    /// 캐시를 쓰지 않는 상태인가(스키마 불일치·조회·쓰기 실패).
    pub fn degraded(&self) -> bool {
        self.broken.is_some()
    }

    /// 아직 저장하지 않은 건수. 실패한 뒤에 상한을 넘겨 쌓이지 않는지 시험에 쓴다.
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    fn lookup_raw(&mut self, ns: &str, k: &str) -> Option<String> {
        if self.broken.is_some() {
            return None;
        }
        if let Some(v) = self.pending.get(&(ns.to_string(), k.to_string())) {
            return Some(v.clone());
        }
        // 조회 오류를 `None`(캐시 없음)으로 접으면 스키마가 다른 캐시에서 매번 조용히 다시 계산하고
        // 넣기는 계속 실패한다. 오류를 드러내고 캐시를 끊는다(#755).
        // 원시 값이 쓰기 상한(MAX_CACHE_VAL_BYTES)을 넘는 오염 행은 SQLite 조건절에서 먼저 걸러
        // 거대 문자열을 Rust 메모리에 적재하기 전에 캐시 없음으로 본다(#11). 텍스트가 아닌 손상
        // 자료형(NULL·BLOB·정수 등)은 1바이트 BLOB 으로 바꿔 조회 오류 경로(degrade)를 유지한다.
        match self
            .conn
            .query_row(
                "SELECT CASE WHEN typeof(v) = 'text' THEN v ELSE zeroblob(1) END \
                 FROM kv \
                 WHERE ns = ?1 AND k = ?2 \
                   AND (typeof(v) != 'text' \
                        OR (length(v) <= ?3 AND length(CAST(v AS BLOB)) <= ?3))",
                params![ns, k, MAX_CACHE_VAL_BYTES as i64],
                |r| r.get::<_, String>(0),
            )
            .optional()
        {
            Ok(Some(raw)) if raw.len() > MAX_CACHE_VAL_BYTES => None,
            Ok(v) => v,
            Err(e) => {
                self.degrade(format!("캐시 조회 실패({e})"));
                None
            }
        }
    }

    /// 서명이 맞는 값을 파싱한 채로 돌려준다. 서명이 없거나 열쇠와 맞지 않으면(다른 판·다른 도구가
    /// 쓴 값, 손상) 캐시 없음으로 본다. 이 판이 쓴 값만 믿기 위해서다(#815).
    fn get_signed(&mut self, ns: &str, k: &str) -> Option<serde_json::Value> {
        let raw = self.lookup_raw(ns, k)?;
        verify_sig(ns, k, &raw)
    }

    /// 값을 서명과 함께 저장할 JSON 글자열로 만든다. 서명은 값(열쇠 차례를 지킨 글자열)에
    /// 이름공간·열쇠를 이어 붙여 섞은 것이라, 값이나 열쇠가 바뀌면 맞지 않는다.
    fn signed(ns: &str, k: &str, body: serde_json::Value) -> Option<String> {
        let m = match body {
            serde_json::Value::Object(m) => m,
            _ => return None,
        };
        let unsigned = serde_json::to_string(&serde_json::Value::Object(m.clone())).ok()?;
        let sig = value_sig(ns, k, &unsigned);
        let mut m = m;
        m.insert("sig".into(), serde_json::Value::String(sig));
        serde_json::to_string(&serde_json::Value::Object(m)).ok()
    }

    pub fn get_morph(
        &mut self,
        body: &str,
        n_refs: usize,
        pfx: &str,
    ) -> Option<Option<Vec<(K, String)>>> {
        if body.len() > crate::np::MAX_BODY_BYTES || n_refs > crate::np::MAX_REFS {
            return None;
        }
        let k = serde_json::to_string(&(body, n_refs, pfx)).ok()?;
        if k.len() > MAX_CACHE_KEY_BYTES {
            return None;
        }
        let val = self.get_signed(&self.ns_morph.clone(), &k)?;
        let u = val.get("u")?;
        if u.is_null() {
            return Some(None);
        }
        let arr = u.as_array()?;
        if arr.len() > crate::np::MAX_UNITS {
            return None;
        }
        if arr.is_empty() && !body.trim().is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let pair = item.as_array()?;
            if pair.len() != 2 {
                return None;
            }
            let kind = K::from_str(pair[0].as_str()?)?;
            let text = pair[1].as_str()?.to_string();
            if kind == K::V || text.is_empty() {
                return None;
            }
            out.push((kind, text));
        }
        // 열쇠는 같은데 내용이 본문과 다른 값(다른 판·다른 도구가 쓴 캐시)은 무효로 본다.
        if !crate::np::units_match_body(&out, body, n_refs, pfx) {
            return None;
        }
        Some(Some(out))
    }

    pub fn put_morph(
        &mut self,
        body: &str,
        n_refs: usize,
        pfx: &str,
        units: &Option<Vec<(K, String)>>,
    ) {
        if self.broken.is_some()
            || body.len() > crate::np::MAX_BODY_BYTES
            || n_refs > crate::np::MAX_REFS
        {
            return;
        }
        if let Some(us) = units.as_ref() {
            // 읽기 경로(`get_morph`)가 거부할 단위 열(준말 길이 0 복원으로 단위 표기가 원문 글자열보다 길어진 경우 포함, #44)은
            // 원문 글자 보존(`units_match_body`, INV-02·INV-05)을 완화하지 않고 쓰기 단계에서 미리 걸러 불필요한 SQLite `rm` 저장을 막는다(문법 층 `rg` 캐시는 정상 적재).
            if us.len() > crate::np::MAX_UNITS
                || !crate::np::units_match_body(us, body, n_refs, pfx)
            {
                return;
            }
        }
        let Ok(k) = serde_json::to_string(&(body, n_refs, pfx)) else {
            return;
        };
        if k.len() > MAX_CACHE_KEY_BYTES {
            return;
        }
        let body_json = match units {
            None => serde_json::json!({"u": serde_json::Value::Null}),
            Some(us) => {
                let pairs: Vec<[&str; 2]> = us
                    .iter()
                    .map(|(kind, s)| [kind.as_str(), s.as_str()])
                    .collect();
                serde_json::json!({"u": pairs})
            }
        };
        let Some(v) = Self::signed(&self.ns_morph.clone(), &k, body_json) else {
            return;
        };
        if v.len() > MAX_CACHE_VAL_BYTES {
            return;
        }
        self.pending.insert((self.ns_morph.clone(), k), v);
        if self.pending.len() >= FLUSH_BATCH {
            self.flush_or_degrade();
        }
    }

    pub fn get_gram(&mut self, units: &[(K, String)]) -> Option<Res> {
        if units.len() > crate::np::MAX_UNITS {
            return None;
        }
        let pairs: Vec<[&str; 2]> = units
            .iter()
            .map(|(kind, s)| [kind.as_str(), s.as_str()])
            .collect();
        let k = serde_json::to_string(&pairs).ok()?;
        if k.len() > MAX_CACHE_KEY_BYTES {
            return None;
        }
        let val = self.get_signed(&self.ns_gram.clone(), &k)?;
        let res = Res::from_json(&val)?;
        // 실패 결과는 단위 대조를 할 읽기가 없어 그대로 최종 결과가 된다. 이 층은 실패를 저장하지
        // 않으므로 실패가 캐시에 있다는 것 자체가 다른 판·다른 도구의 값이다. 쓰지 않는다(#815).
        if !res.ok {
            return None;
        }
        // 단위와 대응하지 않는 결과(다른 단위의 결과·무관한 명사구)는 무효로 본다.
        if !crate::np::readings_match_units(units, &res.readings) {
            return None;
        }
        Some(res)
    }

    pub fn put_gram(&mut self, units: &[(K, String)], res: &Res) {
        if self.broken.is_some() {
            return;
        }
        // 실패 결과는 읽기가 없어 단위와 대조할 것이 없고, 다시 계산해도 같은 값이다(같은 단위 → 같은 결과).
        // 넣지 않는다(#815).
        if !res.ok || units.len() > crate::np::MAX_UNITS {
            return;
        }
        let pairs: Vec<[&str; 2]> = units
            .iter()
            .map(|(kind, s)| [kind.as_str(), s.as_str()])
            .collect();
        let Ok(k) = serde_json::to_string(&pairs) else {
            return;
        };
        if k.len() > MAX_CACHE_KEY_BYTES {
            return;
        }
        let Some(v) = Self::signed(&self.ns_gram.clone(), &k, res.to_json()) else {
            return;
        };
        if v.len() > MAX_CACHE_VAL_BYTES {
            return;
        }
        self.pending.insert((self.ns_gram.clone(), k), v);
        if self.pending.len() >= FLUSH_BATCH {
            self.flush_or_degrade();
        }
    }

    fn flush_or_degrade(&mut self) -> usize {
        match self.flush() {
            Ok(n) => n,
            Err(e) => {
                self.degrade(format!("캐시 쓰기 실패({e})"));
                0
            }
        }
    }

    /// 아직 저장하지 않은 값을 한 트랜잭션으로 넣는다. 실패하면 pending 을 비워
    /// 상한을 넘겨 쌓이지 않게 한다(예전에는 실패한 값을 그대로 두어 다시 시도하며 무한히 늘었다).
    pub fn flush(&mut self) -> Result<usize, String> {
        if self.pending.is_empty() {
            return Ok(0);
        }
        // 넣을 값을 먼저 떼어 낸다. 성공했는데도 `pending` 을 그대로 두면 상한(FLUSH_BATCH)에 닿은
        // 뒤부터는 넣을 때마다 쌓인 전건을 다시 넣고 목록은 계속 자란다(입력 길이에 비례하는 메모리,
        // 재삽입은 제곱). 실패해도 떼어 낸 값은 버려 상한을 넘겨 쌓이지 않는다(#815).
        let batch = std::mem::take(&mut self.pending);
        let n = batch.len();
        self.flush_inner(&batch)?;
        Ok(n)
    }

    fn flush_inner(&mut self, batch: &BTreeMap<(String, String), String>) -> Result<(), String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let max_rows = self.max_rows;
        let max_bytes = self.max_bytes;
        let res = (|| -> Result<(), String> {
            {
                let mut stmt = self
                    .conn
                    .prepare_cached("INSERT OR REPLACE INTO kv (ns, k, v) VALUES (?1, ?2, ?3)")
                    .map_err(|e| e.to_string())?;
                for ((ns, k), v) in batch {
                    stmt.execute(params![ns, k, v]).map_err(|e| e.to_string())?;
                }
            }
            self.trim_limits_in_tx(max_rows, max_bytes)?;
            Ok(())
        })();
        match res {
            Ok(()) => match self.conn.execute_batch("COMMIT") {
                Ok(()) => Ok(()),
                Err(e) => {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    Err(e.to_string())
                }
            },
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    fn trim_rows(&mut self) -> Result<(), String> {
        self.trim_limits_to(self.max_rows, self.max_bytes)
    }

    #[cfg(test)]
    fn trim_rows_to(&mut self, max_rows: i64) -> Result<(), String> {
        self.trim_limits_to(max_rows, self.max_bytes)
    }

    fn trim_limits_to(&mut self, max_rows: i64, max_bytes: i64) -> Result<(), String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        match self.trim_limits_in_tx(max_rows, max_bytes) {
            Ok(()) => match self.conn.execute_batch("COMMIT") {
                Ok(()) => Ok(()),
                Err(e) => {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    Err(e.to_string())
                }
            },
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    fn approx_page_bytes(&self) -> Result<i64, String> {
        let page_count: i64 = self
            .conn
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let freelist: i64 = self
            .conn
            .query_row("PRAGMA freelist_count", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let page_size: i64 = self
            .conn
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        Ok(page_count
            .saturating_sub(freelist)
            .max(0)
            .saturating_mul(page_size))
    }

    fn payload_bytes(&self) -> Result<i64, String> {
        self.conn
            .query_row(
                "SELECT COALESCE(SUM(LENGTH(CAST(ns AS BLOB)) + LENGTH(CAST(k AS BLOB)) + LENGTH(CAST(v AS BLOB))), 0) FROM kv",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())
    }

    fn count_rows(&self) -> Result<i64, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM kv", [], |r| r.get(0))
            .map_err(|e| e.to_string())
    }

    fn count_ns_rows(&self, ns: &str) -> Result<i64, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM kv WHERE ns = ?1", params![ns], |r| {
                r.get(0)
            })
            .map_err(|e| e.to_string())
    }

    /// `ns` 이름공간에서 열쇠가 작은 순서로 `del` 행을 지우고 (지운 행 수, 지운 페이로드 바이트)를
    /// 돌려준다. 지우는 행만 훑어 바이트를 재므로 매 반복 전체 합산(O(n^2))을 피한다.
    fn delete_ns_batch(&mut self, ns: &str, del: i64) -> Result<(i64, i64), String> {
        let sel =
            "FROM kv WHERE ns = ?1 AND k IN (SELECT k FROM kv WHERE ns = ?1 ORDER BY k LIMIT ?2)";
        let bytes: i64 = self
            .conn
            .query_row(
                &format!(
                    "SELECT COALESCE(SUM(LENGTH(CAST(ns AS BLOB)) + LENGTH(CAST(k AS BLOB)) + LENGTH(CAST(v AS BLOB))), 0) {sel}"
                ),
                params![ns, del],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let removed = self
            .conn
            .execute(&format!("DELETE {sel}"), params![ns, del])
            .map_err(|e| e.to_string())? as i64;
        Ok((removed, if removed > 0 { bytes } else { 0 }))
    }

    fn trim_limits_in_tx(&mut self, max_rows: i64, max_bytes: i64) -> Result<(), String> {
        // 통계는 처음에 한 번만 구한다. 페이지 근사치가 상한을 넘을 때만 페이로드 합을 재고,
        // 그다음부터는 지운 행 수·바이트를 빼며 진행해 반복마다 전체 SUM 을 다시 돌지 않는다.
        let mut total_rows = self.count_rows()?;
        if total_rows == 0 {
            return Ok(());
        }
        let byte_tracked = self.approx_page_bytes()? > max_bytes;
        let mut payload = if byte_tracked {
            self.payload_bytes()?
        } else {
            0
        };
        let over = |rows: i64, bytes: i64, tracked: bool| {
            rows > max_rows || (tracked && bytes > max_bytes)
        };
        if !over(total_rows, payload, byte_tracked) {
            return Ok(());
        }
        // 1) 옛 이름공간(다른 판·다른 모델)의 행부터 필요한 만큼만 지운다.
        let mut stale_deleted = 0i64;
        while over(total_rows, payload, byte_tracked) {
            let next_other: Option<(String, i64)> = self
                .conn
                .query_row(
                    "SELECT ns, COUNT(*) FROM kv WHERE ns NOT IN (?1, ?2) GROUP BY ns ORDER BY ns LIMIT 1",
                    params![self.ns_morph, self.ns_gram],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let Some((other_ns, other_n)) = next_other else {
                break;
            };
            let del = delete_step(
                total_rows,
                payload,
                byte_tracked,
                max_rows,
                max_bytes,
                other_n,
            )
            .max(1)
            .min(other_n);
            let (removed, removed_bytes) = self.delete_ns_batch(&other_ns, del)?;
            if removed == 0 {
                break;
            }
            total_rows -= removed;
            if byte_tracked {
                payload = payload.saturating_sub(removed_bytes);
            }
            stale_deleted += removed;
        }
        if stale_deleted > 0 {
            eprintln!(
                "[안내] 명사구 캐시에서 옛 이름공간 {stale_deleted}건을 지웠습니다(다른 판·다른 모델의 값)"
            );
        }
        // 2) 그래도 넘으면 현재 이름공간에서 행이 많은 쪽부터 열쇠가 작은 행을 지운다.
        while over(total_rows, payload, byte_tracked) {
            let mut best: Option<(String, i64)> = None;
            for ns in [self.ns_morph.clone(), self.ns_gram.clone()] {
                let n = self.count_ns_rows(&ns)?;
                if best.as_ref().map(|(_, b)| n > *b).unwrap_or(true) {
                    best = Some((ns, n));
                }
            }
            let Some((ns, n)) = best else { break };
            if n <= 0 {
                break;
            }
            let del = delete_step(total_rows, payload, byte_tracked, max_rows, max_bytes, n)
                .max(1)
                .min(n);
            let (removed, removed_bytes) = self.delete_ns_batch(&ns, del)?;
            if removed == 0 {
                break;
            }
            total_rows -= removed;
            if byte_tracked {
                payload = payload.saturating_sub(removed_bytes);
            }
        }
        Ok(())
    }
}

/// 한 번에 지울 행 수: 행 초과분과 바이트 초과분(평균 행 바이트로 나눈 값) 중 큰 쪽(상한 `cap` 안).
fn delete_step(
    total_rows: i64,
    payload: i64,
    byte_tracked: bool,
    max_rows: i64,
    max_bytes: i64,
    cap: i64,
) -> i64 {
    let row_excess = (total_rows - max_rows).max(0);
    let byte_step = if byte_tracked && payload > max_bytes {
        let avg = (payload / total_rows.max(1)).max(1);
        (((payload - max_bytes) as u64).div_ceil(avg as u64) as i64).max(1)
    } else {
        0
    };
    row_excess.max(byte_step).min(cap)
}

impl Drop for Store {
    fn drop(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let n = self.pending.len();
        if let Err(e) = self.flush() {
            eprintln!("[주의] 남은 명사구 캐시 {n}건을 저장하지 못했습니다: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::np::{gram_only, Ir};

    #[test]
    fn roundtrip_two_layer_sqlite() {
        let dir = std::env::temp_dir().join(format!("klaw_knp_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = dir.join("knp.sqlite");
        let units = vec![
            (K::N, "국세청장".to_string()),
            (K::Gen, "의".to_string()),
            (K::N, "승인".to_string()),
        ];
        let res = gram_only(&units);
        assert!(res.ok);
        {
            let mut st = Store::open(&db, "test-model").unwrap();
            assert!(st.get_morph("국세청장의 승인", 0, "Qref").is_none());
            st.put_morph("국세청장의 승인", 0, "Qref", &Some(units.clone()));
            st.put_gram(&units, &res);
            assert_eq!(st.flush().unwrap(), 2);
        }
        {
            let mut st = Store::open(&db, "test-model").unwrap();
            let got_m = st.get_morph("국세청장의 승인", 0, "Qref").unwrap().unwrap();
            assert_eq!(got_m, units);
            let got_g = st.get_gram(&units).unwrap();
            assert_eq!(got_g, res);
            assert_eq!(
                got_g.readings[0],
                Ir::D(vec![
                    ("head".into(), Ir::S("승인".into())),
                    (
                        "gen".into(),
                        Ir::L(vec![Ir::D(vec![("head".into(), Ir::S("국세청장".into()))])])
                    ),
                ])
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn namespaces_cover_front_constants_and_keep_morph_on_cyk_change() {
        let np_src = include_str!("np.rs");
        let kiwi_src = include_str!("kiwi.rs");
        assert!(np_src.contains("MAX_READINGS: usize = 8"));
        assert!(np_src.contains("// ── CYK"));

        let (m0, g0) = namespaces_for_src("m", kiwi_src, np_src);
        let np_max_changed =
            np_src.replacen("MAX_READINGS: usize = 8", "MAX_READINGS: usize = 16", 1);
        let (m1, g1) = namespaces_for_src("m", kiwi_src, &np_max_changed);
        assert_ne!(g0, g1, "MAX_READINGS 변경은 문법 층 이름공간을 바꿔야 함");
        assert_ne!(m0, m1);

        let np_cyk_changed = np_src.replacen(
            "// ── CYK",
            "// ── CYK\nconst _CYK_ONLY_CHANGE: usize = 1;",
            1,
        );
        let (m2, g2) = namespaces_for_src("m", kiwi_src, &np_cyk_changed);
        assert_eq!(m0, m2, "CYK 뒤쪽 변경은 형태소 층 이름공간을 유지해야 함");
        assert_ne!(g0, g2, "CYK 뒤쪽 변경은 문법 층 이름공간을 바꿔야 함");
    }

    #[test]
    fn word_internal_gakho_impossible_cache_and_cache_replacement_regressions() {
        use crate::np::template_of;
        let (body, refs, _) = template_of("삼각호수에 관한 사항");
        assert!(
            refs.is_empty(),
            "단어 내부 각호가 인용으로 오인되면 안 됨: body={body}, refs={refs:?}"
        );
        assert_eq!(body, "삼각호수에 관한 사항");

        let (body_ok, refs_ok, _) = template_of("다음 각 호의 어느 하나에 해당하는 사항");
        assert_eq!(refs_ok, vec!["다음 각 호".to_string()]);
        assert!(body_ok.contains("Qrefa"));

        let impossible = serde_json::json!({
            "ok": true,
            "readings": [],
            "heads": [],
            "truncated": false
        });
        assert!(
            Res::from_json(&impossible).is_none(),
            "readings 0건 ok=true 캐시는 거부되어야 함"
        );

        let dir = std::env::temp_dir().join(format!("klaw_knp_614_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = dir.join("knp.sqlite");
        let units = vec![
            (K::N, "위원장".to_string()),
            (K::Gen, "의".to_string()),
            (K::N, "지명".to_string()),
        ];
        let valid_res = gram_only(&units);
        assert!(valid_res.ok);

        {
            let st = Store::open(&db, "test-model-614").unwrap();
            let k_gram =
                serde_json::to_string(&vec![["N", "위원장"], ["GEN", "의"], ["N", "지명"]])
                    .unwrap();
            st.conn
                .execute(
                    "INSERT INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                    params![&st.ns_gram, &k_gram, &impossible.to_string()],
                )
                .unwrap();
            let k_morph = serde_json::to_string(&("위원장의 지명", 0usize, "Qref")).unwrap();
            st.conn
                .execute(
                    "INSERT INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                    params![&st.ns_morph, &k_morph, r#"{"u":[["V","지명하다"]]}"#],
                )
                .unwrap();
        }
        {
            let mut st = Store::open(&db, "test-model-614").unwrap();
            assert!(
                st.get_gram(&units).is_none(),
                "불가능한 문법 캐시는 무효 처리되어야 함"
            );
            assert!(
                st.get_morph("위원장의 지명", 0, "Qref").is_none(),
                "불가능한 형태소 캐시는 무효 처리되어야 함"
            );
            st.put_gram(&units, &valid_res);
            st.put_morph("위원장의 지명", 0, "Qref", &Some(units.clone()));
            st.flush().unwrap();
        }
        {
            let mut st = Store::open(&db, "test-model-614").unwrap();
            assert_eq!(
                st.get_gram(&units),
                Some(valid_res),
                "잘못된 문법 캐시가 새 값으로 교체되어야 함"
            );
            assert_eq!(
                st.get_morph("위원장의 지명", 0, "Qref"),
                Some(Some(units)),
                "잘못된 형태소 캐시가 새 값으로 교체되어야 함"
            );
        }

        // 하위 디렉터리 모델 파일 변경 및 동일 크기·동일 mtime 내용 교체 시에도 이름공간이 갱신되어야 함
        let mdir = dir.join("kiwi_model");
        std::fs::create_dir_all(mdir.join("sub")).unwrap();
        let sub_f = mdir.join("sub/dict.bin");
        std::fs::write(&sub_f, b"AAAA").unwrap();
        let fixed_time = std::fs::FileTimes::new()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        std::fs::File::options()
            .write(true)
            .open(&sub_f)
            .unwrap()
            .set_times(fixed_time)
            .unwrap();
        let (ns_m1, _) = namespaces(mdir.to_str().unwrap());

        std::fs::write(&sub_f, b"BBBB").unwrap(); // 동일 길이(4바이트) + 동일 mtime 복원
        std::fs::File::options()
            .write(true)
            .open(&sub_f)
            .unwrap()
            .set_times(fixed_time)
            .unwrap();
        let (ns_m2, _) = namespaces(mdir.to_str().unwrap());
        assert_ne!(
            ns_m1, ns_m2,
            "하위 디렉터리 파일 내용이 동일 크기·동일 mtime 으로 교체되어도 이름공간이 달라져야 함"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod fix755_tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("klaw_knp_755_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_kv_table(db: &Path) {
        let conn = Connection::open(db).unwrap();
        conn.execute_batch(
            "CREATE TABLE kv (
                 ns TEXT NOT NULL,
                 k TEXT NOT NULL,
                 v TEXT NOT NULL,
                 PRIMARY KEY (ns, k)
             ) WITHOUT ROWID;",
        )
        .unwrap();
    }

    #[test]
    fn cache_values_unrelated_to_body_or_units_are_rejected() {
        let dir = tmpdir("mismatch");
        let db = dir.join("knp.sqlite");
        let model = "test-model-755";
        let (ns_m, ns_g) = namespaces(model);
        make_kv_table(&db);
        {
            let conn = Connection::open(&db).unwrap();
            let k_m = serde_json::to_string(&("국세청장의 승인", 0usize, "Qref")).unwrap();
            conn.execute(
                "INSERT INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                params![ns_m, k_m, r#"{"u":[["N","위원장"]]}"#],
            )
            .unwrap();
            let k_g = serde_json::to_string(&vec![["N", "승인"]]).unwrap();
            conn.execute(
                "INSERT INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                params![ns_g, k_g, r#"{"ok":true,"readings":[{"head":"위원장"}],"heads":[["위원장"]],"truncated":false}"#],
            )
            .unwrap();
        }
        let mut st = Store::open(&db, model).unwrap();
        assert!(
            st.get_morph("국세청장의 승인", 0, "Qref").is_none(),
            "본문과 무관한 형태소 캐시가 그대로 통과했습니다"
        );
        assert!(
            st.get_gram(&[(K::N, "승인".to_string())]).is_none(),
            "단위와 무관한 문법 캐시가 그대로 통과했습니다"
        );
        assert!(!st.degraded(), "내용 대조 실패는 캐시를 끊는 오류가 아니다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_cap_and_duplicate_readings_are_rejected() {
        let dir = tmpdir("cap");
        let db = dir.join("knp.sqlite");
        make_kv_table(&db);
        let units = vec![(K::N, "승인".to_string())];
        let mut st = Store::open(&db, "test-model-755-cap").unwrap();
        let mut readings = Vec::new();
        for i in 0..(crate::np::MAX_READINGS + 1) {
            let t: Vec<&str> = std::iter::repeat("승인").take(i).collect();
            readings.push(serde_json::json!({"head": "승인", "t": t}));
        }
        let heads = vec![vec!["승인"]; readings.len()];
        let over = serde_json::json!({"ok": true, "readings": readings, "heads": heads, "truncated": false});
        let k = serde_json::to_string(&vec![["N", "승인"]]).unwrap();
        st.conn
            .execute(
                "INSERT OR REPLACE INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                params![st.ns_gram.clone(), k, over.to_string()],
            )
            .unwrap();
        assert!(
            st.get_gram(&units).is_none(),
            "상한을 넘는 readings 캐시가 통과했습니다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_schema_degrades_and_bounds_pending() {
        let dir = tmpdir("schema");
        let db = dir.join("knp.sqlite");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch("CREATE TABLE kv (a TEXT)").unwrap();
        }
        let mut st = Store::open(&db, "test-model-755-schema").unwrap();
        for i in 0..2000 {
            let b = format!("본문{i}");
            st.put_morph(&b, 0, "Qref", &Some(vec![(K::N, b.clone())]));
        }
        assert!(
            st.degraded(),
            "스키마가 다른 캐시에서 실패가 드러나지 않았습니다"
        );
        assert!(
            st.pending_len() <= FLUSH_BATCH,
            "실패한 뒤 pending 이 상한을 넘겨 쌓였습니다: {}",
            st.pending_len()
        );
        assert!(st.get_morph("본문0", 0, "Qref").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relative_xdg_cache_home_is_ignored() {
        assert_eq!(
            default_store_path_for(None, Some("rel/cache"), Some("/home/u")),
            Some(PathBuf::from("/home/u/.cache/klaw/knp.sqlite"))
        );
        assert_eq!(
            default_store_path_for(None, Some("/abs/cache"), Some("/home/u")),
            Some(PathBuf::from("/abs/cache/klaw/knp.sqlite"))
        );
        assert_eq!(
            default_store_path_for(Some("off"), Some("/abs/cache"), Some("/home/u")),
            None
        );
        // #903: false·no·disabled 도 끄는 값이다(예전에는 상대 경로 `false` 로 취급했다).
        for off in ["false", "FALSE", "no", "disabled", "none", "0"] {
            assert_eq!(
                default_store_path_for(Some(off), Some("/abs/cache"), Some("/home/u")),
                None,
                "KLAW_KNP_CACHE={off} 는 꺼야 한다"
            );
        }
        assert_eq!(
            default_store_path_for(Some("false.db"), None, None),
            Some(PathBuf::from("false.db")),
            "끄는 값과 다른 경로 이름까지 끄면 안 된다"
        );
        assert_eq!(
            default_store_path_for(Some("cache.db"), None, None),
            Some(PathBuf::from("cache.db"))
        );
        assert_eq!(default_store_path_for(None, None, None), None);
    }

    #[test]
    fn model_fingerprint_covers_deep_files() {
        let dir = tmpdir("deep");
        let base = dir.join("model");
        let mut deep = base.clone();
        for i in 0..12 {
            deep = deep.join(format!("d{i}"));
        }
        std::fs::create_dir_all(&deep).unwrap();
        let f = deep.join("dict.bin");
        std::fs::write(&f, b"AAAA").unwrap();
        let fixed = std::fs::FileTimes::new()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_times(fixed)
            .unwrap();
        let (m1, _) = namespaces(base.to_str().unwrap());

        std::fs::write(&f, b"BBBB").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_times(fixed)
            .unwrap();
        let (m2, _) = namespaces(base.to_str().unwrap());
        assert_ne!(m1, m2, "깊은 폴더 파일 내용이 지문에 반영되지 않았습니다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_fingerprint_records_empty_dirs() {
        let dir = tmpdir("empty");
        let base = dir.join("model");
        std::fs::create_dir_all(base.join("one")).unwrap();
        std::fs::write(base.join("dict.bin"), b"A").unwrap();
        let (m1, _) = namespaces(base.to_str().unwrap());
        std::fs::rename(base.join("one"), base.join("two")).unwrap();
        let (m2, _) = namespaces(base.to_str().unwrap());
        assert_ne!(m1, m2, "빈 폴더 이름이 지문에 남지 않았습니다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn model_fingerprint_follows_dir_symlink_targets() {
        let dir = tmpdir("link");
        let target = dir.join("target");
        std::fs::create_dir_all(&target).unwrap();
        let f = target.join("dict.bin");
        std::fs::write(&f, b"AAAA").unwrap();
        let fixed = std::fs::FileTimes::new()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_times(fixed)
            .unwrap();

        let base = dir.join("model");
        std::fs::create_dir_all(&base).unwrap();
        std::os::unix::fs::symlink(&target, base.join("link")).unwrap();
        let (m1, _) = namespaces(base.to_str().unwrap());

        std::fs::write(&f, b"BBBB").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_times(fixed)
            .unwrap();
        let (m2, _) = namespaces(base.to_str().unwrap());
        assert_ne!(
            m1, m2,
            "링크 디렉터리 대상의 파일 내용이 지문에 반영되지 않았습니다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn model_fingerprint_survives_dir_symlink_loop() {
        let dir = tmpdir("loop");
        let base = dir.join("model");
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("sub/dict.bin"), b"A").unwrap();
        std::os::unix::fs::symlink(&base, base.join("sub/back")).unwrap();
        let (m1, _) = namespaces(base.to_str().unwrap());
        let (m2, _) = namespaces(base.to_str().unwrap());
        assert_eq!(m1, m2, "순환 링크에서 지문이 흔들립니다");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod fix815_tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("klaw_knp_815_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn failure_results_are_not_stored() {
        let dir = tmpdir("nofail");
        let db = dir.join("knp.sqlite");
        let mut st = Store::open(&db, "test-model-815").unwrap();
        let fail = Res {
            ok: false,
            why: Some("grammar"),
            readings: vec![],
            heads: vec![],
            truncated: false,
        };
        st.put_gram(&[(K::N, "승인".to_string())], &fail);
        assert_eq!(st.pending_len(), 0, "실패 결과를 캐시에 넣었습니다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn signed_value_is_bound_to_its_key() {
        let dir = tmpdir("sigkey");
        let db = dir.join("knp.sqlite");
        let units = Some(vec![(K::N, "승인".to_string())]);
        {
            let mut st = Store::open(&db, "test-model-815-sig").unwrap();
            st.put_morph("승인", 0, "Qref", &units);
            st.flush().unwrap();
        }
        // 다른 본문의 값 자리로 옮겨 본다(열쇠만 바뀐 캐시). 서명이 열쇠를 묶으므로 쓰지 않아야 한다.
        {
            let st = Store::open(&db, "test-model-815-sig").unwrap();
            let k_other = serde_json::to_string(&("지명", 0usize, "Qref")).unwrap();
            st.conn
                .execute(
                    "UPDATE kv SET k = ?1 WHERE ns = ?2",
                    params![k_other, st.ns_morph],
                )
                .unwrap();
        }
        let mut st = Store::open(&db, "test-model-815-sig").unwrap();
        assert!(
            st.get_morph("지명", 0, "Qref").is_none(),
            "열쇠를 바꾼 값이 그대로 통과했습니다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsigned_values_are_rejected() {
        let dir = tmpdir("nosig");
        let db = dir.join("knp.sqlite");
        let model = "test-model-815-nosig";
        let (ns_m, _) = namespaces(model);
        {
            let st = Store::open(&db, model).unwrap();
            let k = serde_json::to_string(&("승인", 0usize, "Qref")).unwrap();
            st.conn
                .execute(
                    "INSERT INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                    params![ns_m, k, r#"{"u":[["N","승인"]]}"#],
                )
                .unwrap();
        }
        let mut st = Store::open(&db, model).unwrap();
        assert!(
            st.get_morph("승인", 0, "Qref").is_none(),
            "서명이 없는 값이 그대로 통과했습니다"
        );
        assert!(!st.degraded(), "서명 불일치는 캐시를 끊는 오류가 아니다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_namespaces_are_trimmed() {
        let dir = tmpdir("trim");
        let db = dir.join("knp.sqlite");
        let model = "test-model-815-trim";
        let (ns_m, ns_g) = namespaces(model);
        {
            let st = Store::open(&db, model).unwrap();
            for i in 0..10 {
                st.conn
                    .execute(
                        "INSERT INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                        params![format!("rmold{i}"), format!("k{i}"), "{}"],
                    )
                    .unwrap();
            }
            for i in 0..3 {
                st.conn
                    .execute(
                        "INSERT INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                        params![ns_m, format!("k{i}"), "{}"],
                    )
                    .unwrap();
                st.conn
                    .execute(
                        "INSERT INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                        params![ns_g, format!("g{i}"), "{}"],
                    )
                    .unwrap();
            }
        }
        let mut st = Store::open(&db, model).unwrap();
        st.trim_rows_to(5).unwrap();
        let count = |st: &Store| -> i64 {
            st.conn
                .query_row("SELECT COUNT(*) FROM kv", [], |r| r.get(0))
                .unwrap()
        };
        let oldest = |st: &Store| -> i64 {
            st.conn
                .query_row(
                    "SELECT COUNT(*) FROM kv WHERE ns NOT IN (?1, ?2)",
                    params![ns_m, ns_g],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(oldest(&st), 0, "옛 이름공간의 행이 남았습니다");
        assert!(
            count(&st) <= 5,
            "상한 아래로 줄이지 못했습니다: {}",
            count(&st)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_fingerprint_separates_names_that_lossy_conversion_merges() {
        let dir = tmpdir("names");
        let base = dir.join("model");
        std::fs::create_dir_all(base.join("a")).unwrap();
        std::fs::write(base.join("a").join("b"), b"A").unwrap();
        let (m1, _) = namespaces(base.to_str().unwrap());

        // `a\\b` 라는 이름의 파일은 손실 변환에서 `a/b` 로 적혀 `a/b` 폴더와 같은 지문이 되었다.
        std::fs::remove_dir_all(base.join("a")).unwrap();
        std::fs::write(base.join("a\\b"), b"A").unwrap();
        let (m2, _) = namespaces(base.to_str().unwrap());
        assert_ne!(
            m1, m2,
            "역슬래시가 든 이름과 폴더 경계가 같은 지문이 되었습니다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_path_is_not_silently_trimmed() {
        // 앞뒤 공백을 자르면 사용자가 적은 경로와 다른 곳에 쓴다(#815).
        assert_eq!(
            default_store_path_for(Some(" /abs/cache "), None, None),
            Some(PathBuf::from(" /abs/cache "))
        );
        // 상대 경로 HOME 은 작업 디렉터리에 따라 캐시 위치가 달라진다.
        assert_eq!(default_store_path_for(None, None, Some("rel/home")), None);
        assert_eq!(
            default_store_path_for(None, None, Some("/home/u")),
            Some(PathBuf::from("/home/u/.cache/klaw/knp.sqlite"))
        );
    }

    #[test]
    fn flush_return_counts_only_new_keys() {
        let dir = tmpdir("flushcount");
        let db = dir.join("knp.sqlite");
        let mut st = Store::open(&db, "test-model-815-flush").unwrap();
        st.put_morph("가", 0, "Qref", &Some(vec![(K::N, "가".to_string())]));
        st.put_morph("나", 0, "Qref", &Some(vec![(K::N, "나".to_string())]));
        assert_eq!(st.flush().unwrap(), 2);
        assert_eq!(st.pending_len(), 0);
        assert_eq!(st.flush().unwrap(), 0, "저장한 것을 다시 세었습니다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn off_tokens_and_partial_stale_trim_and_unreadable_fingerprint_non_collision() {
        // 1) KLAW_KNP_CACHE 끔 토큰 대소문자 무시 확인 vs 일반 경로 보존
        for off in [
            "", "0", "off", "OFF", "none", "false", "FALSE", "no", "NO", "disabled", "DISABLE",
        ] {
            assert_eq!(
                default_store_path_for(Some(off), None, None),
                None,
                "off={off}"
            );
        }
        assert_eq!(
            default_store_path_for(Some("/tmp/knp.sqlite"), None, None),
            Some(PathBuf::from("/tmp/knp.sqlite"))
        );

        // 2) 상한 초과 시 옛 이름공간을 전멸시키지 않고 필요한 초과분만큼만 먼저 삭제
        let dir = tmpdir("partial_stale");
        let db = dir.join("knp.sqlite");
        let model = "test-model-11-partial";
        let (ns_m, ns_g) = namespaces(model);
        let mut st = Store::open(&db, model).unwrap();
        for i in 0..10 {
            st.conn
                .execute(
                    "INSERT INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                    params!["rm_other", format!("k{i:02}"), "{}"],
                )
                .unwrap();
        }
        for i in 0..6 {
            st.conn
                .execute(
                    "INSERT INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                    params![ns_m, format!("m{i:02}"), "{}"],
                )
                .unwrap();
        }
        // 전체 16행 중 상한 12행으로 줄이면 초과분 4행만 rm_other 에서 삭제되고 6행은 보존되어야 한다.
        st.trim_rows_to(12).unwrap();
        let other_left: i64 = st
            .conn
            .query_row(
                "SELECT COUNT(*) FROM kv WHERE ns NOT IN (?1, ?2)",
                params![ns_m, ns_g],
                |r| r.get(0),
            )
            .unwrap();
        let cur_left: i64 = st
            .conn
            .query_row(
                "SELECT COUNT(*) FROM kv WHERE ns = ?1",
                params![ns_m],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            other_left, 6,
            "초과분(4) 이상으로 다른 이름공간을 과삭제했습니다"
        );
        assert_eq!(cur_left, 6, "현재 이름공간 행이 먼저 삭제되면 안 됩니다");

        // 3) 모델 파일 오류 표식(digest_or_fp_err)은 상대 경로별로 구분되면서 동일 상태 결정론(INV-06)을 유지하고,
        //    비실패 libkiwi 래퍼(namespaces_with_lib)는 적재 실패 시 호출마다 고유 격리 표식을 섞어 충돌을 막는다.
        let missing = dir.join("unreadable_or_missing.bin");
        let d_a1 = digest_or_fp_err(&missing, "a.bin");
        let d_a2 = digest_or_fp_err(&missing, "a.bin");
        let d_b = digest_or_fp_err(&missing, "b.bin");
        assert!(d_a1.starts_with("io_err:") && d_b.starts_with("io_err:"));
        assert_eq!(d_a1, d_a2, "동일 상대 경로 오류 표식은 결정론적이어야 함(INV-06)");
        assert_ne!(d_a1, d_b, "서로 다른 상대 경로 오류 표식이 충돌함");
        let (ns_lib_err1, _) = namespaces_with_lib(model, Some(&missing));
        let (ns_lib_err2, _) = namespaces_with_lib(model, Some(&missing));
        assert_ne!(ns_lib_err1, ns_m, "libkiwi 적재 실패가 미지정(None) 이름공간과 충돌함");
        assert_ne!(ns_lib_err1, ns_lib_err2, "비실패 래퍼의 libkiwi 오류 격리 태그가 고정됨");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inv10_positive_libkiwi_bytes_and_grammar_tokens_change_namespaces() {
        let dir = tmpdir("inv10_pos");
        let model = dir.join("model");
        std::fs::create_dir_all(&model).unwrap();
        std::fs::write(model.join("dict.bin"), b"kiwi-model-v1").unwrap();
        let lib = dir.join("libkiwi.so");
        std::fs::write(&lib, b"libkiwi-bytes-v1").unwrap();

        let (m1, np1) = namespaces_with_lib(model.to_str().unwrap(), Some(&lib));
        std::fs::write(&lib, b"libkiwi-bytes-v2").unwrap();
        let (m2, np2) = namespaces_with_lib(model.to_str().unwrap(), Some(&lib));
        assert_ne!(
            m1, m2,
            "libkiwi 바이트 변경 시 morph 네임스페이스가 바뀌어야 합니다"
        );
        assert_eq!(
            np1, np2,
            "libkiwi 바이트 변경만으로 np 네임스페이스가 바뀌면 안 됩니다"
        );

        let (km1, knp1) = namespaces_for_src_with_lib(
            "fp",
            "lib",
            "fn kiwi() { 1 }",
            "fn pre() { 1 }\n// ── CYK\nfn np() { 1 }",
        );
        let (km2, knp2) = namespaces_for_src_with_lib(
            "fp",
            "lib",
            "fn kiwi() { 2 }",
            "fn pre() { 1 }\n// ── CYK\nfn np() { 1 }",
        );
        let (km3, knp3) = namespaces_for_src_with_lib(
            "fp",
            "lib",
            "fn kiwi() { 1 }",
            "fn pre() { 1 }\n// ── CYK\nfn np() { 2 }",
        );
        assert_ne!(
            km1, km2,
            "kiwi.rs 토큰 변경 시 morph 네임스페이스가 바뀌어야 합니다"
        );
        assert_eq!(
            knp1, knp2,
            "kiwi.rs 토큰 변경만으로 np 네임스페이스가 바뀌면 안 됩니다"
        );
        assert_eq!(
            km1, km3,
            "CYK 구간 np.rs 토큰 변경만으로 morph 네임스페이스가 바뀌면 안 됩니다"
        );
        assert_ne!(
            knp1, knp3,
            "np.rs 토큰 변경 시 np 네임스페이스가 바뀌어야 합니다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inv10_negative_comments_tests_and_model_move_touch_preserve_namespaces() {
        let dir = tmpdir("inv10_neg");
        let model_a = dir.join("model_a");
        let model_b = dir.join("model_b");
        std::fs::create_dir_all(&model_a).unwrap();
        std::fs::create_dir_all(&model_b).unwrap();
        std::fs::write(model_a.join("dict.bin"), b"same-model").unwrap();
        std::fs::write(model_b.join("dict.bin"), b"same-model").unwrap();
        let lib = dir.join("libkiwi.so");
        std::fs::write(&lib, b"same-lib").unwrap();

        let (m_a, np_a) = namespaces_with_lib(model_a.to_str().unwrap(), Some(&lib));
        let (m_b, np_b) = namespaces_with_lib(model_b.to_str().unwrap(), Some(&lib));
        assert_eq!(
            m_a, m_b,
            "모델 절대 경로가 달라도 내용이 같으면 morph 네임스페이스가 같아야 합니다"
        );
        assert_eq!(
            np_a, np_b,
            "모델 절대 경로가 달라도 내용이 같으면 np 네임스페이스가 같아야 합니다"
        );

        // 주석·테스트·비유의미 공백 변경은 정규화되어 동일 네임스페이스를 유지해야 합니다.
        let src_a = "fn f(a: u32) -> u32 {\n  // comment\n  a + 1\n}\n#[cfg(test)]\nmod tests { #[test] fn t() { assert_eq!(1, 1); } }";
        let src_b = "fn f(a:u32)->u32{ /* nested /* block */ */ a+1 }\n#[cfg(test)]\nmod tests { #[test] fn t() { assert_eq!(2, 2); } }";
        let (km1, knp1) = namespaces_for_src_with_lib("fp", "lib", src_a, src_a);
        let (km2, knp2) = namespaces_for_src_with_lib("fp", "lib", src_b, src_b);
        assert_eq!(
            km1, km2,
            "주석/테스트/공백 변경으로 morph 네임스페이스가 바뀌면 안 됩니다"
        );
        assert_eq!(
            knp1, knp2,
            "주석/테스트/공백 변경으로 np 네임스페이스가 바뀌면 안 됩니다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage0_repro_knp_underinvalidation_counterexamples() {
        // 반례 1: 구두점 토큰 경계 접힘 (`a && b` vs `a & &b`)
        assert_ne!(
            strip_rust_for_hash("fn f() { let _ = a && b; }"),
            strip_rust_for_hash("fn f() { let _ = a & &b; }"),
            "서로 다른 연산자 토큰(`&&` vs `& &`)이 같은 정규형으로 접히면 안 됩니다"
        );

        // 반례 2: 파일 중간 `#[cfg(test)]` 아이템 뒤 프로덕션 코드 절단 금지
        let mid_v1 = "#[cfg(test)]\nfn helper() {}\npub fn prod() -> u32 { 1 }";
        let mid_v2 = "#[cfg(test)]\nfn helper() {}\npub fn prod() -> u32 { 2 }";
        assert_ne!(
            strip_rust_for_hash(mid_v1),
            strip_rust_for_hash(mid_v2),
            "#[cfg(test)] 헬퍼 뒤 프로덕션 코드 변경이 해시에서 잘리면 안 됩니다"
        );

        // 반례 3: 원시 문자열(r#"..."#) 내부 따옴표·주석 마커 뒤 프로덕션 코드 증발 금지
        let raw_v1 = "fn f() -> u32 { let _s = r#\"x \" // c\"#; 1 }";
        let raw_v2 = "fn f() -> u32 { let _s = r#\"x \" // c\"#; 2 }";
        assert_ne!(
            strip_rust_for_hash(raw_v1),
            strip_rust_for_hash(raw_v2),
            "raw string 뒤 프로덕션 토큰 변경이 주석으로 삼켜지면 안 됩니다"
        );

        // 반례 4: 지정된 libkiwi 경로 읽기 실패가 미지정(None)과 동일한 빈 해시로 침묵 폴백되면 안 됨
        let dir = tmpdir("stage0_missing_lib");
        let model = dir.join("model");
        std::fs::create_dir_all(&model).unwrap();
        std::fs::write(model.join("dict.bin"), b"kiwi-model").unwrap();
        let missing_lib = dir.join("missing_libkiwi.so");
        let (m_none, _) = namespaces_with_lib(model.to_str().unwrap(), None);
        let (m_missing, _) = namespaces_with_lib(model.to_str().unwrap(), Some(&missing_lib));
        let _ = std::fs::remove_dir_all(&dir);
        assert_ne!(
            m_none, m_missing,
            "libkiwi 읽기 실패가 None 과 동일한 네임스페이스로 침묵 폴백되면 안 됩니다"
        );
    }

    #[test]
    fn inv10_store_open_with_lib_isolates_morph_cache_on_libkiwi_byte_change() {
        let dir = tmpdir("store_open_lib");
        let db = dir.join("knp.sqlite");
        let model = dir.join("model");
        std::fs::create_dir_all(&model).unwrap();
        std::fs::write(model.join("dict.bin"), b"kiwi-model-v1").unwrap();
        let lib_a = dir.join("lib_a");
        let lib_b = dir.join("lib_b");
        std::fs::create_dir_all(&lib_a).unwrap();
        std::fs::create_dir_all(&lib_b).unwrap();
        let lib_file_a = lib_a.join("libkiwi.so");
        let lib_file_b = lib_b.join("libkiwi.so");
        std::fs::write(&lib_file_a, b"libkiwi-binary-v1").unwrap();
        std::fs::write(&lib_file_b, b"libkiwi-binary-v1").unwrap();

        let mut st1 =
            Store::open_with_lib(&db, model.to_str().unwrap(), Some(&lib_file_a)).unwrap();
        st1.put_morph("법령", 0, "Q1", &Some(vec![(K::N, "법령".to_string())]));
        st1.flush().unwrap();
        let ns1 = st1.ns_morph.clone();
        drop(st1);

        // 음성 대조: 다른 경로라도 동일 libkiwi 바이트면 같은 ns_morph 로 적중해야 함
        let mut st_same =
            Store::open_with_lib(&db, model.to_str().unwrap(), Some(&lib_file_b)).unwrap();
        assert_eq!(st_same.ns_morph, ns1);
        assert!(st_same.get_morph("법령", 0, "Q1").is_some());
        drop(st_same);

        // 양성 대조: libkiwi 바이너리 바이트가 바뀌면 Store::open_with_lib 의 ns_morph 가 바뀌어 옛 캐시가 미스되어야 함
        std::fs::write(&lib_file_a, b"libkiwi-binary-v2").unwrap();
        let mut st2 =
            Store::open_with_lib(&db, model.to_str().unwrap(), Some(&lib_file_a)).unwrap();
        assert_ne!(
            st2.ns_morph, ns1,
            "Store::open_with_lib must update ns_morph on libkiwi byte edit"
        );
        assert!(
            st2.get_morph("법령", 0, "Q1").is_none(),
            "old morph cache entry must miss after libkiwi binary replacement"
        );
        drop(st2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inv10_bare_libkiwi_os_loader_resolution_and_hardening_issue26() {
        let dir = tmpdir("issue26_bare_lib");
        let db = dir.join("knp.sqlite");
        let model = dir.join("model");
        std::fs::create_dir_all(&model).unwrap();
        std::fs::write(model.join("dict.bin"), b"kiwi-model-v1").unwrap();

        let sys_lib = dir.join("libkiwi.so");
        std::fs::write(&sys_lib, b"explicit-libkiwi-v1").unwrap();

        // 1) 양성(OS 로더 직접 적재 확정): 플랫폼 기본 공유 라이브러리를 단독 파일명으로 적재할 때
        //    사용자 공간 경로 추측 없이 실제 매핑된 디스크 파일 경로를 확정·해싱해야 함
        #[cfg(target_os = "linux")]
        let (os_bare, os_sym): (&str, &[u8]) = ("libc.so.6", b"strlen\0");
        #[cfg(target_os = "macos")]
        let (os_bare, os_sym): (&str, &[u8]) = ("libSystem.B.dylib", b"strlen\0");
        #[cfg(windows)]
        let (os_bare, os_sym): (&str, &[u8]) = ("kernel32.dll", b"GetCurrentProcessId\0");

        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        {
            let resolved =
                resolve_bare_library_via_os_loader(Path::new(os_bare), os_sym)
                    .expect("OS dynamic loader must resolve real mapped system library");
            assert!(
                !is_bare_library_name(&resolved) && resolved.is_file(),
                "resolved OS library path must be a concrete file: {}",
                resolved.display()
            );
            assert!(hash_file_sha256(&resolved).is_ok());
        }

        // 2) 음성(단독 파일명 fail-loud): 적재 불가능한 단독 파일명 및 비-ELF 미끼 파일은 전역 환경변수 변이 없이
        //    즉시 Err 를 반환하며 SQLite 파일을 오염 생성하지 않아야 함
        let unresolvable = Path::new("libkiwi_nonexistent_issue26_probe.so");
        assert!(
            try_namespaces_with_lib(&model, Some(unresolvable)).is_err(),
            "try_namespaces_with_lib must return Err on unloadable bare library name"
        );
        assert!(
            Store::open_with_lib(&db, &model, Some(unresolvable)).is_err(),
            "Store::open_with_lib must propagate Err instead of opening with a constant sentinel"
        );
        assert!(
            !db.exists(),
            "failed Store::open_with_lib must not create a poisoned sqlite file"
        );

        let dict_file = model.join("dict.bin");
        let (m_before_touch, _) = try_namespaces_with_lib(&model, Some(&sys_lib)).unwrap();
        let future = std::fs::FileTimes::new()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_900_000_000));
        std::fs::File::options()
            .write(true)
            .open(&dict_file)
            .unwrap()
            .set_times(future)
            .unwrap();
        let (m_after_touch, _) = try_namespaces_with_lib(&model, Some(&sys_lib)).unwrap();
        assert_eq!(
            m_before_touch, m_after_touch,
            "touching model mtime without content change must preserve morph namespace"
        );

        // 3) 제네릭 다중 인자 쉼표(`HashMap<String, u32>`, 중첩 `Vec<u64>>`)가 든 `#[cfg(test)]` 구조체 필드 제거 검증
        let field_cfg_a = "pub struct S { pub a: u32, #[cfg(test)] pub t: std::collections::HashMap<String, u32>, pub b: u8 }\npub fn f() -> u32 { 1 }";
        let field_cfg_b = "pub struct S { pub a: u32, /* comment */ #[cfg(test)] pub t: std::collections::HashMap<String, Vec<u64>>, pub b: u8 }\n#[derive(Debug)]\n#[cfg(test)]\nstruct Helper { x: usize }\npub fn f() -> u32 { 1 }";
        let field_cfg_c = "pub struct S { pub a: u32, #[cfg(test)] pub t: std::collections::HashMap<String, u32>, pub b: u8 }\npub fn f() -> u32 { 2 }";
        assert!(!strip_rust_for_hash(field_cfg_a).starts_with("RAW\0"));
        assert_eq!(
            strip_rust_for_hash(field_cfg_a),
            strip_rust_for_hash(field_cfg_b),
            "#[cfg(test)] generic struct field (HashMap<String, u32> vs Vec<u64>>) must strip completely without leaking tokens after generic comma"
        );
        assert_ne!(
            strip_rust_for_hash(field_cfg_a),
            strip_rust_for_hash(field_cfg_c),
            "production change after #[cfg(test)] generic struct field must change normalized tokens"
        );

        let err1 = digest_or_fp_err(&dir.join("missing_a.bin"), "missing_a.bin");
        let err2 = digest_or_fp_err(&dir.join("missing_b.bin"), "missing_b.bin");
        assert_ne!(
            err1, err2,
            "distinct unreadable model files must not share identical io_err digest"
        );
        assert_eq!(
            err1,
            digest_or_fp_err(&dir.join("missing_a.bin"), "missing_a.bin"),
            "model fingerprint error tags must be deterministic across calls (INV-06)"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn inv10_model_symlink_target_move_preserves_fingerprint_issue26() {
        let dir = tmpdir("issue26_symlink_move");
        let target_a = dir.join("abs_loc_a").join("shared");
        let target_b = dir.join("abs_loc_b").join("shared");
        std::fs::create_dir_all(&target_a).unwrap();
        std::fs::create_dir_all(&target_b).unwrap();
        std::fs::write(target_a.join("sub.bin"), b"SHARED_MODEL_WEIGHTS").unwrap();
        std::fs::write(target_b.join("sub.bin"), b"SHARED_MODEL_WEIGHTS").unwrap();
        std::fs::write(dir.join("abs_loc_a").join("single.bin"), b"SINGLE_WEIGHT").unwrap();
        std::fs::write(dir.join("abs_loc_b").join("single.bin"), b"SINGLE_WEIGHT").unwrap();

        let model_a = dir.join("model_a");
        let model_b = dir.join("model_b");
        std::fs::create_dir_all(&model_a).unwrap();
        std::fs::create_dir_all(&model_b).unwrap();
        std::os::unix::fs::symlink(&target_a, model_a.join("linked_dir")).unwrap();
        std::os::unix::fs::symlink(&target_b, model_b.join("linked_dir")).unwrap();
        std::os::unix::fs::symlink(
            dir.join("abs_loc_a").join("single.bin"),
            model_a.join("linked_file.bin"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            dir.join("abs_loc_b").join("single.bin"),
            model_b.join("linked_file.bin"),
        )
        .unwrap();

        let (ma, _) = namespaces(model_a.to_str().unwrap());
        let (mb, _) = namespaces(model_b.to_str().unwrap());
        assert_eq!(
            ma, mb,
            "models with identical resolved contents must have identical fingerprint regardless of absolute symlink target path"
        );

        std::fs::write(dir.join("abs_loc_b").join("single.bin"), b"CHANGED_WEIGHT").unwrap();
        let (mb_changed, _) = namespaces(&model_b);
        assert_ne!(
            ma, mb_changed,
            "changing symlinked file contents must invalidate morph namespace"
        );

        // 형제 심볼릭 링크 별칭 생성 순서를 반대로 해도 정렬 순회 덕분에 모델 지문이 100% 결정론적이어야 함 (`INV-06`)
        let order_1 = dir.join("order_1");
        let order_2 = dir.join("order_2");
        std::fs::create_dir_all(order_1.join("z_real")).unwrap();
        std::fs::write(order_1.join("z_real/w.bin"), b"SAME_W").unwrap();
        std::os::unix::fs::symlink(order_1.join("z_real"), order_1.join("a_alias")).unwrap();

        std::fs::create_dir_all(&order_2).unwrap();
        let tmp_real = order_2.join("z_real");
        std::os::unix::fs::symlink(&tmp_real, order_2.join("a_alias")).unwrap();
        std::fs::create_dir_all(&tmp_real).unwrap();
        std::fs::write(tmp_real.join("w.bin"), b"SAME_W").unwrap();

        assert_eq!(
            namespaces(&order_1).0,
            namespaces(&order_2).0,
            "sibling symlink alias traversal order must be deterministic across creation orders"
        );

        // 비UTF-8 모델 경로도 손실 변환(`U+FFFD` 병합) 없이 서로 다른 경로/내용을 구분해야 함 (`INV-06`)
        use std::os::unix::ffi::OsStrExt;
        let non_utf8_1 = dir.join(std::ffi::OsStr::from_bytes(b"missing_model_\xff_1"));
        let non_utf8_2 = dir.join(std::ffi::OsStr::from_bytes(b"missing_model_\xfe_1"));
        assert_ne!(
            namespaces(&non_utf8_1).0,
            namespaces(&non_utf8_2).0,
            "distinct non-UTF-8 model paths must not merge via lossy replacement"
        );

        // 읽기 불가 파일이 있는 모델도 상대 경로 기반 오류 표식을 써서 배치 절대 경로 이동에 불변이어야 함 (`INV-06`)
        use std::os::unix::fs::PermissionsExt;
        let err_dir_a = dir.join("reloc_err_a").join("m");
        let err_dir_b = dir.join("reloc_err_b").join("m");
        let err_dir_c = dir.join("reloc_err_c").join("m");
        std::fs::create_dir_all(err_dir_a.join("sub")).unwrap();
        std::fs::create_dir_all(err_dir_b.join("sub")).unwrap();
        std::fs::create_dir_all(err_dir_c.join("sub")).unwrap();
        let fa = err_dir_a.join("sub/locked.bin");
        let fb = err_dir_b.join("sub/locked.bin");
        let fc = err_dir_c.join("sub/other_locked.bin");
        std::fs::write(&fa, b"1234").unwrap();
        std::fs::write(&fb, b"5678").unwrap();
        std::fs::write(&fc, b"1234").unwrap();
        std::fs::set_permissions(&fa, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::set_permissions(&fb, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::set_permissions(&fc, std::fs::Permissions::from_mode(0o000)).unwrap();
        // root(CAP_DAC_READ_SEARCH) 등 권한 우회 환경에서도 공허 통과하지 않도록
        // 서로 다른 상위 경로 아래의 부재 파일에 대한 `digest_or_fp_err` 상대 경로 불변성을 무조건 단언한다 (`INV-03`/`INV-06`/`INV-10`).
        let uncond_a = digest_or_fp_err(&err_dir_a.join("sub/missing_reloc.bin"), "sub/locked.bin");
        let uncond_b = digest_or_fp_err(&err_dir_b.join("sub/missing_reloc.bin"), "sub/locked.bin");
        let uncond_c =
            digest_or_fp_err(&err_dir_c.join("sub/missing_reloc.bin"), "sub/other_locked.bin");
        assert!(uncond_a.starts_with("io_err:"));
        assert_eq!(
            uncond_a, uncond_b,
            "error tag must depend only on relative model path, independent of outer directory root or UID"
        );
        assert_ne!(
            uncond_a, uncond_c,
            "distinct relative paths must produce distinct deterministic error tags regardless of UID"
        );
        if std::fs::File::open(&fa).is_err() {
            assert_eq!(
                namespaces(&err_dir_a).0,
                namespaces(&err_dir_b).0,
                "unreadable file error tag must depend on relative path, not absolute model root"
            );
            assert_ne!(
                namespaces(&err_dir_a).0,
                namespaces(&err_dir_c).0,
                "different unreadable relative paths must still produce distinct fingerprints"
            );
        } else {
            eprintln!(
                "[참고] 현재 실행 계정이 chmod 0000 권한을 우회(root/CAP_DAC_READ_SEARCH)하여 chmod 기반 namespaces 보조 단언은 건너뛰고 환경 무관 digest_or_fp_err 단언으로 검증함"
            );
        }
        let _ = std::fs::set_permissions(&fa, std::fs::Permissions::from_mode(0o600));
        let _ = std::fs::set_permissions(&fb, std::fs::Permissions::from_mode(0o600));
        let _ = std::fs::set_permissions(&fc, std::fs::Permissions::from_mode(0o600));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_raw_value_and_units_array_are_rejected_on_read() {
        let dir = tmpdir("oversized_read");
        let db = dir.join("knp.sqlite");
        let model = "test-model-11-oversized";
        let (ns_m, _) = namespaces(model);
        let mut st = Store::open(&db, model).unwrap();

        // 1) 원시 값이 값 상한을 넘는 오염 행은 파싱 전에 캐시 없음으로 본다.
        let body = "국세청장의 승인";
        let k = serde_json::to_string(&(body, 0usize, "Qref")).unwrap();
        let huge = "x".repeat(MAX_CACHE_VAL_BYTES + 16);
        st.conn
            .execute(
                "INSERT OR REPLACE INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                params![ns_m, k, huge],
            )
            .unwrap();
        assert!(
            st.get_morph(body, 0, "Qref").is_none(),
            "값 상한을 넘는 오염 캐시 행이 파싱에 들어갔습니다"
        );

        // 2) 서명이 맞아도 단위 배열이 MAX_UNITS 를 넘으면 할당 전에 거부한다(양성 대조: 같은 값의 짧은 열은 통과).
        let body2 = "승인";
        let k2 = serde_json::to_string(&(body2, 0usize, "Qref")).unwrap();
        let arr: Vec<serde_json::Value> = (0..=crate::np::MAX_UNITS)
            .map(|i| serde_json::json!(["N", format!("명{i}")]))
            .collect();
        let v = Store::signed(&ns_m, &k2, serde_json::json!({"u": arr})).unwrap();
        st.conn
            .execute(
                "INSERT OR REPLACE INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                params![ns_m, k2, v],
            )
            .unwrap();
        assert!(
            st.get_morph(body2, 0, "Qref").is_none(),
            "MAX_UNITS 를 넘는 단위 배열이 통과했습니다"
        );

        // 2b) 외부 도구가 유효한 서명과 함께 불가능한 CASE/ADV 단위 열을 SQLite 에 직접 주입해도 get_morph 가 거부한다.
        let body_poison = "국세청장의 승인";
        let k_poison = serde_json::to_string(&(body_poison, 0usize, "Qref")).unwrap();
        let v_poison = Store::signed(
            &ns_m,
            &k_poison,
            serde_json::json!({"u": [["CASE", "국세청장의"], ["ADV", "승인"]]}),
        )
        .unwrap();
        st.conn
            .execute(
                "INSERT OR REPLACE INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
                params![ns_m, k_poison, v_poison],
            )
            .unwrap();
        assert!(
            st.get_morph(body_poison, 0, "Qref").is_none(),
            "직접 주입된 오염 CASE/ADV 단위 열이 get_morph 를 통과했습니다"
        );

        // 3) 실행 중 flush 마다 행 수(max_rows=5)·바이트(max_bytes=1200) 상한을 적용(set_limits 는 #[cfg(test)] 전용)
        let db_rows = dir.join("knp_rows.sqlite");
        let mut st_r = Store::open(&db_rows, "test-model-11-row-cap").unwrap();
        st_r.set_limits(5, 1024 * 1024).unwrap();
        for i in 0..12 {
            let b = format!("항목{i:02}");
            st_r.put_morph(&b, 0, "Qref", &Some(vec![(K::N, b.clone())]));
        }
        st_r.flush().unwrap();
        let hits_r = (0..12)
            .filter(|i| st_r.get_morph(&format!("항목{i:02}"), 0, "Qref").is_some())
            .count();
        assert!((4..=5).contains(&hits_r), "hits_r={hits_r}");

        let db_bytes = dir.join("knp_bytes.sqlite");
        let mut st_b = Store::open(&db_bytes, "test-model-11-byte-cap").unwrap();
        st_b.set_limits(100, 1200).unwrap();
        for i in 0..10 {
            let b = format!("바이트상한시험명사{i:02}");
            st_b.put_morph(&b, 0, "Qref", &Some(vec![(K::N, b.clone())]));
        }
        st_b.flush().unwrap();
        let hits_b = (0..10)
            .filter(|i| {
                st_b.get_morph(&format!("바이트상한시험명사{i:02}"), 0, "Qref")
                    .is_some()
            })
            .count();
        assert!((2..8).contains(&hits_b), "hits_b={hits_b}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
