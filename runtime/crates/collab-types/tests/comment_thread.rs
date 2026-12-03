//! The canonical shape of a comment thread (ADR-0024 decision 5).

use collab_types::{
    ActorId, AnchorAssociation, AtomRef, CollabError, CommentCreate, CommentId, CommentMessage,
    CommentStatus, CommentThread, MetadataValue, OperationId, RegisterApplied, TextAnchor, TextId,
    TextRange,
};

fn op(actor: u8, sequence: u64, index: u32) -> OperationId {
    OperationId::new(ActorId::from_bytes([actor; 16]), sequence, index).unwrap()
}

fn range(text: u8) -> TextRange {
    let anchor = TextAnchor {
        text_id: TextId::from_bytes([text; 16]),
        left: AtomRef::Start,
        right: AtomRef::End,
        association: AnchorAssociation::BeforeConcurrent,
    };
    TextRange {
        start: anchor,
        end: anchor,
    }
}

fn message(body: &str) -> CommentMessage {
    CommentMessage {
        author: MetadataValue::Text("ana".into()),
        body: body.into(),
    }
}

fn thread(
    status: Vec<(OperationId, CommentStatus)>,
    messages: Vec<(OperationId, CommentMessage)>,
) -> Result<CommentThread, CollabError> {
    let creating = messages.first().map_or(op(1, 1, 0), |(id, _)| *id);
    CommentThread::new(
        CommentId::from_bytes([1; 16]),
        creating,
        range(5),
        status,
        messages,
        None,
        MetadataValue::Text("ana".into()),
    )
}

#[test]
fn a_created_thread_holds_one_message_and_one_status_candidate_of_the_creating_operation() {
    let creating = op(1, 1, 0);
    let create = CommentCreate {
        anchor: range(5),
        status: CommentStatus::Open,
        message: message("look"),
        quoted_context: None,
        created_by: MetadataValue::Text("ana".into()),
    };
    let thread = create
        .thread(CommentId::from_bytes([1; 16]), creating)
        .unwrap();
    assert_eq!(thread.messages(), &[(creating, message("look"))]);
    assert_eq!(thread.status(), CommentStatus::Open);
    assert_eq!(thread.status_register().candidate_count(), 1);
    assert_eq!(thread.status_register().visible_operation_id(), creating);
    assert_eq!(thread.operation_ids(), vec![creating]);
}

#[test]
fn the_visible_status_is_the_candidate_with_the_greatest_operation_id() {
    let lower = op(1, 1, 0);
    let greater = op(2, 1, 0);
    let thread = thread(
        vec![
            (lower, CommentStatus::Resolved),
            (greater, CommentStatus::Open),
        ],
        vec![(lower, message("look"))],
    )
    .unwrap();
    assert_eq!(thread.status(), CommentStatus::Open);
    assert_eq!(thread.operation_ids(), vec![lower, greater]);
}

#[test]
fn the_constructor_refuses_each_malformed_list() {
    let a = op(1, 1, 0);
    let b = op(2, 1, 0);
    let open = |id| vec![(id, CommentStatus::Open)];
    // No message, and an empty body.
    assert_eq!(thread(open(a), vec![]), Err(CollabError::InvalidRange));
    assert_eq!(
        thread(open(a), vec![(a, message(""))]),
        Err(CollabError::InvalidRange)
    );
    // Messages out of order, and one OperationId twice.
    assert!(matches!(
        thread(open(a), vec![(b, message("x")), (a, message("y"))]),
        Err(CollabError::Structural(_))
    ));
    assert!(matches!(
        thread(open(a), vec![(a, message("x")), (a, message("y"))]),
        Err(CollabError::Structural(_))
    ));
    // No status candidate, and status candidates out of order.
    assert!(matches!(
        thread(vec![], vec![(a, message("x"))]),
        Err(CollabError::Structural(_))
    ));
    assert!(matches!(
        thread(
            vec![(b, CommentStatus::Open), (a, CommentStatus::Resolved)],
            vec![(a, message("x"))]
        ),
        Err(CollabError::Structural(_))
    ));
    // An anchor on two texts.
    let mut two_texts = range(5);
    two_texts.end.text_id = TextId::from_bytes([6; 16]);
    assert_eq!(
        CommentThread::new(
            CommentId::from_bytes([1; 16]),
            a,
            two_texts,
            open(a),
            vec![(a, message("x"))],
            None,
            MetadataValue::Text("ana".into()),
        ),
        Err(CollabError::InvalidRange)
    );
}

#[test]
fn the_creating_operation_must_be_one_of_the_messages() {
    let a = op(1, 1, 0);
    let b = op(2, 1, 0);
    let result = CommentThread::new(
        CommentId::from_bytes([1; 16]),
        b,
        range(5),
        vec![(a, CommentStatus::Open)],
        vec![(a, message("x"))],
        None,
        MetadataValue::Text("ana".into()),
    );
    assert!(matches!(result, Err(CollabError::Structural(_))));
    let thread = thread(vec![(a, CommentStatus::Open)], vec![(a, message("x"))]).unwrap();
    assert_eq!(thread.creating_operation(), a);
}

#[test]
fn replies_are_kept_sorted_and_redelivery_is_a_no_op() {
    let create = op(2, 1, 0);
    let lower = op(1, 1, 0);
    let greater = op(3, 1, 0);
    let mut thread = thread(
        vec![(create, CommentStatus::Open)],
        vec![(create, message("first"))],
    )
    .unwrap();
    let before = thread.canonical_fragment().unwrap();
    assert_eq!(thread.append_message(greater, message("third")), Ok(true));
    assert_eq!(thread.append_message(lower, message("second")), Ok(true));
    assert_eq!(
        thread.messages(),
        &[
            (lower, message("second")),
            (create, message("first")),
            (greater, message("third"))
        ]
    );
    assert_eq!(thread.creating_operation(), create);
    assert_eq!(thread.operation_ids(), vec![lower, create, greater]);
    // Redelivery, a conflicting redelivery, and an empty body.
    assert_eq!(thread.append_message(lower, message("second")), Ok(false));
    assert!(matches!(
        thread.append_message(lower, message("other")),
        Err(CollabError::Structural(_))
    ));
    assert_eq!(
        thread.append_message(op(4, 1, 0), message("")),
        Err(CollabError::InvalidRange)
    );
    assert_eq!(thread.messages().len(), 3);
    // The canonical bytes follow the mutation.
    let after = thread.canonical_fragment().unwrap();
    assert_ne!(before, after);
}

#[test]
fn the_status_register_follows_rule_r2() {
    let create = op(1, 1, 0);
    let resolve = op(2, 1, 0);
    let reopen = op(3, 1, 0);
    let settle = op(4, 1, 0);
    // `create` precedes every other operation; `settle` follows all; `resolve` and `reopen` are
    // concurrent.
    let hb = |left: OperationId, right: OperationId| {
        left != right && (left == create || right == settle)
    };
    let mut thread = thread(
        vec![(create, CommentStatus::Open)],
        vec![(create, message("first"))],
    )
    .unwrap();
    assert_eq!(
        thread.set_status(resolve, CommentStatus::Resolved, hb),
        Ok(RegisterApplied::Applied {
            visible_changed: true
        })
    );
    assert_eq!(thread.status_register().candidate_count(), 1);
    assert_eq!(
        thread.set_status(reopen, CommentStatus::Open, hb),
        Ok(RegisterApplied::Applied {
            visible_changed: true
        })
    );
    assert_eq!(thread.status_register().candidate_count(), 2);
    assert_eq!(thread.status(), CommentStatus::Open);
    assert_eq!(
        thread.set_status(create, CommentStatus::Open, hb),
        Ok(RegisterApplied::Discarded)
    );
    assert_eq!(
        thread.set_status(settle, CommentStatus::Resolved, hb),
        Ok(RegisterApplied::Applied {
            visible_changed: true
        })
    );
    assert_eq!(thread.status_register().candidate_count(), 1);
    assert_eq!(thread.status(), CommentStatus::Resolved);
}
