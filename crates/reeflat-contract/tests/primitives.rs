use reeflat_contract::{ExactDecimal, Fault, Hlc, canonical_json, ordered_id, sha256};
use serde_json::json;

#[test]
fn decimal_strings_never_round() {
    let decimal = |text: &str| text.parse::<ExactDecimal>().unwrap();
    assert_eq!(decimal("-00.000").to_string(), "0");
    let amount = decimal("009007199254740993.00000000000000000100");
    assert_eq!(
        serde_json::to_value(&amount).unwrap(),
        "9007199254740993.000000000000000001"
    );
    assert!(amount > decimal("9007199254740993"));
    assert_eq!(
        (amount - decimal("9007199254740993")).to_string(),
        "0.000000000000000001"
    );
    assert_eq!(
        ["0.1", "0.2", "-0.3"]
            .map(decimal)
            .into_iter()
            .sum::<ExactDecimal>()
            .to_string(),
        "0"
    );
    for input in ["1.", ".2", "1e2", "-", "NaN", "1.2.3", "1_2", " 7"] {
        assert_eq!(input.parse::<ExactDecimal>(), Err(Fault::Invalid));
    }
    assert!(serde_json::from_str::<ExactDecimal>("0.1").is_err());
}

#[test]
fn canonical_unicode_order_and_digest() {
    let first = json!({"𐀀":[{"z":-0.0,"a":true}],"\u{e000}":null});
    let second = json!({"\u{e000}":null,"𐀀":[{"a":true,"z":0}]});
    assert_ne!(canonical_json(&first), canonical_json(&second));
    assert_eq!(
        canonical_json(&first).unwrap(),
        "{\"𐀀\":[{\"a\":true,\"z\":-0.0}],\"\u{e000}\":null}".as_bytes()
    );
    assert_eq!(
        sha256(canonical_json(&json!({"b":2,"a":1})).unwrap().as_slice()).unwrap(),
        "43258cff783fe7036d8a43033f830adfc60ec037382473548ac742b888292777"
    );
}

#[test]
fn logical_clock_with_rollback_and_remote_ties() {
    let mut clock = Hlc::new("a".into());
    let first = clock.advance(100, None).unwrap();
    assert!(clock.advance(1, None).unwrap() > first);
    let remote = Hlc {
        wall_ms: 100,
        logical: 1,
        node_id: "b".into(),
    };
    assert!(remote > clock);
    assert_eq!(clock.advance(90, Some(&remote)).unwrap().logical, 2);
    assert_eq!(clock.advance(101, None).unwrap().logical, 0);
    let last = clock.tick().unwrap();
    assert!(clock.observe(&last).unwrap() > last);
    clock.wall_ms = u64::MAX;
    clock.logical = u32::MAX;
    assert_eq!(clock.tick(), Err(Fault::ClockExhausted));
    let ids: Vec<_> = (0..500).map(|_| ordered_id().unwrap()).collect();
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
}
