//! ksem 문장 문법의 Earley 인식기와 공유 포리스트(DAG) 추출.
//!
//! `ksem/_ksem_fast.c`의 `run_earley_core`와 `py_parse_dag`를 그대로 옮긴 것입니다.
//! 항목·역포인터·대기 목록의 삽입 순서를 C판과 같게 두어, 같은 입력에서 같은
//! DAG(노드 번호까지)가 나오게 합니다. C판의 고정 상한(기호 64, 규칙 256, 우변 5,
//! 어절 63)은 기호 비트마스크가 `u64`이라 기호 64만 남기고 나머지는 `Limits`로 받습니다.

pub mod text;

/// 기호 비트마스크가 `u64`이므로 기호 수의 상한은 64로 고정입니다.
pub const MAX_SYMS: usize = 64;

/// 세대 표(`Stamped`) 한 장의 최대 칸 수(67,108,864칸 = 256 MiB, `id_bits <= 26 <= 31`).
pub const MAX_TABLE_CELLS: usize = 1 << 26;

/// [`lean_closed_tables`]가 Lean 표 직렬화에 쓸 수 있는 할당 바이트 예산(64 MiB).
/// `Vec` 머리글리(24바이트)·행 머리글리·항목 저장 공간을 합산한 보수 추정치로 검사합니다.
pub const MAX_LEAN_TABLE_BYTES: usize = 64 << 20;

/// C판 상한. 기본값은 C판과 같고, `MAX_TABLE_CELLS` 범위 안에서 바꿔 쓸 수 있습니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_rules: usize,
    pub max_rhs: usize,
    /// 받는 어절 수의 상한(C판은 `MAX_LEN - 1` = 63).
    pub max_len: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_rules: 256, max_rhs: 5, max_len: 63 }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    NumSyms,
    Mask,
    SpecialSym,
    Rules,
    RuleShape(usize),
    LhsTerm(usize),
    RhsSym(usize),
    RuleReq(usize),
    LatticeLen(usize),
    StartSym,
    TagId(usize),
    Limits,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub lhs: usize,
    pub rhs: Vec<usize>,
    /// 이 규칙을 끝까지 읽으려면 남은 입력에 있어야 하는 단말 기호 마스크.
    /// 건전한 가지치기를 위해 우변에서 반드시 유도되는 단말 집합(`reqOk`)의 부분집합이어야 합니다.
    pub req: u64,
}

/// 검증된 문맥자유문법.
///
/// 불변식 및 공개 필드 계약:
/// - 다운스트림 직렬화·GPU 커널 업로드(`ksem-front`, `klaw-gpu`)의 무복사 읽기를 위해 메타데이터 필드를
///   공개하되, 내부 점 색인(`dot_off`, `dots`)은 비공개로 봉인해 외부 리터럴 생성을 차단합니다.
/// - `Grammar::new`가 검증한 필드를 사후에 가변 참조로 변조하면 인식·유도 건전성이 깨질 수 있으나,
///   모든 공개 질의·인증·검증 함수는 범위 밖 인덱스에 패닉하지 않고 방어합니다.
/// - 규칙 목록은 `(lhs, rhs)` 중복 없는 집합이어야 합니다.
#[derive(Clone, Debug)]
pub struct Grammar {
    pub num_syms: usize,
    pub nonterm: u64,
    pub nullable: u64,
    pub rules: Vec<Rule>,
    pub elems_sym: Option<usize>,
    pub args_sym: Option<usize>,
    pub by_lhs: Vec<Vec<usize>>,
    pub limits: Limits,
    /// 규칙마다 (규칙, 점) 칸의 시작 자리. 규칙 `ri` 의 점 `d` 는 `dot_off[ri] + d` 이고, 칸 수는 `dots` 다.
    /// 우변 길이만큼만 칸을 두어 차트 표가 `max_rhs + 1` 배로 커지지 않게 한다.
    dot_off: Vec<usize>,
    dots: usize,
}

fn compute_sym_req(
    num_syms: usize,
    nonterm: u64,
    nullable: u64,
    rules: &[Rule],
    by_lhs: &[Vec<usize>],
    bound_by_rule_req: bool,
) -> Vec<u64> {
    // 사후 변조된 `Grammar.num_syms` 가 u64 비트 폭을 넘으면 `nonterm >> s`·`1u64 << s` 가
    // 시프트 오버플로로 패닉한다. 공개 필드 계약(비패닉 경계 방어)에 따라 비트 폭으로 자른다.
    let num_syms = num_syms.min(MAX_SYMS);
    let is_nt = |s: usize| s < num_syms && ((nonterm >> s) & 1 == 1);
    let all_term: u64 = (0..num_syms).filter(|&s| !is_nt(s)).fold(0, |a, s| a | (1u64 << s));
    let mut req: Vec<u64> = (0..num_syms)
        .map(|s| {
            if s < num_syms && ((nullable >> s) & 1 == 1) {
                0
            } else if is_nt(s) {
                all_term
            } else {
                1u64 << s
            }
        })
        .collect();
    loop {
        let mut changed = false;
        for s in 0..num_syms {
            if !is_nt(s) {
                continue;
            }
            let nm = if (nullable >> s) & 1 == 1 {
                0
            } else {
                by_lhs.get(s).map_or(all_term, |rlist| {
                    rlist.iter().fold(all_term, |a, &ri| {
                        let Some(r) = rules.get(ri) else { return a };
                        let rhs_u = r.rhs.iter().fold(0, |b, &x| b | req.get(x).copied().unwrap_or(0));
                        let r_mask = if bound_by_rule_req { rhs_u & r.req } else { rhs_u };
                        a & r_mask
                    })
                })
            };
            if nm != req[s] {
                req[s] = nm;
                changed = true;
            }
        }
        if !changed {
            return req;
        }
    }
}

impl Grammar {
    pub fn new(
        num_syms: usize,
        nonterm: u64,
        nullable: u64,
        rules: Vec<Rule>,
        elems_sym: Option<usize>,
        args_sym: Option<usize>,
        limits: Limits,
    ) -> Result<Grammar, Error> {
        if num_syms == 0 || num_syms > MAX_SYMS {
            return Err(Error::NumSyms);
        }
        let valid_mask: u64 = if num_syms == MAX_SYMS { u64::MAX } else { (1u64 << num_syms) - 1 };
        if (nonterm & !valid_mask) != 0 || (nullable & !valid_mask) != 0 || (nullable & !nonterm) != 0 {
            return Err(Error::Mask);
        }
        if elems_sym.is_some_and(|s| s >= num_syms || (nonterm >> s) & 1 == 0)
            || args_sym.is_some_and(|s| s >= num_syms || (nonterm >> s) & 1 == 0)
            || (elems_sym.is_some() && elems_sym == args_sym)
        {
            return Err(Error::SpecialSym);
        }
        if rules.is_empty() || rules.len() > limits.max_rules {
            return Err(Error::Rules);
        }
        if limits.max_rules == 0 {
            return Err(Error::Limits);
        }
        let term_mask = valid_mask & !nonterm;
        let mut by_lhs = vec![Vec::<usize>::new(); num_syms];
        for (ri, r) in rules.iter().enumerate() {
            if r.lhs >= num_syms || r.rhs.len() > limits.max_rhs {
                return Err(Error::RuleShape(ri));
            }
            if (nonterm >> r.lhs) & 1 == 0 {
                return Err(Error::LhsTerm(ri));
            }
            if r.rhs.iter().any(|&s| s >= num_syms) {
                return Err(Error::RhsSym(ri));
            }
            if (r.req & !term_mask) != 0 {
                return Err(Error::RuleReq(ri));
            }
            if by_lhs[r.lhs].iter().any(|&prev| rules[prev].rhs == r.rhs) {
                return Err(Error::Rules);
            }
            by_lhs[r.lhs].push(ri);
        }
        let mut actual_null = 0u64;
        loop {
            let mut changed = false;
            for r in &rules {
                let bit = 1u64 << r.lhs;
                if (actual_null & bit) == 0 && r.rhs.iter().all(|&s| (actual_null >> s) & 1 == 1) {
                    actual_null |= bit;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        if nullable != actual_null {
            return Err(Error::Mask);
        }
        // Lean `EarleyCert.reqOk` 와 동치인 요구 마스크 건전성 검증:
        // 규칙 요구 비트는 우변에서 반드시 유도되는 단말 집합 안에 있어야 하며,
        // 빈 유도가 가능한 규칙이나 도달 불가능 단말을 요구하는 규칙은 거부한다.
        let bounded_sr = compute_sym_req(num_syms, nonterm, nullable, &rules, &by_lhs, true);
        for (ri, r) in rules.iter().enumerate() {
            let rhs_req = r.rhs.iter().fold(0u64, |a, &x| a | bounded_sr[x]);
            if (r.req & !rhs_req) != 0 {
                return Err(Error::RuleReq(ri));
            }
        }
        let mut dot_off = Vec::with_capacity(rules.len());
        let mut dots = 0usize;
        for r in &rules {
            dot_off.push(dots);
            let step = r.rhs.len().checked_add(1).ok_or(Error::Limits)?;
            dots = dots.checked_add(step).ok_or(Error::Limits)?;
        }
        let max_n1 = limits.max_len.checked_add(1).ok_or(Error::Limits)?;
        let max_spans = max_n1.checked_mul(max_n1).ok_or(Error::Limits)?;
        let max_chart_cells = max_spans.checked_mul(dots).ok_or(Error::Limits)?;
        let max_sym_cells = num_syms.checked_mul(max_spans).ok_or(Error::Limits)?;
        if max_chart_cells > MAX_TABLE_CELLS || max_sym_cells > MAX_TABLE_CELLS {
            return Err(Error::Limits);
        }
        Ok(Grammar { num_syms, nonterm, nullable, rules, elems_sym, args_sym, by_lhs, limits, dot_off, dots })
    }

    #[inline]
    pub fn is_nonterm(&self, s: usize) -> bool {
        s < self.num_syms && s < MAX_SYMS && ((self.nonterm >> s) & 1 == 1)
    }
}

/// 역포인터 하나. `stem`이 `Some(j)`이면 단말(어절 `m`의 `j`번째 후보),
/// `None`이면 비단말 `sym`이 구간 `[m, k)`를 덮은 것입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackPtr {
    pub m: usize,
    pub sym: usize,
    pub stem: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub k: usize,
    pub ri: usize,
    pub dot: usize,
    pub org: usize,
    /// 역포인터 목록(차트의 판 `Chart::bps` 에 이은 목록의 처음과 끝, 없으면 `NIL`).
    bp_head: u32,
    bp_tail: u32,
}

const NIL: u32 = u32::MAX;

/// 세대 번호를 붙인 칸 표. 문장마다 표 전체를 다시 채우지 않고, 세대가 지금과 다른 칸은 빈 칸으로 본다.
/// 스레드마다 하나씩 두고 다시 쓴다(`try_take`/`give`).
struct Stamped {
    cells: Vec<u32>,
    gen: u32,
    id_bits: u32,
}

impl Stamped {
    /// `size` 칸 이상인 빈 표(세대를 하나 올림). `size <= MAX_TABLE_CELLS` 여야 한다.
    fn try_take(
        pool: &'static std::thread::LocalKey<std::cell::RefCell<Option<Stamped>>>,
        size: usize,
    ) -> Result<Stamped, Error> {
        if size > MAX_TABLE_CELLS {
            return Err(Error::Limits);
        }
        let mut t = pool
            .with(|p| p.borrow_mut().take())
            .unwrap_or(Stamped { cells: Vec::new(), gen: 0, id_bits: 24 });
        let need = (usize::BITS - size.leading_zeros()).max(24);
        if need > 31 {
            return Err(Error::Limits);
        }
        if need != t.id_bits {
            t.cells.iter_mut().for_each(|c| *c = 0);
            t.id_bits = need;
            t.gen = 0;
        }
        t.gen += 1;
        if t.gen >> (32 - t.id_bits) != 0 {
            t.cells.iter_mut().for_each(|c| *c = 0);
            t.gen = 1;
        }
        if t.cells.len() < size {
            t.cells.resize(size, 0);
        }
        Ok(t)
    }

    fn give(self, pool: &'static std::thread::LocalKey<std::cell::RefCell<Option<Stamped>>>) {
        pool.with(|p| {
            let mut p = p.borrow_mut();
            if p.as_ref().is_none_or(|o| o.cells.len() <= self.cells.len()) {
                *p = Some(self);
            }
        });
    }

    #[inline]
    fn get(&self, i: usize) -> Option<u32> {
        let v = *self.cells.get(i)?;
        if v >> self.id_bits == self.gen { Some(v & ((1 << self.id_bits) - 1)) } else { None }
    }

    #[inline]
    fn set(&mut self, i: usize, x: u32) {
        debug_assert!(x >> self.id_bits == 0);
        if let Some(cell) = self.cells.get_mut(i) {
            *cell = (self.gen << self.id_bits) | x;
        }
    }
}

thread_local! {
    static SLOT_POOL: std::cell::RefCell<Option<Stamped>> = const { std::cell::RefCell::new(None) };
    static SYM_POOL: std::cell::RefCell<Option<Stamped>> = const { std::cell::RefCell::new(None) };
    static ITEM_POOL: std::cell::RefCell<Option<Stamped>> = const { std::cell::RefCell::new(None) };
}

/// 인식이 끝난 차트. 항목 번호는 삽입 순서입니다.
///
/// 불변식 및 공개 필드 계약:
/// - `g`·`n`·`items`는 읽기 전용 검사를 위해 공개되며, 내부 슬롯·역포인터 판(`slots`, `bp`)은 비공개입니다.
/// - `recognize` / `recognize_with`가 만든 필드를 사후 변조하면 차트 닫힘·인증 건전성이 깨질 수 있으나,
///   `slot`·`bps`·`extract_dag`·`certificate` 등 공개 함수는 변조된 좌표에서도 패닉하지 않습니다.
pub struct Chart<'g> {
    pub g: &'g Grammar,
    pub n: usize,
    pub items: Vec<Item>,
    slots: Option<Stamped>,
    /// 모든 항목의 역포인터 판: (역포인터, 같은 항목의 다음 자리)
    bp: Vec<(BackPtr, u32)>,
}

impl Drop for Chart<'_> {
    fn drop(&mut self) {
        if let Some(t) = self.slots.take() {
            t.give(&SLOT_POOL);
        }
    }
}

impl<'g> Chart<'g> {
    #[inline]
    fn code(&self, k: usize, ri: usize, dot: usize, org: usize) -> Option<usize> {
        let n1 = self.n.checked_add(1)?;
        let row = k.checked_mul(n1)?.checked_add(org)?;
        let base = row.checked_mul(self.g.dots)?;
        let off = *self.g.dot_off.get(ri)?;
        base.checked_add(off)?.checked_add(dot)
    }

    /// 항목 `id` 의 역포인터들(넣은 순서, 중복 없음). 범위 밖 `id`는 빈 반복자를 돌려줍니다.
    pub fn bps(&self, id: usize) -> impl Iterator<Item = BackPtr> + '_ {
        let mut at = self.items.get(id).map_or(NIL, |it| it.bp_head);
        std::iter::from_fn(move || {
            if at == NIL {
                return None;
            }
            let &(b, nx) = self.bp.get(at as usize)?;
            at = nx;
            Some(b)
        })
    }

    /// 항목 `(ri, dot, org)`가 위치 `k`에 있으면 그 번호.
    /// `k > n`, `org > k`, `ri >= rules.len()`, `dot > |rhs|` 등 유효하지 않은 좌표는 `None`을 돌려줍니다.
    pub fn slot(&self, k: usize, ri: usize, dot: usize, org: usize) -> Option<usize> {
        let r = self.g.rules.get(ri)?;
        if k > self.n || org > k || dot > r.rhs.len() {
            return None;
        }
        let code = self.code(k, ri, dot, org)?;
        let id = self.slots.as_ref()?.get(code)? as usize;
        if id < self.items.len() { Some(id) } else { None }
    }

    fn complete_at(&self, sym: usize, i: usize, j: usize) -> bool {
        if i > j || j > self.n || !self.g.is_nonterm(sym) {
            return false;
        }
        let Some(rlist) = self.g.by_lhs.get(sym) else { return false };
        rlist.iter().any(|&ri| {
            self.g.rules.get(ri).is_some_and(|r| self.slot(j, ri, r.rhs.len(), i).is_some())
        })
    }

    /// 시작 기호가 `[0, n)`을 덮었는가. 범위 밖이거나 단말인 기호는 `false`입니다.
    pub fn parsed(&self, start: usize) -> bool {
        self.complete_at(start, 0, self.n)
    }

    /// 파싱되지 않았을 때 C판이 돌려주는 값: `Elems`나 `Args`가 `[0, k)`를 덮는 가장 큰 `k`.
    pub fn best_prefix(&self) -> usize {
        // 변조된 `Chart.n`(또는 `limits.max_len`)에 비례해 훑으면 종료가 보장되지 않는다.
        // 정상 차트는 `n <= max_len`이고, 생성 시 `(max_len + 1)^2 * dots <= MAX_TABLE_CELLS`
        // (`dots >= 1`)라 `max_len < 2^13`이므로, 스캔 상한을 그 범위 안으로 자른다.
        // 상한을 넘는 변조 차트는 과잉 무효화 방향으로 0에 가깝게 떨어질 뿐 패닉·무한 점유는 없다.
        let cap = self.n.min(self.g.limits.max_len).min(1 << 13);
        for k in (0..=cap).rev() {
            if self.g.elems_sym.is_some_and(|s| self.complete_at(s, 0, k))
                || self.g.args_sym.is_some_and(|s| self.complete_at(s, 0, k))
            {
                return k;
            }
        }
        0
    }
}

struct Builder<'g> {
    chart: Chart<'g>,
    waits: Vec<Vec<Vec<usize>>>, // [k][sym] → 항목 번호(삽입 순서)
}

impl<'g> Builder<'g> {
    fn add(
        &mut self,
        k: usize,
        ri: usize,
        dot: usize,
        org: usize,
        bp: Option<BackPtr>,
        agenda: Option<&mut Vec<usize>>,
    ) -> usize {
        let code = self.chart.code(k, ri, dot, org).expect("유효한 차트 슬롯 좌표");
        let slots = self.chart.slots.as_mut().unwrap();
        let id = if let Some(v) = slots.get(code) {
            v as usize
        } else {
            let id = self.chart.items.len();
            slots.set(code, id as u32);
            self.chart.items.push(Item { k, ri, dot, org, bp_head: NIL, bp_tail: NIL });
            let rhs = &self.chart.g.rules[ri].rhs;
            if dot < rhs.len() && self.chart.g.is_nonterm(rhs[dot]) {
                self.waits[k][rhs[dot]].push(id);
            }
            if let Some(a) = agenda {
                a.push(id);
            }
            id
        };
        if let Some(b) = bp {
            // 항목마다 따로 할당하지 않고 차트 하나의 판에 이은 목록으로 둔다(넣은 순서 그대로).
            if !self.chart.bps(id).any(|x| x == b) {
                let at = self.chart.bp.len() as u32;
                self.chart.bp.push((b, NIL));
                let it = &mut self.chart.items[id];
                if it.bp_tail == NIL {
                    it.bp_head = at;
                } else {
                    self.chart.bp[it.bp_tail as usize].1 = at;
                }
                it.bp_tail = at;
            }
        }
        id
    }
}

/// 어절 격자: `lattice[m]`은 어절 `m`의 단말 품사(기호 번호) 후보 집합(중복 없는 목록)입니다.
pub fn recognize<'g>(g: &'g Grammar, lattice: &[Vec<usize>], start: usize) -> Result<Chart<'g>, Error> {
    recognize_with(g, lattice, start, true)
}

/// `prune` 이 거짓이면 요구 마스크로 예측을 줄이지 않습니다. 닫힘 인증서(`closed`)는 이 차트로 냅니다.
pub fn recognize_with<'g>(
    g: &'g Grammar,
    lattice: &[Vec<usize>],
    start: usize,
    prune: bool,
) -> Result<Chart<'g>, Error> {
    let n = lattice.len();
    if n > g.limits.max_len {
        return Err(Error::LatticeLen(n));
    }
    if start >= g.num_syms || !g.is_nonterm(start) {
        return Err(Error::StartSym);
    }
    if g.num_syms == 0 || g.num_syms > MAX_SYMS || g.by_lhs.len() != g.num_syms || g.dot_off.len() != g.rules.len() {
        return Err(Error::Mask);
    }
    // 공개 필드 사후 변조 방어: 형상만 맞고 내용이 어긋난 `by_lhs`·`rules`는 아래
    // `g.rules[ri]`·`pos[k] >> sym`·`waits[org][lhs]`에서 패닉하거나, 어긋난 `dot_off`와
    // 결합해 슬롯 코드가 겹쳐 항목이 중복·폭증할 수 있다. `Grammar::new`의 검증 중
    // 패닉·자원 경계에 닿는 항목을 진입부에서 다시 확인해 `Err`로 거부한다.
    // (인식 건전성 자체는 변조 시 보장되지 않는다는 계약은 그대로다.)
    let valid_mask: u64 = if g.num_syms == MAX_SYMS { u64::MAX } else { (1u64 << g.num_syms) - 1 };
    if (g.nonterm & !valid_mask) != 0 || (g.nullable & !valid_mask) != 0 || (g.nullable & !g.nonterm) != 0 {
        return Err(Error::Mask);
    }
    if g.elems_sym.is_some_and(|s| !g.is_nonterm(s))
        || g.args_sym.is_some_and(|s| !g.is_nonterm(s))
        || (g.elems_sym.is_some() && g.elems_sym == g.args_sym)
    {
        return Err(Error::SpecialSym);
    }
    if g.rules.is_empty() || g.rules.len() > g.limits.max_rules {
        return Err(Error::Rules);
    }
    let term_mask = valid_mask & !g.nonterm;
    let mut expected_dot_off = 0usize;
    for (ri, r) in g.rules.iter().enumerate() {
        if r.lhs >= g.num_syms || r.rhs.len() > g.limits.max_rhs {
            return Err(Error::RuleShape(ri));
        }
        if !g.is_nonterm(r.lhs) {
            return Err(Error::LhsTerm(ri));
        }
        if r.rhs.iter().any(|&s| s >= g.num_syms) {
            return Err(Error::RhsSym(ri));
        }
        if (r.req & !term_mask) != 0 {
            return Err(Error::RuleReq(ri));
        }
        if g.dot_off[ri] != expected_dot_off {
            return Err(Error::Mask);
        }
        expected_dot_off = expected_dot_off.checked_add(r.rhs.len() + 1).ok_or(Error::Limits)?;
    }
    if expected_dot_off != g.dots {
        return Err(Error::Mask);
    }
    let mut seen_rule = vec![false; g.rules.len()];
    for (lhs, rlist) in g.by_lhs.iter().enumerate() {
        for &ri in rlist {
            if ri >= g.rules.len() || g.rules[ri].lhs != lhs || seen_rule[ri] {
                return Err(Error::Mask);
            }
            seen_rule[ri] = true;
        }
    }
    if seen_rule.iter().any(|&seen| !seen) {
        return Err(Error::Mask);
    }
    let mut pos = vec![0u64; n + 1];
    for (k, cell) in lattice.iter().enumerate() {
        for &t in cell {
            if t >= g.num_syms || g.is_nonterm(t) {
                return Err(Error::TagId(k));
            }
            let bit = 1u64 << t;
            if (pos[k] & bit) != 0 {
                return Err(Error::TagId(k));
            }
            pos[k] |= bit;
        }
    }
    let mut suffix = vec![0u64; n + 1];
    for k in (0..n).rev() {
        suffix[k] = suffix[k + 1] | pos[k];
    }
    if !prune {
        suffix = vec![u64::MAX; n + 1];
    }
    let n1 = n.checked_add(1).ok_or(Error::Limits)?;
    let size = n1.checked_mul(n1).and_then(|s| s.checked_mul(g.dots)).ok_or(Error::Limits)?;
    let slots = Stamped::try_take(&SLOT_POOL, size)?;
    let mut b = Builder {
        chart: Chart { g, n, items: Vec::new(), slots: Some(slots), bp: Vec::new() },
        waits: vec![vec![Vec::new(); g.num_syms]; n + 1],
    };

    let mut next_pos_start = 0usize;
    for k in 0..=n {
        let mut agenda: Vec<usize> = Vec::new();
        if k == 0 {
            for &ri in &g.by_lhs[start] {
                if g.rules[ri].req & !suffix[0] != 0 {
                    continue;
                }
                b.add(0, ri, 0, 0, None, Some(&mut agenda));
            }
        } else {
            for (id, item) in b.chart.items.iter().enumerate().skip(next_pos_start) {
                if item.k == k {
                    agenda.push(id);
                }
            }
        }
        let mut predicted = 0u64;
        let mut completed = vec![0u64; k + 1];
        let end_before_scan = b.chart.items.len();
        let mut ai = 0;
        while ai < agenda.len() {
            let id = agenda[ai];
            ai += 1;
            let (ri, dot, org) = {
                let it = &b.chart.items[id];
                (it.ri, it.dot, it.org)
            };
            let rule = &g.rules[ri];
            if dot < rule.rhs.len() {
                let sym = rule.rhs[dot];
                if g.is_nonterm(sym) {
                    if (predicted >> sym) & 1 == 0 {
                        predicted |= 1u64 << sym;
                        for &rj in &g.by_lhs[sym] {
                            if g.rules[rj].req & !suffix[k] != 0 {
                                continue;
                            }
                            b.add(k, rj, 0, k, None, Some(&mut agenda));
                        }
                    }
                    if (g.nullable >> sym) & 1 == 1 || (completed[k] >> sym) & 1 == 1 {
                        b.add(k, ri, dot + 1, org, Some(BackPtr { m: k, sym, stem: None }), Some(&mut agenda));
                    }
                } else if k < n && (pos[k] >> sym) & 1 == 1 {
                    for (j, &t) in lattice[k].iter().enumerate() {
                        if t == sym {
                            b.add(k + 1, ri, dot + 1, org, Some(BackPtr { m: k, sym, stem: Some(j) }), None);
                        }
                    }
                }
            } else {
                let lhs = rule.lhs;
                if (completed[org] >> lhs) & 1 == 0 {
                    completed[org] |= 1u64 << lhs;
                    // C판처럼 지금 있는 대기 항목까지만 본다(도는 동안 붙은 것은 제외).
                    let cnt = b.waits[org][lhs].len();
                    for w in 0..cnt {
                        let wid = b.waits[org][lhs][w];
                        let (wri, wdot, worg) = {
                            let it = &b.chart.items[wid];
                            (it.ri, it.dot, it.org)
                        };
                        b.add(k, wri, wdot + 1, worg, Some(BackPtr { m: org, sym: lhs, stem: None }), Some(&mut agenda));
                    }
                }
            }
        }
        next_pos_start = end_before_scan;
    }
    Ok(b.chart)
}

/// 공유 포리스트의 자식 하나: 앞 항목 번호(없으면 `None`)와, 단말 `(어절, 후보)` 또는 기호 노드 번호.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Child {
    Term { m: usize, stem: usize },
    Sym(usize),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dag {
    /// 기호 노드마다 `(규칙, 항목 노드 번호 또는 빈 규칙이면 None)`.
    pub sym_nodes: Vec<Vec<(usize, Option<usize>)>>,
    /// 항목 노드마다 `(앞 항목 노드, 자식)`.
    pub item_nodes: Vec<Vec<(Option<usize>, Child)>>,
}

/// `py_parse_dag`와 같은 순서로 시작 기호에서 닿는 노드만 꺼냅니다.
/// 파싱되지 않았거나 유효하지 않은 시작 기호면 빈 `Dag`를 돌려줍니다.
pub fn extract_dag(c: &Chart, start: usize) -> Dag {
    if !c.parsed(start) {
        return Dag::default();
    }
    let g = c.g;
    let Some(n1) = c.n.checked_add(1) else { return Dag::default() };
    let Some(sym_cap) = g.num_syms.checked_mul(n1).and_then(|x| x.checked_mul(n1)) else {
        return Dag::default();
    };
    // (기호, i, j) → 기호 노드 번호, 차트 항목 번호 → 항목 노드 번호. 세대 표라 비우는 비용이 없다.
    let Ok(mut sym_map) = Stamped::try_take(&SYM_POOL, sym_cap) else { return Dag::default() };
    let Ok(mut item_map) = Stamped::try_take(&ITEM_POOL, c.items.len()) else {
        sym_map.give(&SYM_POOL);
        return Dag::default();
    };
    let skey = |sym: usize, i: usize, j: usize| (sym * n1 + i) * n1 + j;
    let mut sym_q: Vec<(usize, usize, usize)> = vec![(start, 0, c.n)];
    sym_map.set(skey(start, 0, c.n), 0);
    let mut item_q: Vec<usize> = Vec::new();
    let mut dag = Dag::default();
    let (mut si, mut ii) = (0, 0);
    let item_id = |slot: usize, item_map: &mut Stamped, item_q: &mut Vec<usize>| -> usize {
        match item_map.get(slot) {
            Some(v) => v as usize,
            None => {
                item_q.push(slot);
                let id = item_q.len() - 1;
                item_map.set(slot, id as u32);
                id
            }
        }
    };
    while si < sym_q.len() || ii < item_q.len() {
        while si < sym_q.len() {
            let (sym, i, j) = sym_q[si];
            si += 1;
            let mut rl = Vec::new();
            if let Some(rlist) = g.by_lhs.get(sym) {
                for &ri in rlist {
                    let Some(rule) = g.rules.get(ri) else { continue };
                    let rlen = rule.rhs.len();
                    let Some(slot) = c.slot(j, ri, rlen, i) else { continue };
                    let iid = if rlen > 0 { Some(item_id(slot, &mut item_map, &mut item_q)) } else { None };
                    rl.push((ri, iid));
                }
            }
            dag.sym_nodes.push(rl);
        }
        while ii < item_q.len() {
            let slot = item_q[ii];
            ii += 1;
            let Some(it) = c.items.get(slot) else {
                dag.item_nodes.push(Vec::new());
                continue;
            };
            let mut bl = Vec::new();
            for e in c.bps(slot) {
                if e.m > it.k || it.k > c.n {
                    continue;
                }
                let prev = if it.dot >= 2 {
                    let Some(ps) = c.slot(e.m, it.ri, it.dot - 1, it.org) else { continue };
                    Some(item_id(ps, &mut item_map, &mut item_q))
                } else {
                    None
                };
                let child = match e.stem {
                    Some(j) => Child::Term { m: e.m, stem: j },
                    None => {
                        if e.sym >= g.num_syms {
                            continue;
                        }
                        let key = skey(e.sym, e.m, it.k);
                        Child::Sym(match sym_map.get(key) {
                            Some(v) => v as usize,
                            None => {
                                sym_q.push((e.sym, e.m, it.k));
                                let id = sym_q.len() - 1;
                                sym_map.set(key, id as u32);
                                id
                            }
                        })
                    }
                };
                bl.push((prev, child));
            }
            dag.item_nodes.push(bl);
        }
    }
    sym_map.give(&SYM_POOL);
    item_map.give(&ITEM_POOL);
    dag
}

/// 인증서 항목의 근거(Lean `KLawC.EarleyCert.Just`와 같은 꼴). 번호는 인증서 안의 앞선 자리.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Just {
    Pred,
    Scan(usize),
    Comp(usize, usize),
}

/// 차트를 Lean 이 검사할 인증서로 바꿉니다. 항목마다 근거 하나를 고르고, 근거가 가리키는
/// 항목이 늘 앞에 오도록 늘어놓습니다. 근거를 찾지 못한 항목은 넣지 않습니다
/// (인식기가 맞다면 없어야 하며, 그 수를 함께 돌려줍니다).
pub fn certificate(c: &Chart) -> (Vec<(Item, Just)>, usize) {
    use std::collections::{HashMap, VecDeque};

    struct CompEdge {
        target: usize,
        prev: usize,
        gid: usize,
    }

    let g = c.g;
    let nitems = c.items.len();
    let mut pos: Vec<Option<usize>> = vec![None; nitems];
    let mut queued = vec![false; nitems];
    let mut ready: VecDeque<(usize, Just)> = VecDeque::with_capacity(nitems);
    let mut scan_waiters: Vec<Vec<usize>> = vec![Vec::new(); nitems];
    let mut prev_edge_waiters: Vec<Vec<usize>> = vec![Vec::new(); nitems];
    let mut comp_gid_map: HashMap<(usize, usize, usize), usize> = HashMap::new();
    let mut comp_edge_waiters: Vec<Vec<usize>> = Vec::new();
    let mut comp_edges: Vec<CompEdge> = Vec::new();

    for (id, it) in c.items.iter().enumerate() {
        let Some(r) = g.rules.get(it.ri) else { continue };
        if !g.is_nonterm(r.lhs) || it.k > c.n || it.org > it.k || it.dot > r.rhs.len() {
            continue;
        }
        if it.dot == 0 {
            if it.k == it.org {
                queued[id] = true;
                ready.push_back((id, Just::Pred));
            }
            continue;
        }
        let expect_sym = r.rhs[it.dot - 1];
        for e in c.bps(id) {
            let Some(p) = c.slot(e.m, it.ri, it.dot - 1, it.org) else { continue };
            let Some(ep) = c.items.get(p) else { continue };
            // 변조된 앞 항목의 `dot`(`usize::MAX` 등)·역포인터 `m` 에서도 `+1` 오버플로 패닉이 없어야 한다.
            if ep.k != e.m
                || ep.ri != it.ri
                || ep.dot.checked_add(1) != Some(it.dot)
                || ep.org != it.org
            {
                continue;
            }
            match e.stem {
                Some(_) => {
                    if e.m.checked_add(1) == Some(it.k) && !g.is_nonterm(expect_sym) {
                        scan_waiters[p].push(id);
                    }
                }
                None => {
                    if e.sym == expect_sym && g.is_nonterm(e.sym) && e.m <= it.k {
                        let gid = match comp_gid_map.get(&(e.sym, e.m, it.k)) {
                            Some(&gid) => gid,
                            None => {
                                let gid = comp_edge_waiters.len();
                                comp_gid_map.insert((e.sym, e.m, it.k), gid);
                                comp_edge_waiters.push(Vec::new());
                                gid
                            }
                        };
                        let eid = comp_edges.len();
                        comp_edges.push(CompEdge { target: id, prev: p, gid });
                        prev_edge_waiters[p].push(eid);
                        comp_edge_waiters[gid].push(eid);
                    }
                }
            }
        }
    }

    let mut item_comp_gid: Vec<Option<usize>> = vec![None; nitems];
    for (id, it) in c.items.iter().enumerate() {
        let Some(r) = g.rules.get(it.ri) else { continue };
        if g.is_nonterm(r.lhs) && it.k <= c.n && it.org <= it.k && it.dot == r.rhs.len() {
            item_comp_gid[id] = comp_gid_map.get(&(r.lhs, it.org, it.k)).copied();
        }
    }

    let mut comp_pos: Vec<Option<usize>> = vec![None; comp_edge_waiters.len()];
    let mut out: Vec<(Item, Just)> = Vec::with_capacity(nitems);

    while let Some((id, just)) = ready.pop_front() {
        let cur_pos = out.len();
        pos[id] = Some(cur_pos);
        out.push((c.items[id].clone(), just));

        for &target in &scan_waiters[id] {
            if !queued[target] {
                queued[target] = true;
                ready.push_back((target, Just::Scan(cur_pos)));
            }
        }
        for &eid in &prev_edge_waiters[id] {
            let edge = &comp_edges[eid];
            let Some(cc) = comp_pos[edge.gid] else { continue };
            if !queued[edge.target] {
                queued[edge.target] = true;
                ready.push_back((edge.target, Just::Comp(cur_pos, cc)));
            }
        }
        if let Some(gid) = item_comp_gid[id].filter(|&gid| comp_pos[gid].is_none()) {
            comp_pos[gid] = Some(cur_pos);
            for &eid in &comp_edge_waiters[gid] {
                let edge = &comp_edges[eid];
                let Some(pp) = pos[edge.prev] else { continue };
                if !queued[edge.target] {
                    queued[edge.target] = true;
                    ready.push_back((edge.target, Just::Comp(pp, cur_pos)));
                }
            }
        }
    }

    let missing = nitems - out.len();
    (out, missing)
}

/// Lean `okAt` + 위치 범위 불변식(`org <= k <= n`, `dot <= |rhs|`, 좌변 비단말)을 검사합니다.
pub fn check_certificate(g: &Grammar, lattice: &[Vec<usize>], cert: &[(Item, Just)]) -> Result<(), usize> {
    let n = lattice.len();
    for (idx, (it, j)) in cert.iter().enumerate() {
        let Some(r) = g.rules.get(it.ri) else { return Err(idx) };
        if !g.is_nonterm(r.lhs) || it.k > n || it.org > it.k || it.dot > r.rhs.len() {
            return Err(idx);
        }
        let ok = match *j {
            Just::Pred => it.dot == 0 && it.k == it.org,
            Just::Scan(p) => {
                p < idx && {
                    let ep = &cert[p].0;
                    ep.ri == it.ri
                        && ep.org == it.org
                        && ep.dot.checked_add(1) == Some(it.dot)
                        && ep.k.checked_add(1) == Some(it.k)
                        && r.rhs.get(ep.dot).is_some_and(|&s| {
                            !g.is_nonterm(s) && lattice.get(ep.k).is_some_and(|cell| cell.contains(&s))
                        })
                }
            }
            Just::Comp(p, cc) => {
                p < idx && cc < idx && {
                    let (ep, ec) = (&cert[p].0, &cert[cc].0);
                    ep.ri == it.ri
                        && ep.org == it.org
                        && ep.dot.checked_add(1) == Some(it.dot)
                        && ec.org == ep.k
                        && ec.k == it.k
                        && g.rules.get(ec.ri).is_some_and(|rc| {
                            g.is_nonterm(rc.lhs)
                                && ec.dot == rc.rhs.len()
                                && r.rhs.get(ep.dot) == Some(&rc.lhs)
                        })
                }
            }
        };
        if !ok {
            return Err(idx);
        }
    }
    Ok(())
}

/// 인증서에서 `root` 자리 항목이 기대는 항목만 남깁니다(순서와 근거 번호는 다시 매김).
/// `root`가 범위 밖이거나 도달 가능한 항목의 근거가 자기보다 앞(`p < idx`)이 아니면 빈 목록을 돌려줍니다.
pub fn prune_certificate(cert: &[(Item, Just)], root: usize) -> Vec<(Item, Just)> {
    if root >= cert.len() {
        return Vec::new();
    }
    let mut need = vec![false; root + 1];
    need[root] = true;
    for idx in (0..=root).rev() {
        if !need[idx] {
            continue;
        }
        match cert[idx].1 {
            Just::Pred => {}
            Just::Scan(p) => {
                if p >= idx {
                    return Vec::new();
                }
                need[p] = true;
            }
            Just::Comp(p, c) => {
                if p >= idx || c >= idx {
                    return Vec::new();
                }
                need[p] = true;
                need[c] = true;
            }
        }
    }
    let mut map = vec![usize::MAX; root + 1];
    let mut out = Vec::new();
    for idx in 0..=root {
        if need[idx] {
            map[idx] = out.len();
            let j = match cert[idx].1 {
                Just::Pred => Just::Pred,
                Just::Scan(p) => Just::Scan(map[p]),
                Just::Comp(p, c) => Just::Comp(map[p], map[c]),
            };
            out.push((cert[idx].0.clone(), j));
        }
    }
    out
}

/// 시작 기호의 완성 항목 `(n, ri, |rhs|, 0)` 이 인증서 몇째 자리에 있는지.
pub fn root_index(c: &Chart, cert: &[(Item, Just)], start: usize) -> Option<usize> {
    if !c.g.is_nonterm(start) {
        return None;
    }
    cert.iter().position(|(it, _)| {
        it.k == c.n
            && it.org == 0
            && c.g.rules.get(it.ri).is_some_and(|r| r.lhs == start && it.dot == r.rhs.len())
    })
}

/// 인증서를 Lean 식으로 씁니다(`KLawC.EarleyCert` 의 `Gram`, `Lat`, `List Entry`).
pub fn lean_cert(g: &Grammar, lattice: &[Vec<usize>], cert: &[(Item, Just)]) -> (String, String, String) {
    use std::fmt::Write;
    let mut gs = String::from("{ rules := [");
    for (i, r) in g.rules.iter().enumerate() {
        if i > 0 {
            gs.push_str(", ");
        }
        write!(gs, "⟨{}, {:?}⟩", r.lhs, r.rhs).unwrap();
    }
    gs.push_str("], nonterm := [");
    // 변조된 `num_syms`에 비례한 무한 할당을 막는다. 정상 문법은 `num_syms <= MAX_SYMS`라
    // 출력이 바뀌지 않고, 64를 넘는 기호는 마스크로 표현할 수 없어 항상 `false`다.
    for s in 0..g.num_syms.min(MAX_SYMS) {
        if s > 0 {
            gs.push_str(", ");
        }
        gs.push_str(if g.is_nonterm(s) { "true" } else { "false" });
    }
    gs.push_str("] }");
    let ls = format!("{:?}", lattice);
    let mut cs = String::from("[");
    for (i, (it, j)) in cert.iter().enumerate() {
        if i > 0 {
            cs.push_str(",\n  ");
        }
        let js = match j {
            Just::Pred => ".pred".to_string(),
            Just::Scan(p) => format!("(.scan {p})"),
            Just::Comp(p, c) => format!("(.comp {p} {c})"),
        };
        write!(cs, "⟨⟨{}, {}, {}, {}⟩, {}⟩", it.k, it.ri, it.dot, it.org, js).unwrap();
    }
    cs.push(']');
    (gs, ls, cs)
}

/// Lean `closed` 를 그대로 옮긴 검사(시험용). 실패하면 걸린 이유를 돌려줍니다.
pub fn check_closed(g: &Grammar, lattice: &[Vec<usize>], start: usize, items: &[Item]) -> Result<(), String> {
    check_closed_with(g, lattice, start, items, false)
}

/// `prune` 이면 Lean `closedT` 처럼, 남은 입력에 요구 품사가 없는 규칙의 예측은 요구하지 않는다.
pub fn check_closed_with(
    g: &Grammar,
    lattice: &[Vec<usize>],
    start: usize,
    items: &[Item],
    prune: bool,
) -> Result<(), String> {
    if start >= g.num_syms || !g.is_nonterm(start) {
        return Err("범위 밖이거나 단말인 시작 기호".into());
    }
    // 변조된 `Grammar.num_syms` 가 64 를 넘으면 흉내 비트 `1u64 << t` 가 시프트 오버플로로 패닉한다.
    if g.num_syms == 0 || g.num_syms > MAX_SYMS {
        return Err(format!("유효하지 않은 기호 수: {}", g.num_syms));
    }
    let n = lattice.len();
    let mut suffix = vec![0u64; n + 1];
    for k in (0..n).rev() {
        let mut cell_mask = 0u64;
        for &t in &lattice[k] {
            if t >= g.num_syms || g.is_nonterm(t) {
                return Err(format!("유효하지 않은 품사 번호: 어절 {k}"));
            }
            let bit = 1u64 << t;
            if (cell_mask & bit) != 0 {
                return Err(format!("중복 품사 번호: 어절 {k}"));
            }
            cell_mask |= bit;
        }
        suffix[k] = suffix[k + 1] | cell_mask;
    }
    if g.rules.iter().any(|r| !g.is_nonterm(r.lhs)) {
        return Err("좌변이 단말인 규칙".into());
    }
    let need = |k: usize, rj: usize| !prune || g.rules[rj].req & !suffix.get(k).copied().unwrap_or(0) == 0;
    // 1차 패스: 모든 항목의 규칙·위치·점 범위를 먼저 검증하고 `(위치, 대기 비단말)` 색인(`wait_nt`)을 만든다.
    // 완성 항목마다 해당 위치의 전체 항목을 재스캔하지 않고 대기 비단말이 일치하는 항목만 선형 조회한다.
    use std::collections::{HashMap, HashSet};
    let mut wait_nt: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    let mut set: HashSet<(usize, usize, usize, usize)> = HashSet::with_capacity(items.len());
    for (x, it) in items.iter().enumerate() {
        let Some(r) = g.rules.get(it.ri) else {
            return Err(format!("범위 밖 규칙 번호: 항목 {x}"));
        };
        if it.k > n || it.org > it.k {
            return Err(format!("범위 밖 위치: 항목 {x}"));
        }
        if it.dot > r.rhs.len() {
            return Err(format!("범위 밖 점 위치: 항목 {x}"));
        }
        if r.rhs.get(it.dot).is_some_and(|&s| g.is_nonterm(s)) {
            wait_nt.entry((it.k, r.rhs[it.dot])).or_default().push(x);
        }
        set.insert((it.k, it.ri, it.dot, it.org));
    }
    let has = |k, ri, dot, org| set.contains(&(k, ri, dot, org));
    for (ri, r) in g.rules.iter().enumerate() {
        if r.lhs == start && need(0, ri) && !has(0, ri, 0, 0) {
            return Err(format!("시작 예측 없음: 규칙 {ri}"));
        }
    }
    let mut seen_comp: HashSet<(usize, usize, usize)> = HashSet::new();
    // 예측 의무는 `(위치, 대기 비단말)` 이 같으면 중복 검사하므로 한 번만 본다.
    let mut seen_pred: HashSet<(usize, usize)> = HashSet::new();
    for (x, it) in items.iter().enumerate() {
        let r = &g.rules[it.ri];
        match r.rhs.get(it.dot) {
            Some(&s) if g.is_nonterm(s) => {
                if seen_pred.insert((it.k, s)) {
                    if let Some(rlist) = g.by_lhs.get(s) {
                        for &rj in rlist {
                            if rj < g.rules.len() && need(it.k, rj) && !has(it.k, rj, 0, it.k) {
                                return Err(format!("예측 빠짐: 항목 {x}"));
                            }
                        }
                    }
                }
            }
            Some(&s) => {
                if lattice.get(it.k).is_some_and(|c| c.contains(&s)) && !has(it.k + 1, it.ri, it.dot + 1, it.org) {
                    return Err(format!("읽기 빠짐: 항목 {x}"));
                }
            }
            None => {
                if seen_comp.insert((r.lhs, it.org, it.k)) {
                    for &pi in wait_nt.get(&(it.org, r.lhs)).map_or(&[][..], Vec::as_slice) {
                        let p = &items[pi];
                        if !has(it.k, p.ri, p.dot + 1, p.org) {
                            return Err(format!("완성 빠짐: 항목 {x}"));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Lean `closedT` 에 넣을 색인(`T`, `byLhs`, `W`)을 Lean 식으로 씁니다.
///
/// 표 행은 항목이 실제로 있는 최대 위치(`k`)까지만 만듭니다(뒤쪽 빈 행은 어차피 잘리므로 결과가 같습니다).
/// 범위 밖 항목(`k > n`, `ri >= rules.len()`, `dot > |rhs|`, `org > k`, 범위 밖 우변 기호)은 조용히 버리지 않고
/// `Err`로 알리며, `Vec` 머리글리를 포함한 바이트 추정치가 [`MAX_LEAN_TABLE_BYTES`]를 넘으면 할당 전에 `Err`로 거부합니다.
pub fn lean_closed_tables(
    g: &Grammar,
    items: &[Item],
    n: usize,
) -> Result<(String, String, String), String> {
    let nr = g.rules.len();
    let nsym = g.num_syms;
    if nr == 0 || nsym == 0 || nsym > MAX_SYMS {
        return Err(format!("유효하지 않은 문법: 규칙 {nr}개, 기호 {nsym}개"));
    }
    let mut max_k: Option<usize> = None;
    for (idx, it) in items.iter().enumerate() {
        let Some(r) = g.rules.get(it.ri) else {
            return Err(format!("범위 밖 규칙 번호: 항목 {idx}"));
        };
        if it.k > n || it.org > it.k || it.dot > r.rhs.len() {
            return Err(format!("범위 밖 항목 좌표: 항목 {idx}"));
        }
        if r.rhs.get(it.dot).is_some_and(|&s| s >= nsym) {
            return Err(format!("범위 밖 우변 기호: 항목 {idx}"));
        }
        max_k = Some(max_k.map_or(it.k, |m| m.max(it.k)));
    }
    let rows = match max_k {
        None => 0,
        Some(k) => k.checked_add(1).ok_or_else(|| "Lean 표 행 수 넘침".to_string())?,
    };
    // `Vec` 머리글리 기준 바이트 추정: 바깥 두 표의 행 머리글리 + 행마다 nr+nsym 칸 머리글리 + 항목 저장(양쪽 합 보수치).
    let vec_hdr = std::mem::size_of::<Vec<()>>();
    let row_bytes = vec_hdr
        .checked_mul(2)
        .and_then(|h| nr.checked_add(nsym)?.checked_mul(vec_hdr)?.checked_add(h))
        .ok_or_else(|| "Lean 표 크기 계산 넘침".to_string())?;
    let table_bytes = rows.checked_mul(row_bytes).ok_or_else(|| "Lean 표 크기 계산 넘침".to_string())?;
    let entry_bytes = items
        .len()
        .checked_mul(vec_hdr.saturating_mul(2))
        .ok_or_else(|| "Lean 표 크기 계산 넘침".to_string())?;
    let total_bytes = table_bytes
        .checked_add(entry_bytes)
        .ok_or_else(|| "Lean 표 크기 계산 넘침".to_string())?;
    if total_bytes > MAX_LEAN_TABLE_BYTES {
        return Err(format!(
            "Lean 표 상한 초과: 행 {rows}개, 칸 {}개, 추정 {total_bytes} bytes > {} bytes",
            rows.saturating_mul(nr.saturating_add(nsym)),
            MAX_LEAN_TABLE_BYTES
        ));
    }
    if rows == 0 {
        return Ok(("[]".to_string(), format!("{:?}", g.by_lhs), "[]".to_string()));
    }
    let mut t = vec![vec![Vec::<(usize, usize)>::new(); nr]; rows];
    let mut w = vec![vec![Vec::<(usize, usize, usize)>::new(); nsym]; rows];
    for it in items {
        let r = &g.rules[it.ri];
        t[it.k][it.ri].push((it.dot, it.org));
        if let Some(&s) = r.rhs.get(it.dot) {
            w[it.k][s].push((it.ri, it.dot, it.org));
        }
    }
    // 뒤쪽 빈 칸은 잘라 식을 줄인다(getD 가 [] 를 돌려주므로 뜻은 같다).
    fn trim<T: Clone>(v: &mut Vec<Vec<T>>) {
        while v.last().is_some_and(|x| x.is_empty()) {
            v.pop();
        }
    }
    let mut ts = String::from("[");
    for (k, row) in t.iter_mut().enumerate() {
        trim(row);
        if k > 0 {
            ts.push_str(",\n ");
        }
        ts.push_str(&format!("{:?}", row));
    }
    ts.push(']');
    let mut ws = String::from("[");
    for (k, row) in w.iter_mut().enumerate() {
        trim(row);
        if k > 0 {
            ws.push_str(",\n ");
        }
        ws.push_str(&format!("{:?}", row));
    }
    ws.push(']');
    Ok((ts, format!("{:?}", g.by_lhs), ws))
}

/// 파이썬 `_SYM_REQ` 와 같은 고정점: 기호를 어떻게 펼쳐도 반드시 나오는 단말 품사 마스크.
pub fn sym_req(g: &Grammar) -> Vec<u64> {
    compute_sym_req(g.num_syms, g.nonterm, g.nullable, &g.rules, &g.by_lhs, false)
}

fn bits(m: u64) -> Vec<usize> {
    (0..64).filter(|&i| (m >> i) & 1 == 1).collect()
}

/// Lean `reqOk` 에 넣을 `symReq`, `ruleReq` 를 Lean 식으로.
pub fn lean_req(g: &Grammar) -> (String, String) {
    let sr: Vec<Vec<usize>> =
        compute_sym_req(g.num_syms, g.nonterm, g.nullable, &g.rules, &g.by_lhs, true)
            .into_iter()
            .map(bits)
            .collect();
    let rr: Vec<Vec<usize>> = g.rules.iter().map(|r| bits(r.req)).collect();
    (format!("{:?}", sr), format!("{:?}", rr))
}

/// 공유 포리스트가 나타내는 파스 트리(유도) 수.
///
/// 1단계에서 유한 유도 트리가 1개 이상 존재하는 생산적(productive) 노드만 바텀업 작업 큐로 추려
/// 죽은 가지(`0` 곱) 뒤 순환이 메모를 `u128::MAX`로 오염시키는 문제를 원천 차단하고,
/// 2단계에서 명시적 힙 스택 기반 3색 DFS로 깊은 사슬 DAG의 호출 스택 오버플로 없이 계수합니다.
/// 생산적 순환이나 넘침이 있으면 `u128::MAX`로 포화시킵니다.
pub fn count_trees(d: &Dag) -> u128 {
    let ns = d.sym_nodes.len();
    let ni = d.item_nodes.len();
    if ns == 0 {
        return 0;
    }
    let nv = match ns.checked_add(ni) {
        Some(v) => v,
        None => return u128::MAX,
    };

    // 1단계: 유한 파스 트리가 존재하는 생산적 노드(`count >= 1`) 판별 (비재귀 O(V + E))
    let mut prod = vec![false; nv];
    let mut q: Vec<usize> = Vec::new();
    let mut watchers: Vec<Vec<usize>> = vec![Vec::new(); nv];
    let mut alt_owner: Vec<usize> = Vec::new();
    let mut alt_rem: Vec<u8> = Vec::new();

    for (s, alts) in d.sym_nodes.iter().enumerate() {
        for &(_, iid) in alts {
            match iid {
                None => {
                    if !prod[s] {
                        prod[s] = true;
                        q.push(s);
                    }
                }
                Some(i) if i < ni => {
                    let aid = alt_owner.len();
                    alt_owner.push(s);
                    alt_rem.push(1);
                    watchers[ns + i].push(aid);
                }
                Some(_) => {}
            }
        }
    }
    for (i, alts) in d.item_nodes.iter().enumerate() {
        let owner = ns + i;
        for &(p, ch) in alts {
            if p.is_some_and(|pi| pi >= ni) {
                continue;
            }
            if let Child::Sym(cs) = ch {
                if cs >= ns {
                    continue;
                }
            }
            let mut rem = 0u8;
            if p.is_some() {
                rem += 1;
            }
            if matches!(ch, Child::Sym(_)) {
                rem += 1;
            }
            if rem == 0 {
                if !prod[owner] {
                    prod[owner] = true;
                    q.push(owner);
                }
            } else {
                let aid = alt_owner.len();
                alt_owner.push(owner);
                alt_rem.push(rem);
                if let Some(pi) = p {
                    watchers[ns + pi].push(aid);
                }
                if let Child::Sym(cs) = ch {
                    watchers[cs].push(aid);
                }
            }
        }
    }

    let mut qi = 0usize;
    while qi < q.len() {
        let u = q[qi];
        qi += 1;
        for &aid in &watchers[u] {
            if alt_rem[aid] > 0 {
                alt_rem[aid] -= 1;
                if alt_rem[aid] == 0 {
                    let ow = alt_owner[aid];
                    if !prod[ow] {
                        prod[ow] = true;
                        q.push(ow);
                    }
                }
            }
        }
    }
    drop(watchers);
    drop(alt_owner);
    drop(alt_rem);
    drop(q);

    if !prod[0] {
        return 0;
    }

    // 2단계: 생산적 부분그래프 위에서 명시적 스택 3색 DFS + 포화 DP (0=Unseen, 1=Active, 2=Done)
    let mut state = vec![0u8; nv];
    let mut val = vec![0u128; nv];
    struct Frame {
        u: usize,
        alt_idx: usize,
        step: u8,
    }
    let mut stack = vec![Frame { u: 0, alt_idx: 0, step: 0 }];
    state[0] = 1;

    while let Some(top) = stack.last_mut() {
        let u = top.u;
        if u < ns {
            let alts = &d.sym_nodes[u];
            let mut pushed = false;
            while top.alt_idx < alts.len() {
                let (_, iid) = alts[top.alt_idx];
                top.alt_idx += 1;
                if let Some(i) = iid {
                    if i < ni && prod[ns + i] {
                        let v = ns + i;
                        if state[v] == 0 {
                            state[v] = 1;
                            stack.push(Frame { u: v, alt_idx: 0, step: 0 });
                            pushed = true;
                            break;
                        }
                    }
                }
            }
            if pushed {
                continue;
            }
            let mut t = 0u128;
            for &(_, iid) in alts {
                let c = match iid {
                    None => 1,
                    Some(i) if i < ni && prod[ns + i] => {
                        let v = ns + i;
                        if state[v] == 1 { u128::MAX } else { val[v] }
                    }
                    Some(_) => 0,
                };
                t = t.saturating_add(c);
            }
            val[u] = t;
            state[u] = 2;
            stack.pop();
        } else {
            let i = u - ns;
            let alts = &d.item_nodes[i];
            let mut pushed = false;
            while top.alt_idx < alts.len() {
                let (p, ch) = alts[top.alt_idx];
                let p_ok = match p {
                    None => true,
                    Some(pi) => pi < ni && prod[ns + pi],
                };
                let c_ok = match ch {
                    Child::Term { .. } => true,
                    Child::Sym(cs) => cs < ns && prod[cs],
                };
                if !p_ok || !c_ok {
                    top.alt_idx += 1;
                    top.step = 0;
                    continue;
                }
                if top.step == 0 {
                    top.step = 1;
                    if let Some(pi) = p {
                        let v = ns + pi;
                        if state[v] == 0 {
                            state[v] = 1;
                            stack.push(Frame { u: v, alt_idx: 0, step: 0 });
                            pushed = true;
                            break;
                        }
                    }
                }
                if top.step == 1 {
                    top.alt_idx += 1;
                    top.step = 0;
                    if let Child::Sym(cs) = ch {
                        if state[cs] == 0 {
                            state[cs] = 1;
                            stack.push(Frame { u: cs, alt_idx: 0, step: 0 });
                            pushed = true;
                            break;
                        }
                    }
                }
            }
            if pushed {
                continue;
            }
            let mut t = 0u128;
            for &(p, ch) in alts {
                let a = match p {
                    None => 1,
                    Some(pi) if pi < ni && prod[ns + pi] => {
                        let v = ns + pi;
                        if state[v] == 1 { u128::MAX } else { val[v] }
                    }
                    Some(_) => 0,
                };
                let b = match ch {
                    Child::Term { .. } => 1,
                    Child::Sym(cs) if cs < ns && prod[cs] => {
                        if state[cs] == 1 { u128::MAX } else { val[cs] }
                    }
                    Child::Sym(_) => 0,
                };
                let prod_ab = if a == 0 || b == 0 {
                    0
                } else if a == u128::MAX || b == u128::MAX {
                    u128::MAX
                } else {
                    a.saturating_mul(b)
                };
                t = t.saturating_add(prod_ab);
            }
            val[u] = t;
            state[u] = 2;
            stack.pop();
        }
    }

    val[0]
}
