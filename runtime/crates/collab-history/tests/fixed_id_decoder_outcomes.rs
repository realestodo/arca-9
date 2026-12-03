//! RM4.5 R3 item 4: the fixed-width identifier decoders of collab-history are consolidated onto
//! the shared codec in collab-types. This table pins the pre-consolidation outcome of every site
//! (the hand-written `expect_bytes` then `try_from_slice` chain): a value that is not a byte string
//! is a codec error that names the site's own shape, and a byte string of the wrong width is
//! `InvalidIdLength`. The table was observed green on the hand-written decoders before the sites
//! moved, and it must stay green after.

use collab_codec::{encode, CborValue};
use collab_history::ChangeBody;
use collab_types::CollabError;

fn bytes(len: usize, byte: u8) -> CborValue {
    CborValue::Bytes(vec![byte; len])
}

fn text(value: &str) -> CborValue {
    CborValue::Text(value.into())
}

fn int(value: i128) -> CborValue {
    CborValue::Int(value)
}

fn array(items: Vec<CborValue>) -> CborValue {
    CborValue::Array(items)
}

fn id16(byte: u8) -> CborValue {
    bytes(16, byte)
}

fn merge_barrier() -> CborValue {
    array(vec![int(0), CborValue::Null])
}

/// A well-formed change body whose operations are `operations`.
fn change(operations: Vec<CborValue>) -> Vec<CborValue> {
    vec![
        int(2),
        id16(1),
        id16(2),
        id16(3),
        int(1),
        array(Vec::new()),
        id16(8),
        CborValue::Map(Vec::new()),
        array(operations),
    ]
}

fn decode(body: Vec<CborValue>) -> Result<ChangeBody, CollabError> {
    ChangeBody::decode_canonical(&encode(&array(body)).unwrap())
}

fn shape_error(shape: &str) -> CollabError {
    CollabError::Codec(format!("invalid CBOR shape: {shape}"))
}

fn length_error(expected: usize, actual: usize) -> CollabError {
    CollabError::InvalidIdLength { expected, actual }
}

/// A site: the shape name it reports, the identifier width, and a builder that places the
/// malformed element at the site of an otherwise valid change.
struct Site {
    name: &'static str,
    shape: &'static str,
    width: usize,
    build: fn(CborValue) -> Vec<CborValue>,
}

fn operation_change(operation: CborValue) -> Vec<CborValue> {
    change(vec![operation])
}

fn insert_run(text_id: CborValue) -> Vec<CborValue> {
    operation_change(array(vec![
        int(32),
        array(vec![
            text_id,
            array(vec![int(0)]),
            array(vec![int(1)]),
            CborValue::Bytes(b"x".to_vec()),
        ]),
    ]))
}

fn delete_atoms(text_id: CborValue) -> Vec<CborValue> {
    operation_change(array(vec![
        int(33),
        array(vec![
            text_id,
            array(vec![array(vec![
                array(vec![id16(4), int(1), int(0)]),
                int(0),
                int(1),
            ])]),
        ]),
    ]))
}

fn anchor(byte: u8) -> CborValue {
    array(vec![
        id16(byte),
        array(vec![int(0)]),
        array(vec![int(1)]),
        int(0),
    ])
}

fn mark_span(text_id: CborValue) -> Vec<CborValue> {
    operation_change(array(vec![
        int(34),
        array(vec![
            text_id,
            anchor(0x42),
            anchor(0x42),
            text("core.bold"),
            array(vec![int(1), CborValue::Bool(true)]),
            int(0),
            CborValue::Null,
            CborValue::Null,
        ]),
    ]))
}

fn placement_op(component_id: CborValue, action: CborValue) -> Vec<CborValue> {
    operation_change(array(vec![int(128), array(vec![component_id, action])]))
}

fn set_field(component_id: CborValue) -> Vec<CborValue> {
    operation_change(array(vec![
        int(130),
        array(vec![
            component_id,
            text("title"),
            CborValue::Null,
            array(vec![int(0)]),
        ]),
    ]))
}

fn create_with_reference(scope: CborValue, component: CborValue) -> Vec<CborValue> {
    operation_change(array(vec![
        int(129),
        array(vec![
            array(vec![text("com.example.card"), int(1), bytes(32, 7)]),
            CborValue::Map(Vec::new()),
            CborValue::Map(vec![(text("source"), array(vec![scope, component]))]),
        ]),
    ]))
}

fn sites() -> Vec<Site> {
    vec![
        Site {
            name: "change document-id",
            shape: "document-id",
            width: 16,
            build: |bad| {
                let mut body = change(vec![merge_barrier()]);
                body[1] = bad;
                body
            },
        },
        Site {
            name: "change scope-id",
            shape: "scope-id",
            width: 16,
            build: |bad| {
                let mut body = change(vec![merge_barrier()]);
                body[2] = bad;
                body
            },
        },
        Site {
            name: "change actor-id",
            shape: "actor-id",
            width: 16,
            build: |bad| {
                let mut body = change(vec![merge_barrier()]);
                body[3] = bad;
                body
            },
        },
        Site {
            name: "change dependency",
            shape: "dependency",
            width: 32,
            build: |bad| {
                let mut body = change(vec![merge_barrier()]);
                body[5] = array(vec![bad]);
                body
            },
        },
        Site {
            name: "change transaction-id",
            shape: "transaction-id",
            width: 16,
            build: |bad| {
                let mut body = change(vec![merge_barrier()]);
                body[6] = bad;
                body
            },
        },
        Site {
            name: "operation 32 text-id",
            shape: "text-id",
            width: 16,
            build: insert_run,
        },
        Site {
            name: "operation 33 text-id",
            shape: "text-id",
            width: 16,
            build: delete_atoms,
        },
        Site {
            name: "operation 34 text-id",
            shape: "text-id",
            width: 16,
            build: mark_span,
        },
        Site {
            name: "operation 128 component-id",
            shape: "component-id",
            width: 16,
            build: |bad| placement_op(bad, array(vec![int(2)])),
        },
        Site {
            name: "operation 128 placement-target-parent",
            shape: "placement-target-parent",
            width: 16,
            build: |bad| {
                placement_op(
                    id16(9),
                    array(vec![
                        int(0),
                        array(vec![int(1), bad, text("children")]),
                        array(vec![int(0)]),
                        array(vec![int(1)]),
                    ]),
                )
            },
        },
        Site {
            name: "operation 129 target-scope",
            shape: "target-scope",
            width: 16,
            build: |bad| create_with_reference(bad, id16(6)),
        },
        Site {
            name: "operation 129 target-component",
            shape: "target-component",
            width: 16,
            build: |bad| create_with_reference(id16(5), bad),
        },
        Site {
            name: "operation 130 component-id",
            shape: "component-id",
            width: 16,
            build: set_field,
        },
    ]
}

#[test]
fn fixed_id_decoders_of_collab_history_keep_their_head_outcomes() {
    for site in sites() {
        // Control: the site accepts a well-formed identifier of its width.
        let good = bytes(site.width, 0x42);
        assert!(
            decode((site.build)(good)).is_ok(),
            "{}: the control change must decode",
            site.name
        );
        for (case, malformed, expected) in [
            ("text", text("x"), shape_error(site.shape)),
            ("integer", int(7), shape_error(site.shape)),
            ("null", CborValue::Null, shape_error(site.shape)),
            ("empty", bytes(0, 0), length_error(site.width, 0)),
            (
                "one short",
                bytes(site.width - 1, 1),
                length_error(site.width, site.width - 1),
            ),
            (
                "one long",
                bytes(site.width + 1, 1),
                length_error(site.width, site.width + 1),
            ),
            (
                "double width",
                bytes(site.width * 2, 1),
                length_error(site.width, site.width * 2),
            ),
        ] {
            assert_eq!(
                decode((site.build)(malformed)).unwrap_err(),
                expected,
                "{} with a {case} element",
                site.name
            );
        }
    }
}

#[test]
fn a_dependency_that_is_not_ascending_keeps_its_structural_refusal() {
    // The dependency rule that follows the identifier decoding is unchanged by the consolidation.
    let mut body = change(vec![merge_barrier()]);
    body[5] = array(vec![bytes(32, 9), bytes(32, 3)]);
    assert!(matches!(decode(body), Err(CollabError::Structural(_))));
}
