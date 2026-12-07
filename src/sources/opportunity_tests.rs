use super::opportunities::*;
use serde_json::{json, Value};
fn now() -> chrono::DateTime<chrono::Utc> {
    "2026-12-07T10:00:00Z".parse().unwrap()
}
fn entry() -> Value {
    json!({"id":"sample", "project":"Project2", "kind":"free_mint", "what_is_free":"biaya mint",
    "deadline":null,"supply":null,"costs":"gas_only","official_url":"https://example.org/",
    "verification_url":"https://example.org/source","verified_at":"2026-12-07T09:00:00Z","verified_by":"local-reviewer"})
}
fn parse(entry: Value) -> Result<ValidatedCatalog, InputError> {
    parse_file(
        &serde_json::to_vec(&json!({"schema_version":1,"opportunities":[entry]})).unwrap(),
        now(),
    )
}

#[test]
fn valid_unknown_fields_remain_unknown_and_digit_label_is_trusted() {
    let c = parse(entry()).unwrap();
    let o = &c.entries()[0];
    assert_eq!(o.supply(), None);
    assert_eq!(o.deadline(), None);
    assert_eq!(o.display_name(), "Project2");
    assert!(o.current_errors(now(), Some(o.version_hash())).is_empty());
    assert!(o.costs().qualifier().contains("gas"));
}
#[test]
fn invalid_replacement_cannot_erase_a_previously_valid_catalog() {
    let active = parse(entry()).unwrap();
    for bytes in [
        b"{".as_slice(),
        b"null",
        b"\xff",
        b"{} {}",
        b"{\"schema_version\":1,\"schema_version\":1,\"opportunities\":[]}",
    ] {
        assert!(parse_file(bytes, now()).is_err());
        assert_eq!(active.entries().len(), 1);
    }
    let mut second = entry();
    second["costs"] = json!("unknown");
    let bytes =
        serde_json::to_vec(&json!({"schema_version":1,"opportunities":[entry(),second]})).unwrap();
    assert!(parse_file(&bytes, now()).is_err());
    assert_eq!(active.entries().len(), 1);
}
#[test]
fn rejects_bad_fields_types_missing_nullable_fields_and_duplicates() {
    for (key, bad) in [
        ("extra", json!(true)),
        ("deadline", json!("tomorrow")),
        ("deadline", json!("2026-12-08T10:00:00")),
        ("supply", json!("-1")),
        ("supply", json!("+1")),
        ("supply", json!("1.0")),
        ("supply", json!("18446744073709551616")),
        ("supply", json!(1)),
        ("costs", json!("maybe")),
        ("verified_at", json!("2026-12-07T10:05:00.001Z")),
        ("verified_by", json!("")),
        ("official_url", json!("http://example.org/")),
        ("official_url", json!("https://user:pass@example.org/")),
        ("official_url", json!("https://example.org/a\nb")),
        ("official_url", json!("https://é.test/")),
        ("what_is_free", json!("visit evil.test")),
        ("what_is_free", json!("**mint**")),
        ("what_is_free", json!("claim\u{202e}")),
        ("project", json!("Bad.Name")),
        ("project", json!("Unicodeé")),
        ("id", json!("bad id")),
    ] {
        let mut e = entry();
        e[key] = bad;
        assert!(parse(e).is_err(), "{key}");
    }
    for field in ["deadline", "supply", "costs", "verified_by", "official_url"] {
        let mut e = entry();
        e.as_object_mut().unwrap().remove(field);
        assert!(parse(e).is_err(), "{field}");
    }
    let e = serde_json::to_string(&entry())
        .unwrap()
        .replacen('{', "{\"id\":\"other\",", 1);
    assert!(parse_file(
        format!("{{\"schema_version\":1,\"opportunities\":[{e}]}}").as_bytes(),
        now()
    )
    .is_err());
    let b =
        serde_json::to_vec(&json!({"schema_version":1,"opportunities":[entry(),entry()]})).unwrap();
    assert!(parse_file(&b, now()).is_err());
}
#[test]
fn aliases_bounds_supply_zero_and_stage_currentness() {
    let mut e = entry();
    e["project"] = json!("Namaé");
    e["display_name_ascii"] = json!("Nama");
    e["supply"] = json!("0");
    let c = parse(e).unwrap();
    let o = &c.entries()[0];
    assert!(!o.current_errors(now(), Some(o.version_hash())).is_empty());
    let c = parse(entry()).unwrap();
    let o = &c.entries()[0];
    assert!(!o.current_errors(now(), None).is_empty());
    assert!(!o
        .current_errors(now() + chrono::TimeDelta::hours(24), Some(o.version_hash()))
        .is_empty());
    for n in [512, 513] {
        let u = format!("https://example.org/{}", "a".repeat(n - 20));
        assert_eq!(checked_https(&u, "url").is_ok(), n == 512);
    }
    assert!(parse_file(&vec![b' '; 128 * 1024 + 1], now()).is_err());
}
#[test]
fn normalized_versions_ignore_json_field_order_and_timestamp_offset() {
    let first = parse(entry()).unwrap();
    let mut e = entry();
    e["verified_at"] = json!("2026-12-07T16:00:00+07:00");
    assert_eq!(first.normalized_hash, parse(e).unwrap().normalized_hash);
}

#[test]
fn file_and_entry_bounds_are_whole_file_errors() {
    for (field, value) in [
        ("id", json!("a".repeat(65))),
        ("project", json!("a".repeat(81))),
        ("what_is_free", json!("a".repeat(161))),
        ("verified_notes", json!(vec!["valid"; 11])),
        ("verified_notes", json!(["a".repeat(241)])),
        ("verified_notes", json!(["read www.example.org"])),
        (
            "official_url",
            json!(format!("https://example.org/{}", "a".repeat(493))),
        ),
    ] {
        let mut e = entry();
        e[field] = value;
        assert!(parse(e).is_err(), "{field}");
    }
    let entries = (0..101)
        .map(|i| {
            let mut e = entry();
            e["id"] = json!(format!("entry-{i}"));
            e
        })
        .collect::<Vec<_>>();
    let bytes = serde_json::to_vec(&json!({"schema_version":1,"opportunities":entries})).unwrap();
    assert!(parse_file(&bytes, now()).is_err());
    for bytes in [
        b"{\"schema_version\":2,\"opportunities\":[]}".as_slice(),
        b"{\"schema_version\":1,\"opportunities\":[],\"extra\":true}",
        b"{\"schema_version\":1,\"opportunities\":[],\"opportunities\":[]}",
    ] {
        assert!(parse_file(bytes, now()).is_err());
    }
}
