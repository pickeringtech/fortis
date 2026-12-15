//! `Map` and `Set` (6.7): first-insertion order with constant-time lookup; list helpers with the contracts of
//! library/fortis/prelude.ft.

use std::collections::HashMap;

use crate::hash::FastState;
use std::hash::Hash;

use crate::failure::{Dyn, Failure, Outcome};
use crate::show::Show;

/// Each key is held once, in `slots`, so it is destroyed once: the index maps a key's hash to the positions of the
/// keys with that hash, not to a second copy of the key, whose drop would run the key's `cleanup` again (D-1001). No
/// operation copies a key, so a key or a set's member need not be `Clone`: a linear one is not (D-2585).
///
/// Removal leaves a hole (D-543): its slot becomes `None` and its position leaves the index, so `remove` touches one
/// bucket and no other entry; iteration skips the holes, so first-insertion order is kept. When the holes outnumber the
/// entries, the slots are compacted and the index's positions renumbered, once for at least as many removals as there
/// are entries left, so removal is amortised O(1) and a walk stays O(count). `head` is the first slot that may hold an
/// entry (every slot before it is a hole), so removing the oldest entries one by one never walks the holes they left.
#[derive(Clone, Debug)]
pub struct OrderedMap<K: Hash + Eq, V> {
    index: HashMap<u64, Vec<usize>, FastState>,
    state: FastState,
    slots: Vec<Option<(K, V)>>,
    live: usize,
    head: usize,
    /// The slots compaction and `head` have walked: the work removal does beyond its own bucket, which the tests bound.
    #[cfg(test)]
    walked: usize,
}

impl<K: Hash + Eq, V> Default for OrderedMap<K, V> {
    fn default() -> Self {
        OrderedMap {
            index: HashMap::default(),
            state: FastState::default(),
            slots: Vec::new(),
            live: 0,
            head: 0,
            #[cfg(test)]
            walked: 0,
        }
    }
}

impl<K: Hash + Eq, V> OrderedMap<K, V> {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }
    /// The entry in slot `i`, which the index names, so it is never a hole.
    #[inline]
    fn entry(&self, i: usize) -> &(K, V) {
        self.slots[i].as_ref().expect("the index names only slots that hold an entry")
    }
    #[inline]
    fn entry_mut(&mut self, i: usize) -> &mut (K, V) {
        self.slots[i].as_mut().expect("the index names only slots that hold an entry")
    }
    /// The position of the entry whose key equals `k`, by any borrowed form of the key.
    #[inline]
    fn position<Q: ?Sized + Hash + Eq>(&self, k: &Q) -> Option<usize>
    where
        K: std::borrow::Borrow<Q>,
    {
        use std::hash::BuildHasher;
        let h = self.state.hash_one(k);
        self.index.get(&h)?.iter().copied().find(|&i| std::borrow::Borrow::<Q>::borrow(&self.entry(i).0) == k)
    }
    /// Lookup by any borrowed form of the key (`map.get("apple")` for a `String` key).
    #[inline]
    pub fn get<Q: ?Sized + Hash + Eq>(&self, k: &Q) -> Option<&V>
    where
        K: std::borrow::Borrow<Q>,
    {
        self.position(k).map(|i| &self.entry(i).1)
    }
    /// Insert or replace; replacing keeps the first insertion's key and position (the old value and the new key are
    /// dropped). A new key goes after every entry, holes included, so it is last in first-insertion order.
    #[inline]
    pub fn set(&mut self, k: K, v: V) {
        use std::hash::BuildHasher;
        match self.position::<K>(&k) {
            Some(i) => self.entry_mut(i).1 = v,
            None => {
                let h = self.state.hash_one(&k);
                let n = self.slots.len();
                self.slots.push(Some((k, v)));
                self.live += 1;
                self.index.entry(h).or_default().push(n);
            }
        }
    }
    /// `Map.of`: the entries in argument order, as `new()` followed by `set` of each: a key given twice keeps its first
    /// position and its last value (6.7; X-1160).
    pub fn of(entries: Vec<(K, V)>) -> Self {
        let mut m = Self::new();
        for (k, v) in entries {
            m.set(k, v);
        }
        m
    }
    /// `replace`: as `set`, but the replaced value is handed back, now the caller's; none for a new key. Replacing
    /// keeps the stored key and its position, and the key given is dropped (6.7; X-1160).
    #[inline]
    pub fn replace(&mut self, k: K, v: V) -> Option<V> {
        match self.position::<K>(&k) {
            Some(i) => Some(std::mem::replace(&mut self.entry_mut(i).1, v)),
            None => {
                self.set(k, v);
                None
            }
        }
    }
    /// Puts `k` in place of the stored key equal to it and hands that key back, or inserts it with `v` and gives none: a
    /// set's `replace` (6.7; X-1160). The index stays valid, since equal keys hash alike.
    pub fn replace_key(&mut self, k: K, v: V) -> Option<K> {
        match self.position::<K>(&k) {
            Some(i) => Some(std::mem::replace(&mut self.entry_mut(i).0, k)),
            None => {
                self.set(k, v);
                None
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
    /// `remove`: the value of the entry, now the caller's, or null when there is none. The other entries keep their
    /// order, and the cost is amortised O(1) (6.7; D-543).
    pub fn remove<Q: ?Sized + Hash + Eq>(&mut self, k: &Q) -> Option<V>
    where
        K: std::borrow::Borrow<Q>,
    {
        self.remove_entry(k).map(|(_, v)| v)
    }
    /// The entry for `k`, key and value, taken out (a set's `take`; X-1160): its slot becomes a hole and its position
    /// leaves its bucket, and no other entry moves until the holes outnumber the entries (`compact`; D-543).
    pub fn remove_entry<Q: ?Sized + Hash + Eq>(&mut self, k: &Q) -> Option<(K, V)>
    where
        K: std::borrow::Borrow<Q>,
    {
        use std::hash::BuildHasher;
        let at = self.position(k)?;
        let h = self.state.hash_one(&self.entry(at).0);
        if let Some(bucket) = self.index.get_mut(&h) {
            bucket.retain(|&i| i != at);
            if bucket.is_empty() {
                self.index.remove(&h);
            }
        }
        let entry = self.slots[at].take().expect("the index names only slots that hold an entry");
        self.live -= 1;
        while self.head < self.slots.len() && self.slots[self.head].is_none() {
            self.head += 1;
            #[cfg(test)]
            {
                self.walked += 1;
            }
        }
        if self.slots.len() - self.live > self.live {
            self.compact();
        }
        Some(entry)
    }
    /// Closes the holes, keeping the entries' order, and builds the index again for the entries left: O(slots), paid
    /// for by the removals that made the holes, which outnumber the entries left. The index is made anew, at the size of
    /// the entries left, because a hash table never shrinks as keys leave it: renumbering the old one walked every bucket
    /// the map ever had, so a map that once held many keys paid for them at each compaction (D-3057).
    fn compact(&mut self) {
        use std::hash::BuildHasher;
        #[cfg(test)]
        {
            self.walked += self.slots.len();
        }
        self.slots.retain(Option::is_some);
        if self.slots.capacity() > 4 * self.slots.len().max(8) {
            self.slots.shrink_to(2 * self.slots.len().max(8));
        }
        let mut index: HashMap<u64, Vec<usize>, FastState> = HashMap::with_capacity_and_hasher(self.slots.len(), FastState::default());
        for (i, slot) in self.slots.iter().enumerate() {
            let (k, _) = slot.as_ref().expect("compaction keeps only slots that hold an entry");
            index.entry(self.state.hash_one(k)).or_default().push(i);
        }
        self.index = index;
        self.head = 0;
    }
    #[inline]
    pub fn count(&self) -> i64 {
        self.live as i64
    }
    /// The entries in first-insertion order, the holes skipped.
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = &(K, V)> {
        self.slots[self.head..].iter().filter_map(Option::as_ref)
    }
    #[inline]
    pub fn into_entries(self) -> Vec<(K, V)> {
        self.slots.into_iter().flatten().collect()
    }
    /// The slots the map holds, entries and holes: what a walk costs, at most twice the count plus one (D-543).
    #[inline]
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }
}

/// Two maps are equal when they hold as many entries and each key of one finds an equal value in the other: insertion
/// order does not count, and a set compares its items the same way (6.7, X-851; D-946).
impl<K: Hash + Eq + PartialEq, V: PartialEq> PartialEq for OrderedMap<K, V> {
    fn eq(&self, o: &Self) -> bool {
        self.live == o.live && self.iter().all(|(k, v)| o.get::<K>(k) == Some(v))
    }
}

impl<K: Hash + Eq + Show, V: Show> Show for OrderedMap<K, V> {
    fn show(&self) -> String {
        format!("{{{}}}", self.iter().map(|(k, v)| format!("{}: {}", k.show(), v.show())).collect::<Vec<_>>().join(", "))
    }
}

#[derive(Clone, Debug)]
pub struct OrderedSet<T: Hash + Eq> {
    map: OrderedMap<T, ()>,
}

impl<T: Hash + Eq> Default for OrderedSet<T> {
    fn default() -> Self {
        OrderedSet { map: OrderedMap::default() }
    }
}

impl<T: Hash + Eq> OrderedSet<T> {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }
    /// `Set.of`: the items in argument order, as `new()` followed by `add` of each: an item given twice keeps the
    /// first (6.7; X-1160).
    pub fn of(items: Vec<T>) -> Self {
        let mut s = Self::new();
        for item in items {
            s.add(item);
        }
        s
    }
    #[inline]
    pub fn add(&mut self, v: T) -> bool {
        if self.map.get::<T>(&v).is_some() {
            return false;
        }
        self.map.set(v, ());
        true
    }
    /// `replace`: puts the item in and hands back the equal member it replaced, or none; the new member takes the old
    /// one's place (6.7; X-1160).
    #[inline]
    pub fn replace(&mut self, v: T) -> Option<T> {
        self.map.replace_key(v, ())
    }
    #[inline]
    pub fn contains<Q: ?Sized + Hash + Eq>(&self, v: &Q) -> bool
    where
        T: std::borrow::Borrow<Q>,
    {
        self.map.get(v).is_some()
    }
    /// `remove`: true when the item was present. The other items keep their order, and the cost is amortised O(1) (6.7;
    /// D-543).
    #[inline]
    pub fn remove<Q: ?Sized + Hash + Eq>(&mut self, v: &Q) -> bool
    where
        T: std::borrow::Borrow<Q>,
    {
        self.map.remove(v).is_some()
    }
    /// `take`: the member equal to `v`, taken out and now the caller's, or none; the other members keep their order, and
    /// the cost is amortised O(1) (6.7; X-1160; D-543).
    #[inline]
    pub fn take<Q: ?Sized + Hash + Eq>(&mut self, v: &Q) -> Option<T>
    where
        T: std::borrow::Borrow<Q>,
    {
        self.map.remove_entry(v).map(|(k, _)| k)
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

impl<T: Hash + Eq + PartialEq> PartialEq for OrderedSet<T> {
    fn eq(&self, o: &Self) -> bool {
        self.map == o.map
    }
}

impl<T: Hash + Eq + Show> Show for OrderedSet<T> {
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

    /// D-543: removal is amortised O(1). 64,000 removals in a loop, oldest first, newest first and every other one, the
    /// size at which removal that moved or renumbered the other entries was quadratic (5.65 s); judged by the slots
    /// walked beyond the removed entry's bucket, never by time. Compaction walks the slots once the holes outnumber the
    /// entries, and `head` passes each hole once, so the walks stay under three slots a removal, and no more holes than
    /// entries are ever kept.
    #[test]
    fn removal_in_a_loop_is_amortised_constant() {
        const N: i64 = 64_000;
        // the keys go in out of their sorted order (7919 is prime to N), so the entries left are checked in
        // first-insertion order, which a compaction that sorted them would break
        let insertion: Vec<i64> = (0..N).map(|i| (i * 7919) % N).collect();
        let every_other: Vec<i64> = insertion.iter().step_by(2).chain(insertion.iter().skip(1).step_by(2)).copied().collect();
        let orders: [Vec<i64>; 3] = [insertion.clone(), insertion.iter().rev().copied().collect(), every_other];
        for order in orders {
            let mut m = super::OrderedMap::new();
            for i in &insertion {
                m.set(*i, i * 10);
            }
            for (k, i) in order.iter().enumerate() {
                assert_eq!(m.remove(i), Some(i * 10));
                assert!(m.slot_count() <= 2 * m.count() as usize, "more holes than entries after {k} removals");
                if k == order.len() / 2 {
                    let gone: std::collections::HashSet<i64> = order[..=k].iter().copied().collect();
                    let left: Vec<i64> = insertion.iter().copied().filter(|x| !gone.contains(x)).collect();
                    assert_eq!(m.iter().map(|(k, _)| *k).collect::<Vec<_>>(), left);
                    assert!(left.iter().all(|i| m.get(i) == Some(&(i * 10))));
                }
            }
            assert_eq!((m.count(), m.slot_count()), (0, 0));
            assert!(m.walked > 0 && m.walked < 3 * N as usize, "{} slots walked for {N} removals", m.walked);
        }
    }

    /// D-3057: a map that once held many keys and then few compacts at the size of the few. Its index is built again at
    /// each compaction, so it does not keep, and walk, the buckets of the keys that left: after the drain the index is
    /// small, and a cycle of setting and removing a few keys walks the few slots alone.
    #[test]
    fn compaction_drops_the_buckets_of_keys_that_left() {
        const PEAK: i64 = 200_000;
        let mut m = super::OrderedMap::new();
        for i in 0..PEAK {
            m.set(i, i);
        }
        for i in 10..PEAK {
            assert_eq!(m.remove(&i), Some(i));
        }
        assert_eq!(m.count(), 10);
        assert!(m.index.capacity() <= 64, "the index kept {} buckets for 10 keys", m.index.capacity());
        assert!(m.slots.capacity() <= 64, "the slots kept {} places for 10 keys", m.slots.capacity());
        let before = m.walked;
        for c in 0..1000 {
            for j in 0..11 {
                m.set(PEAK + c * 11 + j, j);
            }
            for j in 0..11 {
                assert_eq!(m.remove(&(PEAK + c * 11 + j)), Some(j));
            }
            assert!(m.index.capacity() <= 64);
        }
        assert_eq!(m.iter().map(|(k, _)| *k).collect::<Vec<_>>(), (0..10).collect::<Vec<_>>());
        assert!(m.walked - before <= 1000 * 2 * 22, "{} slots walked in 1000 cycles of 11 keys", m.walked - before);
    }

    /// D-543 with D-1001: compaction moves the entries without dropping one, and a key removed and set again goes last.
    #[test]
    fn compaction_keeps_order_and_drops_each_key_once() {
        use std::cell::Cell;
        use std::rc::Rc;
        #[derive(Debug)]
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
            let mut m = super::OrderedMap::new();
            for i in 0..50 {
                m.set(Key(i, drops.clone()), i);
            }
            for i in 0..40 {
                assert_eq!(m.remove(&Key(i, drops.clone())), Some(i)); // the probe and the removed key
            }
            assert_eq!(drops.get(), 80);
            assert!(m.slot_count() <= 2 * m.count() as usize);
            m.set(Key(3, drops.clone()), 30);
            m.set(Key(45, drops.clone()), 450); // replacing keeps the place, and drops the key given
            assert_eq!(drops.get(), 81);
            assert_eq!(m.iter().map(|(k, v)| (k.0, *v)).collect::<Vec<_>>(), [(40, 40), (41, 41), (42, 42), (43, 43), (44, 44), (45, 450), (46, 46), (47, 47), (48, 48), (49, 49), (3, 30)]);
        }
        assert_eq!(drops.get(), 92); // the eleven keys left, with the map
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
