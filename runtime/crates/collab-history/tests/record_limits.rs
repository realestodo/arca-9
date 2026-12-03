//! RM4.7 T1 section 1 (SPEC-005 section 18, now normative): the limits of `InsertRun` and
//! `DeleteAtoms` are enforced at the change admission. The refusing side is pinned by the unit tests
//! of `collab-history` (`max_insert_run_bytes` and `max_delete_intervals`, one past the limit); this
//! file pins the admitting side at exactly the limit, on decode, which is where a remote change is
//! judged. 256 KiB of UTF-8 is at most 262,144 scalars (a scalar takes at least one byte), so the
//! byte limit also enforces the scalar limit of section 18.

use collab_history::{ChangeBody, ChangeBodyInit, ChangeRecord};
use collab_types::{
    ActorId, AtomInterval, AtomRef, ChangeMetadata, CollabError, DocumentId, LimitKind, Operation,
    OperationId, ScopeId, TextDeleteAtoms, TextId, TextInsertRun, TransactionId,
};

const MAX_INSERT_RUN_BYTES: usize = 256 * 1024;
const MAX_SCALARS_PER_RUN: usize = 262_144;
const MAX_DELETE_INTERVALS: u32 = 4096;

fn text_id() -> TextId {
    TextId::from_bytes([3; 16])
}

fn body(operation: Operation) -> ChangeBody {
    ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::default(),
        scope_id: ScopeId::default(),
        actor_id: ActorId::from_bytes([9; 16]),
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![operation],
    })
    .unwrap()
}

fn insert_of(utf8: Vec<u8>) -> Operation {
    Operation::TextInsertRun(TextInsertRun {
        text_id: text_id(),
        left_origin: AtomRef::Start,
        right_origin: AtomRef::End,
        utf8,
    })
}

fn limit_of(result: Result<ChangeRecord, CollabError>) -> Option<(LimitKind, u64)> {
    match result {
        Err(CollabError::LimitExceeded { limit, maximum, .. }) => Some((limit, maximum)),
        _ => None,
    }
}

#[test]
fn an_insert_run_of_exactly_256_kib_is_admitted_and_one_byte_more_is_refused() {
    let at_limit = body(insert_of(vec![b'x'; MAX_INSERT_RUN_BYTES]))
        .canonical_bytes()
        .unwrap();
    let record = ChangeRecord::decode(&at_limit).expect("256 KiB of UTF-8 is admitted");
    assert_eq!(record.body().operations().len(), 1);

    let over = body(insert_of(vec![b'x'; MAX_INSERT_RUN_BYTES + 1]))
        .canonical_bytes()
        .unwrap();
    assert_eq!(
        limit_of(ChangeRecord::decode(&over)),
        Some((LimitKind::InsertRunBytes, MAX_INSERT_RUN_BYTES as u64))
    );
}

#[test]
fn a_run_of_262144_scalars_is_admitted_and_it_is_the_byte_limit_that_caps_the_scalars() {
    // One byte per scalar: the byte limit and the scalar limit coincide.
    let ascii = body(insert_of(vec![b'a'; MAX_SCALARS_PER_RUN]))
        .canonical_bytes()
        .unwrap();
    let record = ChangeRecord::decode(&ascii).expect("262,144 scalars of one byte are admitted");
    let Operation::TextInsertRun(insert) = &record.body().operations()[0] else {
        panic!("an insert run");
    };
    assert_eq!(insert.text().unwrap().chars().count(), MAX_SCALARS_PER_RUN);
    // Wider scalars reach the byte limit with fewer scalars, so no run can exceed the scalar limit.
    let wide = "\u{20ac}".repeat(MAX_INSERT_RUN_BYTES / 3);
    assert!(wide.len() <= MAX_INSERT_RUN_BYTES);
    let bytes = body(insert_of(wide.into_bytes()))
        .canonical_bytes()
        .unwrap();
    assert!(ChangeRecord::decode(&bytes).is_ok());
}

fn deletion(intervals: u32) -> Operation {
    let run_id = OperationId::new(ActorId::from_bytes([1; 16]), 1, 0).unwrap();
    Operation::TextDeleteAtoms(TextDeleteAtoms {
        text_id: text_id(),
        intervals: (0..intervals)
            .map(|index| AtomInterval {
                run_id,
                start_scalar: index * 2,
                scalar_count: 1,
            })
            .collect(),
    })
}

#[test]
fn a_delete_of_exactly_4096_intervals_is_admitted_and_4097_are_refused() {
    let at_limit = body(deletion(MAX_DELETE_INTERVALS))
        .canonical_bytes()
        .unwrap();
    let record = ChangeRecord::decode(&at_limit).expect("4,096 intervals are admitted");
    let Operation::TextDeleteAtoms(delete) = &record.body().operations()[0] else {
        panic!("a delete");
    };
    assert_eq!(delete.intervals.len(), MAX_DELETE_INTERVALS as usize);

    let over = body(deletion(MAX_DELETE_INTERVALS + 1))
        .canonical_bytes()
        .unwrap();
    assert_eq!(
        limit_of(ChangeRecord::decode(&over)),
        Some((LimitKind::DeleteIntervals, u64::from(MAX_DELETE_INTERVALS)))
    );
}
