//! 수집 캐시 저장소 (`--cache <DIR>`, 저장소 외부 전용) (#368).
//!
//! - 이어받기(`queries_done.jsonl`)를 지원해 중단 후 재실행 시 이미 조회한 `(target, query)`는 건너뛴다.
//! - 저장 시 `BTreeSet` 중복 제거·정렬 및 임시 파일 후 원자적 교체를 사용한다.
//! - 덧붙이기 전에 마지막 줄의 개행을 확인해, 개행 없이 절단된 줄에 새 레코드가 붙어 두 레코드가
//!   함께 손상되는 일을 막는다. 쓰기 뒤에는 `sync_data` 로 디스크에 내린다 (#756).
//! - 같은 캐시에 두 수집 과정이 동시에 쓰지 않도록 잠금 파일을 쓴다 (#756).
use crate::model::{ArticleRelation, DailyTerm, LegalTerm, TermRelation};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_NONCE: AtomicU64 = AtomicU64::new(1);

/// 예측 불가능한 고유 임시 파일 경로를 만들고 동기화 뒤 원자적으로 교체한다 (#12).
pub fn write_atomic_synced(dst: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = dst.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("출력 디렉터리 생성 실패 ({}): {e}", parent.display()))?;
    }
    let fname = dst
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{fname}.{}.{nanos:x}.{seq}.tmp", std::process::id()));
    let write_res = (|| -> Result<(), std::io::Error> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("임시 파일 쓰기·동기화 실패 ({}): {e}", tmp.display()));
    }
    if let Err(e) = fs::rename(&tmp, dst) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("원자적 파일 교체 실패 ({}): {e}", dst.display()));
    }
    Ok(())
}

/// 수집 캐시 파일 이름들(갱신 시 함께 정리한다).
pub const COLLECTED_FILES: &[&str] = &[
    "lstrm_ai.jsonl",
    "dlytrm.jsonl",
    "dlytrm_rlt.jsonl",
    "lstrm_rlt.jsonl",
    "article_rlt.jsonl",
    "queries_done.jsonl",
    "failed.jsonl",
    "manifest.json",
    "failures.jsonl",
];

#[derive(Debug, Clone)]
pub struct KbStore {
    root: PathBuf,
}

/// 수집 잠금. 떨어질 때 본인이 만든 잠금 토큰이 일치할 때만 지운다 (#12).
pub struct KbLock {
    path: PathBuf,
    token: String,
}

impl Drop for KbLock {
    fn drop(&mut self) {
        if fs::read_to_string(&self.path).ok().as_deref() == Some(self.token.as_str()) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl KbStore {
    pub fn open(root: &Path) -> Result<Self, String> {
        fs::create_dir_all(root).map_err(|e| format!("캐시 디렉터리 생성 실패: {e}"))?;
        Ok(Self {
            root: root.to_path_buf(),
        })
    }

    pub fn open_existing(root: &Path) -> Result<Self, String> {
        if !root.is_dir() {
            return Err(format!(
                "캐시 디렉터리가 존재하지 않습니다: {}",
                root.display()
            ));
        }
        Ok(Self {
            root: root.to_path_buf(),
        })
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 같은 캐시에 다른 수집 과정이 쓰고 있으면 오류를 돌려준다.
    ///
    /// 잠금 파일에 적힌 pid가 이미 끝난 과정이면, 비정상 종료로 남은 잠금임을
    /// 구분해 알린다. pid 재사용·다른 기계 공유 가능성을 배제할 수 없어 자동으로
    /// 지우지는 않고, 확인 후 직접 지우도록 안내한다 (#770 리뷰).
    pub fn lock(&self) -> Result<KbLock, String> {
        let path = self.path(".klaw-kb.lock");
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let token = format!("{}\ntoken={nanos:x}-{seq}\n", std::process::id());
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(token.as_bytes()).and_then(|()| f.sync_data()) {
                    drop(f);
                    let _ = fs::remove_file(&path);
                    return Err(format!("수집 잠금 파일 쓰기 실패: {e}"));
                }
                Ok(KbLock { path, token })
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(lock_conflict_message(&path))
            }
            Err(e) => Err(format!("수집 잠금 파일 생성 실패: {e}")),
        }
    }

    pub fn load_done(&self) -> BTreeSet<(String, String)> {
        let mut set = BTreeSet::new();
        let p = self.path("queries_done.jsonl");
        let f = match File::open(&p) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return set,
            Err(e) => {
                eprintln!("[klaw-kb] 경고: queries_done.jsonl 열기 실패: {e}");
                return set;
            }
        };
        let mut rd = BufReader::new(f);
        let mut raw = Vec::new();
        let mut bad = 0usize;
        loop {
            raw.clear();
            match rd.read_until(b'\n', &mut raw) {
                Ok(0) => break,
                Ok(_) => {}
                Err(_) => {
                    bad += 1;
                    break;
                }
            }
            let Ok(line) = std::str::from_utf8(&raw) else {
                bad += 1;
                continue;
            };
            if line.trim().is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                bad += 1;
                continue;
            };
            let count_ok = v.get("count").is_none_or(|c| c.as_u64().is_some());
            if let (Some(t), Some(q), true) = (
                v.get("target").and_then(|x| x.as_str()).filter(|s| !s.is_empty()),
                v.get("query").and_then(|x| x.as_str()).filter(|s| !s.is_empty()),
                count_ok,
            ) {
                set.insert((t.to_string(), q.to_string()));
            } else {
                bad += 1;
            }
        }
        if bad > 0 {
            eprintln!("[klaw-kb] 경고: queries_done.jsonl 손상·모양 오류 줄 {bad}건 건너뜀");
        }
        set
    }

    /// `queries_done.jsonl`을 엄격히 검증해 `(target, query) -> count` 맵으로 돌려주고,
    /// 기록된 건수와 실제 타깃 데이터 파일 줄 수를 대조한다 (#12).
    pub fn load_done_strict(&self) -> Result<BTreeMap<(String, String), u64>, String> {
        let p = self.path("queries_done.jsonl");
        let f = match File::open(&p) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => return Err(format!("queries_done.jsonl 열기 실패: {e}")),
        };
        let mut rd = BufReader::new(f);
        let mut raw = Vec::new();
        let mut done: BTreeMap<(String, String), u64> = BTreeMap::new();
        let mut line_no = 0usize;
        loop {
            raw.clear();
            match rd.read_until(b'\n', &mut raw) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => return Err(format!("queries_done.jsonl 읽기 실패: {e}")),
            }
            line_no += 1;
            let line = std::str::from_utf8(&raw)
                .map_err(|_| format!("queries_done.jsonl {line_no}행 UTF-8 손상"))?;
            if line.trim().is_empty() {
                continue;
            }
            let v: serde_json::Value = serde_json::from_str(line)
                .map_err(|e| format!("queries_done.jsonl {line_no}행 JSON 손상: {e}"))?;
            let Some(t) = v
                .get("target")
                .and_then(|x| x.as_str())
                .filter(|s| !s.trim().is_empty())
            else {
                return Err(format!("queries_done.jsonl {line_no}행 target 필드 오류"));
            };
            let Some(q) = v
                .get("query")
                .and_then(|x| x.as_str())
                .filter(|s| !s.trim().is_empty())
            else {
                return Err(format!("queries_done.jsonl {line_no}행 query 필드 오류"));
            };
            let Some(cnt) = v.get("count").and_then(|x| x.as_u64()) else {
                return Err(format!("queries_done.jsonl {line_no}행 count 필드 오류"));
            };
            done.insert((t.to_string(), q.to_string()), cnt);
        }

        let mut expected_by_file: BTreeMap<&'static str, u64> = BTreeMap::new();
        for ((target, _), cnt) in &done {
            let Some(fname) = target_data_file(target) else {
                return Err(format!("queries_done.jsonl 에 알 수 없는 target 이 있습니다: {target}"));
            };
            let entry = expected_by_file.entry(fname).or_insert(0);
            *entry = entry.saturating_add(*cnt);
        }
        for (fname, min_lines) in expected_by_file {
            if min_lines == 0 {
                continue;
            }
            let actual_lines = self.line_count_checked(fname)?;
            if actual_lines < min_lines {
                return Err(format!(
                    "완료 기록(queries_done.jsonl)의 {fname} 적재 건수 합({min_lines})보다 실제 파일 줄 수({actual_lines})가 적습니다"
                ));
            }
        }
        Ok(done)
    }

    /// 이어받기 기록을 모두 지우고, 기존 수집 파일은 `*.prev` 로 원자적으로 옮긴다 (#756, #12).
    ///
    /// 중간 단계에서 이름 바꾸기가 실패하면 이미 옮긴 파일과 백업해 둔 이전 `.prev` 를 되돌려
    /// 혼합 상태가 남지 않게 한다.
    pub fn reset_collected(&self) -> Result<Vec<String>, String> {
        let seq = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let mut old_prev_backups: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut moved_pairs: Vec<(String, PathBuf, PathBuf)> = Vec::new();

        let rollback = |moved: &[(String, PathBuf, PathBuf)], backups: &[(PathBuf, PathBuf)]| {
            for (_, src, dst) in moved.iter().rev() {
                let _ = fs::rename(dst, src);
            }
            for (dst, bak) in backups.iter().rev() {
                let _ = fs::rename(bak, dst);
            }
        };

        for name in COLLECTED_FILES {
            let src = self.path(name);
            if !src.exists() {
                continue;
            }
            let dst = self.path(&format!("{name}.prev"));
            if dst.exists() {
                let bak = self.path(&format!(".{name}.prev.bak.{}.{seq}", std::process::id()));
                if let Err(e) = fs::rename(&dst, &bak) {
                    rollback(&moved_pairs, &old_prev_backups);
                    return Err(format!("이전 세대 파일 백업 실패 ({}): {e}", dst.display()));
                }
                old_prev_backups.push((dst.clone(), bak));
            }
            if let Err(e) = fs::rename(&src, &dst) {
                rollback(&moved_pairs, &old_prev_backups);
                return Err(format!(
                    "기존 수집 파일을 {} 로 옮기지 못했습니다: {e}",
                    dst.display()
                ));
            }
            moved_pairs.push((name.to_string(), src, dst));
        }

        for (_, bak) in old_prev_backups {
            let _ = fs::remove_file(bak);
        }
        Ok(moved_pairs.into_iter().map(|(n, _, _)| n).collect())
    }

    /// 개행으로 끝나지 않은 마지막 줄에 새 레코드가 붙지 않도록 개행을 보충하고 덧붙인다.
    fn append_line(&self, name: &str, line: &str) -> Result<(), String> {
        let p = self.path(name);
        let mut f = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&p)
            .map_err(|e| format!("{name} 열기 실패: {e}"))?;
        let len = f
            .metadata()
            .map_err(|e| format!("{name} 메타데이터 실패: {e}"))?
            .len();
        if len > 0 {
            f.seek(SeekFrom::End(-1))
                .map_err(|e| format!("{name} 위치 이동 실패: {e}"))?;
            let mut b = [0u8; 1];
            f.read_exact(&mut b)
                .map_err(|e| format!("{name} 마지막 바이트 읽기 실패: {e}"))?;
            if b[0] != b'\n' {
                f.write_all(b"\n")
                    .map_err(|e| format!("{name} 개행 보충 실패: {e}"))?;
            }
        }
        f.write_all(line.as_bytes())
            .map_err(|e| format!("{name} 쓰기 실패: {e}"))?;
        f.write_all(b"\n")
            .map_err(|e| format!("{name} 쓰기 실패: {e}"))?;
        f.sync_data()
            .map_err(|e| format!("{name} 동기화 실패: {e}"))
    }

    pub fn mark_done(&self, target: &str, query: &str, count: usize) -> Result<(), String> {
        let line = serde_json::json!({
            "target": target,
            "query": query,
            "count": count,
        });
        self.append_line("queries_done.jsonl", &line.to_string())
    }

    pub fn append_failed(&self, target: &str, query: &str, err: &str) -> Result<(), String> {
        let line = serde_json::json!({
            "target": target,
            "query": query,
            "error": err,
        });
        self.append_line("failed.jsonl", &line.to_string())
    }

    pub fn append_jsonl<T: Serialize>(&self, name: &str, items: &[T]) -> Result<(), String> {
        if items.is_empty() {
            return Ok(());
        }
        let mut data = String::new();
        for item in items {
            let line =
                serde_json::to_string(item).map_err(|e| format!("{name} 직렬화 실패: {e}"))?;
            data.push_str(&line);
            data.push('\n');
        }
        self.append_line(name, data.trim_end_matches('\n'))
    }

    /// JSONL 을 읽어 정렬된 목록으로 돌려준다.
    ///
    /// 파일이 없으면 빈 목록이지만, 권한 오류·디렉터리처럼 다른 열기 실패는 빈 목록으로
    /// 감추지 않고 오류로 돌려준다 (#756).
    pub fn read_jsonl_sorted<T: DeserializeOwned + Ord>(
        &self,
        name: &str,
    ) -> Result<Vec<T>, String> {
        let p = self.path(name);
        let f = match File::open(&p) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("{name} 열기 실패: {e}")),
        };
        let mut set = BTreeSet::new();
        let mut bad = 0usize;
        let mut rd = BufReader::new(f);
        let mut raw = Vec::new();
        loop {
            raw.clear();
            match rd.read_until(b'\n', &mut raw) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => return Err(format!("{name} 읽기 실패: {e}")),
            }
            let Ok(line) = std::str::from_utf8(&raw) else {
                bad += 1;
                continue;
            };
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<T>(line) {
                Ok(item) => {
                    set.insert(item);
                }
                Err(_) => bad += 1,
            }
        }
        if bad > 0 {
            eprintln!("[klaw-kb] 경고: {} 손상 JSONL 줄 {}건 건너뜀", name, bad);
        }
        Ok(set.into_iter().collect())
    }

    pub fn read_lstrm_ai(&self) -> Result<Vec<LegalTerm>, String> {
        self.read_jsonl_sorted("lstrm_ai.jsonl")
    }

    pub fn read_dlytrm(&self) -> Result<Vec<DailyTerm>, String> {
        self.read_jsonl_sorted("dlytrm.jsonl")
    }

    pub fn read_dlytrm_rlt(&self) -> Result<Vec<TermRelation>, String> {
        self.read_jsonl_sorted("dlytrm_rlt.jsonl")
    }

    pub fn read_lstrm_rlt(&self) -> Result<Vec<TermRelation>, String> {
        self.read_jsonl_sorted("lstrm_rlt.jsonl")
    }

    pub fn read_article_rlt(&self) -> Result<Vec<ArticleRelation>, String> {
        self.read_jsonl_sorted("article_rlt.jsonl")
    }

    /// 손상 줄·절단 줄을 허용하지 않고 JSONL 을 읽어 정렬·중복 제거된 목록을 돌려준다 (#12).
    pub fn read_jsonl_strict<T: DeserializeOwned + Ord>(
        &self,
        name: &str,
    ) -> Result<Vec<T>, String> {
        let p = self.path(name);
        let f = match File::open(&p) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("{name} 열기 실패: {e}")),
        };
        let mut set = BTreeSet::new();
        let mut rd = BufReader::new(f);
        let mut raw = Vec::new();
        let mut line_no = 0usize;
        loop {
            raw.clear();
            match rd.read_until(b'\n', &mut raw) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => return Err(format!("{name} 읽기 실패: {e}")),
            }
            line_no += 1;
            let line = std::str::from_utf8(&raw)
                .map_err(|_| format!("{name} {line_no}행 UTF-8 손상"))?;
            if line.trim().is_empty() {
                continue;
            }
            let item: T = serde_json::from_str(line)
                .map_err(|e| format!("{name} {line_no}행 JSON 손상·절단: {e}"))?;
            set.insert(item);
        }
        Ok(set.into_iter().collect())
    }

    /// JSONL 파일의 비어 있지 않은 줄 수(손상 줄 포함). 파일이 없으면 0.
    pub fn line_count(&self, name: &str) -> u64 {
        self.line_count_checked(name).unwrap_or(0)
    }

    /// JSONL 파일의 비어 있지 않은 줄 수. 열기/읽기 오류를 0으로 접지 않는다 (#12).
    pub fn line_count_checked(&self, name: &str) -> Result<u64, String> {
        let p = self.path(name);
        let f = match File::open(&p) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(format!("{name} 열기 실패: {e}")),
        };
        let mut rd = BufReader::new(f);
        let mut raw = Vec::new();
        let mut n = 0u64;
        loop {
            raw.clear();
            match rd.read_until(b'\n', &mut raw) {
                Ok(0) => break,
                Ok(_) => {
                    if !raw.iter().all(u8::is_ascii_whitespace) {
                        n += 1;
                    }
                }
                Err(e) => return Err(format!("{name} 읽기 실패: {e}")),
            }
        }
        Ok(n)
    }

    fn unique_query_key_count(&self, name: &str) -> Result<(usize, u64), String> {
        let p = self.path(name);
        let f = match File::open(&p) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
            Err(e) => return Err(format!("{name} 열기 실패: {e}")),
        };
        let mut rd = BufReader::new(f);
        let mut raw = Vec::new();
        let mut raw_lines = 0u64;
        let mut uniq: BTreeSet<(String, String)> = BTreeSet::new();
        loop {
            raw.clear();
            match rd.read_until(b'\n', &mut raw) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => return Err(format!("{name} 읽기 실패: {e}")),
            }
            if raw.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            raw_lines += 1;
            if let Ok(line) = std::str::from_utf8(&raw) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
                    if let (Some(t), Some(q)) = (
                        v.get("target").and_then(|x| x.as_str()),
                        v.get("query").and_then(|x| x.as_str()),
                    ) {
                        uniq.insert((t.to_string(), q.to_string()));
                    }
                }
            }
        }
        Ok((uniq.len(), raw_lines))
    }

    /// `failed.jsonl`을 엄격히 검증해 `(고유 (target, query) 수, 원시 줄 수)`를 돌려준다 (#12).
    /// 손상 줄을 건너뛰면 manifest 건수와 우연히 맞아 침묵 통과하므로 오류로 드러낸다.
    /// 의미상 빈 레코드(공백뿐인 target/query/error, 알 수 없는 target)도 같은 이유로 거부한다.
    fn failed_counts_strict(&self) -> Result<(u64, u64), String> {
        let p = self.path("failed.jsonl");
        let f = match File::open(&p) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
            Err(e) => return Err(format!("failed.jsonl 열기 실패: {e}")),
        };
        let mut rd = BufReader::new(f);
        let mut raw = Vec::new();
        let mut raw_lines = 0u64;
        let mut uniq: BTreeSet<(String, String)> = BTreeSet::new();
        let mut line_no = 0usize;
        loop {
            raw.clear();
            match rd.read_until(b'\n', &mut raw) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => return Err(format!("failed.jsonl 읽기 실패: {e}")),
            }
            line_no += 1;
            let line = std::str::from_utf8(&raw)
                .map_err(|_| format!("failed.jsonl {line_no}행 UTF-8 손상"))?;
            if line.trim().is_empty() {
                continue;
            }
            raw_lines += 1;
            let v: serde_json::Value = serde_json::from_str(line)
                .map_err(|e| format!("failed.jsonl {line_no}행 JSON 손상: {e}"))?;
            let Some(t) = v
                .get("target")
                .and_then(|x| x.as_str())
                .filter(|x| !x.trim().is_empty())
            else {
                return Err(format!("failed.jsonl {line_no}행 target 필드 오류"));
            };
            if target_data_file(t).is_none() {
                return Err(format!(
                    "failed.jsonl {line_no}행에 알 수 없는 target 이 있습니다: {t}"
                ));
            }
            let Some(q) = v
                .get("query")
                .and_then(|x| x.as_str())
                .filter(|x| !x.trim().is_empty())
            else {
                return Err(format!("failed.jsonl {line_no}행 query 필드 오류"));
            };
            if v.get("error")
                .and_then(|x| x.as_str())
                .is_none_or(|x| x.trim().is_empty())
            {
                return Err(format!("failed.jsonl {line_no}행 error 필드 오류"));
            }
            uniq.insert((t.to_string(), q.to_string()));
        }
        Ok((uniq.len() as u64, raw_lines))
    }

    pub fn write_manifest(&self) -> Result<(), String> {
        let lstrm = self.read_lstrm_ai()?.len();
        let dlytrm = self.read_dlytrm()?.len();
        let dly_rlt = self.read_dlytrm_rlt()?.len();
        let ls_rlt = self.read_lstrm_rlt()?.len();
        let art_rlt = self.read_article_rlt()?.len();
        let (done_uniq, done_raw) = self.unique_query_key_count("queries_done.jsonl")?;
        let (fail_uniq, fail_raw) = self.unique_query_key_count("failed.jsonl")?;
        let manifest = serde_json::json!({
            "version": 2,
            "counts": {
                "lstrm_ai": lstrm,
                "dlytrm": dlytrm,
                "dlytrm_rlt": dly_rlt,
                "lstrm_rlt": ls_rlt,
                "article_rlt": art_rlt,
                "queries_done": done_uniq,
                "failed": fail_uniq,
            },
            "raw_lines": {
                "queries_done": done_raw,
                "failed": fail_raw,
            },
            "gate_consumed": ["lstrm_ai", "dlytrm_rlt", "lstrm_rlt"],
            "unconsumed_by_gate": ["dlytrm", "article_rlt"],
        });
        let dst = self.path("manifest.json");
        let data = serde_json::to_string_pretty(&manifest)
            .map_err(|e| format!("manifest 직렬화 실패: {e}"))?;
        write_atomic_synced(&dst, format!("{data}\n").as_bytes())
    }

    /// 게이트 실행 전 수집 산출물·`queries_done.jsonl`·`manifest.json`의 무결성과 건수 일치를 검증한다 (#12).
    pub fn verify_and_read_for_gate(&self) -> Result<(Vec<LegalTerm>, Vec<TermRelation>), String> {
        let manifest_path = self.path("manifest.json");
        let manifest_raw = match fs::read_to_string(&manifest_path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "캐시에 manifest.json 이 없습니다(수집 또는 스냅샷 적재 미완료): {}",
                    manifest_path.display()
                ));
            }
            Err(e) => return Err(format!("manifest.json 읽기 실패: {e}")),
        };
        let mv: serde_json::Value = serde_json::from_str(&manifest_raw)
            .map_err(|e| format!("manifest.json JSON 손상: {e}"))?;
        let manifest_ver = match mv.get("version").and_then(|x| x.as_u64()) {
            Some(v @ (1 | 2)) => v,
            Some(other) => {
                return Err(format!("지원하지 않는 manifest.json version: {other}"));
            }
            None => {
                return Err("manifest.json 에 유효한 version 정수가 없습니다".to_string());
            }
        };
        let Some(counts) = mv.get("counts").and_then(|x| x.as_object()) else {
            return Err("manifest.json 에 counts 객체가 없습니다".to_string());
        };

        let done_map = self.load_done_strict()?;
        let lstrm: Vec<LegalTerm> = self.read_jsonl_strict("lstrm_ai.jsonl")?;
        let dlytrm: Vec<DailyTerm> = self.read_jsonl_strict("dlytrm.jsonl")?;
        let dly_rlt: Vec<TermRelation> = self.read_jsonl_strict("dlytrm_rlt.jsonl")?;
        let ls_rlt: Vec<TermRelation> = self.read_jsonl_strict("lstrm_rlt.jsonl")?;
        let art_rlt: Vec<ArticleRelation> = self.read_jsonl_strict("article_rlt.jsonl")?;

        for (key, actual, fname) in [
            ("lstrm_ai", lstrm.len(), "lstrm_ai.jsonl"),
            ("dlytrm", dlytrm.len(), "dlytrm.jsonl"),
            ("dlytrm_rlt", dly_rlt.len(), "dlytrm_rlt.jsonl"),
            ("lstrm_rlt", ls_rlt.len(), "lstrm_rlt.jsonl"),
            ("article_rlt", art_rlt.len(), "article_rlt.jsonl"),
        ] {
            let Some(exp_u) = counts.get(key).and_then(|x| x.as_u64()) else {
                return Err(format!("manifest.json counts.{key} 필드가 없거나 정수가 아닙니다"));
            };
            if exp_u != actual as u64 {
                return Err(format!(
                    "manifest.json 건수 불일치 ({fname}): manifest={exp_u}, 실제={actual}"
                ));
            }
        }
        let Some(exp_done) = counts.get("queries_done").and_then(|x| x.as_u64()) else {
            return Err("manifest.json counts.queries_done 필드가 없거나 정수가 아닙니다".to_string());
        };
        let Some(exp_failed) = counts.get("failed").and_then(|x| x.as_u64()) else {
            return Err("manifest.json counts.failed 필드가 없거나 정수가 아닙니다".to_string());
        };
        let actual_done_uniq = done_map.len() as u64;
        let actual_done_raw = self.line_count_checked("queries_done.jsonl")?;
        // 손상 줄을 건너뛰는 집계로는 manifest 건수와 우연히 맞아 침묵 통과하므로 엄격 검증한다.
        let (actual_failed_uniq, actual_failed_raw) = self.failed_counts_strict()?;

        if manifest_ver >= 2 || mv.get("raw_lines").is_some() {
            let Some(raw_obj) = mv.get("raw_lines").and_then(|x| x.as_object()) else {
                return Err("manifest.json(v2) 에 raw_lines 객체가 없습니다".to_string());
            };
            let Some(exp_done_raw) = raw_obj.get("queries_done").and_then(|x| x.as_u64()) else {
                return Err(
                    "manifest.json raw_lines.queries_done 필드가 없거나 정수가 아닙니다".to_string(),
                );
            };
            let Some(exp_failed_raw) = raw_obj.get("failed").and_then(|x| x.as_u64()) else {
                return Err(
                    "manifest.json raw_lines.failed 필드가 없거나 정수가 아닙니다".to_string(),
                );
            };
            if exp_done != actual_done_uniq || exp_done_raw != actual_done_raw {
                return Err(format!(
                    "manifest.json queries_done 건수 불일치: manifest=(고유 {exp_done}, 원시 {exp_done_raw}), 실제=(고유 {actual_done_uniq}, 원시 {actual_done_raw})"
                ));
            }
            if exp_failed != actual_failed_uniq || exp_failed_raw != actual_failed_raw {
                return Err(format!(
                    "manifest.json failed 건수 불일치: manifest=(고유 {exp_failed}, 원시 {exp_failed_raw}), 실제=(고유 {actual_failed_uniq}, 원시 {actual_failed_raw})"
                ));
            }
        } else {
            if exp_done != actual_done_uniq && exp_done != actual_done_raw {
                return Err(format!(
                    "manifest.json queries_done 건수 불일치: manifest={exp_done}, 실제={actual_done_uniq}(원시 {actual_done_raw})"
                ));
            }
            if exp_failed != actual_failed_uniq && exp_failed != actual_failed_raw {
                return Err(format!(
                    "manifest.json failed 건수 불일치: manifest={exp_failed}, 실제={actual_failed_uniq}(원시 {actual_failed_raw})"
                ));
            }
        }

        let mut relations = dly_rlt;
        relations.extend(ls_rlt);
        Ok((lstrm, relations))
    }
}

fn target_data_file(target: &str) -> Option<&'static str> {
    match target {
        "lstrmAI" => Some("lstrm_ai.jsonl"),
        "dlytrm" => Some("dlytrm.jsonl"),
        "dlytrmRlt" => Some("dlytrm_rlt.jsonl"),
        "lstrmRlt" => Some("lstrm_rlt.jsonl"),
        "lstrmRltJo" | "joRltLstrm" => Some("article_rlt.jsonl"),
        _ => None,
    }
}

/// 잠금 파일 첫 줄에 적힌 pid. 읽을 수 없거나 숫자가 아니면 `None`.
fn lock_owner_pid(path: &Path) -> Option<u32> {
    fs::read_to_string(path)
        .ok()?
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

/// pid가 살아 있는지. `/proc`가 없는 플랫폼에서는 확인할 수 없어 `None`이다.
/// macOS 등 `/proc` 없는 Unix에서 살아 있는 과정을 끝난 것으로 안내하면
/// 사용자가 사용 중인 잠금을 지울 수 있어 Linux/Android로 좁힌다.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn pid_alive(pid: u32) -> Option<bool> {
    // procfs가 마운트되지 않았으면 부재를 죽음으로 읽지 않는다.
    if !Path::new("/proc/self").exists() {
        return None;
    }
    Some(Path::new(&format!("/proc/{pid}")).exists())
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn pid_alive(_pid: u32) -> Option<bool> {
    None
}

fn lock_conflict_message(path: &Path) -> String {
    match lock_owner_pid(path) {
        Some(pid) if pid_alive(pid) == Some(false) => format!(
            "이전 수집 과정(pid {pid})이 끝났는데 잠금 파일이 남아 있습니다(잠금 파일: {}). \
             같은 캐시를 쓰는 과정이 없는지 확인한 뒤 잠금 파일을 지우고 다시 실행하세요.",
            path.display()
        ),
        Some(pid) => format!(
            "다른 수집 과정(pid {pid})이 이 캐시를 쓰고 있습니다(잠금 파일: {}). 끝난 뒤 다시 실행하세요.",
            path.display()
        ),
        None => format!(
            "다른 수집 과정이 이 캐시를 쓰고 있습니다(잠금 파일: {}). 끝난 뒤 다시 실행하세요.",
            path.display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(tag: &str) -> (PathBuf, KbStore) {
        let dir = std::env::temp_dir().join(format!(
            "klaw-kb-store-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let store = KbStore::open(&dir).expect("임시 저장소 열기");
        (dir, store)
    }

    #[test]
    fn lock_conflict_reports_owner_pid() {
        let (dir, store) = temp_store("conflict");
        let _lock = store.lock().expect("첫 잠금");
        let err = store.lock().err().expect("두 번째 잠금은 실패해야 한다");
        assert!(
            err.contains(&format!("pid {}", std::process::id())),
            "{err}"
        );
        drop(_lock);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn stale_lock_from_dead_pid_is_distinguished() {
        let (dir, store) = temp_store("stale");
        // pid 상한을 넘는 값이라 /proc에 있을 수 없다.
        fs::write(store.path(".klaw-kb.lock"), format!("{}\n", u32::MAX)).expect("잠금 파일 쓰기");
        let err = store.lock().err().expect("남은 잠금은 실패해야 한다");
        assert!(err.contains("남아 있습니다"), "{err}");
        assert!(err.contains("지우고 다시 실행"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
