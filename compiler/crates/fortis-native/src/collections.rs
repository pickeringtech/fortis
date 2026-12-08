//! `Map` and `Set` (6.7): first-insertion order with constant-time lookup; list helpers with the contracts of
//! library/fortis/prelude.ft.

use std::collections::HashMap;

use crate::hash::FastState;
use std::hash::Hash;

use crate::failure::{Dyn, Failure, Outcome};
use crate::show::Show;

/// Each key is held once, in `entries`, so it is destroyed once: the index maps a key's hash to the positions of the
/// keys with that hash, not to a second copy of the key, whose drop would run the key's `cleanup` again (D-1001).
#[derive(Clone, Debug)]
pub struct OrderedMap<K: Hash + Eq + Clone, V> {
    index: HashMap<u64, Vec<usize>, FastState>,
    state: FastState,
    entries: Vec<(K, V)>,
}

impl<K: Hash + Eq + Clone, V> Default for OrderedMap<K, V> {
    fn default() -> Self {
        OrderedMap { index: HashMap::default(), state: FastState::default(), entries: Vec::new() }
    }
}

impl<K: Hash + Eq + Clone, V> OrderedMap<K, V> {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }
    /// The position of the entry whose key equals `k`, by any borrowed form of the key.
    #[inline]
    fn position<Q: ?Sized + Hash + Eq>(&self, k: &Q) -> Option<usize>
    where
        K: std::borrow::Borrow<Q>,
    {
        use std::hash::BuildHasher;
        let h = self.state.hash_one(k);
        self.index.get(&h)?.iter().copied().find(|&i| std::borrow::Borrow::<Q>::borrow(&self.entries[i].0) == k)
    }
    /// Lookup by any borrowed form of the key (`map.get("apple")` for a `String` key).
    #[inline]
    pub fn get<Q: ?Sized + Hash + Eq>(&self, k: &Q) -> Option<&V>
    where
        K: std::borrow::Borrow<Q>,
    {
        self.position(k).map(|i| &self.entries[i].1)
    }
    /// Insert or replace; replacing keeps the first insertion's key and position (the old value and the new key are
    /// dropped).
    #[inline]
    pub fn set(&mut self, k: K, v: V) {
        use std::hash::BuildHasher;
        match self.position::<K>(&k) {
            Some(i) => self.entries[i].1 = v,
            None => {
                let h = self.state.hash_one(&k);
                let n = self.entries.len();
                self.entries.push((k, v));
                self.index.entry(h).or_default().push(n);
            }
        }
    }
    /// `containsKey`: whether the key has an entry, by any borrowed form of the key.
    #[inline]
    pub fn contains_key<Q: ?Sized + Hash + Eq>(&self, k: &Q) -> bool
    where
        K: std::borrow::Borrow<Q>,
    {
        self.position(k).is_some()
    }
    /// `remove`: the value of the entry, now the caller's, or null when there is none. The entries after it keep
    /// their order and move up one place, so the cost is O(n) in them (6.7).
    pub fn remove<Q: ?Sized + Hash + Eq>(&mut self, k: &Q) -> Option<V>
    where
        K: std::borrow::Borrow<Q>,
    {
        use std::hash::BuildHasher;
        let at = self.position(k)?;
        let h = self.state.hash_one(&self.entries[at].0);
        if let Some(bucket) = self.index.get_mut(&h) {
            bucket.retain(|&i| i != at);
            if bucket.is_empty() {
                self.index.remove(&h);
            }
        }
        let (_, v) = self.entries.remove(at);
        for bucket in self.index.values_mut() {
            for i in bucket.iter_mut().filter(|i| **i > at) {
                *i -= 1;
            }
        }
        Some(v)
    }
    #[inline]
    pub fn count(&self) -> i64 {
        self.entries.len() as i64
    }
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = &(K, V)> {
        self.entries.iter()
    }
    #[inline]
    pub fn into_entries(self) -> Vec<(K, V)> {
        self.entries
    }
}

/// Two maps are equal when they hold as many entries and each key of one finds an equal value in the other: insertion
/// order does not count, and a set compares its items the same way (6.7, X-851; D-946).
impl<K: Hash + Eq + Clone + PartialEq, V: PartialEq> PartialEq for OrderedMap<K, V> {
    fn eq(&self, o: &Self) -> bool {
        self.entries.len() == o.entries.len() && self.entries.iter().all(|(k, v)| o.get::<K>(k) == Some(v))
    }
}

impl<K: Hash + Eq + Clone + Show, V: Show> Show for OrderedMap<K, V> {
    fn show(&self) -> String {
        format!("{{{}}}", self.entries.iter().map(|(k, v)| format!("{}: {}", k.show(), v.show())).collect::<Vec<_>>().join(", "))
    }
}

#[derive(Clone, Debug)]
pub struct OrderedSet<T: Hash + Eq + Clone> {
    map: OrderedMap<T, ()>,
}

impl<T: Hash + Eq + Clone> Default for OrderedSet<T> {
    fn default() -> Self {
        OrderedSet { map: OrderedMap::default() }
    }
}

impl<T: Hash + Eq + Clone> OrderedSet<T> {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }
    #[inline]
    pub fn add(&mut self, v: T) -> bool {
        if self.map.get::<T>(&v).is_some() {
            return false;
        }
        self.map.set(v, ());
        true
    }
    #[inline]
    pub fn contains<Q: ?Sized + Hash + Eq>(&self, v: &Q) -> bool
    where
        T: std::borrow::Borrow<Q>,
    {
        self.map.get(v).is_some()
    }
    /// `remove`: true when the item was present. The items after it keep their order (6.7).
    #[inline]
    pub fn remove<Q: ?Sized + Hash + Eq>(&mut self, v: &Q) -> bool
    where
        T: std::borrow::Borrow<Q>,
    {
        self.map.remove(v).is_some()
    }
    #[inline]
    pub fn count(&self) -> i64 {
        self.map.count()
    }
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.map.iter().map(|(k, _)| k)
    }
    #[inline]
    pub fn into_items(self) -> Vec<T> {
        self.map.into_entries().into_iter().map(|(k, _)| k).collect()
    }
}

impl<T: Hash + Eq + Clone + PartialEq> PartialEq for OrderedSet<T> {
    fn eq(&self, o: &Self) -> bool {
        self.map == o.map
    }
}

impl<T: Hash + Eq + Clone + Show> Show for OrderedSet<T> {
    fn show(&self) -> String {
        format!("{{{}}}", self.iter().map(|x| x.show()).collect::<Vec<_>>().join(", "))
    }
}

/// `xs.get(i)` for `(alias T from self)?`: a loan of the item, or null when out of range.
#[inline]
pub fn list_get_ref<T>(xs: &[T], i: i64) -> Option<&T> {
    if i < 0 {
        None
    } else {
        xs.get(i as usize)
    }
}

/// `xs.get(i)`: the item, or null when out of range.
#[inline]
pub fn list_get<T: Clone>(xs: &[T], i: i64) -> Option<T> {
    if i < 0 {
        None
    } else {
        xs.get(i as usize).cloned()
    }
}
/// `xs.at(i)`: the item, or `collection.index`.
#[inline]
pub fn list_at<T: Clone>(xs: &[T], i: i64) -> Outcome<T> {
    if i >= 0 && (i as usize) < xs.len() {
        Ok(xs[i as usize].clone())
    } else {
        Err(Failure::new("collection.index", "").with("index", Dyn::Int(i as i128)))
    }
}
/// `xs.set(i, v)`: replaces the item (dropping the old one), or `collection.index`.
#[inline]
pub fn list_set<T>(xs: &mut [T], i: i64, v: T) -> Outcome<()> {
    if i >= 0 && (i as usize) < xs.len() {
        xs[i as usize] = v;
        Ok(())
    } else {
        Err(Failure::new("collection.index", "").with("index", Dyn::Int(i as i128)))
    }
}
/// `count()` as an `Int` (D-160): a collection of a zero-sized element type can be longer than `Int.MAX` without using
/// memory, so the conversion is checked; such a collection is past what an `Int` count can describe, which is out of
/// memory (10.8), never a negative count.
#[inline]
pub fn count<T>(xs: &[T]) -> i64 {
    i64::try_from(xs.len()).unwrap_or_else(|_| crate::defect("out_of_memory"))
}

/// The length of `a` and `b` joined, checked against `Int.MAX` before anything is copied (D-160).
#[inline]
pub fn joined_len<T>(a: &[T], b: &[T]) -> usize {
    joined_count(a.len(), b.len())
}

/// `joined_len` for two lengths: a list's and a view's, which need not be a slice (X-1176).
#[inline]
pub fn joined_count(a: usize, b: usize) -> usize {
    match a.checked_add(b) {
        Some(n) if n <= i64::MAX as usize => n,
        _ => crate::defect("out_of_memory"),
    }
}

/// `xs[i]` with a proved index. Were the proof wrong, the program stops with the dynamic check the interpreter and the
/// VM give (`index 5 out of range 0..2 (proof-required)`, exit 2), never a Rust panic or a different stop (D-1880).
#[inline]
pub fn index<T: Clone>(xs: &[T], i: i64) -> T {
    match usize::try_from(i).ok().and_then(|u| xs.get(u)) {
        Some(x) => x.clone(),
        None => out_of_range(i, xs.len()),
    }
}

/// `xs[i]` lent to a read parameter: a loan of the element's place, checked as `index` is, never a copy that no source
/// `copy` asks for, so an element of any type is lent, a type parameter's included (X-1323; D-2098).
#[inline]
pub fn element<T>(xs: &[T], i: i64) -> &T {
    match usize::try_from(i).ok().and_then(|u| xs.get(u)) {
        Some(x) => x,
        None => out_of_range(i, xs.len()),
    }
}

/// The stop of an index the checkers proved in range when the proof was wrong: the interpreter's and the VM's dynamic
/// check, word for word (D-1880).
#[cold]
pub fn out_of_range(i: i64, len: usize) -> ! {
    crate::dynamic(&format!("index {i} out of range 0..{len} (proof-required)"))
}

/// The index of a place, `xs[0] = v` or `a.set(i, v)` on an `Array` (7.2, 6.7): checked like a read, so an index the
/// checkers proved wrongly stops with the dynamic check, as on the interpreter and the VM, never a Rust panic
/// (D-1880). Rust still chooses `Index` or `IndexMut` from the use.
#[derive(Clone, Copy, Debug)]
pub struct Slot(pub i64);

impl<T> std::ops::Index<Slot> for Vec<T> {
    type Output = T;
    #[inline]
    fn index(&self, s: Slot) -> &T {
        match usize::try_from(s.0).ok().and_then(|u| self.get(u)) {
            Some(x) => x,
            None => out_of_range(s.0, self.len()),
        }
    }
}
impl<T> std::ops::IndexMut<Slot> for Vec<T> {
    #[inline]
    fn index_mut(&mut self, s: Slot) -> &mut T {
        let len = self.len();
        match usize::try_from(s.0).ok().and_then(|u| self.get_mut(u)) {
            Some(x) => x,
            None => out_of_range(s.0, len),
        }
    }
}

/// `List.iterate()`: a cursor over read loans of the items (`ListCursor[T] from self`). It copies nothing: a copy
/// of an item would be a second owner, and its drop would run the item's `cleanup` again (12.2; D-338).
pub struct Cursor<'a, T> {
    /// the items walked first, last to first when `reversed`
    first: &'a [T],
    reversed: bool,
    /// the items walked after `first`, first to last
    second: &'a [T],
    pos: usize,
}
impl<'a, T> Cursor<'a, T> {
    #[inline]
    pub fn new(items: &'a [T]) -> Cursor<'a, T> {
        Cursor { first: items, reversed: false, second: &[], pos: 0 }
    }
    /// `Deque.iterate()` (X-576): the items of `front` from the last to the first, then those of `back`.
    #[inline]
    pub fn joined(front: &'a [T], back: &'a [T]) -> Cursor<'a, T> {
        Cursor { first: front, reversed: true, second: back, pos: 0 }
    }
    /// `next()`: a read loan of the next item, `(alias T from self)?`.
    #[inline]
    pub fn next(&mut self) -> Option<&'a T> {
        let n = self.first.len();
        let v = if self.pos < n { self.first.get(if self.reversed { n - 1 - self.pos } else { self.pos }) } else { self.second.get(self.pos - n) };
        if v.is_some() {
            self.pos += 1;
        }
        v
    }
}

/// A `for` over a class that implements `Iterable` walks the cursor its `iterate()` gives (5.3; D-545).
impl<'a, T> Iterator for Cursor<'a, T> {
    type Item = &'a T;
    #[inline]
    fn next(&mut self) -> Option<&'a T> {
        Cursor::next(self)
    }
}

/// `Outcome.collect(xs)`: every success, or the first failure.
#[inline]
pub fn collect<T>(items: Vec<Outcome<T>>) -> Outcome<Vec<T>> {
    // the first failure is the result; every other element is destroyed here, in index order, before the failure
    // reaches a handler, as on the interpreter and the VM (7.9, 10.7; D-1682)
    let Some(first) = items.iter().position(|it| it.is_err()) else {
        return Ok(items.into_iter().filter_map(|it| it.ok()).collect());
    };
    let mut failure = None;
    for (i, it) in items.into_iter().enumerate() {
        match it {
            Err(f) if i == first => failure = Some(f),
            other => drop(other),
        }
    }
    Err(failure.expect("the first failure"))
}

#[cfg(test)]
mod tests {
    /// 7.9, 10.7 (D-1682): a failing `collect` returns its first failure and destroys every other element in the call,
    /// in index order; a succeeding one keeps the order of its successes.
    #[test]
    fn collect_destroys_the_rest_in_index_order() {
        use std::cell::RefCell;
        use std::rc::Rc;
        struct Noisy(i64, Rc<RefCell<Vec<i64>>>);
        impl Drop for Noisy {
            fn drop(&mut self) {
                self.1.borrow_mut().push(self.0);
            }
        }
        let log = Rc::new(RefCell::new(vec![]));
        let n = |i| Ok(Noisy(i, log.clone()));
        let items: Vec<crate::Outcome<Noisy>> = vec![n(1), Err(crate::Failure::new("a.first", "")), n(3), Err(crate::Failure::new("a.second", "")), n(5)];
        let got = super::collect(items);
        assert_eq!(*log.borrow(), vec![1, 3, 5]);
        assert_eq!(got.err().map(|f| f.code.to_string()), Some("a.first".to_string()));
        let all = super::collect(vec![n(7), n(8)]).ok().unwrap();
        assert_eq!(all.iter().map(|x| x.0).collect::<Vec<_>>(), vec![7, 8]);
    }

    /// D-160: a zero-sized collection longer than `Int.MAX` has no `Int` count. `count` stops the program with the
    /// out-of-memory defect (exit 3 and a `defect` record; D-59.2) instead of returning a negative count. The defect exits the
    /// process, so the check runs in a child process.
    #[test]
    fn count_past_int_max_is_a_defect() {
        if std::env::var("FORTIS_D160_CHILD").is_ok() {
            // 63 doublings, as the generated `concat` does them (a slice copy of zero-sized elements copies nothing), reach
            // a length of 2^63 = Int.MAX + 1 at once and without memory
            let mut v: Vec<()> = vec![()];
            for _ in 0..63 {
                let w = v.clone();
                v.extend_from_slice(&w);
            }
            let n = super::count(&v);
            println!("CHILD-RETURNED {n}");
            std::process::exit(0);
        }
        let exe = std::env::current_exe().expect("test binary");
        let out = std::process::Command::new(exe)
            .args(["--exact", "collections::tests::count_past_int_max_is_a_defect", "--nocapture", "--test-threads=1"])
            .env("FORTIS_D160_CHILD", "1")
            .output()
            .expect("child");
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(!text.contains("CHILD-RETURNED"), "count returned for a length past Int.MAX: {text}");
        assert!(text.contains("out_of_memory"), "no out-of-memory defect record: {text}");
        assert_eq!(out.status.code(), Some(3), "{text}");
    }

    /// D-160: the joined length of two collections is checked against `Int.MAX` before anything is built.
    #[test]
    fn joined_len_within_int_max() {
        let a: Vec<()> = vec![(); 3];
        assert_eq!(super::joined_len(&a, &a), 6);
        assert_eq!(super::joined_count(3, 0), 3);
        assert_eq!(super::joined_count(i64::MAX as usize - 1, 1), i64::MAX as usize);
    }

    fn map(entries: &[(i64, i64)]) -> super::OrderedMap<i64, i64> {
        let mut m = super::OrderedMap::new();
        for (k, v) in entries {
            m.set(*k, *v);
        }
        m
    }

    fn set(items: &[i64]) -> super::OrderedSet<i64> {
        let mut s = super::OrderedSet::new();
        for x in items {
            s.add(*x);
        }
        s
    }

    /// D-946: maps and sets are equal by their entries, whatever order they were inserted in (6.7, X-851).
    #[test]
    fn map_and_set_equality_ignores_insertion_order() {
        assert!(map(&[(1, 10), (2, 20)]) == map(&[(2, 20), (1, 10)]));
        assert!(map(&[]) == map(&[]));
        assert!(map(&[(1, 10)]) != map(&[(1, 11)]));
        assert!(map(&[(1, 10)]) != map(&[(2, 10)]));
        assert!(map(&[(1, 10)]) != map(&[(1, 10), (2, 20)]));
        assert!(set(&[1, 2, 3]) == set(&[3, 1, 2]));
        assert!(set(&[1, 2]) != set(&[1, 3]));
        assert!(set(&[]) != set(&[1]));
    }

    /// D-1001: a key is held once, so it is dropped once: on removal, on a rejected duplicate, and with the map.
    #[test]
    fn each_key_is_dropped_once() {
        use std::cell::Cell;
        use std::rc::Rc;
        #[derive(Clone, Debug)]
        struct Key(i64, Rc<Cell<i64>>);
        impl PartialEq for Key {
            fn eq(&self, o: &Self) -> bool {
                self.0 == o.0
            }
        }
        impl Eq for Key {}
        impl std::hash::Hash for Key {
            fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
                self.0.hash(h)
            }
        }
        impl Drop for Key {
            fn drop(&mut self) {
                self.1.set(self.1.get() + 1);
            }
        }
        let drops = Rc::new(Cell::new(0));
        {
            let mut s = super::OrderedSet::new();
            assert!(s.add(Key(1, drops.clone())));
            assert!(s.add(Key(2, drops.clone())));
            assert!(!s.add(Key(1, drops.clone()))); // the rejected duplicate is dropped once, here
            assert_eq!(drops.get(), 1);
            assert!(s.remove(&Key(2, drops.clone()))); // the probe and the removed key
            assert_eq!(drops.get(), 3);
            assert!(s.contains(&Key(1, drops.clone())));
            assert_eq!(drops.get(), 4);
        }
        assert_eq!(drops.get(), 5); // the one key left, with the set
        let mut m = super::OrderedMap::new();
        for i in 0..50 {
            m.set(i, i * 10);
        }
        for i in (0..50).step_by(3) {
            assert_eq!(m.remove(&i), Some(i * 10));
        }
        for i in 0..50 {
            assert_eq!(m.get(&i).copied(), if i % 3 == 0 { None } else { Some(i * 10) });
        }
        assert_eq!(m.iter().map(|(k, _)| *k).collect::<Vec<_>>(), (0..50).filter(|i| i % 3 != 0).collect::<Vec<_>>());
    }

    /// D-945: a map shows `{key: value, …}` and a set `{item, …}` in first-insertion order (X-850).
    #[test]
    fn map_and_set_show_in_insertion_order() {
        use crate::show::Show;
        assert_eq!(map(&[(2, 20), (1, 10)]).show(), "{2: 20, 1: 10}");
        assert_eq!(map(&[]).show(), "{}");
        assert_eq!(set(&[3, 1]).show(), "{3, 1}");
        assert_eq!(set(&[]).show(), "{}");
    }
}
