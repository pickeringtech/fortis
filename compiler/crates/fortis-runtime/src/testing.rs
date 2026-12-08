//! Version 1 of reference/testing-protocol.md. Shared by the VM and native runner.
#![forbid(unsafe_code)]
pub use fortis_diag::Json;

pub const VERSION: i64 = 1;

/// The execution budget of a test case (LR 14.3, X-870): one step for each call of a function, method, closure or
/// cleanup written in the program, and for each pass of a loop written in it (each test of a `while` condition, each
/// iteration of `for` and `loop`). Standard-library code takes none. The same unit and limit on every runner.
pub const CASE_STEPS: u64 = 5_000_000;

/// The steps this process's test cases took, and the whole run's allowance (X-870, X-874). `FORTIS_TEST_STEPS`:
/// `count` reports the total on standard error (`fortis-test-steps: N`); a number is the most steps the whole run may
/// take, shared by its cases, bounds the regions' ceilings as tightly, and reports too. `FORTIS_TEST_ALLOWANCE`, which
/// a mutation run sets for each mutant, is the most steps the whole run may take and nothing else. The regions the
/// budget does not count (one implicit call, an ended case's cleanups) have a ceiling of their own: the case limit,
/// or a numeric `FORTIS_TEST_STEPS` when less, or `FORTIS_TEST_CEILING` when less, which a mutation run sets for each
/// mutant from the largest region the unchanged run took (X-879); a counting run reports that region
/// (`fortis-test-region: R`).
pub mod steps {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::OnceLock;
    static LEFT: AtomicU64 = AtomicU64::new(u64::MAX);
    static BOUND: AtomicU64 = AtomicU64::new(u64::MAX);
    static USED: AtomicU64 = AtomicU64::new(0);
    static CAP: AtomicU64 = AtomicU64::new(u64::MAX);
    static REGION: AtomicU64 = AtomicU64::new(0);
    static MODE: OnceLock<bool> = OnceLock::new();

    /// From `FORTIS_TEST_STEPS` and `FORTIS_TEST_ALLOWANCE`: (the run's allowance, the regions' bound, whether the
    /// run reports its steps); `u64::MAX` where there is none. A number is ASCII digits only, as the interpreter reads
    /// it: `+300`, `-1`, ` 30` or non-ASCII digits are no number (X-870).
    pub fn read(steps: Option<&str>, allowance: Option<&str>) -> (u64, u64, bool) {
        let number = |v: Option<&str>| v.and_then(number);
        let bound = number(steps).unwrap_or(u64::MAX);
        (number(allowance).unwrap_or(bound), bound, steps.is_some_and(|v| !v.is_empty()))
    }

    /// A step count from the environment: one or more ASCII digits; a value too large for 64 bits is the largest.
    pub fn number(v: &str) -> Option<u64> {
        (!v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())).then(|| v.parse::<u64>().unwrap_or(u64::MAX))
    }

    fn reporting() -> bool {
        *MODE.get_or_init(|| {
            let var = |name| std::env::var(name).ok();
            let (left, bound, reporting) = read(var("FORTIS_TEST_STEPS").as_deref(), var("FORTIS_TEST_ALLOWANCE").as_deref());
            LEFT.store(left, Ordering::SeqCst);
            BOUND.store(bound, Ordering::SeqCst);
            CAP.store(var("FORTIS_TEST_CEILING").as_deref().and_then(number).unwrap_or(u64::MAX), Ordering::SeqCst);
            reporting
        })
    }

    /// The ceiling of a region the case's budget does not count (X-873): the steps inside one implicit `equals` or
    /// `compare`, and the cleanups an ended case runs. The case limit, or a numeric `FORTIS_TEST_STEPS` when that is
    /// less, so a small one bounds them as tightly as it bounds a case; a mutant's `FORTIS_TEST_ALLOWANCE` leaves
    /// them alone (X-874), and its `FORTIS_TEST_CEILING` bounds them (X-879).
    pub fn ceiling() -> u64 {
        reporting();
        super::CASE_STEPS.min(BOUND.load(Ordering::SeqCst)).min(CAP.load(Ordering::SeqCst))
    }

    /// One region the budget does not count ended, having taken `used` steps: an outermost implicit call, or the
    /// cleanups of an ended case. The largest is reported (X-879).
    pub fn region(used: u64) {
        REGION.fetch_max(used, Ordering::SeqCst);
    }

    /// The budget of the next case: the case limit, or what is left of the run's allowance when that is less.
    pub fn budget() -> u64 {
        reporting();
        super::CASE_STEPS.min(LEFT.load(Ordering::SeqCst))
    }

    /// A case given `budget` steps ended with `remaining` unspent.
    pub fn spend(budget: u64, remaining: u64) {
        let n = budget.saturating_sub(remaining);
        USED.fetch_add(n, Ordering::SeqCst);
        let left = LEFT.load(Ordering::SeqCst);
        if left != u64::MAX {
            LEFT.store(left.saturating_sub(n), Ordering::SeqCst);
        }
    }

    /// At the end of a run: the total, on standard error, when `FORTIS_TEST_STEPS` asks for it.
    pub fn report() {
        if reporting() {
            eprintln!("fortis-test-steps: {}", USED.load(Ordering::SeqCst));
            eprintln!("fortis-test-region: {}", REGION.load(Ordering::SeqCst));
        }
    }
}
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
    pub fn between(&mut self, lo: i128, hi: i128) -> i128 {
        lo + self.next() as i128 % (hi - lo + 1)
    }
}
pub fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf29ce484222325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    })
}
pub fn case_seed(seed: u64, index: usize) -> u64 {
    fnv(&format!("{seed}/{index}"))
}
pub fn kind(d: &Json) -> &str {
    d.get("kind").and_then(Json::as_str).unwrap_or("")
}
pub fn field<'a>(d: &'a Json, key: &str) -> &'a Json {
    d.get(key).expect("checked domain")
}
fn items<'a>(d: &'a Json, key: &str) -> &'a [Json] {
    field(d, key).as_arr().expect("checked domain")
}
fn pair(p: &Json) -> (&str, &Json) {
    let a = p.as_arr().expect("checked domain");
    (a[0].as_str().unwrap(), &a[1])
}
fn bound(d: &Json, key: &str) -> i128 {
    match field(d, key) {
        Json::Int(i) => *i as i128,
        Json::Str(s) => s.parse().expect("checked domain bound"),
        _ => unreachable!(),
    }
}
pub fn integer(v: &Json) -> Option<i128> {
    match v {
        Json::Int(i) => Some(*i as i128),
        Json::Str(s) => {
            let n: i128 = s.parse().ok()?;
            (n.to_string() == *s && i64::try_from(n).is_err()).then_some(n)
        }
        _ => None,
    }
}
pub fn wire_int(n: i128) -> Json {
    i64::try_from(n)
        .map(Json::Int)
        .unwrap_or_else(|_| Json::str(n.to_string()))
}
pub fn inhabited(d: &Json) -> bool {
    match kind(d) {
        "empty" => false,
        "record" | "class" => items(d, "fields").iter().all(|p| inhabited(pair(p).1)),
        "tuple" => items(d, "items").iter().all(inhabited),
        "enum" => items(d, "variants").iter().any(|p| inhabited(pair(p).1)),
        "newtype" => inhabited(field(d, "value")),
        "list" | "set" => bound(d, "lo") == 0 || inhabited(field(d, "item")),
        _ => true,
    }
}
fn unique(values: Vec<Json>) -> Vec<Json> {
    let mut out = vec![];
    for v in values {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}
pub const MAX_SIZE: usize = 8192;
pub fn minimum_size(d: &Json) -> usize {
    let sum = |ts: Vec<&Json>| {
        1usize.saturating_add(
            ts.iter()
                .fold(0usize, |a, t| a.saturating_add(minimum_size(t))),
        )
    };
    match kind(d) {
        "empty" => MAX_SIZE + 1,
        "string" | "bytes" => 1 + bound(d, "lo") as usize,
        "list" | "set" => 1usize.saturating_add(
            (bound(d, "lo") as usize).saturating_mul(minimum_size(field(d, "item"))),
        ),
        "tuple" => sum(items(d, "items").iter().collect()),
        "record" | "class" => sum(items(d, "fields").iter().map(|p| pair(p).1).collect()),
        "enum" => {
            1 + items(d, "variants")
                .iter()
                .map(|p| minimum_size(pair(p).1))
                .min()
                .unwrap_or(MAX_SIZE + 1)
        }
        "newtype" => minimum_size(field(d, "value")),
        _ => 1,
    }
}
pub fn value_size(d: &Json, v: &Json) -> usize {
    match kind(d) {
        "string" => 1 + v.as_str().unwrap().chars().count(),
        "bytes" => 1 + field(v, "bytes").as_str().unwrap().len() / 2,
        "list" | "set" => {
            1 + v
                .as_arr()
                .unwrap()
                .iter()
                .map(|v| value_size(field(d, "item"), v))
                .sum::<usize>()
        }
        "map" => {
            1 + v
                .as_arr()
                .unwrap()
                .iter()
                .map(|p| {
                    let a = p.as_arr().unwrap();
                    value_size(field(d, "key"), &a[0]) + value_size(field(d, "value"), &a[1])
                })
                .sum::<usize>()
        }
        "tuple" => {
            1 + items(d, "items")
                .iter()
                .zip(field(v, "tuple").as_arr().unwrap())
                .map(|(d, v)| value_size(d, v))
                .sum::<usize>()
        }
        "record" | "class" => {
            1 + items(d, "fields")
                .iter()
                .map(|p| {
                    let (n, t) = pair(p);
                    value_size(t, field(v, n))
                })
                .sum::<usize>()
        }
        "optional" => {
            if *v == Json::Null {
                1
            } else {
                1 + value_size(field(d, "item"), v)
            }
        }
        "newtype" => value_size(field(d, "value"), v),
        "enum" => {
            1 + value_size(
                items(d, "variants")
                    .iter()
                    .map(pair)
                    .find(|(n, _)| Some(*n) == field(v, "variant").as_str())
                    .unwrap()
                    .1,
                field(v, "fields"),
            )
        }
        _ => 1,
    }
}
fn many(domains: Vec<&Json>, rng: &mut Rng, mut allowance: usize) -> Result<Vec<Json>, String> {
    let mut required: usize = domains.iter().map(|t| minimum_size(t)).sum();
    let mut out = vec![];
    for t in domains {
        required -= minimum_size(t);
        let v = generate_bounded(t, rng, allowance - required)?;
        allowance -= value_size(t, &v);
        out.push(v);
    }
    Ok(out)
}
pub fn generate(d: &Json, rng: &mut Rng) -> Result<Json, String> {
    generate_bounded(d, rng, MAX_SIZE)
}
pub fn generate_bounded(d: &Json, rng: &mut Rng, budget: usize) -> Result<Json, String> {
    if !inhabited(d) || minimum_size(d) > budget {
        return Err("E-TST-001: no inhabitant within the generation size bound".into());
    }
    Ok(match kind(d) {
        "int" => {
            let (lo, hi) = (bound(d, "lo"), bound(d, "hi"));
            let (a, b) = (lo.max(-1000), hi.min(1000));
            wire_int(if a <= b {
                rng.between(a, b)
            } else {
                rng.between(lo, hi)
            })
        }
        "bool" => Json::Bool(rng.between(0, 1) == 1),
        "unit" => Json::Null,
        "float" => Json::obj([("float", Json::str(rng.between(-1000, 1000).to_string()))]),
        "optional" => {
            if !inhabited(field(d, "item"))
                || minimum_size(field(d, "item")) >= budget
                || rng.between(0, 4) == 0
            {
                Json::Null
            } else {
                generate_bounded(field(d, "item"), rng, budget - 1)?
            }
        }
        k @ ("string" | "bytes" | "list" | "set") => {
            let cost = if matches!(k, "list" | "set") {
                minimum_size(field(d, "item"))
            } else {
                1
            };
            let n = rng.between(
                bound(d, "lo"),
                bound(d, "hi")
                    .min(bound(d, "lo") + 8)
                    .min(((budget - 1) / cost) as i128),
            ) as usize;
            match k {
                "string" => Json::str(
                    (0..n)
                        .map(|_| b"abcxyz "[rng.between(0, 6) as usize] as char)
                        .collect::<String>(),
                ),
                "bytes" => Json::obj([(
                    "bytes",
                    Json::str(
                        (0..n)
                            .map(|_| format!("{:02x}", rng.between(0, 255)))
                            .collect::<String>(),
                    ),
                )]),
                _ => {
                    let xs = many(vec![field(d, "item"); n], rng, budget - 1)?;
                    Json::Arr(if k == "set" { unique(xs) } else { xs })
                }
            }
        }
        "map" => {
            let mut out = vec![];
            let cost = minimum_size(field(d, "key")) + minimum_size(field(d, "value"));
            let n = rng.between(0, 8.min(((budget - 1) / cost) as i128)) as usize;
            let vs = many(
                (0..n)
                    .flat_map(|_| [field(d, "key"), field(d, "value")])
                    .collect(),
                rng,
                budget - 1,
            )?;
            for p in vs.chunks(2) {
                if !out
                    .iter()
                    .any(|old: &Json| old.as_arr().unwrap()[0] == p[0])
                {
                    out.push(Json::Arr(p.to_vec()));
                }
            }
            Json::Arr(out)
        }
        "tuple" => Json::obj([(
            "tuple",
            Json::Arr(many(items(d, "items").iter().collect(), rng, budget - 1)?),
        )]),
        "record" | "class" => Json::obj(items(d, "fields").iter().map(|p| pair(p).0).zip(many(
            items(d, "fields").iter().map(|p| pair(p).1).collect(),
            rng,
            budget - 1,
        )?)),
        "newtype" => generate_bounded(field(d, "value"), rng, budget)?,
        "enum" => {
            let vs: Vec<_> = items(d, "variants")
                .iter()
                .map(pair)
                .filter(|(_, t)| inhabited(t) && minimum_size(t) < budget)
                .collect();
            let (n, t) = vs[rng.between(0, vs.len() as i128 - 1) as usize];
            Json::obj([
                ("variant", Json::str(n)),
                ("fields", generate_bounded(t, rng, budget - 1)?),
            ])
        }
        k => return Err(format!("E-TST-001: unsupported domain {k}")),
    })
}
fn exact(v: &Json, keys: &[&str]) -> bool {
    matches!(v, Json::Obj(m) if m.len() == keys.len() && keys.iter().all(|k| m.contains_key(*k)))
}
pub fn valid(d: &Json, v: &Json) -> bool {
    match kind(d) {
        "int" => integer(v).map_or(false, |n| bound(d, "lo") <= n && n <= bound(d, "hi")),
        "bool" => matches!(v, Json::Bool(_)),
        "unit" => *v == Json::Null,
        "empty" => false,
        "float" => {
            exact(v, &["float"])
                && field(v, "float").as_str().map_or(false, |s| {
                    s.parse::<i64>()
                        .ok()
                        .map_or(false, |n| (-1000..=1000).contains(&n) && n.to_string() == s)
                })
        }
        "optional" => *v == Json::Null || valid(field(d, "item"), v),
        "string" => v.as_str().map_or(false, |s| {
            (bound(d, "lo")..=bound(d, "hi")).contains(&(s.chars().count() as i128))
        }),
        "bytes" => {
            exact(v, &["bytes"])
                && field(v, "bytes").as_str().map_or(false, |s| {
                    s.len() % 2 == 0
                        && (bound(d, "lo")..=bound(d, "hi")).contains(&(s.len() as i128 / 2))
                        && s.bytes().all(|b| b"0123456789abcdef".contains(&b))
                })
        }
        k @ ("list" | "set") => v.as_arr().map_or(false, |a| {
            (bound(d, "lo")..=bound(d, "hi")).contains(&(a.len() as i128))
                && a.iter().all(|v| valid(field(d, "item"), v))
                && (k != "set" || unique(a.clone()) == *a)
        }),
        "map" => v.as_arr().map_or(false, |a| {
            a.iter().all(|x| {
                x.as_arr().map_or(false, |p| {
                    p.len() == 2 && valid(field(d, "key"), &p[0]) && valid(field(d, "value"), &p[1])
                })
            }) && unique(a.iter().map(|x| x.as_arr().unwrap()[0].clone()).collect()).len()
                == a.len()
        }),
        "tuple" => {
            exact(v, &["tuple"])
                && field(v, "tuple").as_arr().map_or(false, |a| {
                    a.len() == items(d, "items").len()
                        && a.iter().zip(items(d, "items")).all(|(v, t)| valid(t, v))
                })
        }
        "record" | "class" => match v {
            Json::Obj(m) => {
                m.len() == items(d, "fields").len()
                    && items(d, "fields").iter().all(|p| {
                        let (n, t) = pair(p);
                        m.get(n).map_or(false, |v| valid(t, v))
                    })
            }
            _ => false,
        },
        "newtype" => valid(field(d, "value"), v),
        "enum" => {
            exact(v, &["variant", "fields"])
                && items(d, "variants").iter().any(|p| {
                    let (n, t) = pair(p);
                    field(v, "variant").as_str() == Some(n) && valid(t, field(v, "fields"))
                })
        }
        _ => false,
    }
}
fn pack(k: &str, xs: Vec<Json>) -> Json {
    match k {
        "string" => Json::str(xs.iter().map(|x| x.as_str().unwrap()).collect::<String>()),
        "bytes" => Json::obj([(
            "bytes",
            Json::str(
                xs.iter()
                    .map(|x| format!("{:02x}", x.as_i64().unwrap()))
                    .collect::<String>(),
            ),
        )]),
        _ => Json::Arr(xs),
    }
}
/// Visit reductions in protocol order, stopping immediately when the consumer returns false.
pub fn for_each_shrink(d: &Json, v: &Json, emit: &mut dyn FnMut(Json) -> bool) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    raw_shrinks(d, v, &mut |c| {
        if c != *v && valid(d, &c) && value_size(d, &c) <= MAX_SIZE && seen.insert(c.to_line()) {
            emit(c)
        } else {
            true
        }
    })
}
pub fn shrinks(d: &Json, v: &Json) -> Vec<Json> {
    let mut out = vec![];
    for_each_shrink(d, v, &mut |c| {
        out.push(c);
        true
    });
    out
}
fn raw_shrinks(d: &Json, v: &Json, emit: &mut dyn FnMut(Json) -> bool) -> bool {
    match kind(d) {
        "int" => {
            let x = integer(v).unwrap();
            let target = 0i128.clamp(bound(d, "lo"), bound(d, "hi"));
            if x != target {
                if !emit(wire_int(target)) {
                    return false;
                }
                let mut delta = (x - target).abs();
                while delta > 1 {
                    delta /= 2;
                    if !emit(wire_int(if x > target { x - delta } else { x + delta })) {
                        return false;
                    }
                }
            }
        }
        "bool" if *v == Json::Bool(true) => return emit(Json::Bool(false)),
        "float" => {
            let dom = Json::obj([
                ("kind", Json::str("int")),
                ("lo", Json::str("-1000")),
                ("hi", Json::str("1000")),
            ]);
            let x = Json::Int(field(v, "float").as_str().unwrap().parse().unwrap());
            return for_each_shrink(&dom, &x, &mut |c| {
                emit(Json::obj([(
                    "float",
                    Json::str(c.as_i64().unwrap().to_string()),
                )]))
            });
        }
        "optional" if *v != Json::Null => {
            return emit(Json::Null) && for_each_shrink(field(d, "item"), v, emit);
        }
        k @ ("string" | "bytes" | "list" | "set" | "map") => {
            let xs: Vec<Json> = match k {
                "string" => v
                    .as_str()
                    .unwrap()
                    .chars()
                    .map(|c| Json::str(c.to_string()))
                    .collect(),
                "bytes" => field(v, "bytes")
                    .as_str()
                    .unwrap()
                    .as_bytes()
                    .chunks(2)
                    .map(|p| {
                        Json::Int(i64::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
                    })
                    .collect(),
                _ => v.as_arr().unwrap().clone(),
            };
            let lo = if k == "map" {
                0
            } else {
                bound(d, "lo") as usize
            };
            if xs.len() > lo && !emit(pack(k, xs[..lo].to_vec())) {
                return false;
            }
            let mut chunk = xs.len() / 2;
            while chunk > 0 {
                for start in (0..xs.len()).step_by(chunk) {
                    let end = (start + chunk).min(xs.len());
                    if xs.len() - (end - start) >= lo {
                        let ys = xs[..start]
                            .iter()
                            .chain(xs[end..].iter())
                            .cloned()
                            .collect();
                        if !emit(pack(k, ys)) {
                            return false;
                        }
                    }
                }
                chunk /= 2;
            }
            for (i, x) in xs.iter().enumerate() {
                let mut replace = |c| {
                    let mut ys = xs.clone();
                    ys[i] = c;
                    emit(pack(k, ys))
                };
                let complete = match k {
                    "string" => x.as_str() == Some("a") || replace(Json::str("a")),
                    "bytes" => *x == Json::Int(0) || replace(Json::Int(0)),
                    "map" => {
                        let pair = x.as_arr().unwrap();
                        for_each_shrink(field(d, "key"), &pair[0], &mut |c| {
                            replace(Json::Arr(vec![c, pair[1].clone()]))
                        }) && for_each_shrink(field(d, "value"), &pair[1], &mut |c| {
                            replace(Json::Arr(vec![pair[0].clone(), c]))
                        })
                    }
                    _ => for_each_shrink(field(d, "item"), x, &mut replace),
                };
                if !complete {
                    return false;
                }
            }
        }
        "tuple" => {
            let xs = field(v, "tuple").as_arr().unwrap();
            for (i, t) in items(d, "items").iter().enumerate() {
                if !for_each_shrink(t, &xs[i], &mut |c| {
                    let mut ys = xs.clone();
                    ys[i] = c;
                    emit(Json::obj([("tuple", Json::Arr(ys))]))
                }) {
                    return false;
                }
            }
        }
        "record" | "class" => {
            for p in items(d, "fields") {
                let (n, t) = pair(p);
                if !for_each_shrink(t, field(v, n), &mut |c| {
                    let mut w = v.clone();
                    if let Json::Obj(m) = &mut w {
                        m.insert(n.into(), c);
                    }
                    emit(w)
                }) {
                    return false;
                }
            }
        }
        "newtype" => return for_each_shrink(field(d, "value"), v, emit),
        "enum" => {
            for p in items(d, "variants") {
                let (n, t) = pair(p);
                if field(v, "variant").as_str() == Some(n) {
                    return for_each_shrink(t, field(v, "fields"), &mut |c| {
                        emit(Json::obj([("variant", Json::str(n)), ("fields", c)]))
                    });
                }
                if inhabited(t)
                    && minimum_size(t) < MAX_SIZE
                    && !emit(Json::obj([
                        ("variant", Json::str(n)),
                        ("fields", generate(t, &mut Rng(0)).unwrap()),
                    ]))
                {
                    return false;
                }
            }
        }
        _ => {}
    }
    true
}
pub fn failure_key(status: &str, evidence: &Json) -> (String, i64, i64, String) {
    if status == "pass" {
        return (status.into(), 0, 0, String::new());
    }
    let line = evidence.get("line").and_then(Json::as_i64).unwrap_or(0);
    let actual = evidence.get("actual").and_then(Json::as_str).unwrap_or("");
    (
        status.into(),
        line,
        evidence.get("column").and_then(Json::as_i64).unwrap_or(0),
        if line != 0 && !actual.starts_with("failure ") {
            String::new()
        } else {
            actual.into()
        },
    )
}
pub struct Reduction {
    pub minimal: Json,
    pub attempts: usize,
    pub shrinks: usize,
    pub budget_ended: bool,
    pub evidence: Json,
}
pub fn minimise(
    d: &Json,
    original: &Json,
    budget: usize,
    mut run: impl FnMut(&Json) -> (String, Json),
) -> Reduction {
    let mut cur = original.clone();
    let (status, mut evidence) = run(&cur);
    let key = failure_key(&status, &evidence);
    let (mut attempts, mut accepted, mut ended) = (0, 0, false);
    while status != "pass" {
        let mut next = None;
        for_each_shrink(d, &cur, &mut |candidate| {
            if attempts >= budget {
                ended = true;
                return false;
            }
            attempts += 1;
            let (s, ev) = run(&candidate);
            if failure_key(&s, &ev) == key {
                next = Some((candidate, ev));
                return false;
            }
            true
        });
        if let Some((candidate, ev)) = next {
            cur = candidate;
            evidence = ev;
            accepted += 1;
        } else {
            break;
        }
    }
    Reduction {
        minimal: cur,
        attempts,
        shrinks: accepted,
        budget_ended: ended,
        evidence,
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub test: Option<String>,
    pub case: Option<String>,
    pub seed: Option<u64>,
    pub cases: usize,
    pub shrink_budget: usize,
    pub fuzz: bool,
    pub budget: usize,
    pub corpus: Option<std::path::PathBuf>,
    pub replay: Option<std::path::PathBuf>,
    pub command: String,
    pub backend: String,
    /// `--update-snapshots`: every snapshot assertion writes its value and passes (14, X-861)
    pub update_snapshots: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            test: None,
            case: None,
            seed: None,
            cases: 100,
            shrink_budget: 2000,
            fuzz: false,
            budget: 10000,
            corpus: None,
            replay: None,
            command: "fortis test".into(),
            backend: String::new(),
            update_snapshots: false,
        }
    }
}
impl Options {
    pub fn parse(args: &[String], command: String, backend: &str) -> Result<Self, String> {
        let mut o = Self {
            command,
            backend: backend.into(),
            ..Self::default()
        };
        let mut i = 0;
        while i < args.len() {
            let flag = args[i].as_str();
            i += 1;
            if flag == "--fuzz" {
                o.fuzz = true;
                continue;
            }
            if flag == crate::snapshot::UPDATE_FLAG {
                o.update_snapshots = true;
                continue;
            }
            if !matches!(
                flag,
                "--test"
                    | "--case"
                    | "--seed"
                    | "--cases"
                    | "--budget"
                    | "--shrink-budget"
                    | "--corpus"
                    | "--replay"
                    | "--format"
            ) {
                // the native test executable is given only the options it handles, so another one is refused rather
                // than ignored (coverage, which native code does not measure, among them; D-872); the VM's runner
                // shares its command line with options this parser does not read
                if backend == "native" {
                    return Err(format!("{flag}: not an option of the native test runner (coverage is measured by fortis test and fortisc test)"));
                }
                continue;
            }
            let v = args
                .get(i)
                .ok_or_else(|| format!("{flag} requires a value"))?;
            i += 1;
            match flag {
                "--test" => o.test = Some(v.clone()),
                "--case" => o.case = Some(v.clone()),
                "--seed" => {
                    o.seed = Some(
                        v.parse()
                            .map_err(|_| "--seed requires an unsigned 64-bit integer")?,
                    )
                }
                "--cases" => {
                    o.cases = v
                        .parse()
                        .map_err(|_| "--cases requires a positive integer")?
                }
                "--budget" => {
                    o.budget = v
                        .parse()
                        .map_err(|_| "--budget requires a positive integer")?
                }
                "--shrink-budget" => {
                    o.shrink_budget = v
                        .parse()
                        .map_err(|_| "--shrink-budget requires a non-negative integer")?
                }
                "--corpus" => o.corpus = Some(v.into()),
                "--replay" => o.replay = Some(v.into()),
                _ => {}
            }
        }
        if o.cases == 0 || o.budget == 0 {
            return Err("case and fuzz budgets must be positive".into());
        }
        Ok(o)
    }
    pub fn selected(&self, title: &str, case: &str) -> bool {
        self.test.as_ref().map_or(true, |t| t == title)
            && self.case.as_ref().map_or(true, |c| c == case)
    }
}
pub fn result(title: &str, case: &str, status: &str, evidence: Json) -> Json {
    Json::obj([
        ("kind", Json::str("test-result")),
        ("test", Json::str(title)),
        ("case", Json::str(case)),
        ("status", Json::str(status)),
        ("evidence", evidence),
        ("rule", Json::str("LANG-14-02")),
    ])
}
pub fn error(title: &str, case: &str, why: &str) -> Json {
    result(
        title,
        case,
        "error",
        Json::obj([
            ("actual", Json::str(why)),
            ("expected", Json::str("a valid property input")),
            ("line", Json::Int(0)),
        ]),
    )
}
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
pub fn slug(title: &str) -> String {
    let text: String = title
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let text = text
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    format!(
        "{}-{:08x}",
        text.chars().take(40).collect::<String>(),
        fnv(title) as u32
    )
}
pub fn saved(title: &str, domain: &Json, inputs: &Json) -> Json {
    Json::obj([
        ("protocol", Json::Int(VERSION)),
        ("test", Json::str(title)),
        ("domain", domain.clone()),
        ("inputs", inputs.clone()),
    ])
}
pub fn read_replay(path: &std::path::Path) -> Result<Json, String> {
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > 1 << 20 {
        return Err("E-LIM-005: saved input exceeds 1048576 bytes".into());
    }
    Json::parse_unique(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
}
pub fn replay_input<'a>(j: &'a Json, title: &str, domain: &Json) -> Result<&'a Json, String> {
    if j.get("protocol") != Some(&Json::Int(VERSION)) {
        return Err("unsupported replay protocol".into());
    }
    if j.get("test").and_then(Json::as_str) != Some(title) || j.get("domain") != Some(domain) {
        return Err("saved property or parameter domains do not match".into());
    }
    let input = j
        .get("inputs")
        .or_else(|| j.get("minimal"))
        .ok_or("missing saved inputs")?;
    if !valid(domain, input) || value_size(domain, input) > MAX_SIZE {
        return Err("saved inputs do not fit the property's parameters".into());
    }
    Ok(input)
}
/// Structural mutation, always checked against the same wire domain as generation and replay.
pub fn mutate(d: &Json, v: &Json, rng: &mut Rng) -> Json {
    let candidate = match kind(d) {
        "int" => {
            let x = integer(v).unwrap();
            let (lo, hi) = (bound(d, "lo"), bound(d, "hi"));
            let n = match rng.between(0, 6) {
                0 => x + 1,
                1 => x - 1,
                2 => x * 2,
                3 => x / 2,
                4 => [lo, hi, 0, -1, 1][rng.between(0, 4) as usize],
                5 => -x,
                _ => rng.between(lo.max(-1000000).min(hi), hi.min(1000000).max(lo)),
            };
            wire_int(n.clamp(lo, hi))
        }
        "record" | "class" => {
            let fs = items(d, "fields");
            let mut w = v.clone();
            if !fs.is_empty() {
                let (n, t) = pair(&fs[rng.between(0, fs.len() as i128 - 1) as usize]);
                if let Json::Obj(m) = &mut w {
                    m.insert(n.into(), mutate(t, field(v, n), rng));
                }
            }
            w
        }
        "list" | "set" => {
            let mut xs = v.as_arr().unwrap().clone();
            let t = field(d, "item");
            let action = rng.between(0, 3);
            if action == 0 || xs.is_empty() {
                if let Ok(x) = generate(t, rng) {
                    let at = rng.between(0, xs.len() as i128) as usize;
                    xs.insert(at, x);
                }
            } else {
                let at = rng.between(0, xs.len() as i128 - 1) as usize;
                match action {
                    1 => {
                        xs.remove(at);
                    }
                    2 => xs.insert(at, xs[at].clone()),
                    _ => xs[at] = mutate(t, &xs[at], rng),
                }
            }
            Json::Arr(xs)
        }
        "newtype" => mutate(field(d, "value"), v, rng),
        _ => generate(d, rng).unwrap_or_else(|_| v.clone()),
    };
    if valid(d, &candidate) && value_size(d, &candidate) <= MAX_SIZE {
        candidate
    } else {
        v.clone()
    }
}
/// The callback constructs fresh runtime values for each invocation and returns its backend's coverage keys.
pub fn property(
    title: &str,
    d: &Json,
    o: &Options,
    mut run: impl FnMut(&Json, bool) -> (String, Json, std::collections::BTreeSet<String>),
) -> Vec<Json> {
    use std::collections::BTreeSet;
    if let Some(path) = &o.replay {
        return vec![
            match read_replay(path).and_then(|j| replay_input(&j, title, d).cloned()) {
                Ok(input) => {
                    let (s, e, _) = run(&input, false);
                    result(title, "replay", &s, e)
                }
                Err(why) => error(title, "replay", &why),
            },
        ];
    }
    let seed = o.seed.unwrap_or_else(|| fnv(title));
    let mode = if o.fuzz { "fuzz" } else { "generated" };
    let count = if o.fuzz { o.budget } else { o.cases };
    let mut ran = 0;
    let mut covered = BTreeSet::new();
    let mut corpus: Vec<(Json, BTreeSet<String>)> = vec![];
    let directory = o
        .corpus
        .clone()
        .or_else(|| o.fuzz.then(|| std::path::PathBuf::from(".fortis/fuzz")))
        .map(|p| p.join(slug(title)));
    // Loaded corpus is validated and sorted by filename; coverage is remeasured on this backend.
    if o.fuzz {
        if let Some(dir) = &directory {
            let mut paths: Vec<_> = std::fs::read_dir(dir)
                .map(|es| {
                    es.filter_map(|e| e.ok().map(|e| e.path()))
                        .filter(|p| p.extension().map_or(false, |e| e == "json"))
                        .collect()
                })
                .unwrap_or_default();
            paths.sort();
            for p in paths {
                if let Ok(j) = read_replay(&p) {
                    if let Ok(input) = replay_input(&j, title, d) {
                        let (s, _, cov) = run(input, true);
                        if s == "pass" && !cov.is_subset(&covered) {
                            covered.extend(cov.clone());
                            corpus.push((input.clone(), cov));
                        }
                    }
                }
            }
        }
    }
    for k in 0..count {
        let case = format!("{} {}", if o.fuzz { "fuzz" } else { "case" }, k + 1);
        if o.case.as_ref().map_or(false, |c| *c != case) {
            continue;
        }
        let mut rng = Rng(case_seed(seed, k));
        let input = if o.fuzz && !corpus.is_empty() && rng.between(0, 9) != 0 {
            let index = rng.between(0, corpus.len() as i128 - 1) as usize;
            mutate(d, &corpus[index].0, &mut rng)
        } else {
            match generate(d, &mut rng) {
                Ok(v) => v,
                Err(e) => return vec![error(title, &case, &e)],
            }
        };
        let (status, evidence, coverage) = run(&input, false);
        ran += 1;
        if status != "pass" {
            let mut records = vec![result(title, &case, &status, evidence)];
            let reduced = minimise(d, &input, o.shrink_budget, |v| {
                let (s, e, _) = run(v, true);
                (s, e)
            });
            let mut replay = format!(
                "{} --test {} --seed {seed} --cases {} --case {} --shrink-budget {}",
                o.command,
                shell_quote(title),
                o.cases.max(k + 1),
                shell_quote(&case),
                o.shrink_budget
            );
            if o.fuzz {
                let dir = directory
                    .clone()
                    .unwrap_or_else(|| std::path::PathBuf::from(".fortis/fuzz").join(slug(title)))
                    .join("failures");
                let body = saved(title, d, &reduced.minimal).to_line();
                let path = dir.join(format!("{:016x}.json", fnv(&body)));
                if let Err(e) = std::fs::create_dir_all(&dir)
                    .and_then(|_| std::fs::write(&path, format!("{body}\n")))
                {
                    records.push(error(title, &case, &format!("cannot save failure: {e}")));
                }
                replay = format!(
                    "{} --replay {}",
                    o.command,
                    shell_quote(&fortis_diag::paths::shown(&path))
                );
            }
            records.push(Json::obj([
                ("kind", Json::str("property-failure")),
                ("protocol", Json::Int(VERSION)),
                ("domain", d.clone()),
                ("test", Json::str(title)),
                ("mode", Json::str(mode)),
                ("seed", Json::str(seed.to_string())),
                ("case", Json::str(&case)),
                ("original", input),
                ("minimal", reduced.minimal.clone()),
                ("inputs", reduced.minimal),
                ("shrinks", Json::Int(reduced.shrinks as i64)),
                ("attempts", Json::Int(reduced.attempts as i64)),
                ("budget_ended", Json::Bool(reduced.budget_ended)),
                ("evidence", reduced.evidence),
                ("replay", Json::str(replay)),
                ("rule", Json::str("PROG-TST-02")),
            ]));
            return records;
        }
        if o.fuzz && (!coverage.is_subset(&covered) || corpus.is_empty()) {
            covered.extend(coverage.clone());
            corpus.push((input, coverage));
        }
    }
    if ran == 0 {
        return vec![];
    }
    if o.fuzz {
        // Keep the smallest deterministic set that retains every measured coverage key.
        corpus.sort_by_key(|(v, _)| v.to_line().len());
        let mut have = BTreeSet::new();
        let mut kept = vec![];
        for (v, cov) in corpus {
            if kept.is_empty() || !cov.is_subset(&have) {
                have.extend(cov);
                kept.push(v);
            }
        }
        if let Some(dir) = directory {
            if let Err(e) = std::fs::create_dir_all(&dir) {
                return vec![error(title, "fuzz", &format!("cannot save corpus: {e}"))];
            }
            let mut names = BTreeSet::new();
            for v in &kept {
                let body = saved(title, d, v).to_line();
                let name = format!("{:016x}.json", fnv(&body));
                names.insert(name.clone());
                if let Err(e) = std::fs::write(dir.join(name), body) {
                    return vec![error(title, "fuzz", &format!("cannot save corpus: {e}"))];
                }
            }
            if let Ok(es) = std::fs::read_dir(&dir) {
                for e in es.flatten() {
                    let p = e.path();
                    if p.extension().map_or(false, |e| e == "json")
                        && !names.contains(&e.file_name().to_string_lossy().to_string())
                    {
                        let _ = std::fs::remove_file(p);
                    }
                }
            }
        }
        return vec![result(
            title,
            "fuzz",
            "pass",
            Json::obj([
                ("executions", Json::Int(ran)),
                ("corpus", Json::Int(kept.len() as i64)),
                ("branches", Json::Int(covered.len() as i64)),
                ("backend", Json::str(&o.backend)),
            ]),
        )];
    }
    let case = o.case.clone().unwrap_or_else(|| format!("{ran} cases"));
    vec![result(
        title,
        &case,
        "pass",
        Json::obj([
            ("cases", Json::Int(ran)),
            ("seed", Json::str(seed.to_string())),
        ]),
    )]
}

/// Common native/VM expectation evidence. Old stored MIR has column zero.
pub fn expectation_parts(text: &str) -> (i64, i64, &str) {
    let text = text.strip_prefix("expect:").unwrap_or(text);
    if let Some((position, rest)) = text.split_once(':') {
        let (line, column) = position.split_once('.').unwrap_or((position, "0"));
        if let (Ok(line), Ok(column)) = (line.parse(), column.parse()) {
            return (line, column, rest);
        }
    }
    (0, 0, text)
}
pub fn expectation_evidence(text: &str) -> Json {
    let (line, column, text) = expectation_parts(text);
    // a snapshot assertion's evidence travels as one JSON object (14, X-861)
    if let Some(Ok(Json::Obj(mut fields))) = text.strip_prefix("snapshot=").map(Json::parse) {
        fields.insert("line".into(), Json::Int(line));
        if column != 0 {
            fields.insert("column".into(), Json::Int(column));
        }
        return Json::Obj(fields);
    }
    let (actual, expected) = text
        .strip_prefix("actual=")
        .and_then(|s| s.split_once(" expected="))
        .unwrap_or((text, "true"));
    let mut fields = vec![
        ("actual", Json::str(actual)),
        ("expected", Json::str(expected)),
        ("line", Json::Int(line)),
    ];
    if column != 0 {
        fields.push(("column", Json::Int(column)));
    }
    Json::obj(fields)
}

pub fn selection_reason(reason: Option<&str>) -> &'static str {
    if reason.map_or(false, |s| s.starts_with("E-LIM-005")) {
        "E-LIM-005: saved input exceeds reader budget (1048576 bytes, 128 nesting levels)"
    } else {
        "no selected test or valid saved property"
    }
}
