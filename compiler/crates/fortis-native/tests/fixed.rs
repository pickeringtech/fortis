use fortis_native::fixed::{FixedList, FixedMap};
use fortis_native::Show;
#[test]
fn list_capacity_loans_and_indices() {
    let mut xs = FixedList::<i64, 2>::new();
    assert!(xs.pop().is_none());
    assert_eq!(xs.get(-1), None);
    xs.push(4).unwrap();
    xs.push(8).unwrap();
    assert_eq!(xs.push(12).unwrap_err().code, "collection.full");
    assert_eq!(xs.at(2).unwrap_err().int("index"), 2);
    assert_eq!(xs.set(-1, 0).unwrap_err().code, "collection.index");
    xs.set(0, 3).unwrap();
    assert_eq!(xs.show(), "[3, 8]");
    assert_eq!(xs.iter().copied().collect::<Vec<_>>(), vec![3, 8]);
    assert_eq!(xs.clone().into_iter().collect::<Vec<_>>(), vec![3, 8]);
    assert_eq!(xs.pop(), Some(8));
    assert_eq!(xs.count(), 1);
    assert!(FixedList::<i64, 0>::new().push(1).is_err());
}
#[test]
fn map_replacement_removal_and_equality() {
    let mut m = FixedMap::<i64, i64, 2>::new();
    m.set(2, 20).unwrap();
    m.set(1, 10).unwrap();
    m.set(2, 21).unwrap();
    assert_eq!(m.get(&2), Some(&21));
    assert_eq!(m.set(3, 30).unwrap_err().code, "collection.full");
    assert_eq!(m.show(), "{2: 21, 1: 10}");
    let mut other = FixedMap::new();
    other.set(1, 10).unwrap();
    other.set(2, 21).unwrap();
    assert_eq!(m, other);
    assert_eq!(m.remove(&2), Some(21));
    m.set(2, 22).unwrap();
    assert_eq!(m.into_entries().collect::<Vec<_>>(), vec![(1, 10), (2, 22)]);
    assert!(FixedMap::<i64, i64, 0>::new().set(0, 0).is_err());
}
#[test]
fn borrowed_text_keys_and_view() {
    let mut m = FixedMap::<String, i64, 1>::new();
    m.set("a".into(), 1).unwrap();
    assert!(m.contains_key("a"));
    assert_eq!(m.remove("a"), Some(1));
    let mut xs = FixedList::<String, 1>::new();
    xs.push("a".into()).unwrap();
    let view: &dyn fortis_native::fixed::Sequence<String> = &xs;
    assert_eq!(view.get(0).map(String::as_str), Some("a"));
    assert_eq!(&view[0], "a");
}
#[test]
fn fixed_list_is_a_structural_hash_key() {
    let mut a = FixedList::<i64, 2>::new();
    a.push(4).unwrap();
    let mut b = a.clone();
    b.push(9).unwrap();
    b.pop();
    let mut m = fortis_native::OrderedMap::new();
    m.set(a, 7);
    assert_eq!(m.get(&b), Some(&7));
    m.set(b, 8);
    assert_eq!(m.count(), 1);
}
#[test]
fn codecs_bound_storage_and_preserve_tags() {
    use fortis_native::codec::{self, Refine};
    let x: FixedList<i64, 2> = codec::from_text("[3,1]", &Refine::NONE, "").unwrap();
    let bytes = codec::to_bytes(&x);
    assert_eq!(bytes, vec![b'F', b'T', b'B', 1, 8, 2, 3, 6, 3, 2]);
    assert_eq!(
        codec::from_bytes::<FixedList<i64, 2>>(&bytes, &Refine::NONE, "").unwrap(),
        x
    );
    assert!(codec::from_text::<FixedList<i64, 1>>("[3,1]", &Refine::NONE, "").is_err());
    let m: FixedMap<i64, i64, 2> = codec::from_text("[[2,20],[1,10]]", &Refine::NONE, "").unwrap();
    assert_eq!(
        codec::from_bytes::<FixedMap<i64, i64, 2>>(&codec::to_bytes(&m), &Refine::NONE, "")
            .unwrap(),
        m
    );
    assert!(codec::from_text::<FixedMap<i64, i64, 1>>("[[1,2],[2,3]]", &Refine::NONE, "").is_err());
    assert!(codec::from_text::<FixedMap<i64, i64, 2>>("[[1,2],[1,3]]", &Refine::NONE, "").is_err());
}
#[test]
fn seeded_map_operations_match_model() {
    let mut seed = 17u64;
    let mut map = FixedMap::<i64, i64, 4>::new();
    let mut model = Vec::<(i64, i64)>::new();
    for _ in 0..400 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let k = ((seed >> 32) % 7) as i64;
        if seed & 1 == 0 {
            let got = map.remove(&k);
            let want = model
                .iter()
                .position(|(key, _)| *key == k)
                .map(|i| model.remove(i).1);
            assert_eq!(got, want);
        } else {
            let v = (seed >> 40) as i64;
            let expected = if let Some(i) = model.iter().position(|(key, _)| *key == k) {
                model[i].1 = v;
                true
            } else if model.len() < 4 {
                model.push((k, v));
                true
            } else {
                false
            };
            assert_eq!(map.set(k, v).is_ok(), expected);
        }
        assert_eq!(map.iter().copied().collect::<Vec<_>>(), model);
    }
}
#[test]
fn views_index_reverse_and_copy_like_slices() {
    use fortis_native::fixed::{index, Sequence};
    let mut xs = FixedList::<i64, 3>::new();
    xs.push(1).unwrap();
    xs.push(2).unwrap();
    let list = vec![7i64, 8, 9];
    let views: [&dyn Sequence<i64>; 2] = [&xs, &list];
    assert_eq!(views[0].iter().rev().copied().collect::<Vec<_>>(), vec![2, 1]);
    assert_eq!(views[1].iter().rev().copied().collect::<Vec<_>>(), vec![9, 8, 7]);
    assert_eq!(views[0].iter().len(), 2);
    let mut both = views[1].iter();
    assert_eq!((both.next(), both.next_back(), both.next(), both.next()), (Some(&7), Some(&9), Some(&8), None));
    assert_eq!(views[0].to_vec(), vec![1, 2]);
    assert_eq!(index(&views[0], 1), 2);
    assert_eq!(index(&&views[1], 2), 9);
    assert_eq!(index(&xs, 0), 1);
    assert_eq!(index(&&mut xs, 1), 2);
}

/// X-1323, D-2098: `xs[i]` lent to a read parameter is a loan of the element's own place, on a list, a fixed list and
/// a view, for an element type that has no copy at all (a closure); the copying read gives an equal value.
#[test]
fn an_element_lent_to_a_read_parameter_is_its_own_place() {
    let words = vec![String::from("a"), String::from("bc")];
    assert!(std::ptr::eq(fortis_native::collections::element(&words, 1), &words[1]));
    assert_eq!(fortis_native::collections::index(&words, 1), "bc");
    let closures: Vec<Box<dyn Fn(i64) -> i64>> = vec![Box::new(|n| n + 1), Box::new(|n| n * 2)];
    assert_eq!((fortis_native::collections::element(&closures, 1))(4), 8);
    let mut fixed = FixedList::<String, 2>::new();
    fixed.push(String::from("x")).unwrap();
    assert!(std::ptr::eq(fortis_native::fixed::element(&fixed, 0), &fixed[0]));
    assert_eq!(fortis_native::fixed::index(&fixed, 0), "x");
}
