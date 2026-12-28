//! Kiwi C API(`include/kiwi/capi.h`, libkiwi 0.25.0)를 실행 중에 dlopen 으로 불러온다.
//!
//! 링크하지 않고 실행 중에 부르므로 libkiwi 가 없는 곳에서도 이 크레이트(와 klaw-rec·klaw-sem)는 빌드된다.
//! 설정은 `knp.kiwi()` 의 `Kiwi(num_workers=0)` 과 `tokenize(text)` 기본값에 맞춘다:
//! - 빌드 선택 KIWI_BUILD_DEFAULT(이형태 통합, 기본·오타·다어절 사전), 모델 종류 none, 방언 standard, 오타 교정기 없음
//! - match_options = Match.ALL(URL·EMAIL·HASHTAG·MENTION·SERIAL·EMOJI) | Z_CODA | OOV_CHR_MODEL
//! - 전역 설정은 kiwipiepy 의 `KiwiConfig` 데이터클래스 기본값(oov_global_weight=75 등. C++ 기본값 35 와 다름),
//!   데이터클래스에 없는 칸은 C++ `KiwiConfig` 기본값(파이썬도 그 값으로 넘김)
//! - 태그의 "-R"(규칙 활용) 표시는 kiwipiepy 의 getTagStr 규칙으로 다시 붙인다("이르" 등에서 C API 와 다름)
//! - 위치는 kiwipiepy 처럼 UTF-16 위치를 코드 포인트 위치로 바꾼다(시작은 내림, 끝은 올림)

use libloading::Library;
use std::ffi::{c_char, c_float, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};

pub const KIWI_LIB_VERSION: &str = "0.25.0";

/// 한 번에 받는 토큰 수 상한. `kiwi_res_word_num` 이 돌려준 수를 그대로 `Vec::with_capacity` 에
/// 넣으면, 큰 값 하나가 할당으로 프로세스를 죽인다. 한 줄이 이만큼의 토큰을 낼 수는 없다(#815).
pub const MAX_TOKENS: c_int = 1 << 20;

#[repr(C)]
#[derive(Clone, Copy)]
struct AnalyzeOption {
    match_options: c_int,
    blocklist: *mut c_void,
    open_ending: c_int,
    allowed_dialects: c_int,
    dialect_cost: c_float,
    typo_transformer: *mut c_void,
    typo_threshold: c_float,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Config {
    integrate_allomorph: u8,
    cut_off_threshold: f32,
    oov_rule_scale: f32,
    oov_rule_bias: f32,
    oov_chr_bias: f32,
    oov_global_weight: f32,
    oov_local_weight: f32,
    oov_global_min_freq: f32,
    space_penalty: f32,
    typo_cost_weight: f32,
    max_unk_form_size: u32,
    max_unk_form_size_followed_by_j_class: u32,
    space_tolerance: u32,
    oov_cut_off_threshold: f32,
    oov_total_smoothness: f32,
}

const MATCH_ALL_PY: c_int = 63; // kiwipiepy.const.Match.ALL
const MATCH_Z_CODA: c_int = 1 << 23;
const MATCH_OOV_CHR_MODEL: c_int = 1 << 8;
const BUILD_DEFAULT: c_int = 15;

type FnVersion = unsafe extern "C" fn() -> *const c_char;
type FnError = unsafe extern "C" fn() -> *const c_char;
type FnInit = unsafe extern "C" fn(*const c_char, c_int, c_int, c_int) -> *mut c_void;
type FnSetConfig = unsafe extern "C" fn(*mut c_void, Config);
type FnAnalyzeW =
    unsafe extern "C" fn(*mut c_void, *const u16, c_int, AnalyzeOption, *mut c_void) -> *mut c_void;
type FnResWordNum = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type FnResStr = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> *const c_char;
type FnResInt = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type FnResClose = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnClose = unsafe extern "C" fn(*mut c_void) -> c_int;

/// 형태소 하나: (표기, 태그, 시작, 길이). 시작·길이는 코드 포인트 단위(파이썬 str 의 위치)
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub form: String,
    pub tag: String,
    pub start: usize,
    pub len: usize,
}

pub struct Kiwi {
    _lib: Library,
    /// 적재한 `libkiwi` 파일 경로 (#26).
    ///
    /// `dladdr`/`GetModuleHandleExW`로 심볼 매핑 경로를 확정하면 그 정규화 경로다.
    /// 확정할 수 없으면(또는 비지원 플랫폼이면) 요청 경로(`Kiwi::load(lib, ..)`의 `lib`)를
    /// 그대로 담는다. 이 폴백은 "적재 확정 경로"가 아니므로 호출자는 해시 대상으로
    /// 신뢰하지 말고 `Store::open_*_with_lib`에 그대로 넘겨 `Store` 층의 fail-closed
    /// 검증(단독 파일명은 OS 로더로 재확정, 확정 불가 시 캐시 비활성/오류)을 거치게 해야 한다.
    loaded_path: PathBuf,
    handle: *mut c_void,
    analyze_w: FnAnalyzeW,
    res_word_num: FnResWordNum,
    res_form: FnResStr,
    res_tag: FnResStr,
    res_position: FnResInt,
    res_length: FnResInt,
    res_close: FnResClose,
    close: FnClose,
    error: FnError,
}

// Kiwi::analyze 는 const 이고 kiwipiepy 도 GIL 없이 여러 스레드에서 같은 객체로 부른다.
unsafe impl Send for Kiwi {}
unsafe impl Sync for Kiwi {}

/// libkiwi 경로: 인자 → 환경변수 KLAW_KIWI_LIB → 시스템 탐색("libkiwi.so")
/// 빈 인자는 없는 것으로 본다(환경변수도 빈 값을 건너뛰는 것과 같게).
pub fn lib_path(arg: Option<&str>) -> PathBuf {
    if let Some(a) = arg.filter(|a| !a.trim().is_empty()) {
        return PathBuf::from(a);
    }
    // 환경변수 값은 UTF-8 이 아니어도 그대로 경로로 받는다(없는 것으로 보면 시스템 탐색으로
    // 조용히 폴백해 다른 라이브러리를 불러온다).
    if let Some(v) = std::env::var_os("KLAW_KIWI_LIB") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    PathBuf::from(if cfg!(target_os = "macos") {
        "libkiwi.dylib"
    } else {
        "libkiwi.so"
    })
}

/// 모델 폴더: 인자 → 환경변수 KLAW_KIWI_MODEL. 빈 인자는 없는 것으로 본다.
pub fn model_path(arg: Option<&str>) -> Option<PathBuf> {
    arg.filter(|a| !a.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("KLAW_KIWI_MODEL")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
}

/// `libloading 0.9`는 `Display`에 일반 문구(`dlopen failed`, `dlsym failed` 등)만 출력하고
/// OS 동적 로더의 상세 원인(`dlerror` / Win32 오류)은 `Error::source()`에 분리한다.
/// 진단 정보 유실을 막기 위해 `source()` 체인을 함께 이어 붙인다.
pub(crate) fn format_libloading_error(err: &libloading::Error) -> String {
    use std::error::Error as _;
    let mut msg = err.to_string();
    let mut cur = err.source();
    while let Some(src) = cur {
        let detail = src.to_string();
        if !detail.is_empty() && !msg.contains(&detail) {
            msg.push_str(": ");
            msg.push_str(&detail);
        }
        cur = src.source();
    }
    msg
}

unsafe fn sym<T: Copy>(lib: &Library, name: &[u8]) -> Result<T, String> {
    let display_name = name.strip_suffix(b"\0").unwrap_or(name);
    lib.get::<T>(name).map(|s| *s).map_err(|e| {
        format!(
            "libkiwi: {} 없음: {}",
            String::from_utf8_lossy(display_name),
            format_libloading_error(&e)
        )
    })
}

/// 동적 적재된 심볼 주소로부터 OS 커널·동적 로더가 실제 매핑한 공유 라이브러리 파일 경로를 조회한다 (#26).
/// 단독 파일명(`libkiwi.so` / `libkiwi.dylib` / `kiwi.dll`)으로 적재한 경우에도
/// 실제 로드된 바이너리 파일의 경로를 확정해 `Store` 형태소 캐시 이름공간(`rm`) 해시 대상과 일치시킨다.
#[cfg(unix)]
pub(crate) fn loaded_library_path_from_sym(sym_addr: *const c_void) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;

    #[repr(C)]
    struct DlInfo {
        dli_fname: *const c_char,
        dli_fbase: *mut c_void,
        dli_sname: *const c_char,
        dli_saddr: *mut c_void,
    }

    extern "C" {
        fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
    }

    if sym_addr.is_null() {
        return None;
    }
    unsafe {
        let mut info = std::mem::zeroed::<DlInfo>();
        if dladdr(sym_addr, &mut info) != 0 && !info.dli_fname.is_null() {
            let bytes = CStr::from_ptr(info.dli_fname).to_bytes();
            if !bytes.is_empty() {
                let p = PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
                if p.is_file() {
                    return Some(std::fs::canonicalize(&p).unwrap_or(p));
                }
            }
        }
    }
    None
}

#[cfg(windows)]
pub(crate) fn loaded_library_path_from_sym(sym_addr: *const c_void) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;

    const GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: u32 = 0x0000_0002;
    const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x0000_0004;

    extern "system" {
        fn GetModuleHandleExW(flags: u32, module_name: *const u16, module: *mut *mut c_void)
            -> i32;
        fn GetModuleFileNameW(module: *mut c_void, filename: *mut u16, size: u32) -> u32;
    }

    if sym_addr.is_null() {
        return None;
    }
    unsafe {
        let mut hmod: *mut c_void = std::ptr::null_mut();
        let ok = GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            sym_addr as *const u16,
            &mut hmod,
        );
        if ok == 0 || hmod.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 32768];
        let len = GetModuleFileNameW(hmod, buf.as_mut_ptr(), buf.len() as u32) as usize;
        if len == 0 || len >= buf.len() {
            return None;
        }
        let p = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
        if p.is_file() {
            return Some(std::fs::canonicalize(&p).unwrap_or(p));
        }
    }
    None
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn loaded_library_path_from_sym(_sym_addr: *const c_void) -> Option<PathBuf> {
    None
}

impl Kiwi {
    /// libkiwi 를 불러오고 모델을 적재한다. 판이 0.25.0 이 아니면 실패한다(분석 결과가 판에 따라 다르다).
    pub fn load(lib: &Path, model: &Path) -> Result<Kiwi, String> {
        unsafe {
            let l = Library::new(lib).map_err(|e| {
                format!(
                    "libkiwi 를 불러오지 못함 ({}): {}",
                    lib.display(),
                    format_libloading_error(&e)
                )
            })?;
            let version: FnVersion = sym(&l, b"kiwi_version\0")?;
            let loaded_path = loaded_library_path_from_sym(version as *const c_void)
                .or_else(|| {
                    // 단독 파일명(`libkiwi.so`)에서 `dladdr`가 실패했을 때 현재 작업 디렉터리의 동명 미끼 파일을
                    // 오인하지 않도록 명시적 경로가 주어진 경우에만 파일 존재 폴백을 허용한다 (#26).
                    if !crate::store::is_bare_library_name(lib) && lib.is_file() {
                        Some(std::fs::canonicalize(lib).unwrap_or_else(|_| lib.to_path_buf()))
                    } else {
                        None
                    }
                })
                // 미확정 폴백: 요청 경로를 그대로 둔다. 단독 파일명이면 `Store` 층이 OS 로더로
                // 재확정하거나 캐시를 열지 않고 fail-closed 로 거절하고, 비지원 플랫폼에서는
                // 심볼 경로 해석이 불가하므로 같은 경로로 캐시가 꺼진다(#26).
                .unwrap_or_else(|| lib.to_path_buf());
            // 반환 포인터를 널 검사 없이 `CStr::from_ptr` 에 넘기면 라이브러리 오류 하나로 프로세스가 죽는다(#815).
            let vp = version();
            if vp.is_null() {
                return Err("libkiwi: kiwi_version() 이 널 포인터를 돌려줬습니다".into());
            }
            let v = CStr::from_ptr(vp).to_string_lossy().into_owned();
            if v != KIWI_LIB_VERSION {
                return Err(format!(
                    "libkiwi {KIWI_LIB_VERSION} 이 필요합니다 (지금 {v})"
                ));
            }
            // 심볼을 모두 먼저 찾는다. `kiwi_init` 뒤에 찾다 실패하면 핸들을 닫지 않은 채 함수를 빠져나가
            // 라이브러리가 적재된 채 남는다(#815).
            let init: FnInit = sym(&l, b"kiwi_init\0")?;
            let set_config: FnSetConfig = sym(&l, b"kiwi_set_global_config\0")?;
            let error: FnError = sym(&l, b"kiwi_error\0")?;
            let analyze_w: FnAnalyzeW = sym(&l, b"kiwi_analyze_w\0")?;
            let res_word_num: FnResWordNum = sym(&l, b"kiwi_res_word_num\0")?;
            let res_form: FnResStr = sym(&l, b"kiwi_res_form\0")?;
            let res_tag: FnResStr = sym(&l, b"kiwi_res_tag\0")?;
            let res_position: FnResInt = sym(&l, b"kiwi_res_position\0")?;
            let res_length: FnResInt = sym(&l, b"kiwi_res_length\0")?;
            let res_close: FnResClose = sym(&l, b"kiwi_res_close\0")?;
            let close: FnClose = sym(&l, b"kiwi_close\0")?;
            #[cfg(unix)]
            let mp_bytes = std::os::unix::ffi::OsStrExt::as_bytes(model.as_os_str());
            #[cfg(not(unix))]
            let mp_lossy = model.to_string_lossy();
            #[cfg(not(unix))]
            let mp_bytes = mp_lossy.as_bytes();
            let mp = CString::new(mp_bytes).map_err(|e| e.to_string())?;
            let h = init(mp.as_ptr(), 0, BUILD_DEFAULT, 0);
            if h.is_null() {
                let e = error();
                let msg = if e.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(e).to_string_lossy().into_owned()
                };
                return Err(format!("kiwi_init 실패 ({}): {msg}", model.display()));
            }
            // kiwipiepy KiwiConfig 데이터클래스 기본값 + C++ KiwiConfig 기본값(데이터클래스에 없는 칸)
            set_config(
                h,
                Config {
                    integrate_allomorph: 1,
                    cut_off_threshold: 8.0,
                    oov_rule_scale: 4.0,
                    oov_rule_bias: 4.0,
                    oov_chr_bias: 0.0,
                    oov_global_weight: 75.0,
                    oov_local_weight: 3.0,
                    oov_global_min_freq: 4.0,
                    space_penalty: 7.0,
                    typo_cost_weight: 6.0,
                    max_unk_form_size: 6,
                    max_unk_form_size_followed_by_j_class: u32::MAX,
                    space_tolerance: 0,
                    oov_cut_off_threshold: 5.0,
                    oov_total_smoothness: 0.1,
                },
            );
            Ok(Kiwi {
                loaded_path,
                handle: h,
                analyze_w,
                res_word_num,
                res_form,
                res_tag,
                res_position,
                res_length,
                res_close,
                close,
                error,
                _lib: l,
            })
        }
    }

    /// 적재한 `libkiwi` 파일 경로를 반환한다 (#26).
    ///
    /// `dladdr`/`GetModuleHandleExW`로 실제 매핑 파일을 확정했을 때만 정규화된 적재 경로다.
    /// 확정 불가·비지원 플랫폼(`not(unix/windows)`)에서는 요청 경로를 그대로 돌려주는
    /// 미확정 폴백이며, `Store::open_with_lib`/`try_namespaces_with_lib`에 넘기면
    /// 단독 파일명은 OS 로더 재확정 또는 오류(`Err`)로 처리되고 절대 상수 센티널 해시로
    /// 바뀌지 않는다.
    pub fn loaded_lib_path(&self) -> &Path {
        &self.loaded_path
    }

    /// `kiwi.tokenize(text)` (top 1). 위치는 코드 포인트 단위.
    pub fn tokenize(&self, text: &str) -> Result<Vec<Token>, String> {
        // kiwi_analyze_w 는 길이를 받지 않고 NUL 종단 UTF-16 을 받는다. 본문에 NUL 이 있으면
        // 그 뒤가 조용히 분석에서 빠지므로, 넘기기 전에 거절한다(#755).
        if text.contains('\0') {
            return Err("본문에 NUL(U+0000) 문자가 있어 분석할 수 없습니다".into());
        }
        let mut u16s: Vec<u16> = Vec::with_capacity(text.len() + 1);
        // UTF-16 위치 → 코드 포인트 위치. cp_at[i] = UTF-16 위치 i 앞의 코드 포인트 수 (i 가 서로게이트 쌍 가운데면 그 쌍 앞)
        let mut cp_floor: Vec<usize> = Vec::with_capacity(text.len() + 1);
        let mut cp_ceil: Vec<usize> = Vec::with_capacity(text.len() + 1);
        for (ci, ch) in text.chars().enumerate() {
            let mut b = [0u16; 2];
            let enc = ch.encode_utf16(&mut b);
            for (k, u) in enc.iter().enumerate() {
                u16s.push(*u);
                cp_floor.push(ci);
                cp_ceil.push(if k == 0 { ci } else { ci + 1 });
            }
        }
        let n_cp = text.chars().count();
        cp_floor.push(n_cp);
        cp_ceil.push(n_cp);
        u16s.push(0);
        let opt = AnalyzeOption {
            match_options: MATCH_ALL_PY | MATCH_Z_CODA | MATCH_OOV_CHR_MODEL,
            blocklist: std::ptr::null_mut(),
            open_ending: 0,
            allowed_dialects: 0,
            dialect_cost: 3.0,
            typo_transformer: std::ptr::null_mut(),
            typo_threshold: 2.5,
        };
        unsafe {
            let res = (self.analyze_w)(self.handle, u16s.as_ptr(), 1, opt, std::ptr::null_mut());
            if res.is_null() {
                let e = (self.error)();
                let msg = if e.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(e).to_string_lossy().into_owned()
                };
                return Err(format!("kiwi_analyze_w 실패: {msg}"));
            }
            let n = (self.res_word_num)(res, 0);
            // 음수는 오류다. 예전에는 빈 토큰 목록으로 성공 처리해 빈 단위 열이 되었다.
            if n < 0 {
                (self.res_close)(res);
                return Err(format!("kiwi_res_word_num 이 음수를 돌려줌: {n}"));
            }
            // 상한을 넘는 수를 그대로 `Vec::with_capacity` 에 넣지 않는다(#815).
            if n > MAX_TOKENS {
                (self.res_close)(res);
                return Err(format!("kiwi 토큰 수가 상한({MAX_TOKENS})을 넘습니다: {n}"));
            }
            let mut out = Vec::with_capacity(n as usize);
            for i in 0..n {
                let f = (self.res_form)(res, 0, i);
                let t = (self.res_tag)(res, 0, i);
                let p = (self.res_position)(res, 0, i);
                let l = (self.res_length)(res, 0, i);
                if f.is_null() || t.is_null() || p < 0 || l < 0 {
                    (self.res_close)(res);
                    return Err("kiwi_res_* 실패".into());
                }
                let (p, l) = (p as usize, l as usize);
                let max = cp_floor.len() - 1;
                // 범위 밖 위치는 오류다. 예전에는 끝으로 clamp 해 길이 0 토큰을 만들었다.
                if p > max || l > max - p {
                    (self.res_close)(res);
                    return Err(format!("kiwi_res_* 위치가 본문 범위 밖: start={p}, len={l}, 본문 UTF-16 길이={max}"));
                }
                // 손실 변환(`to_string_lossy`)은 읽지 못한 표기를 U+FFFD 로 바꿔, 본문과 다른 표기가
                // 조용히 단위가 되게 한다. 읽지 못하면 오류로 알린다(#815).
                let form = match CStr::from_ptr(f).to_str() {
                    Ok(x) => x.to_string(),
                    Err(_) => {
                        (self.res_close)(res);
                        return Err(format!(
                            "kiwi 토큰 표기를 UTF-8 로 읽지 못했습니다(위치 {p})"
                        ));
                    }
                };
                let tag = match CStr::from_ptr(t).to_str() {
                    Ok(x) => py_tag(x.to_string(), &form),
                    Err(_) => {
                        (self.res_close)(res);
                        return Err(format!(
                            "kiwi 토큰 태그를 UTF-8 로 읽지 못했습니다(위치 {p})"
                        ));
                    }
                };
                // 빈 표기나 빈 태그는 뒤에서 조용히 버려져 본문 글자 하나가 단위 열에서 사라진다(#815).
                if form.is_empty() {
                    (self.res_close)(res);
                    return Err(format!("kiwi 토큰의 표기가 비었습니다(위치 {p})"));
                }
                if tag.is_empty() {
                    (self.res_close)(res);
                    return Err(format!("kiwi 토큰의 태그가 비었습니다(위치 {p})"));
                }
                let (b, e) = match cp_span(&cp_floor, &cp_ceil, p, l) {
                    Ok(x) => x,
                    Err(why) => {
                        (self.res_close)(res);
                        return Err(why);
                    }
                };
                out.push(Token {
                    form,
                    tag,
                    start: b,
                    len: e - b,
                });
            }
            (self.res_close)(res);
            check_zero_len_neighbors(&out, text)?;
            Ok(out)
        }
    }
}

/// UTF-16 위치·길이를 코드 포인트 구간(시작 내림, 끝 올림)으로 바꾼다.
///
/// UTF-16 길이가 0 인 토큰은 그대로 빈 구간이 된다(줄어든 말의 복원 토큰, #44). 다만 서로게이트 쌍
/// 가운데를 가리키는 빈 토큰은 내림·올림이 갈려 글자 하나를 덮은 것처럼 보이므로 오류다.
/// 길이가 있는데 코드 포인트 구간이 비면 위치 표가 깨진 것이므로 역시 오류다.
fn cp_span(
    cp_floor: &[usize],
    cp_ceil: &[usize],
    p: usize,
    l: usize,
) -> Result<(usize, usize), String> {
    let (b, e) = (cp_floor[p], cp_ceil[p + l]);
    if l == 0 && e != b {
        return Err(format!(
            "길이 0 인 kiwi 토큰이 서로게이트 쌍 가운데를 가리킵니다(위치 {p})"
        ));
    }
    if l > 0 && e <= b {
        return Err(format!("kiwi 토큰의 코드 포인트 길이가 0 입니다(위치 {p})"));
    }
    Ok((b, e))
}

/// 길이 0 토큰이 줄어든 말에서 복원된 것인지, 글자를 잃은 것인지 가른다(#44, #11).
///
/// `하려는`(← `하려고 하는`)의 `하/VX` 나 `자라`(← `자이라`)의 `이/VCP` 는 원문에 글자가 없어 길이가
/// 0 이지만, 앞뒤 토큰이 원문을 빈틈없이 덮는다. 길이 0 토큰에서 양쪽으로 가장 가까운 덮인 글자까지
/// 가는 사이에 단위가 담아야 하는 글자(`needs_token_cover`)가 남아 있으면 그 글자가 사라진 것이므로 오류다.
fn check_zero_len_neighbors(toks: &[Token], text: &str) -> Result<(), String> {
    if toks.iter().all(|t| t.len > 0) {
        return Ok(());
    }
    let cs: Vec<char> = text.chars().collect();
    let mut covered = vec![false; cs.len()];
    for t in toks {
        covered[t.start..t.start + t.len].fill(true);
    }
    for t in toks.iter().filter(|t| t.len == 0) {
        let before = (0..t.start).rev().take_while(|&i| !covered[i]);
        let after = (t.start..cs.len()).take_while(|&i| !covered[i]);
        if let Some(i) = before
            .chain(after)
            .find(|&i| crate::np::needs_token_cover(cs[i]))
        {
            return Err(format!(
                "kiwi 토큰의 길이가 0 인데 옆 글자({:?}, 위치 {i})를 덮는 토큰이 없습니다(위치 {})",
                cs[i], t.start
            ));
        }
    }
    Ok(())
}

/// kiwipiepy `getTagStr`: 규칙 활용 표시 "-R" 을 C API(`tagRToString`)와 조금 다르게 붙인다.
/// C 는 끝 글자가 한글 음절이고 받침이 ㄷ·ㅂ·ㅅ 일 때만, kiwipiepy 는 `(끝 UTF-16 단위 - 0xAC00) % 28`(C int 나머지)이
/// 7·17·19 이거나 표기가 "이르" 일 때 붙인다(예: "이른" 의 이르/VA 는 kiwipiepy 에서 VA-R).
fn py_tag(tag: String, form: &str) -> String {
    if !matches!(tag.as_str(), "VV" | "VA" | "VX" | "XSA") {
        return tag;
    }
    let last = form.encode_utf16().last().map(|u| u as i32).unwrap_or(0);
    let r = (last - 0xAC00) % 28;
    if r == 7 || r == 17 || r == 19 || form == "이르" {
        format!("{tag}-R")
    } else {
        tag
    }
}

impl Drop for Kiwi {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(form: &str, tag: &str, start: usize, len: usize) -> Token {
        Token {
            form: form.into(),
            tag: tag.into(),
            start,
            len,
        }
    }

    #[test]
    fn zero_len_token_is_kept_only_when_neighbors_cover_the_text() {
        // 양성: `하려는` ← `하려고 하는`. 원문에 없는 `하/VX` 만 길이 0 이고 나머지가 원문을 덮는다(#44).
        let ok = [
            tok("하", "VV", 0, 1),
            tok("려고", "EC", 1, 1),
            tok("하", "VX", 2, 0),
            tok("는", "ETM", 2, 1),
        ];
        assert_eq!(check_zero_len_neighbors(&ok, "하려는"), Ok(()));
        // 양성: 공백·기호만 비어 있는 자리는 잃은 글자가 없다(`에 든`, `"라`).
        let gap = [
            tok("에", "JKB", 0, 1),
            tok("이", "VCP", 2, 0),
            tok("든", "EC", 2, 1),
        ];
        assert_eq!(check_zero_len_neighbors(&gap, "에 든"), Ok(()));
        assert_eq!(check_zero_len_neighbors(&gap, "에\"든"), Ok(()));

        // 음성: 길이 0 토큰의 뒤·앞 글자나 토큰 자신의 글자를 아무도 덮지 않으면 오류다(#11).
        let lost_after = [tok("하", "VV", 0, 1), tok("려는", "ETM", 1, 0)];
        assert!(check_zero_len_neighbors(&lost_after, "하려는").is_err());
        let lost_before = [
            tok("하", "VV", 0, 1),
            tok("하", "VX", 2, 0),
            tok("는", "ETM", 2, 1),
        ];
        assert!(check_zero_len_neighbors(&lost_before, "하려는").is_err());
        assert!(check_zero_len_neighbors(&[tok("가", "NNG", 0, 0)], "가").is_err());
        // 음성: 공백 건너 있는 글자와 단위가 담아야 하는 기호(`²`)도 놓치지 않는다.
        assert!(check_zero_len_neighbors(&gap[..2], "에 든").is_err());
        assert!(check_zero_len_neighbors(&gap, "에²든").is_err());
    }

    #[test]
    fn cp_span_keeps_empty_spans_but_rejects_split_surrogates() {
        // "𠀀가": UTF-16 위치 0·1 이 한 글자다.
        let (floor, ceil) = ([0, 0, 1, 2], [0, 1, 1, 2]);
        assert_eq!(cp_span(&floor, &ceil, 0, 2), Ok((0, 1)));
        assert_eq!(cp_span(&floor, &ceil, 2, 1), Ok((1, 2)));
        assert_eq!(cp_span(&floor, &ceil, 2, 0), Ok((1, 1)));
        assert_eq!(cp_span(&floor, &ceil, 3, 0), Ok((2, 2)));
        assert!(cp_span(&floor, &ceil, 1, 0).is_err());
        // 깨진 위치 표: 길이가 있는데 구간이 빈다.
        assert!(cp_span(&[1, 1], &[1, 1], 0, 1).is_err());
    }

    #[test]
    fn inv10_loaded_library_path_from_sym_resolves_real_mapped_binary_and_rejects_null() {
        assert!(
            loaded_library_path_from_sym(std::ptr::null()).is_none(),
            "널 심볼 포인터는 None 이어야 함"
        );
        let sym_ptr = loaded_library_path_from_sym as *const () as *const c_void;
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        {
            let p = loaded_library_path_from_sym(sym_ptr).expect(
                "지원 플랫폼(Linux/macOS/Windows)에서는 매핑된 현재 바이너리 심볼 경로가 반드시 Some 이어야 함",
            );
            assert!(
                p.is_file(),
                "해석된 적재 바이너리 경로는 실제 파일이어야 함: {}",
                p.display()
            );
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        if let Some(p) = loaded_library_path_from_sym(sym_ptr) {
            assert!(p.is_file());
        }
    }

    #[test]
    fn inv10_libloading_09_preserves_os_loader_detail_on_dlopen_and_dlsym_failures() {
        let missing = std::env::temp_dir().join(format!(
            "klaw_knp_missing_libkiwi_{}.so",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&missing);
        let model_dir = std::env::temp_dir();

        let err_missing = match Kiwi::load(&missing, &model_dir) {
            Ok(_) => panic!("없는 라이브러리 경로는 반드시 실패해야 함"),
            Err(e) => e,
        };
        assert!(
            err_missing.contains("libkiwi 를 불러오지 못함"),
            "접두어 누락: {err_missing}"
        );
        #[cfg(unix)]
        {
            let (_, after) = err_missing
                .split_once("dlopen failed: ")
                .unwrap_or_else(|| panic!("dlopen failed 뒤 OS dlerror 상세가 보존되어야 함: {err_missing}"));
            assert!(
                !after.trim().is_empty(),
                "OS dlerror 상세가 비어 있으면 안 됨: {err_missing}"
            );

            // 음성 대조 2: 존재하지만 유효한 공유 객체가 아닌 파일은 missing 과 다른 dlerror 원인을 담는다.
            let invalid_so = std::env::temp_dir().join(format!(
                "klaw_knp_invalid_elf_{}.so",
                std::process::id()
            ));
            std::fs::write(&invalid_so, b"not-an-elf-shared-object").unwrap();
            let err_invalid = match Kiwi::load(&invalid_so, &model_dir) {
                Ok(_) => panic!("비정상 공유 객체 파일은 반드시 실패해야 함"),
                Err(e) => e,
            };
            let _ = std::fs::remove_file(&invalid_so);
            let (_, after_invalid) = err_invalid
                .split_once("dlopen failed: ")
                .unwrap_or_else(|| panic!("비정상 파일에서도 dlerror 상세가 보존되어야 함: {err_invalid}"));
            assert!(!after_invalid.trim().is_empty());
            assert_ne!(
                after.trim(),
                after_invalid.trim(),
                "부재 파일과 손상 파일의 OS dlerror 상세가 구분되어야 함"
            );

            // 음성 대조 2b: 디렉터리 경로 적재 시도 시에도 generic 문구 뒤에 OS dlerror 상세가 보존된다.
            let err_dir = match Kiwi::load(&model_dir, &model_dir) {
                Ok(_) => panic!("디렉터리 경로는 반드시 실패해야 함"),
                Err(e) => e,
            };
            let (_, after_dir) = err_dir
                .split_once("dlopen failed: ")
                .unwrap_or_else(|| panic!("디렉터리 경로에서도 dlerror 상세가 보존되어야 함: {err_dir}"));
            assert!(!after_dir.trim().is_empty());

            // 음성 대조 2c: dlsym 실패(sym 헬퍼)도 후행 NUL 제거 및 OS dlerror 상세를 보존한다.
            let self_lib: Library = libloading::os::unix::Library::this().into();
            let err_sym = match unsafe { sym::<FnVersion>(&self_lib, b"klaw_nonexistent_sym_inv10\0") } {
                Ok(_) => panic!("없는 심볼 조회는 반드시 실패해야 함"),
                Err(e) => e,
            };
            assert!(
                err_sym.contains("libkiwi: klaw_nonexistent_sym_inv10 없음:") && !err_sym.contains('\0'),
                "심볼 오류 접두어 또는 NUL 제거 누락: {err_sym}"
            );
            let (_, after_sym) = err_sym
                .split_once("dlsym failed: ")
                .unwrap_or_else(|| panic!("dlsym failed 뒤 OS dlerror 상세가 보존되어야 함: {err_sym}"));
            assert!(!after_sym.trim().is_empty(), "dlsym OS 상세 누락: {err_sym}");
        }
        #[cfg(windows)]
        {
            let (_, after) = err_missing
                .split_once("LoadLibraryExW failed: ")
                .unwrap_or_else(|| panic!("LoadLibraryExW failed 뒤 OS 오류 상세가 보존되어야 함: {err_missing}"));
            assert!(!after.trim().is_empty());
        }

        // 음성 대조 3: 내부 NUL 바이트 경로(source() == None)는 빈 콜론 없이 깔끔히 포맷된다.
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let nul_path = Path::new(std::ffi::OsStr::from_bytes(b"bad\0lib.so"));
            let err_nul = match Kiwi::load(nul_path, &model_dir) {
                Ok(_) => panic!("내부 NUL 경로는 실패해야 함"),
                Err(e) => e,
            };
            assert!(
                err_nul.contains("interior zero element") && !err_nul.ends_with(": "),
                "예상치 못한 NUL 경로 오류 포맷: {err_nul}"
            );
        }
    }
}
