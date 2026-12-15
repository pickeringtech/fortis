//! `OrderedMap[K, V]` (6.7; X-1174): a map kept in ascending key order. A key is found by `compare`, which native
//! code lowers to `PartialOrd`: two keys are the same key when it gives `Equal`, as a `SortedSet` member is. The
//! entries sit in one vector in key order, so `get` and `containsKey` are O(log n) and `set` and `remove` move the
//! entries after the one they change, O(n), as the interpreter's and the VM's maps do.

use std::borrow::Borrow;
use std::cmp::Ordering;

use crate::show::Show;

/// Each key is held once, in `entries`, so it is destroyed once (D-1001).
#[derive(Clone, Debug)]
pub struct SortedMap<K, V> {
    entries: Vec<(K, V)>,
}

impl<K, V> Default for SortedMap<K, V> {
    fn default() -> Self {
        SortedMap { entries: Vec::new() }
    }
}

/// The order of two keys; `Comparable` is total for every type that implements it (no `Float` key exists, 6.10).
#[inline]
fn order<Q: ?Sized + PartialOrd>(a: &Q, b: &Q) -> Ordering {
    a.partial_cmp(b).unwrap_or_else(|| unreachable!("an OrderedMap key that does not compare: the checker proved K Comparable"))
}

impl<K: PartialOrd, V> SortedMap<K, V> {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }
    /// The position of the entry whose key compares equal to `k` (`Ok`), or the position it would take (`Err`), by
    /// any borrowed form of the key (`map.get("apple")` for a `String` key).
    #[inline]
    fn position<Q: ?Sized + PartialOrd>(&self, k: &Q) -> Result<usize, usize>
    where
        K: Borrow<Q>,
    {
        self.entries.binary_search_by(|(x, _)| order(x.borrow(), k))
    }
    /// `get`: a loan of the value for `k`, or none.
    #[inline]
    pub fn get<Q: ?Sized + PartialOrd>(&self, k: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.position(k).ok().map(|i| &self.entries[i].1)
    }
    /// `set`: insert or replace; replacing keeps the stored key (the old value and the new key are dropped), and a new
    /// key takes its place in key order.
    #[inline]
    pub fn set(&mut self, k: K, v: V) {
        match self.position::<K>(&k) {
            Ok(i) => self.entries[i].1 = v,
            Err(i) => self.entries.insert(i, (k, v)),
        }
    }
    /// `OrderedMap.of`: the entries in key order, as `new()` followed by `set` of each: a key given twice keeps its last
    /// value (6.7; X-1160).
    pub fn of(entries: Vec<(K, V)>) -> Self {
        let mut m = Self::new();
        for (k, v) in entries {
            m.set(k, v);
        }
        m
    }
    /// `replace`: as `set`, but the replaced value is handed back, now the caller's; none for a new key (6.7; X-1160).
    #[inline]
    pub fn replace(&mut self, k: K, v: V) -> Option<V> {
        match self.position::<K>(&k) {
            Ok(i) => Some(std::mem::replace(&mut self.entries[i].1, v)),
            Err(i) => {
                self.entries.insert(i, (k, v));
                None
            }
        }
    }
    /// `containsKey`: whether the key has an entry, by any borrowed form of the key.
    #[inline]
    pub fn contains_key<Q: ?Sized + PartialOrd>(&self, k: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.position(k).is_ok()
    }
    /// `remove`: the value of the entry, now the caller's, or none; the entries after it move up one place.
    pub fn remove<Q: ?Sized + PartialOrd>(&mut self, k: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        let at = self.position(k).ok()?;
        Some(self.entries.remove(at).1)
    }
}

impl<K, V> SortedMap<K, V> {
    #[inline]
    pub fn count(&self) -> i64 {
        crate::collections::count(&self.entries)
    }
    /// The entries in ascending key order.
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = &(K, V)> {
        self.entries.iter()
    }
    #[inline]
    pub fn into_entries(self) -> Vec<(K, V)> {
        self.entries
    }
}

/// Two ordered maps are equal when they hold as many entries and each key of one finds, by `compare`, an equal value
/// in the other (6.7, X-851; D-946).
impl<K: PartialOrd, V: PartialEq> PartialEq for SortedMap<K, V> {
    fn eq(&self, o: &Self) -> bool {
        self.entries.len() == o.entries.len() && self.entries.iter().all(|(k, v)| o.get::<K>(k) == Some(v))
    }
}

/// `{key: value, …}` in ascending key order (6.7; X-1174).
impl<K: Show, V: Show> Show for SortedMap<K, V> {
    fn show(&self) -> String {
        format!("{{{}}}", self.entries.iter().map(|(k, v)| format!("{}: {}", k.show(), v.show())).collect::<Vec<_>>().join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_ascending_key_order_whatever_the_insertion_order() {
        let mut m = SortedMap::new();
        for (k, v) in [(5, "five"), (-1, "minus"), (3, "three"), (5, "FIVE")] {
            m.set(k, v);
        }
        assert_eq!(m.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>(), vec![(-1, "minus"), (3, "three"), (5, "FIVE")]);
        assert_eq!(m.count(), 3);
    }

    #[test]
    fn finds_a_text_key_by_a_view() {
        let mut m: SortedMap<String, i64> = SortedMap::new();
        m.set("pear".into(), 3);
        m.set("apple".into(), 1);
        assert_eq!(m.get("apple"), Some(&1));
        assert!(m.contains_key("pear"));
        assert!(!m.contains_key("fig"));
        assert_eq!(m.remove("pear"), Some(3));
        assert_eq!(m.remove("pear"), None);
        assert_eq!(m.show(), "{apple: 1}");
    }

    #[test]
    fn equality_ignores_how_the_maps_were_built() {
        let mut a = SortedMap::new();
        let mut b = SortedMap::new();
        a.set(1, 10);
        a.set(2, 20);
        b.set(2, 20);
        b.set(1, 10);
        assert!(a == b);
        b.set(1, 11);
        assert!(a != b);
    }

    #[test]
    fn a_seeded_sequence_of_operations_matches_a_sorted_model() {
        // a SplitMix64 stream drives set and remove; the map's entries are always the model's, sorted and unique
        let mut state: u64 = 0x5eed;
        let mut next = || {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        let mut m = SortedMap::new();
        let mut model: std::collections::BTreeMap<i64, u64> = Default::default();
        for _ in 0..2000 {
            let r = next();
            let k = (r % 64) as i64 - 32;
            if r & 0x100 == 0 {
                m.set(k, r);
                model.insert(k, r);
            } else {
                assert_eq!(m.remove(&k), model.remove(&k));
            }
            assert_eq!(m.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>(), model.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>());
        }
    }
}
