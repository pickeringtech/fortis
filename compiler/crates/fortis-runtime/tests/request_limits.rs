use fortis_runtime::request_limits::*;
use fortis_testkit::Json;
fn text(v: &Json) -> &str {
    v.as_str().unwrap()
}
fn number(v: &Json) -> u64 {
    v.as_i64().unwrap() as u64
}
#[test]
fn shared_policy_cases() {
    for row in fortis_testkit::read_cases("http/request_limits.json") {
        let d = &row.input;
        match text(d.get("kind").unwrap()) {
            "bucket" => {
                let cap = number(d.get("capacity").unwrap()) as usize;
                let mut bucket = Buckets::new(cap);
                let rates: Vec<_> = d
                    .get("rates")
                    .unwrap()
                    .as_arr()
                    .unwrap()
                    .iter()
                    .map(|r| Rate {
                        requests: number(r.get("requests").unwrap()) as u32,
                        per_ns: number(r.get("per_ns").unwrap()),
                    })
                    .collect();
                let actual: Vec<_> = d
                    .get("calls")
                    .unwrap()
                    .as_arr()
                    .unwrap()
                    .iter()
                    .map(|c| {
                        let c = c.as_arr().unwrap();
                        bucket.take(text(&c[0]), &rates, number(&c[1]))
                    })
                    .collect();
                let expected: Vec<_> = row.expect.as_arr().unwrap().iter().map(number).collect();
                assert_eq!(actual, expected, "{}", row.name);
                assert!(bucket.len() <= cap);
            }
            "proxy" => {
                let blocks: Vec<_> = d
                    .get("blocks")
                    .unwrap()
                    .as_arr()
                    .unwrap()
                    .iter()
                    .map(|v| Cidr::parse(text(v)).unwrap())
                    .collect();
                let headers: Vec<_> = d
                    .get("headers")
                    .unwrap()
                    .as_arr()
                    .unwrap()
                    .iter()
                    .map(|v| {
                        let a = v.as_arr().unwrap();
                        (text(&a[0]).into(), text(&a[1]).into())
                    })
                    .collect();
                let got = forwarded(
                    text(d.get("peer").unwrap()).parse().unwrap(),
                    matches!(d.get("secure"), Some(Json::Bool(true))),
                    &headers,
                    &blocks,
                );
                assert_eq!(got.2, matches!(d.get("warning"), Some(Json::Bool(true))), "{}", row.name);
                let expected = row.expect.as_arr().unwrap();
                assert_eq!(
                    (got.0.to_string(), got.1),
                    (
                        text(&expected[0]).into(),
                        matches!(expected[1], Json::Bool(true))
                    ),
                    "{}",
                    row.name
                );
            }
            "cidr" => assert_eq!(
                Cidr::parse(text(d.get("value").unwrap())).is_some(),
                matches!(row.expect, Json::Bool(true)),
                "{}",
                row.name
            ),
            "key" => assert_eq!(
                address_key(text(d.get("value").unwrap())),
                text(&row.expect),
                "{}",
                row.name
            ),
            _ => panic!("unknown row {}", row.name),
        }
    }
}
#[test]
fn deadlines_restore_and_limits_choose_the_smaller() {
    use std::time::{Duration, Instant};
    assert!(remaining().is_none());
    {
        let _guard = activate(Some(Instant::now() - Duration::from_secs(1)));
        assert_eq!(remaining(), Some(Duration::ZERO));
        {
            let _guard = activate(None);
            assert!(remaining().is_none());
        }
        assert_eq!(remaining(), Some(Duration::ZERO));
    }
    assert!(remaining().is_none());
    let a = Rate {
        requests: 1,
        per_ns: 100,
    };
    let b = Rate {
        requests: 3,
        per_ns: 200,
    };
    let (limits, rates) = Limits {
        body_bytes: Some(80),
        timeout_ns: Some(200),
        rate: Some(a),
        file_bytes: None,
    }
    .effective(&Limits {
        body_bytes: Some(100),
        timeout_ns: Some(50),
        rate: Some(b),
        file_bytes: Some(30),
    });
    assert_eq!(
        limits,
        Limits {
            body_bytes: Some(80),
            timeout_ns: Some(50),
            rate: None,
            file_bytes: Some(30),
        }
    );
    assert_eq!(rates, vec![a, b]);
}
#[test]
fn ten_thousand_key_bound() {
    let mut bucket = Buckets::default();
    let rates = [Rate {
        requests: 1,
        per_ns: 1_000_000_000,
    }];
    for n in 0..10001 {
        bucket.take(&n.to_string(), &rates, 0);
    }
    assert_eq!(bucket.len(), 10000);
    assert_eq!(bucket.take("0", &rates, 0), 0);
}

#[test]
fn runtime_limits_need_positive_durations() {
    assert!(Limits::default().valid());
    assert!(!Limits {
        timeout_ns: Some(0),
        ..Default::default()
    }
    .valid());
    assert!(!Limits {
        rate: Some(Rate {
            requests: 3,
            per_ns: 0
        }),
        ..Default::default()
    }
    .valid());
}
