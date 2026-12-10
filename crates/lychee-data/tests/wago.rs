use lychee_data::{
    Error, dbd,
    hotfix::decode_wago_fields,
    wago::{BuildFilter, UtcTimestamp},
};
use serde_json::{Value, json};

#[test]
fn build_numbers_use_explicit_endpoints_and_never_invent_branches() {
    let doc =
        dbd::parse("COLUMNS\nint ID\n\nBUILD 12.1.7.100-12.1.7.200, 12.1.7.200\n$id$ID<u32>\n")
            .unwrap();
    assert_eq!(
        doc.select_explicit_build_number(200).unwrap().0,
        [12, 1, 7, 200]
    );
    assert!(matches!(
        doc.select_explicit_build_number(199),
        Err(Error::Missing(_))
    ));
    assert!(doc.select(None, Some("200")).is_err());
    assert!(matches!(
        doc.select(None, Some("1.2.3.200")),
        Err(Error::Missing(_))
    ));
    let mut ambiguous = doc.clone();
    let mut other = doc.variants[0].clone();
    other.builds = vec![([1, 2, 3, 200], [1, 2, 3, 200])];
    ambiguous.variants.push(other);
    assert!(matches!(
        ambiguous.select_explicit_build_number(200),
        Err(Error::Invalid("ambiguous DBD build"))
    ));
    for s in [
        "0",
        "1.2.3.0",
        "1.2.3",
        "1.2.3.4.",
        "-1",
        "+1",
        "1..2.3",
        "4294967296",
    ] {
        assert!(s.parse::<BuildFilter>().is_err(), "{s}");
    }
    for s in ["71346", "1.60.1.71346"] {
        let b = s.parse::<BuildFilter>().unwrap();
        assert_eq!(b.number(), 71346);
        assert_eq!(serde_json::to_value(b).unwrap(), s);
    }
}

#[test]
fn spell_effect_cells_are_normalized_without_changing_raw_data() {
    let doc=dbd::parse("COLUMNS\nint ID\nfloat Power\nint Amount\nuint Unsigned\nstring Name\n\nBUILD 1.2.3.4\n$noninline,id$ID<8>\nPower\nAmount<8>[3]\nUnsigned<u64>\nName\n").unwrap();
    let schema = doc.select(None, Some("1.2.3.4")).unwrap();
    let cells = json!(["-1", "4000", ["0", "-2", "3"], "18446744073709551615", "ok"]);
    let raw = Value::String(cells.to_string());
    let expected =
        json!({"ID":-1,"Power":4000.0,"Amount":[0,-2,3],"Unsigned":u64::MAX,"Name":"ok"});
    assert_eq!(
        Value::Object(decode_wago_fields(&raw, 255, schema).unwrap()),
        expected
    );
    let mut omitted = cells.as_array().unwrap().clone();
    omitted.remove(0);
    assert_eq!(
        Value::Object(decode_wago_fields(&json!(omitted), 255, schema).unwrap()),
        expected
    );
    for text in ["NaN", "Infinity", "-Infinity", "1e999"] {
        let fields =
            decode_wago_fields(&json!({"power":text,"Amount":[null,"-1",0]}), 500, schema).unwrap();
        assert!(fields["Power"].is_null());
        assert_eq!(fields["ID"], 500);
        assert_eq!(fields["Amount"], json!([null, -1, 0]));
    }
    for raw in [
        json!([]),
        json!([4, "4000", ["0", "0", "4"], 1, "ok"]),
        json!({"ID":1}),
        json!({"Name":5}),
        json!({"Amount":[1,2]}),
        json!({"Amount":[1,128,3]}),
        json!({"Unsigned":"18446744073709551616"}),
        json!({"Unsigned":-1}),
        json!({"Power":"garbage"}),
        json!({"Unsigned":0.5}),
    ] {
        assert!(decode_wago_fields(&raw, 255, schema).is_err(), "{raw}");
    }
    let doc = dbd::parse("COLUMNS\nuint ID\n\nBUILD 1.2.3.4\n$id$ID<u8>\n").unwrap();
    let schema = &doc.variants[0].definition;
    assert!(decode_wago_fields(&json!([3]), 4, schema).is_err());
    assert!(decode_wago_fields(&json!([256]), 256, schema).is_err());
    assert!(decode_wago_fields(&json!([]), 4, schema).is_err());
}

#[test]
fn utc_bounds_validate_calendar_and_normalize_offsets() {
    for (input, utc) in [
        ("2024-02-29 23:59:59", "2024-02-29T23:59:59Z"),
        ("2000-03-01T00:00:00.5+01:01", "2000-02-29T22:59:00.500000Z"),
        ("1969-12-31T23:59:58-00:02", "1970-01-01T00:01:58Z"),
    ] {
        let parsed = input.parse::<UtcTimestamp>().unwrap();
        assert_eq!(parsed.to_string(), utc);
        assert_eq!(parsed, utc.parse().unwrap());
    }
    for bad in [
        "1900-02-29 00:00:00",
        "2023-02-29 00:00:00",
        "2023-04-31 00:00:00",
        "2020-13-01 00:00:00",
        "2024-01-01T24:01:02Z",
        "2024-01-01T01:60:00Z",
        "2024-01-01T01:02:60Z",
        "2024-01-01T01:02:03",
        "2024-01-01T01:02:03+24:00",
        "2024-01-01T01:02:03+00:60",
        "2024-01-01T01:02:03.Z",
    ] {
        assert!(bad.parse::<UtcTimestamp>().is_err(), "{bad}");
    }
}
