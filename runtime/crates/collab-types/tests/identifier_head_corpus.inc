// Malformed and boundary CBOR inputs for the identifier decoder outcome tables
// (RM4.2 item 3). This file is included, not compiled on its own, by the test
// modules of collab-types, collab-snapshot, and collab-text. Each site's HEAD
// outcome table (ea5f80a) names these cases, so every site is pinned over the
// same inputs. The including module must have `CborValue`, `Result`, and the
// site's `anchor_association_from_u64` and outcome decoders in scope, and the
// shared helpers below resolve those names at the including module.

fn rm42_b16() -> CborValue {
    CborValue::Bytes(vec![0x11; 16])
}
fn rm42_b15() -> CborValue {
    CborValue::Bytes(vec![0x11; 15])
}
fn rm42_op() -> CborValue {
    CborValue::Array(vec![rm42_b16(), CborValue::Int(3), CborValue::Int(1)])
}
fn rm42_atom() -> CborValue {
    CborValue::Array(vec![rm42_op(), CborValue::Int(4)])
}
fn rm42_cases() -> Vec<(&'static str, CborValue)> {
    let i = CborValue::Int;
    vec![
        ("int", i(1)),
        ("int-zero", i(0)),
        ("int-two", i(2)),
        ("int-negative", i(-1)),
        ("int-u64-max", i(u64::MAX as i128)),
        ("text", CborValue::Text("x".into())),
        ("empty", CborValue::Array(vec![])),
        ("ref-start", CborValue::Array(vec![i(0)])),
        ("ref-end", CborValue::Array(vec![i(1)])),
        ("ref-start-extra", CborValue::Array(vec![i(0), i(0)])),
        ("ref-tag2-only", CborValue::Array(vec![i(2)])),
        ("ref-tag2-valid", CborValue::Array(vec![i(2), rm42_atom()])),
        (
            "ref-tag2-three",
            CborValue::Array(vec![i(2), rm42_atom(), i(0)]),
        ),
        (
            "ref-tag2-four",
            CborValue::Array(vec![i(2), rm42_atom(), i(0), i(0)]),
        ),
        ("ref-unknown-tag", CborValue::Array(vec![i(9)])),
        (
            "ref-text-tag",
            CborValue::Array(vec![CborValue::Text("x".into())]),
        ),
        ("ref-tag2-atom-int", CborValue::Array(vec![i(2), i(5)])),
        (
            "ref-tag2-atom-offset-overflow",
            CborValue::Array(vec![i(2), CborValue::Array(vec![rm42_op(), i(4294967296)])]),
        ),
        (
            "ref-tag2-atom-max",
            CborValue::Array(vec![i(2), CborValue::Array(vec![rm42_op(), i(u32::MAX as i128)])]),
        ),
        (
            "ref-tag2-atom-both-bad",
            CborValue::Array(vec![
                i(2),
                CborValue::Array(vec![
                    CborValue::Array(vec![rm42_b15(), i(3), i(1)]),
                    i(4294967296),
                ]),
            ]),
        ),
        (
            "ref-tag2-atom-run-bad-len",
            CborValue::Array(vec![
                i(2),
                CborValue::Array(vec![rm42_b15(), i(3), i(1), i(4)]),
            ]),
        ),
        ("atom-valid", rm42_atom()),
        (
            "atom-scalar-max",
            CborValue::Array(vec![rm42_op(), i(u32::MAX as i128)]),
        ),
        ("atom-empty", CborValue::Array(vec![])),
        ("atom-one", CborValue::Array(vec![rm42_op()])),
        ("atom-three", CborValue::Array(vec![rm42_op(), i(4), i(4)])),
        (
            "atom-scalar-overflow",
            CborValue::Array(vec![rm42_op(), i(4294967296)]),
        ),
        (
            "atom-scalar-negative",
            CborValue::Array(vec![rm42_op(), i(-1)]),
        ),
        ("atom-run-int", CborValue::Array(vec![i(5), i(4)])),
        (
            "atom-run-short-actor",
            CborValue::Array(vec![CborValue::Array(vec![rm42_b15(), i(3), i(1)]), i(4)]),
        ),
        (
            "atom-both-bad",
            CborValue::Array(vec![
                CborValue::Array(vec![rm42_b15(), i(3), i(1)]),
                i(4294967296),
            ]),
        ),
        ("op-valid", rm42_op()),
        ("op-empty", CborValue::Array(vec![])),
        ("op-two", CborValue::Array(vec![rm42_b16(), i(3)])),
        (
            "op-four",
            CborValue::Array(vec![rm42_b16(), i(3), i(1), i(0)]),
        ),
        (
            "op-seq-zero",
            CborValue::Array(vec![rm42_b16(), i(0), i(0)]),
        ),
        (
            "op-index-overflow",
            CborValue::Array(vec![rm42_b16(), i(1), i(4294967296)]),
        ),
        (
            "op-actor-15",
            CborValue::Array(vec![rm42_b15(), i(1), i(0)]),
        ),
        ("op-actor-int", CborValue::Array(vec![i(7), i(1), i(0)])),
        (
            "op-seq-text",
            CborValue::Array(vec![rm42_b16(), CborValue::Text("s".into()), i(0)]),
        ),
        (
            "op-seq-negative",
            CborValue::Array(vec![rm42_b16(), i(-3), i(0)]),
        ),
        (
            "op-seq-max",
            CborValue::Array(vec![rm42_b16(), i(u64::MAX as i128), i(u32::MAX as i128)]),
        ),
        ("block-start", CborValue::Array(vec![i(0)])),
        ("block-end", CborValue::Array(vec![i(1)])),
        ("block-component", CborValue::Array(vec![i(2), rm42_b16()])),
        (
            "block-component-15",
            CborValue::Array(vec![i(2), rm42_b15()]),
        ),
        ("block-component-int", CborValue::Array(vec![i(2), i(4)])),
        ("block-tag2-only", CborValue::Array(vec![i(2)])),
        ("block-empty", CborValue::Array(vec![])),
        (
            "block-three",
            CborValue::Array(vec![i(2), rm42_b16(), i(0)]),
        ),
        ("block-unknown", CborValue::Array(vec![i(3)])),
        (
            "anchor-valid",
            CborValue::Array(vec![
                rm42_b16(),
                CborValue::Array(vec![i(0)]),
                CborValue::Array(vec![i(1)]),
                i(0),
            ]),
        ),
        (
            "anchor-assoc-2",
            CborValue::Array(vec![
                rm42_b16(),
                CborValue::Array(vec![i(0)]),
                CborValue::Array(vec![i(1)]),
                i(2),
            ]),
        ),
        (
            "anchor-text-15",
            CborValue::Array(vec![
                rm42_b15(),
                CborValue::Array(vec![i(0)]),
                CborValue::Array(vec![i(1)]),
                i(0),
            ]),
        ),
        (
            "anchor-three",
            CborValue::Array(vec![
                rm42_b16(),
                CborValue::Array(vec![i(0)]),
                CborValue::Array(vec![i(1)]),
            ]),
        ),
        ("anchor-empty", CborValue::Array(vec![])),
        (
            "anchor-left-int",
            CborValue::Array(vec![rm42_b16(), i(0), CborValue::Array(vec![i(1)]), i(0)]),
        ),
        (
            "anchor-left-empty",
            CborValue::Array(vec![
                rm42_b16(),
                CborValue::Array(vec![]),
                CborValue::Array(vec![i(1)]),
                i(0),
            ]),
        ),
        (
            "anchor-right-empty",
            CborValue::Array(vec![
                rm42_b16(),
                CborValue::Array(vec![i(0)]),
                CborValue::Array(vec![]),
                i(0),
            ]),
        ),
        (
            "anchor-left-len3",
            CborValue::Array(vec![
                rm42_b16(),
                CborValue::Array(vec![i(0), i(0), i(0)]),
                CborValue::Array(vec![i(1)]),
                i(0),
            ]),
        ),
        (
            "anchor-left-atom-both-bad",
            CborValue::Array(vec![
                rm42_b16(),
                CborValue::Array(vec![
                    i(2),
                    CborValue::Array(vec![
                        CborValue::Array(vec![rm42_b15(), i(3), i(1)]),
                        i(4294967296),
                    ]),
                ]),
                CborValue::Array(vec![i(1)]),
                i(0),
            ]),
        ),
        (
            "anchor-assoc-text",
            CborValue::Array(vec![
                rm42_b16(),
                CborValue::Array(vec![i(0)]),
                CborValue::Array(vec![i(1)]),
                CborValue::Text("a".into()),
            ]),
        ),
    ]
}

fn outcome<T: std::fmt::Debug>(result: Result<T>) -> String {
    match result {
        Ok(value) => format!("Ok({value:?})"),
        Err(error) => format!("Err({error:?})"),
    }
}

/// Decodes a CBOR value as an anchor association through the calling module's
/// `anchor_association_from_u64`, with the same shape check every site performs.
fn rm42_assoc(value: CborValue) -> Result<impl std::fmt::Debug> {
    anchor_association_from_u64(collab_codec::expect_u64(value, "anchor-association")?)
}

/// Asserts that every (family, case) pair produced by a site matches its HEAD
/// outcome row, and that the table has exactly the rows the site produces.
fn assert_head_outcomes(
    site: &str,
    head: &[(&str, &str, &str)],
    produce: impl Fn(CborValue) -> Vec<(&'static str, String)>,
) {
    let mut mismatches = Vec::new();
    let mut checked = 0;
    for (case, value) in rm42_cases() {
        for (family, actual) in produce(value) {
            checked += 1;
            match head.iter().find(|(f, c, _)| *f == family && *c == case) {
                Some((_, _, expected)) if *expected == actual => {}
                Some((_, _, expected)) => {
                    mismatches.push(format!("{site} {family}/{case}: head={expected} now={actual}"))
                }
                None => mismatches.push(format!("{site} {family}/{case}: no HEAD row")),
            }
        }
    }
    assert_eq!(
        checked,
        head.len(),
        "{site}: produced rows and HEAD table rows differ in number"
    );
    assert!(
        mismatches.is_empty(),
        "{site} decoder outcomes differ from HEAD:\n{}",
        mismatches.join("\n")
    );
}
