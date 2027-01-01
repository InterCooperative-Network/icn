//! Wire-format tests for `UtcTimestamp`: stored rows, UTC normalization and range checks.
use icn_time::utc::UtcTimestamp;

#[test]
fn historical_utc_rows_keep_precision_and_api_offset() -> Result<(), serde_json::Error> {
    let cases: &[(&str, i64, u32)] = &[
        ("1969-12-31T23:59:59.999999999Z", -1, 999999999),
        ("1970-01-01T00:00:00Z", 0, 0),
        ("2000-02-29T00:00:00.001Z", 951782400, 1000000),
        ("2024-02-29T23:59:59.123400Z", 1709251199, 123400000),
        ("2038-01-19T03:14:08Z", 2147483648, 0),
        ("-262143-01-01T00:00:00Z", -8334601228800, 0),
        (
            "+262142-12-31T23:59:59.999999999Z",
            8210266876799,
            999999999,
        ),
    ];
    for &(wire, seconds, nanos) in cases {
        let parsed: UtcTimestamp = serde_json::from_value(serde_json::json!(wire))?;
        assert_eq!(parsed.timestamp(), seconds, "{wire}");
        assert_eq!(parsed.utc().nanosecond(), nanos, "{wire}");
        assert_eq!(serde_json::to_string(&parsed)?, format!("\"{wire}\""));
        assert_eq!(
            parsed.to_rfc3339(),
            format!("{}+00:00", wire.trim_end_matches('Z'))
        );
    }
    Ok(())
}

#[test]
fn normalization_respects_utc_day_and_month() -> Result<(), serde_json::Error> {
    for (input, expected, sunday_zero) in [
        ("2024-03-01T00:30:00+01:00", "2024-02-29T23:30:00Z", 4),
        ("2023-12-31T23:00:00-01:00", "2024-01-01T00:00:00Z", 1),
        ("2024-03-02T23:00:00-01:00", "2024-03-03T00:00:00Z", 0),
    ] {
        let stamp: UtcTimestamp = serde_json::from_value(serde_json::json!(input))?;
        assert_eq!(serde_json::to_value(stamp)?, expected);
        assert_eq!(stamp.utc().weekday().number_days_from_sunday(), sunday_zero);
    }
    Ok(())
}

#[test]
fn reject_invalid_and_out_of_range_values() {
    for bad in [
        "",
        "1900-02-29T00:00:00Z",
        "2024-04-31T00:00:00Z",
        "2024-12-31T23:59:59",
        "+262143-01-01T00:00:00Z",
        "-262144-12-31T23:59:59Z",
    ] {
        assert!(
            serde_json::from_value::<UtcTimestamp>(serde_json::json!(bad)).is_err(),
            "{bad}"
        );
    }
    assert!(UtcTimestamp::from_timestamp(-8_334_601_228_801).is_none());
    assert!(UtcTimestamp::from_timestamp(8_210_266_876_800).is_none());
}
