//! The interval domain of Language Reference 6.3 (DEL-13): a port of checker/intervals.py.

use std::collections::{BTreeMap, BTreeSet};

use crate::types::{int_bounds, Int, Type};

pub type Interval = (Int, Int);

pub const RANGED_LENGTH_FACT: bool = true;
pub const CHECKED_RESULT_INTERVAL: bool = true;

/// A fault switch of SP-18's apparatus check (X-1402; spikes/SP-18/faults.json): each weakens one rule of the first
/// cut, to show a fixture fails when it does. Only a build with the `interval-faults` feature has them; it reads
/// FORTIS_INTERVAL_FAULT, the switches on, comma-separated, as checker/intervals.py's `fault` does.
pub fn fault(name: &str) -> bool {
    #[cfg(feature = "interval-faults")]
    {
        std::env::var("FORTIS_INTERVAL_FAULT").map(|v| v.split(',').any(|f| f == name)).unwrap_or(false)
    }
    #[cfg(not(feature = "interval-faults"))]
    {
        let _ = name;
        false
    }
}

pub fn hull(a: Option<Interval>, b: Option<Interval>) -> Option<Interval> {
    match (a, b) {
        (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
        _ => None,
    }
}

pub fn meet(a: Interval, b: Interval) -> Option<Interval> {
    let (lo, hi) = (a.0.max(b.0), a.1.min(b.1));
    if lo <= hi {
        Some((lo, hi))
    } else {
        None
    }
}

fn mul(a: Int, b: Int) -> Int {
    a.saturating_mul(b)
}

pub fn tdiv(x: Int, y: Int) -> Int {
    let q = x.abs() / y.abs();
    if (x >= 0) == (y >= 0) {
        q
    } else {
        -q
    }
}

fn shl(a: Int, b: Int) -> Int {
    if a == 0 {
        return 0;
    }
    if b >= 126 {
        return if a > 0 { Int::MAX } else { Int::MIN };
    }
    a.saturating_mul(1i128 << b)
}

/// Interval arithmetic of 6.3/6.4; None when the rules give no result.
pub fn arith(op: &str, a: Interval, b: Interval, width: Int) -> Option<Interval> {
    match op {
        "+" => Some((a.0.saturating_add(b.0), a.1.saturating_add(b.1))),
        "-" => Some((a.0.saturating_sub(b.1), a.1.saturating_sub(b.0))),
        "*" => {
            let ps = [mul(a.0, b.0), mul(a.0, b.1), mul(a.1, b.0), mul(a.1, b.1)];
            Some((*ps.iter().min().unwrap(), *ps.iter().max().unwrap()))
        }
        "/" => {
            if b.0 <= 0 && 0 <= b.1 {
                return None;
            }
            let qs = [tdiv(a.0, b.0), tdiv(a.0, b.1), tdiv(a.1, b.0), tdiv(a.1, b.1)];
            Some((*qs.iter().min().unwrap(), *qs.iter().max().unwrap()))
        }
        "%" => {
            if b.0 <= 0 && 0 <= b.1 {
                return None;
            }
            let m = b.0.abs().max(b.1.abs());
            if a.0 >= 0 {
                Some((0, m - 1))
            } else if a.1 <= 0 {
                Some((-(m - 1), 0))
            } else {
                Some((-(m - 1), m - 1))
            }
        }
        "<<" => {
            if b.0 < 0 || b.1 > width - 1 {
                return None;
            }
            let vals = [shl(a.0, b.0), shl(a.0, b.1), shl(a.1, b.0), shl(a.1, b.1)];
            Some((*vals.iter().min().unwrap(), *vals.iter().max().unwrap()))
        }
        ">>" => {
            if b.0 < 0 || b.1 > width - 1 {
                return None;
            }
            let vals = [a.0 >> b.0, a.0 >> b.1, a.1 >> b.0, a.1 >> b.1];
            Some((*vals.iter().min().unwrap(), *vals.iter().max().unwrap()))
        }
        _ => None,
    }
}

/// The interval of a place p after `p op c` holds.
/// The key of the fact `place < N` that a test against an `Array[T, N]`'s count gives (D-1891). It sits under the
/// place, so a write of the place discards it, and no loan or write of the array does, since an array's count is N.
pub fn shown_place(place: &str) -> String {
    // a place as the reader writes it: an index step `xs.[0]` is `xs[0]` (D-1897)
    place.replace(".[", "[")
}

pub fn below_key(place: &str) -> String {
    format!("{place}.#below")
}

pub fn narrow(op: &str, p: Interval, c: Interval) -> Option<Interval> {
    match op {
        "<" => meet(p, (p.0, c.1 - 1)),
        "<=" => meet(p, (p.0, c.1)),
        ">" => meet(p, (c.0 + 1, p.1)),
        ">=" => meet(p, (c.0, p.1)),
        "==" => meet(p, c),
        "!=" => {
            if c.0 == c.1 {
                if p.0 == c.0 {
                    return meet(p, (p.0 + 1, p.1));
                }
                if p.1 == c.0 {
                    return meet(p, (p.0, p.1 - 1));
                }
            }
            Some(p)
        }
        _ => Some(p),
    }
}

pub fn negate_op(op: &str) -> &'static str {
    match op {
        "<" => ">=",
        "<=" => ">",
        ">" => "<=",
        ">=" => "<",
        "==" => "!=",
        _ => "==",
    }
}

pub fn flip_op(op: &str) -> &'static str {
    match op {
        "<" => ">",
        "<=" => ">=",
        ">" => "<",
        ">=" => "<=",
        "==" => "==",
        _ => "!=",
    }
}

/// Flow-sensitive facts about places: integer intervals, presence of optionals, index-below-length facts.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub ints: BTreeMap<String, Interval>,
    pub present: BTreeMap<String, usize>,
    /// index place -> every collection place whose length bounds it: a later test against another collection adds to
    /// the set and never replaces a test still in force (D-2014)
    pub below: BTreeMap<String, BTreeSet<String>>,
    /// the first cut of proof inference (X-1402): a place's interval as R3's lengths, R5-i's and R12's narrowing make it,
    /// where it is narrower than `ints`. `ints` stays v1.0's and gives a place's type; these only prove the operations,
    /// indexes, conversions and refinements a read meets (`fine_at`), so no type ever holds them (D-2610)
    pub fine: BTreeMap<String, Interval>,
}

/// The place `a` is `b`, a prefix of it, or a field of it: a write to one may change the other.
pub fn overlaps(a: &str, b: &str) -> bool {
    a == b || a.starts_with(&format!("{b}.")) || b.starts_with(&format!("{a}."))
}

impl Facts {
    /// The hull of every incoming path (6.3); `states` is not empty.
    pub fn join_all(states: &[Facts]) -> Facts {
        let mut out = states[0].clone();
        for s in &states[1..] {
            out = out.join(s);
        }
        out
    }

    pub fn join(&self, other: &Facts) -> Facts {
        let mut ints = BTreeMap::new();
        for (k, v) in &self.ints {
            if let Some(o) = other.ints.get(k) {
                if let Some(h) = hull(Some(*v), Some(*o)) {
                    ints.insert(k.clone(), h);
                }
            }
        }
        let present = self.present.iter().filter_map(|(k, v)| other.present.get(k).map(|w| (k.clone(), (*v).min(*w)))).collect();
        let below = self.below.iter().filter_map(|(k, v)| {
            let both: BTreeSet<String> = v.intersection(other.below.get(k)?).cloned().collect();
            (!both.is_empty()).then(|| (k.clone(), both))
        }).collect();
        let mut fine = BTreeMap::new();
        for k in self.fine.keys().chain(other.fine.keys()) {
            if let Some(h) = hull(self.fine_at(k), other.fine_at(k)) {
                if ints.get(k) != Some(&h) {
                    fine.insert(k.clone(), h);
                }
            }
        }
        Facts { ints, present, below, fine }
    }

    /// The first cut's interval of a place, within v1.0's (`ints`) where both are known; None when neither is.
    pub fn fine_at(&self, place: &str) -> Option<Interval> {
        match (self.fine.get(place).copied(), self.ints.get(place).copied()) {
            (None, i) => i,
            (Some(f), None) => Some(f),
            (Some(f), Some(i)) => Some(meet(f, i).unwrap_or(i)),
        }
    }

    /// Record the first cut's interval of a place, where it is narrower than v1.0's.
    pub fn refine(&mut self, place: &str, interval: Option<Interval>) {
        let Some(n) = interval else { return };
        match self.fine_at(place) {
            Some(held) if !(n.0 >= held.0 && n.1 <= held.1 && n != held) => {}
            _ => {
                self.fine.insert(place.to_string(), n);
            }
        }
    }

    /// `index < coll.count()` holds, beside every such fact already in force (D-2014).
    pub fn add_below(&mut self, index: &str, coll: &str) {
        self.below.entry(index.to_string()).or_default().insert(coll.to_string());
    }

    /// Whether `index < coll.count()` is in force.
    pub fn is_below(&self, index: &str, coll: &str) -> bool {
        self.below.get(index).is_some_and(|v| v.contains(coll))
    }

    /// Every fact about the place, a prefix of it, or a field of it is discarded (6.3). A collection's length fact
    /// (`i < xs.count()`) is discarded when the collection itself, or a place holding it, is written or loaned, but not
    /// when one of its elements is (`xs[0] = v`, `xs.[0]`): an element write never changes the count (D-1892).
    pub fn invalidate(&mut self, place: &str) {
        let hit = |k: &str| k == place || k.starts_with(&format!("{place}.")) || place.starts_with(&format!("{k}."));
        let holds = |v: &str| v == place || v.starts_with(&format!("{place}."));
        self.ints.retain(|k, _| !hit(k));
        self.present.retain(|k, _| !hit(k));
        self.fine.retain(|k, _| !hit(k));
        self.below.retain(|k, v| {
            v.retain(|c| !holds(c));
            !hit(k) && !v.is_empty()
        });
    }

    /// Facts about `names` (each place, a prefix of it, or a field of it), removed from `self`.
    /// A match arm uses this so a guard fact stays with the binding that established it (6.8, 9.8).
    pub fn split_off_names(&mut self, names: &[String]) -> Facts {
        let hit = |place: &str| names.iter().any(|n| overlaps(place, n));
        let mut saved = Facts::default();
        for k in self.ints.keys().filter(|k| hit(k)).cloned().collect::<Vec<_>>() {
            if let Some(v) = self.ints.remove(&k) {
                saved.ints.insert(k, v);
            }
        }
        for k in self.present.keys().filter(|k| hit(k)).cloned().collect::<Vec<_>>() {
            if let Some(v) = self.present.remove(&k) {
                saved.present.insert(k, v);
            }
        }
        for k in self.fine.keys().filter(|k| hit(k)).cloned().collect::<Vec<_>>() {
            if let Some(v) = self.fine.remove(&k) {
                saved.fine.insert(k, v);
            }
        }
        for k in self.below.iter().filter(|(k, v)| hit(k) || v.iter().any(|c| hit(c))).map(|(k, _)| k.clone()).collect::<Vec<_>>() {
            if let Some(v) = self.below.remove(&k) {
                saved.below.insert(k, v);
            }
        }
        saved
    }

    /// Drop facts about `names`, then install `saved` (what those names meant for an outer binding).
    pub fn restore_names(&mut self, names: &[String], saved: &Facts) {
        let _ = self.split_off_names(names);
        self.ints.extend(saved.ints.clone());
        self.present.extend(saved.present.clone());
        self.below.extend(saved.below.clone());
        self.fine.extend(saved.fine.clone());
    }

    /// A copy that carries `outer` for `names` instead of this state's facts about them.
    pub fn sealed(&self, names: &[String], outer: &Facts) -> Facts {
        let mut f = self.clone();
        f.restore_names(names, outer);
        f
    }
}

pub fn declared(t: &Type) -> Option<Interval> {
    int_bounds(t)
}

/// violated when the intervals are disjoint, unproved when they overlap but have is not contained.
pub fn classify(have: Interval, want: Interval) -> &'static str {
    if have.1 < want.0 || have.0 > want.1 {
        "violated"
    } else {
        "unproved"
    }
}
