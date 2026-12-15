//! Maps and sets of values that are not `Clone`, as a linear value is not (X-1160; D-2585): `of`, `replace` and
//! `take` move values in and hand displaced ones back, and nothing copies a key or a member.
use fortis_native::collections::{OrderedMap, OrderedSet};
use fortis_native::sorted_map::SortedMap;
use std::hash::{Hash, Hasher};

/// A member equal by its id only, holding a round that tells two equal members apart; not `Clone`.
#[derive(Debug)]
struct Lease {
    id: i64,
    round: &'static str,
}
impl PartialEq for Lease {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
    }
}
impl Eq for Lease {}
impl Hash for Lease {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.id.hash(h);
    }
}

#[test]
fn a_set_replace_hands_the_equal_member_back_and_keeps_its_place() {
    let mut s = OrderedSet::new();
    assert!(s.replace(Lease { id: 7, round: "first" }).is_none());
    assert!(s.replace(Lease { id: 9, round: "first" }).is_none());
    let old = s.replace(Lease { id: 7, round: "second" }).expect("an equal member");
    assert_eq!(old.round, "first");
    let rounds: Vec<(i64, &str)> = s.iter().map(|l| (l.id, l.round)).collect();
    assert_eq!(rounds, vec![(7, "second"), (9, "first")]);
}

#[test]
fn a_set_take_hands_the_member_back_and_keeps_the_order() {
    let mut s = OrderedSet::of(vec![Lease { id: 1, round: "a" }, Lease { id: 2, round: "b" }, Lease { id: 3, round: "c" }]);
    let taken = s.take(&Lease { id: 2, round: "probe" }).expect("present");
    assert_eq!(taken.round, "b");
    assert!(s.take(&Lease { id: 8, round: "probe" }).is_none());
    assert_eq!(s.iter().map(|l| l.id).collect::<Vec<_>>(), vec![1, 3]);
    assert!(s.contains(&Lease { id: 3, round: "probe" }));
}

#[test]
fn a_map_replace_hands_the_value_back_and_of_keeps_the_last_value_at_the_first_place() {
    let mut m = OrderedMap::of(vec![(1, Lease { id: 1, round: "a" }), (2, Lease { id: 2, round: "b" }), (1, Lease { id: 1, round: "c" })]);
    assert_eq!(m.iter().map(|(k, v)| (*k, v.round)).collect::<Vec<_>>(), vec![(1, "c"), (2, "b")]);
    let old = m.replace(2, Lease { id: 2, round: "d" }).expect("a value under 2");
    assert_eq!(old.round, "b");
    assert!(m.replace(3, Lease { id: 3, round: "e" }).is_none());
    let mut o = SortedMap::of(vec![(5, "five"), (1, "one"), (5, "FIVE")]);
    assert_eq!(o.replace(1, "uno"), Some("one"));
    assert_eq!(o.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>(), vec![(1, "uno"), (5, "FIVE")]);
}
