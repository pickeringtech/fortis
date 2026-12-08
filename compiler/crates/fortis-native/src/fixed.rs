//! Inline fixed collections (LR 6.7, X-1176, X-1177). No storage allocation, including errors.
use crate::{Failure, Outcome, Show};
use std::borrow::Borrow;
use std::ops::{Index, IndexMut};

/// A read loan over either contiguous elements or occupied inline slots: what a `ListView` lowers to, so a view of
/// a `FixedList` copies nothing (X-1176). It reads as a slice does: by index, forwards and backwards, or copied out.
pub trait Sequence<T>: Index<usize, Output = T> {
    fn len(&self) -> usize;
    fn get(&self, index: usize) -> Option<&T>;
    fn iter(&self) -> SequenceIter<'_, T>;
    /// The elements copied into a new `Vec`, in order, as a slice's `to_vec` makes them.
    fn to_vec(&self) -> Vec<T>
    where
        T: Clone,
    {
        self.iter().cloned().collect()
    }
}
/// The elements of a `Sequence` from `at` up to `end`, from either end, as a slice's iterator visits them.
pub struct SequenceIter<'a, T> {
    seq: &'a dyn Sequence<T>,
    at: usize,
    end: usize,
}
impl<'a, T> SequenceIter<'a, T> {
    fn over(seq: &'a dyn Sequence<T>) -> Self {
        SequenceIter { seq, at: 0, end: seq.len() }
    }
}
impl<'a, T> Iterator for SequenceIter<'a, T> {
    type Item = &'a T;
    fn next(&mut self) -> Option<Self::Item> {
        if self.at >= self.end {
            return None;
        }
        self.at += 1;
        self.seq.get(self.at - 1)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.end - self.at;
        (n, Some(n))
    }
}
impl<T> DoubleEndedIterator for SequenceIter<'_, T> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.at >= self.end {
            return None;
        }
        self.end -= 1;
        self.seq.get(self.end)
    }
}
impl<T> ExactSizeIterator for SequenceIter<'_, T> {}
impl<T> Sequence<T> for Vec<T> {
    fn len(&self) -> usize {
        Vec::len(self)
    }
    fn get(&self, index: usize) -> Option<&T> {
        self.as_slice().get(index)
    }
    fn iter(&self) -> SequenceIter<'_, T> {
        SequenceIter::over(self)
    }
}
/// What `xs[i]` reads natively when `xs` is a `ListView` or a `FixedList`: the element at `index`, through any
/// number of loans (a list or an array is indexed as a slice, `collections::index`).
pub trait Indexed<T> {
    fn slot(&self, index: usize) -> Option<&T>;
    /// The number of occupied elements, for the dynamic check of a wrongly proved index (D-1880).
    fn slot_count(&self) -> usize;
}
impl<T> Indexed<T> for Vec<T> {
    fn slot(&self, index: usize) -> Option<&T> {
        self.as_slice().get(index)
    }
    fn slot_count(&self) -> usize {
        self.len()
    }
}
impl<T> Indexed<T> for dyn Sequence<T> + '_ {
    fn slot(&self, index: usize) -> Option<&T> {
        self.get(index)
    }
    fn slot_count(&self) -> usize {
        self.len()
    }
}
impl<T, const N: usize> Indexed<T> for FixedList<T, N> {
    fn slot(&self, index: usize) -> Option<&T> {
        Sequence::get(self, index)
    }
    fn slot_count(&self) -> usize {
        self.len
    }
}
impl<T, S: Indexed<T> + ?Sized> Indexed<T> for &S {
    fn slot(&self, index: usize) -> Option<&T> {
        (**self).slot(index)
    }
    fn slot_count(&self) -> usize {
        (**self).slot_count()
    }
}
impl<T, S: Indexed<T> + ?Sized> Indexed<T> for &mut S {
    fn slot(&self, index: usize) -> Option<&T> {
        (**self).slot(index)
    }
    fn slot_count(&self) -> usize {
        (**self).slot_count()
    }
}
/// `xs[i]` on a view or a fixed list (6.3): a copy of the element the checker proved in range, as
/// `collections::index` gives for a list; an index outside the occupied elements is a defect.
pub fn index<T: Clone, S: Indexed<T> + ?Sized>(xs: &S, i: i64) -> T {
    element(xs, i).clone()
}
/// `xs[i]` on a view or a fixed list lent to a read parameter: a loan of the element, checked as `index` is, as
/// `collections::element` lends a list's (X-1323; D-2098).
pub fn element<T, S: Indexed<T> + ?Sized>(xs: &S, i: i64) -> &T {
    match usize::try_from(i).ok().and_then(|i| xs.slot(i)) {
        Some(x) => x,
        None => crate::collections::out_of_range(i, xs.slot_count()),
    }
}
impl<T: Show> Show for dyn Sequence<T> + '_ {
    fn show(&self) -> String {
        format!(
            "[{}]",
            self.iter().map(Show::show).collect::<Vec<_>>().join(", ")
        )
    }
}
#[derive(Clone, Debug)]
pub struct FixedList<T, const N: usize> {
    slots: [Option<T>; N],
    len: usize,
}
impl<T, const N: usize> Default for FixedList<T, N> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T, const N: usize> FixedList<T, N> {
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            len: 0,
        }
    }
    pub fn count(&self) -> i64 {
        self.len as i64
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn get(&self, index: i64) -> Option<&T> {
        usize::try_from(index)
            .ok()
            .filter(|&i| i < self.len)
            .and_then(|i| self.slots[i].as_ref())
    }
    pub fn at(&self, index: i64) -> Outcome<&T> {
        self.get(index).ok_or_else(|| index_failure(index))
    }
    pub fn push(&mut self, item: T) -> Outcome<()> {
        if self.len == N {
            return Err(Failure::new("collection.full", ""));
        }
        self.slots[self.len] = Some(item);
        self.len += 1;
        Ok(())
    }
    pub fn pop(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        self.slots[self.len].take()
    }
    pub fn set(&mut self, index: i64, item: T) -> Outcome<()> {
        if index < 0 || index as usize >= self.len {
            return Err(index_failure(index));
        }
        self.slots[index as usize] = Some(item);
        Ok(())
    }
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.slots[..self.len].iter().flatten()
    }
    fn remove(&mut self, i: usize) -> T {
        let old = self.slots[i].take().unwrap();
        for j in i..self.len - 1 {
            self.slots[j] = self.slots[j + 1].take();
        }
        self.len -= 1;
        old
    }
}
fn index_failure(index: i64) -> Failure {
    Failure::new("collection.index", "").with_inline("index", crate::Dyn::Int(index as i128))
}
impl<T, const N: usize> Index<usize> for FixedList<T, N> {
    type Output = T;
    fn index(&self, i: usize) -> &T {
        &self[crate::collections::Slot(i as i64)]
    }
}
/// An index place, `xs[0] = v` (LR 6.7, 7.2): both checkers prove the index below the count, as for a read (D-1674),
/// and the element it replaces is dropped, as a `List` element's is.
impl<T, const N: usize> IndexMut<usize> for FixedList<T, N> {
    fn index_mut(&mut self, i: usize) -> &mut T {
        &mut self[crate::collections::Slot(i as i64)]
    }
}
/// A place index past the occupied elements stops with the dynamic check, as for a `List` (D-1880).
impl<T, const N: usize> Index<crate::collections::Slot> for FixedList<T, N> {
    type Output = T;
    fn index(&self, s: crate::collections::Slot) -> &T {
        match usize::try_from(s.0).ok().filter(|u| *u < self.len).and_then(|u| self.slots[u].as_ref()) {
            Some(x) => x,
            None => crate::collections::out_of_range(s.0, self.len),
        }
    }
}
impl<T, const N: usize> IndexMut<crate::collections::Slot> for FixedList<T, N> {
    fn index_mut(&mut self, s: crate::collections::Slot) -> &mut T {
        let len = self.len;
        match usize::try_from(s.0).ok().filter(|u| *u < len).and_then(|u| self.slots[u].as_mut()) {
            Some(x) => x,
            None => crate::collections::out_of_range(s.0, len),
        }
    }
}
impl<T, const N: usize> Sequence<T> for FixedList<T, N> {
    fn len(&self) -> usize {
        self.len
    }
    fn get(&self, i: usize) -> Option<&T> {
        self.slots.get(i).and_then(Option::as_ref)
    }
    fn iter(&self) -> SequenceIter<'_, T> {
        SequenceIter::over(self)
    }
}
impl<T, const N: usize> IntoIterator for FixedList<T, N> {
    type Item = T;
    type IntoIter = std::iter::Flatten<std::array::IntoIter<Option<T>, N>>;
    fn into_iter(self) -> Self::IntoIter {
        self.slots.into_iter().flatten()
    }
}
impl<T: PartialEq, const N: usize> PartialEq for FixedList<T, N> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}
impl<T: Eq, const N: usize> Eq for FixedList<T, N> {}
impl<T: std::hash::Hash, const N: usize> std::hash::Hash for FixedList<T, N> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.len.hash(state);
        for item in self.iter() {
            item.hash(state);
        }
    }
}
impl<T: Show, const N: usize> Show for FixedList<T, N> {
    fn show(&self) -> String {
        format!(
            "[{}]",
            self.iter().map(Show::show).collect::<Vec<_>>().join(", ")
        )
    }
}
#[derive(Clone, Debug)]
pub struct FixedMap<K, V, const N: usize> {
    entries: FixedList<(K, V), N>,
}
impl<K: PartialEq, V, const N: usize> Default for FixedMap<K, V, N> {
    fn default() -> Self {
        Self::new()
    }
}
impl<K: PartialEq, V, const N: usize> FixedMap<K, V, N> {
    pub fn new() -> Self {
        Self {
            entries: FixedList::new(),
        }
    }
    fn position<Q: ?Sized + PartialEq>(&self, key: &Q) -> Option<usize>
    where
        K: Borrow<Q>,
    {
        self.entries.iter().position(|(k, _)| k.borrow() == key)
    }
    pub fn get<Q: ?Sized + PartialEq>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.position(key).map(|i| &self.entries[i].1)
    }
    pub fn contains_key<Q: ?Sized + PartialEq>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.position(key).is_some()
    }
    pub fn set(&mut self, key: K, value: V) -> Outcome<()> {
        if let Some(i) = self.position::<K>(&key) {
            self.entries.slots[i].as_mut().unwrap().1 = value;
            Ok(())
        } else if self.entries.len() == N {
            drop(value);
            drop(key);
            Err(Failure::new("collection.full", ""))
        } else {
            self.entries.push((key, value))
        }
    }
    pub fn remove<Q: ?Sized + PartialEq>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        let i = self.position(key)?;
        Some(self.entries.remove(i).1)
    }
    pub fn count(&self) -> i64 {
        self.entries.count()
    }
    pub fn iter(&self) -> impl Iterator<Item = &(K, V)> {
        self.entries.iter()
    }
    pub fn into_entries(self) -> impl Iterator<Item = (K, V)> {
        self.entries.into_iter()
    }
}
impl<K: PartialEq, V: PartialEq, const N: usize> PartialEq for FixedMap<K, V, N> {
    fn eq(&self, other: &Self) -> bool {
        self.count() == other.count() && self.iter().all(|(k, v)| other.get::<K>(k) == Some(v))
    }
}
impl<K: PartialEq + Show, V: Show, const N: usize> Show for FixedMap<K, V, N> {
    fn show(&self) -> String {
        format!(
            "{{{}}}",
            self.iter()
                .map(|(k, v)| format!("{}: {}", k.show(), v.show()))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

impl<'a, T, const N: usize> IntoIterator for &'a FixedList<T, N> {
    type Item = &'a T;
    type IntoIter = std::iter::Flatten<std::slice::Iter<'a, Option<T>>>;
    fn into_iter(self) -> Self::IntoIter {
        self.slots[..self.len].iter().flatten()
    }
}
