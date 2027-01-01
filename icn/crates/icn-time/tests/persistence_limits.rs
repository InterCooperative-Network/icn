#![allow(clippy::unwrap_used)]

use icn_time::utc::{Duration, UtcTimestamp};
fn check(t: UtcTimestamp, bound: UtcTimestamp) {
    assert_eq!(t, bound);
    let json = serde_json::to_string(&t).unwrap();
    assert_eq!(serde_json::from_str::<UtcTimestamp>(&json).unwrap(), t);
    let bytes = bincode::serialize(&t).unwrap();
    assert_eq!(bincode::deserialize::<UtcTimestamp>(&bytes).unwrap(), t);
}
#[test]
fn upper_bound() {
    check(UtcTimestamp::MAX + Duration::seconds(1), UtcTimestamp::MAX);
}
#[test]
fn lower_bound() {
    let min = UtcTimestamp::from_timestamp(-8_334_601_228_800).unwrap();
    check(min - Duration::nanoseconds(1), min);
}
#[test]
fn extreme_addition() {
    check(UtcTimestamp::MAX + Duration::MAX, UtcTimestamp::MAX);
    let min = UtcTimestamp::from_timestamp(-8_334_601_228_800).unwrap();
    check(UtcTimestamp::EPOCH + Duration::MIN, min);
}
#[test]
fn extreme_subtraction() {
    check(UtcTimestamp::EPOCH - Duration::MIN, UtcTimestamp::MAX);
    let min = UtcTimestamp::from_timestamp(-8_334_601_228_800).unwrap();
    check(UtcTimestamp::EPOCH - Duration::MAX, min);
}
#[test]
fn in_range_is_exact() {
    let ns = Duration::nanoseconds(1);
    let min = UtcTimestamp::from_timestamp(-8_334_601_228_800).unwrap();
    check(min + ns - ns, min);
    check(UtcTimestamp::MAX - ns + ns, UtcTimestamp::MAX);
    check(UtcTimestamp::EPOCH - ns + ns, UtcTimestamp::EPOCH);
}
