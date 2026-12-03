//! RM4.5 R3 item 4: the table and chart projection decoders of collab-types read their component
//! and dataset identities through the shared codec. This table pins the pre-consolidation outcome
//! of each site (the hand-written `expect_bytes` then `try_from_slice` chain): a value that is not
//! a byte string is a codec error that names the site's own shape, and a byte string of the wrong
//! width is `InvalidIdLength`. It was observed green on the hand-written decoders before the sites
//! moved.

use collab_codec::{encode, CborValue};
use collab_types::{ChartProjection, CollabError, TableProjection};

fn id16(byte: u8) -> CborValue {
    CborValue::Bytes(vec![byte; 16])
}

fn table_with(component: CborValue, dataset: CborValue) -> Vec<u8> {
    encode(&CborValue::Array(vec![
        component,
        dataset,
        CborValue::Array(Vec::new()),
        CborValue::Array(Vec::new()),
    ]))
    .unwrap()
}

fn chart_with(component: CborValue, dataset: CborValue) -> Vec<u8> {
    encode(&CborValue::Array(vec![
        component,
        dataset,
        CborValue::Text("label".into()),
        CborValue::Text("value".into()),
        CborValue::Array(Vec::new()),
    ]))
    .unwrap()
}

fn malformed(shape: &str) -> Vec<(CborValue, CollabError)> {
    let shape_error = CollabError::Codec(format!("invalid CBOR shape: {shape}"));
    vec![
        (CborValue::Text("x".into()), shape_error.clone()),
        (CborValue::Int(7), shape_error.clone()),
        (CborValue::Null, shape_error),
        (
            CborValue::Bytes(Vec::new()),
            CollabError::InvalidIdLength {
                expected: 16,
                actual: 0,
            },
        ),
        (
            CborValue::Bytes(vec![1; 15]),
            CollabError::InvalidIdLength {
                expected: 16,
                actual: 15,
            },
        ),
        (
            CborValue::Bytes(vec![1; 17]),
            CollabError::InvalidIdLength {
                expected: 16,
                actual: 17,
            },
        ),
    ]
}

#[test]
fn projection_decoders_keep_their_head_outcomes() {
    assert!(TableProjection::decode_v1(&table_with(id16(1), id16(2))).is_ok());
    assert!(ChartProjection::decode_v1(&chart_with(id16(1), id16(2))).is_ok());
    for (value, expected) in malformed("component-id") {
        assert_eq!(
            TableProjection::decode_v1(&table_with(value.clone(), id16(2))).unwrap_err(),
            expected,
            "table component-id"
        );
        assert_eq!(
            ChartProjection::decode_v1(&chart_with(value, id16(2))).unwrap_err(),
            expected,
            "chart component-id"
        );
    }
    for (value, expected) in malformed("dataset-id") {
        assert_eq!(
            TableProjection::decode_v1(&table_with(id16(1), value.clone())).unwrap_err(),
            expected,
            "table dataset-id"
        );
        assert_eq!(
            ChartProjection::decode_v1(&chart_with(id16(1), value)).unwrap_err(),
            expected,
            "chart dataset-id"
        );
    }
}
