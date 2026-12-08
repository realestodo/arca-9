//! Host commands through the native C ABI (RM4.5 R4, failure list items T6 to T11): the generic
//! write entry points take canonical CBOR in the closed `host-command` grammar, report the created
//! identities in every commit result, and run under the executor rules of the typed entry points.

use std::ptr;
use std::slice;

use collab_conformance::regenerate::official_pinned_key;
use collab_ffi::*;
use collab_history::{
    component_id_for_create, decode_created_identities, encode_host_step, encode_host_transaction,
    owned_text_id_for_create,
};
use collab_types::{
    BlockRef, CanonicalValue, Command, CreatedIdentity, MarkBoundaryMode, MetadataValue,
    OperationId, PlacementTarget, TextId,
};
use std::collections::BTreeMap;

const ACTOR: [u8; 16] = [0x01; 16];

fn id(bytes: [u8; 16]) -> ArcaId16 {
    ArcaId16 { bytes }
}

fn new_runtime(actor: [u8; 16]) -> *mut ArcaRuntime {
    let mut runtime = ptr::null_mut();
    let status = unsafe {
        arca_runtime_new(
            ArcaId16::default(),
            ArcaId16::default(),
            id(actor),
            &mut runtime,
        )
    };
    assert_eq!(status, ARCA_STATUS_OK);
    runtime
}

fn buffer_bytes(buffer: &ArcaByteBuffer) -> Vec<u8> {
    if buffer.ptr.is_null() {
        return Vec::new();
    }
    unsafe { slice::from_raw_parts(buffer.ptr, buffer.len as usize) }.to_vec()
}

struct Commit {
    change_id: [u8; 32],
    state_hash: [u8; 32],
    outbound: Vec<u8>,
    patches: Vec<u8>,
    created: Vec<u8>,
}

fn take_commit(mut result: ArcaCommitResult) -> Commit {
    let commit = Commit {
        change_id: result.change_id.bytes,
        state_hash: result.state_hash.bytes,
        outbound: buffer_bytes(&result.outbound_change),
        patches: buffer_bytes(&result.patch_list_cbor),
        created: buffer_bytes(&result.created_cbor),
    };
    unsafe { arca_commit_result_free(&mut result) };
    commit
}

fn host_transact(runtime: *mut ArcaRuntime, undoable: u8, bytes: &[u8]) -> Result<Commit, u32> {
    let mut result = ArcaCommitResult::default();
    let status = unsafe {
        arca_runtime_transact_host_command(
            runtime,
            undoable,
            bytes.as_ptr(),
            bytes.len() as u64,
            &mut result,
        )
    };
    if status == ARCA_STATUS_OK {
        Ok(take_commit(result))
    } else {
        // A failure leaves a zeroed result that is safe to free.
        assert_eq!(result.change_id.bytes, [0; 32]);
        assert!(result.outbound_change.ptr.is_null());
        assert!(result.patch_list_cbor.ptr.is_null());
        assert!(result.created_cbor.ptr.is_null());
        Err(status)
    }
}

fn host_step(
    runtime: *mut ArcaRuntime,
    handle: u64,
    bytes: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), u32> {
    let mut patches = ArcaByteBuffer::empty();
    let mut created = ArcaByteBuffer::empty();
    let status = unsafe {
        arca_runtime_execute_host_command(
            runtime,
            handle,
            bytes.as_ptr(),
            bytes.len() as u64,
            &mut patches,
            &mut created,
        )
    };
    if status != ARCA_STATUS_OK {
        assert!(patches.ptr.is_null() && created.ptr.is_null());
        return Err(status);
    }
    let out = (buffer_bytes(&patches), buffer_bytes(&created));
    unsafe {
        arca_buffer_free(&mut patches);
        arca_buffer_free(&mut created);
    }
    Ok(out)
}

fn state_hash(runtime: *const ArcaRuntime) -> [u8; 32] {
    let mut hash = ArcaHash32::default();
    assert_eq!(
        unsafe { arca_runtime_state_hash(runtime, &mut hash) },
        ARCA_STATUS_OK
    );
    hash.bytes
}

fn visible_text(runtime: *const ArcaRuntime, text_id: [u8; 16]) -> String {
    let mut buffer = ArcaByteBuffer::empty();
    assert_eq!(
        unsafe { arca_runtime_visible_text(runtime, id(text_id), &mut buffer) },
        ARCA_STATUS_OK
    );
    let text = String::from_utf8(buffer_bytes(&buffer)).unwrap();
    unsafe { arca_buffer_free(&mut buffer) };
    text
}

fn typed_insert(runtime: *mut ArcaRuntime, text_id: [u8; 16], index: u64, text: &str) -> Commit {
    let mut result = ArcaCommitResult::default();
    assert_eq!(
        unsafe {
            arca_runtime_insert_text(
                runtime,
                id(text_id),
                index,
                text.as_ptr(),
                text.len() as u64,
                &mut result,
            )
        },
        ARCA_STATUS_OK
    );
    take_commit(result)
}

/// Creates the root text of the runtime through the generic host command and returns the identity
/// that the commit reports (created identity kind 3, RT1).
fn create_root_text(runtime: *mut ArcaRuntime) -> [u8; 16] {
    let commit = host_transact(runtime, 1, &step_bytes(&Command::CreateRootText)).unwrap();
    match decode_created_identities(&commit.created)
        .unwrap()
        .as_slice()
    {
        [CreatedIdentity::RootText(text)] => *text.as_bytes(),
        other => panic!("a root text creation reports one root text identity, got {other:?}"),
    }
}

fn heading(level: i128) -> Command {
    Command::CreateComponent {
        definition: official_pinned_key("core.heading").unwrap(),
        initial_fields: BTreeMap::from([("level".to_owned(), CanonicalValue::Int(level))]),
        references: BTreeMap::new(),
    }
}

fn step_bytes(command: &Command) -> Vec<u8> {
    encode_host_step(command).unwrap()
}

#[test]
fn host_transact_matches_the_typed_entry_points_for_text_commands() {
    let typed = new_runtime(ACTOR);
    let host = new_runtime(ACTOR);
    // Both runtimes share the actor, so the root text creation derives the same identity.
    let text_id = create_root_text(typed);
    assert_eq!(create_root_text(host), text_id);

    let a = typed_insert(typed, text_id, 0, "hello world");
    let b = host_transact(
        host,
        1,
        &step_bytes(&Command::InsertText {
            text_id: TextId::from_bytes(text_id),
            scalar_index: 0,
            text: "hello world".into(),
        }),
    )
    .unwrap();
    assert_eq!(a.change_id, b.change_id);
    assert_eq!(a.outbound, b.outbound);
    assert_eq!(a.patches, b.patches);
    assert_eq!(a.state_hash, b.state_hash);
    // A commit that creates nothing reports an empty definite array.
    assert_eq!(b.created, vec![0x80]);
    assert_eq!(a.created, vec![0x80]);

    // SetMark, ClearMark, CreateComment, DeleteText: the same change on both surfaces.
    let key = "core.bold";
    let true_cbor = [0xf5u8];
    let mut result = ArcaCommitResult::default();
    assert_eq!(
        unsafe {
            arca_runtime_set_mark(
                typed,
                id(text_id),
                0,
                5,
                key.as_ptr(),
                key.len() as u64,
                true_cbor.as_ptr(),
                1,
                ARCA_MARK_BOUNDARY_EXPANDING,
                &mut result,
            )
        },
        ARCA_STATUS_OK
    );
    let a = take_commit(result);
    let b = host_transact(
        host,
        1,
        &step_bytes(&Command::SetMark {
            text_id: TextId::from_bytes(text_id),
            start_scalar: 0,
            end_scalar: 5,
            key: key.into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Expanding,
        }),
    )
    .unwrap();
    assert_eq!(
        (a.change_id, a.outbound, a.patches),
        (b.change_id, b.outbound, b.patches)
    );

    let mut result = ArcaCommitResult::default();
    assert_eq!(
        unsafe {
            arca_runtime_clear_mark(
                typed,
                id(text_id),
                0,
                5,
                key.as_ptr(),
                key.len() as u64,
                ARCA_MARK_BOUNDARY_EXPANDING,
                &mut result,
            )
        },
        ARCA_STATUS_OK
    );
    let a = take_commit(result);
    let b = host_transact(
        host,
        1,
        &step_bytes(&Command::ClearMark {
            text_id: TextId::from_bytes(text_id),
            start_scalar: 0,
            end_scalar: 5,
            key: key.into(),
            boundary_mode: MarkBoundaryMode::Expanding,
        }),
    )
    .unwrap();
    assert_eq!(a.outbound, b.outbound);

    let mut result = ArcaCommitResult::default();
    let (body, author) = ("note", "tester");
    assert_eq!(
        unsafe {
            arca_runtime_create_text_comment(
                typed,
                id(text_id),
                6,
                11,
                body.as_ptr(),
                body.len() as u64,
                author.as_ptr(),
                author.len() as u64,
                ptr::null(),
                0,
                &mut result,
            )
        },
        ARCA_STATUS_OK
    );
    let a = take_commit(result);
    let b = host_transact(
        host,
        1,
        &step_bytes(&Command::CreateTextComment {
            text_id: TextId::from_bytes(text_id),
            start_scalar: 6,
            end_scalar: 11,
            body: body.into(),
            created_by: MetadataValue::Text(author.into()),
            quoted_context: None,
        }),
    )
    .unwrap();
    assert_eq!(a.outbound, b.outbound);
    // A comment thread is reported as one created identity of kind 2, by both surfaces.
    let created = decode_created_identities(&b.created).unwrap();
    assert!(matches!(created.as_slice(), [CreatedIdentity::Comment(_)]));
    assert_eq!(a.created, b.created);

    let mut result = ArcaCommitResult::default();
    assert_eq!(
        unsafe { arca_runtime_delete_text(typed, id(text_id), 0, 6, &mut result) },
        ARCA_STATUS_OK
    );
    let a = take_commit(result);
    let b = host_transact(
        host,
        1,
        &step_bytes(&Command::DeleteText {
            text_id: TextId::from_bytes(text_id),
            start_scalar: 0,
            end_scalar: 6,
        }),
    )
    .unwrap();
    assert_eq!(a.outbound, b.outbound);
    assert_eq!(a.state_hash, b.state_hash);
    assert_eq!(state_hash(typed), state_hash(host));
    assert_eq!(visible_text(host, text_id), "world");

    unsafe {
        let (mut typed, mut host) = (typed, host);
        assert_eq!(arca_runtime_destroy(&mut typed), ARCA_STATUS_OK);
        assert_eq!(arca_runtime_destroy(&mut host), ARCA_STATUS_OK);
    }
}

#[test]
fn host_transact_reports_the_identities_that_a_creating_command_made() {
    let runtime = new_runtime(ACTOR);
    let commit = host_transact(runtime, 1, &step_bytes(&heading(2))).unwrap();
    let created = decode_created_identities(&commit.created).unwrap();
    // The creating operation is the first operation of the first change of the actor.
    let creating = OperationId::new(collab_types::ActorId::from_bytes(ACTOR), 1, 0).unwrap();
    let component = component_id_for_create(creating).unwrap();
    let text = owned_text_id_for_create(creating, "text").unwrap();
    assert_eq!(
        created,
        vec![
            CreatedIdentity::Component(component),
            CreatedIdentity::Text(text)
        ]
    );
    // The created text is writable by identity.
    host_transact(
        runtime,
        1,
        &step_bytes(&Command::InsertText {
            text_id: text,
            scalar_index: 0,
            text: "Title".into(),
        }),
    )
    .unwrap();
    assert_eq!(visible_text(runtime, *text.as_bytes()), "Title");
    let mut runtime = runtime;
    assert_eq!(
        unsafe { arca_runtime_destroy(&mut runtime) },
        ARCA_STATUS_OK
    );
}

#[test]
fn a_root_text_is_created_by_a_host_command_and_never_implicitly() {
    let runtime = new_runtime(ACTOR);
    // No text exists yet: a text command on a host-chosen identity is refused, nothing is created.
    let before = state_hash(runtime);
    let stray = TextId::from_bytes([0x11; 16]);
    assert_eq!(
        host_transact(
            runtime,
            1,
            &step_bytes(&Command::InsertText {
                text_id: stray,
                scalar_index: 0,
                text: "x".into(),
            }),
        )
        .err(),
        Some(ARCA_STATUS_INVALID_RANGE)
    );
    assert_eq!(state_hash(runtime), before);
    // The creation is the first operation of the first change: its derived identity is reported.
    let creating = OperationId::new(collab_types::ActorId::from_bytes(ACTOR), 1, 0).unwrap();
    let expected = collab_history::root_text_id_for_create(creating).unwrap();
    let created = create_root_text(runtime);
    assert_eq!(created, *expected.as_bytes());
    assert_eq!(visible_text(runtime, created), "");
    // A stepped transaction may create a root text and write it in the same change.
    let mut handle = 0u64;
    assert_eq!(
        unsafe { arca_runtime_begin_transaction(runtime, 1, &mut handle) },
        ARCA_STATUS_OK
    );
    let (_, created_cbor) = host_step(runtime, handle, &step_bytes(&Command::CreateRootText))
        .expect("a second root text of the same actor is its own creation");
    let second = match decode_created_identities(&created_cbor).unwrap().as_slice() {
        [CreatedIdentity::RootText(text)] => *text,
        other => panic!("one root text identity expected, got {other:?}"),
    };
    assert_ne!(*second.as_bytes(), created);
    host_step(
        runtime,
        handle,
        &step_bytes(&Command::InsertText {
            text_id: second,
            scalar_index: 0,
            text: "in one change".into(),
        }),
    )
    .unwrap();
    let mut result = ArcaCommitResult::default();
    assert_eq!(
        unsafe { arca_runtime_commit_transaction(runtime, handle, &mut result) },
        ARCA_STATUS_OK
    );
    let commit = take_commit(result);
    // The commit result reports the root text that the transaction created.
    assert!(matches!(
        decode_created_identities(&commit.created)
            .unwrap()
            .as_slice(),
        [CreatedIdentity::RootText(text)] if *text == second
    ));
    assert_eq!(visible_text(runtime, *second.as_bytes()), "in one change");
    assert_eq!(visible_text(runtime, created), "");
    let mut runtime = runtime;
    unsafe { arca_runtime_destroy(&mut runtime) };
}

#[test]
fn a_host_transaction_is_one_atomic_change() {
    let typed = new_runtime(ACTOR);
    let host = new_runtime(ACTOR);
    let text_id = create_root_text(typed);
    assert_eq!(create_root_text(host), text_id);
    typed_insert(typed, text_id, 0, "abcdef");
    typed_insert(host, text_id, 0, "abcdef");

    let batch = encode_host_transaction(&[
        Command::InsertText {
            text_id: TextId::from_bytes(text_id),
            scalar_index: 6,
            text: "!".into(),
        },
        Command::SetMark {
            text_id: TextId::from_bytes(text_id),
            start_scalar: 0,
            end_scalar: 3,
            key: "core.bold".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Fixed,
        },
    ])
    .unwrap();
    let committed = host_transact(host, 1, &batch).unwrap();

    let commands = [
        ArcaCommand {
            kind: ARCA_COMMAND_INSERT_TEXT,
            primary_id: id(text_id),
            start_index: 6,
            str1_ptr: b"!".as_ptr(),
            str1_len: 1,
            ..ArcaCommand::default()
        },
        ArcaCommand {
            kind: ARCA_COMMAND_SET_MARK,
            primary_id: id(text_id),
            start_index: 0,
            end_index: 3,
            tag_u32: ARCA_MARK_BOUNDARY_FIXED,
            str1_ptr: b"core.bold".as_ptr(),
            str1_len: 9,
            bytes_ptr: [0xf5u8].as_ptr(),
            bytes_len: 1,
            ..ArcaCommand::default()
        },
    ];
    let mut result = ArcaCommitResult::default();
    assert_eq!(
        unsafe { arca_runtime_transact(typed, 1, commands.as_ptr(), 2, &mut result) },
        ARCA_STATUS_OK
    );
    let reference = take_commit(result);
    assert_eq!(committed.change_id, reference.change_id);
    assert_eq!(committed.outbound, reference.outbound);
    assert_eq!(committed.state_hash, reference.state_hash);
    assert_eq!(committed.patches, reference.patches);
    assert_eq!(visible_text(host, text_id), "abcdef!");
    unsafe {
        let (mut typed, mut host) = (typed, host);
        arca_runtime_destroy(&mut typed);
        arca_runtime_destroy(&mut host);
    }
}

#[test]
fn a_failing_batch_leaves_the_state_unchanged_and_emits_no_change() {
    let runtime = new_runtime(ACTOR);
    let text_id = create_root_text(runtime);
    typed_insert(runtime, text_id, 0, "abc");
    let before = state_hash(runtime);
    let batch = encode_host_transaction(&[
        Command::InsertText {
            text_id: TextId::from_bytes(text_id),
            scalar_index: 3,
            text: "NO".into(),
        },
        Command::DeleteText {
            text_id: TextId::from_bytes(text_id),
            start_scalar: 0,
            end_scalar: 99,
        },
    ])
    .unwrap();
    assert_eq!(
        host_transact(runtime, 1, &batch).err(),
        Some(ARCA_STATUS_INVALID_RANGE)
    );
    assert_eq!(state_hash(runtime), before);
    assert_eq!(visible_text(runtime, text_id), "abc");
    // The executor stays usable and the next change takes the next sequence number.
    let next = host_transact(
        runtime,
        1,
        &step_bytes(&Command::InsertText {
            text_id: TextId::from_bytes(text_id),
            scalar_index: 3,
            text: "d".into(),
        }),
    )
    .unwrap();
    assert_ne!(next.state_hash, before);
    assert_eq!(visible_text(runtime, text_id), "abcd");
    let mut runtime = runtime;
    unsafe { arca_runtime_destroy(&mut runtime) };
}

#[test]
fn a_step_inside_an_open_transaction_names_the_identity_the_transaction_created() {
    let host = new_runtime(ACTOR);

    let mut handle = 0u64;
    assert_eq!(
        unsafe { arca_runtime_begin_transaction(host, 1, &mut handle) },
        ARCA_STATUS_OK
    );
    let (create_patches, create_created) =
        host_step(host, handle, &step_bytes(&heading(2))).unwrap();
    assert!(!create_patches.is_empty());
    let created = decode_created_identities(&create_created).unwrap();
    let [CreatedIdentity::Component(component), CreatedIdentity::Text(text)] = created.as_slice()
    else {
        panic!("a heading reports its component and its owned text: {created:?}")
    };
    let (attach_patches, attach_created) = host_step(
        host,
        handle,
        &step_bytes(&Command::AttachComponent {
            component_id: *component,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        }),
    )
    .unwrap();
    assert!(!attach_patches.is_empty());
    assert_eq!(attach_created, vec![0x80]);
    host_step(
        host,
        handle,
        &step_bytes(&Command::InsertText {
            text_id: *text,
            scalar_index: 0,
            text: "Hi".into(),
        }),
    )
    .unwrap();
    let mut result = ArcaCommitResult::default();
    assert_eq!(
        unsafe { arca_runtime_commit_transaction(host, handle, &mut result) },
        ARCA_STATUS_OK
    );
    let committed = take_commit(result);
    // The commit lists every identity of the transaction, in creation order.
    assert_eq!(
        decode_created_identities(&committed.created).unwrap(),
        created
    );
    assert_eq!(visible_text(host, *text.as_bytes()), "Hi");

    // The Rust runtime, driven directly with the same generic commands, makes the same change: the
    // same bytes, the same change identifier, the same state, and the same created identities.
    let mut reference = collab_runtime::DocumentRuntime::new(
        collab_types::DocumentId::default(),
        collab_types::ScopeId::default(),
        collab_types::ActorId::from_bytes(ACTOR),
    );
    let reference_tx = reference
        .begin_transaction(collab_types::TransactionMetadata::default())
        .unwrap();
    collab_runtime::sugar::BlockPlacer::new(&reference)
        .unwrap()
        .place_text_block(
            &mut reference,
            reference_tx,
            collab_runtime::sugar::TextBlockKind::Heading { level: 2 },
            0,
        )
        .unwrap();
    reference
        .execute(
            reference_tx,
            Command::InsertText {
                text_id: *text,
                scalar_index: 0,
                text: "Hi".into(),
            },
        )
        .unwrap();
    let reference = reference.commit(reference_tx).unwrap();
    assert_eq!(committed.outbound, reference.outbound_change);
    assert_eq!(committed.change_id, *reference.change_id.as_bytes());
    assert_eq!(committed.state_hash, *reference.state_hash.as_bytes());
    assert_eq!(
        decode_created_identities(&committed.created).unwrap(),
        reference.created
    );
    let mut host = host;
    unsafe { arca_runtime_destroy(&mut host) };
}

#[test]
fn a_step_refuses_a_batch_an_unknown_handle_and_an_aborted_transaction() {
    let runtime = new_runtime(ACTOR);
    let text_id = TextId::from_bytes(create_root_text(runtime));
    let insert = Command::InsertText {
        text_id,
        scalar_index: 0,
        text: "x".into(),
    };
    let mut handle = 0u64;
    assert_eq!(
        unsafe { arca_runtime_begin_transaction(runtime, 1, &mut handle) },
        ARCA_STATUS_OK
    );
    let batch = encode_host_transaction(std::slice::from_ref(&insert)).unwrap();
    assert_eq!(
        host_step(runtime, handle, &batch).err(),
        Some(ARCA_STATUS_STRUCTURAL_ERROR)
    );
    assert_eq!(
        host_step(runtime, handle + 100, &step_bytes(&insert)).err(),
        Some(ARCA_STATUS_UNKNOWN_TRANSACTION)
    );
    // A failed step leaves the transaction usable.
    assert_eq!(
        host_step(
            runtime,
            handle,
            &step_bytes(&Command::DeleteText {
                text_id,
                start_scalar: 0,
                end_scalar: 4
            })
        )
        .err(),
        Some(ARCA_STATUS_INVALID_RANGE)
    );
    host_step(runtime, handle, &step_bytes(&insert)).unwrap();
    let before = state_hash(runtime);
    assert_eq!(
        unsafe { arca_runtime_abort_transaction(runtime, handle) },
        ARCA_STATUS_OK
    );
    assert_eq!(state_hash(runtime), before, "an abort leaves no trace");
    assert_eq!(
        host_step(runtime, handle, &step_bytes(&insert)).err(),
        Some(ARCA_STATUS_UNKNOWN_TRANSACTION)
    );
    let mut runtime = runtime;
    unsafe { arca_runtime_destroy(&mut runtime) };
}

#[test]
fn host_commands_map_every_failure_through_the_existing_status_codes() {
    let runtime = new_runtime(ACTOR);
    let text_id = create_root_text(runtime);
    let good = step_bytes(&Command::InsertText {
        text_id: TextId::from_bytes(text_id),
        scalar_index: 0,
        text: "x".into(),
    });

    // Null pointers: the runtime, the command bytes with a length above zero, and each out pointer.
    let mut result = ArcaCommitResult::default();
    assert_eq!(
        unsafe {
            arca_runtime_transact_host_command(
                ptr::null_mut(),
                1,
                good.as_ptr(),
                good.len() as u64,
                &mut result,
            )
        },
        ARCA_STATUS_NULL_POINTER
    );
    assert_eq!(
        unsafe {
            arca_runtime_transact_host_command(
                runtime,
                1,
                good.as_ptr(),
                good.len() as u64,
                ptr::null_mut(),
            )
        },
        ARCA_STATUS_NULL_POINTER
    );
    assert_eq!(
        unsafe { arca_runtime_transact_host_command(runtime, 1, ptr::null(), 5, &mut result) },
        ARCA_STATUS_NULL_POINTER
    );
    let mut patches = ArcaByteBuffer::empty();
    let mut created = ArcaByteBuffer::empty();
    assert_eq!(
        unsafe {
            arca_runtime_execute_host_command(
                runtime,
                1,
                good.as_ptr(),
                good.len() as u64,
                ptr::null_mut(),
                &mut created,
            )
        },
        ARCA_STATUS_NULL_POINTER
    );
    assert_eq!(
        unsafe {
            arca_runtime_execute_host_command(
                runtime,
                1,
                good.as_ptr(),
                good.len() as u64,
                &mut patches,
                ptr::null_mut(),
            )
        },
        ARCA_STATUS_NULL_POINTER
    );

    // The undoable flag is 0 or 1.
    assert_eq!(
        host_transact(runtime, 2, &good).err(),
        Some(ARCA_STATUS_INVALID_ARGUMENT)
    );
    // Empty input is not a command.
    assert_eq!(
        host_transact(runtime, 1, &[]).err(),
        Some(ARCA_STATUS_CODEC_ERROR)
    );
    // Non-canonical bytes: trailing data, an indefinite array, a non-shortest tag.
    let mut trailing = good.clone();
    trailing.push(0);
    assert_eq!(
        host_transact(runtime, 1, &trailing).err(),
        Some(ARCA_STATUS_CODEC_ERROR)
    );
    let mut non_shortest = good.clone();
    non_shortest.splice(1..2, [0x18, 0x01]);
    assert_eq!(
        host_transact(runtime, 1, &non_shortest).err(),
        Some(ARCA_STATUS_CODEC_ERROR)
    );
    // An unknown tag and a wrong arity are grammar failures (the step tags end at 18, so 19 is unknown).
    let mut unknown_tag = good.clone();
    unknown_tag[1] = 0x13;
    assert_eq!(
        host_transact(runtime, 1, &unknown_tag).err(),
        Some(ARCA_STATUS_STRUCTURAL_ERROR)
    );
    assert_eq!(
        host_transact(runtime, 1, &[0x81, 0x01]).err(),
        Some(ARCA_STATUS_STRUCTURAL_ERROR)
    );
    // Input above the change limit is a limit failure with the input subcode.
    let oversized = vec![0u8; 1024 * 1024 + 1];
    assert_eq!(
        host_transact(runtime, 1, &oversized).err(),
        Some(ARCA_STATUS_LIMIT_EXCEEDED)
    );
    let mut detail = ArcaErrorDetail::default();
    assert_eq!(
        unsafe { arca_runtime_last_error(runtime, &mut detail) },
        ARCA_STATUS_OK
    );
    assert_eq!(detail.status, ARCA_STATUS_LIMIT_EXCEEDED);
    assert_eq!(detail.subcode, ARCA_SUBCODE_LIMIT_CBOR_INPUT_BYTES);
    // A runtime refusal keeps the status of the typed entry point for the same refusal.
    let out_of_range = step_bytes(&Command::DeleteText {
        text_id: TextId::from_bytes(text_id),
        start_scalar: 0,
        end_scalar: 9,
    });
    assert_eq!(
        host_transact(runtime, 1, &out_of_range).err(),
        Some(ARCA_STATUS_INVALID_RANGE)
    );
    let mut typed = ArcaCommitResult::default();
    assert_eq!(
        unsafe { arca_runtime_delete_text(runtime, id(text_id), 0, 9, &mut typed) },
        ARCA_STATUS_INVALID_RANGE
    );
    // A malformed batch member refuses the whole batch with a grammar failure.
    let mut bad_batch = encode_host_transaction(&[Command::InsertText {
        text_id: TextId::from_bytes(text_id),
        scalar_index: 0,
        text: "x".into(),
    }])
    .unwrap();
    // The text header 0x61 becomes the byte-string header 0x41: the member breaks the grammar.
    let header = bad_batch.len() - 2;
    assert_eq!(bad_batch[header], 0x61);
    bad_batch[header] = 0x41;
    assert_eq!(
        host_transact(runtime, 1, &bad_batch).err(),
        Some(ARCA_STATUS_STRUCTURAL_ERROR)
    );
    assert_eq!(visible_text(runtime, text_id), "");
    let mut runtime = runtime;
    unsafe { arca_runtime_destroy(&mut runtime) };
}

#[test]
fn the_state_profile_accessor_returns_the_executed_set_as_a_canonical_array() {
    let runtime = new_runtime(ACTOR);
    let mut buffer = ArcaByteBuffer::empty();
    assert_eq!(
        unsafe { arca_runtime_state_profiles(runtime, &mut buffer) },
        ARCA_STATUS_OK
    );
    let value = collab_codec::decode_canonical(&buffer_bytes(&buffer)).unwrap();
    let collab_codec::CborValue::Array(items) = value else {
        panic!("the state-profile-id-set is an array")
    };
    let names: Vec<String> = items
        .into_iter()
        .map(|item| match item {
            collab_codec::CborValue::Text(text) => text,
            other => panic!("a profile identifier is text: {other:?}"),
        })
        .collect();
    let expected: Vec<String> = collab_snapshot::kernel::STATE_PROFILE_IDS
        .iter()
        .map(|id| (*id).to_owned())
        .collect();
    assert_eq!(names, expected);
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "the set is sorted");
    unsafe { arca_buffer_free(&mut buffer) };
    assert!(buffer.ptr.is_null());

    let mut out = ArcaByteBuffer::empty();
    assert_eq!(
        unsafe { arca_runtime_state_profiles(ptr::null(), &mut out) },
        ARCA_STATUS_NULL_POINTER
    );
    assert_eq!(
        unsafe { arca_runtime_state_profiles(runtime, ptr::null_mut()) },
        ARCA_STATUS_NULL_POINTER
    );
    let mut runtime = runtime;
    unsafe { arca_runtime_destroy(&mut runtime) };
}

/// The `registry-keys` list that the C ABI returns, decoded independently of the encoder.
fn registry_keys_of(runtime: *const ArcaRuntime) -> Vec<([u8; 32], String, i128)> {
    let mut buffer = ArcaByteBuffer::empty();
    assert_eq!(
        unsafe { arca_runtime_registry_keys(runtime, &mut buffer) },
        ARCA_STATUS_OK
    );
    let collab_codec::CborValue::Array(items) =
        collab_codec::decode_canonical(&buffer_bytes(&buffer)).unwrap()
    else {
        panic!("registry-keys is an array")
    };
    unsafe { arca_buffer_free(&mut buffer) };
    assert!(buffer.ptr.is_null());
    items
        .into_iter()
        .map(|item| {
            let collab_codec::CborValue::Array(parts) = item else {
                panic!("a registry key is an array")
            };
            let [collab_codec::CborValue::Bytes(hash), collab_codec::CborValue::Text(type_id), collab_codec::CborValue::Int(version)] =
                parts.as_slice()
            else {
                panic!("a registry key is [hash, type_id, schema_version]")
            };
            (hash.as_slice().try_into().unwrap(), type_id.clone(), *version)
        })
        .collect()
}

#[test]
fn the_registry_keys_accessor_returns_the_effective_registry() {
    // S3: the official set, a set after a host AppendRegistryDefinitions, and the failure mapping.
    let runtime = new_runtime(ACTOR);
    let official = collab_snapshot::kernel::ComponentRegistry::official();
    let mut expected: Vec<([u8; 32], String, i128)> = official
        .definitions()
        .map(|definition| {
            (
                definition.hash(),
                definition.key().type_id.clone(),
                i128::from(definition.key().schema_version),
            )
        })
        .collect();
    expected.sort();
    let listed = registry_keys_of(runtime);
    assert_eq!(listed, expected);
    for type_id in [
        "core.paragraph",
        "core.heading",
        "core.dataset",
        "core.table-view",
        "core.chart-view",
    ] {
        let pinned = official_pinned_key(type_id).unwrap();
        assert!(
            listed.contains(&(pinned.definition_hash, type_id.to_owned(), 1)),
            "{type_id} resolves to the hash that the reference pins"
        );
    }

    // A host appends a definition (tag 8): the effective registry now lists it, sorted.
    let mut manifest = official
        .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
            type_id: "core.dataset".into(),
            schema_version: 1,
        })
        .unwrap()
        .manifest()
        .unwrap();
    let CanonicalValue::Map(entries) = &mut manifest else {
        panic!("a manifest is a map")
    };
    for (key, value) in entries.iter_mut() {
        if key == &CanonicalValue::Text("type_id".into()) {
            *value = CanonicalValue::Text("example.appended".into());
        }
    }
    let appended_hash =
        collab_snapshot::kernel::ComponentDefinition::from_manifest(manifest.clone())
            .unwrap()
            .hash();
    let append = Command::AppendRegistryDefinitions {
        definitions: vec![manifest],
    };
    host_transact(runtime, 1, &step_bytes(&append)).unwrap();
    let after = registry_keys_of(runtime);
    assert_eq!(after.len(), listed.len() + 1);
    assert!(after.contains(&(appended_hash, "example.appended".to_owned(), 1)));
    assert!(
        after.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "sorted by hash"
    );

    let mut out = ArcaByteBuffer::empty();
    assert_eq!(
        unsafe { arca_runtime_registry_keys(ptr::null(), &mut out) },
        ARCA_STATUS_NULL_POINTER
    );
    assert!(out.ptr.is_null(), "the output is zeroed on failure");
    assert_eq!(
        unsafe { arca_runtime_registry_keys(runtime, ptr::null_mut()) },
        ARCA_STATUS_NULL_POINTER
    );
    let mut runtime = runtime;
    unsafe { arca_runtime_destroy(&mut runtime) };
}

#[test]
fn the_generic_host_command_capability_is_advertised_with_its_symbols() {
    // S5: the bit is the bit 6 of the flags, ARCA_CAP_ALL names it, and the symbols that it
    // promises are the exported ones. RM6b removes unexposed bit 1 (0xE5); ADR-0019 Amendment 1
    // adds bit 8 (ARCA_CAP_NATIVE_ABI_V1_3 -> 0x1E5).
    let mut caps = ArcaAbiCapabilities::default();
    assert_eq!(unsafe { arca_abi_capabilities(&mut caps) }, ARCA_STATUS_OK);
    assert_eq!(ARCA_CAP_GENERIC_HOST_COMMANDS, 1 << 6);
    assert_eq!(ARCA_CAP_NATIVE_ABI_V1_3, 1 << 8);
    assert_eq!(ARCA_CAP_ALL, 0x1E5);
    assert_eq!(caps.capability_flags, 0x1E5);
    assert_eq!(caps.capability_flags & (1 << 1), 0);
    assert_ne!(caps.capability_flags & ARCA_CAP_GENERIC_HOST_COMMANDS, 0);
    assert_ne!(caps.capability_flags & ARCA_CAP_NATIVE_ABI_V1_3, 0);
    let header = include_str!("../include/arcanine_ffi.h");
    for symbol in [
        "arca_runtime_transact_host_command",
        "arca_runtime_execute_host_command",
        "arca_runtime_state_profiles",
        "arca_runtime_registry_keys",
    ] {
        assert!(
            header.contains(&format!("arca_status_t {symbol}(")),
            "{symbol} is declared in the header"
        );
    }
}

#[test]
fn the_generic_read_capability_is_advertised_and_the_entry_checks_its_pointers() {
    // Step 2: the bit 7 of the flags, the declared symbol, and the pointer rules of the entry.
    let mut caps = ArcaAbiCapabilities::default();
    assert_eq!(unsafe { arca_abi_capabilities(&mut caps) }, ARCA_STATUS_OK);
    assert_eq!(ARCA_CAP_GENERIC_READS, 1 << 7);
    assert_ne!(caps.capability_flags & ARCA_CAP_GENERIC_READS, 0);
    let header = include_str!("../include/arcanine_ffi.h");
    assert!(header.contains("arca_status_t arca_runtime_read("));

    let runtime = new_runtime(ACTOR);
    // The root texts of a fresh runtime: the query [6] and the empty list 0x80.
    let query = [0x81u8, 0x06];
    let mut view = ArcaByteBuffer::empty();
    assert_eq!(
        unsafe { arca_runtime_read(runtime, query.as_ptr(), query.len() as u64, &mut view) },
        ARCA_STATUS_OK
    );
    assert_eq!(buffer_bytes(&view), vec![0x80]);
    unsafe { arca_buffer_free(&mut view) };
    // A read changes nothing.
    let before = state_hash(runtime);
    let mut again = ArcaByteBuffer::empty();
    assert_eq!(
        unsafe { arca_runtime_read(runtime, query.as_ptr(), query.len() as u64, &mut again) },
        ARCA_STATUS_OK
    );
    unsafe { arca_buffer_free(&mut again) };
    assert_eq!(state_hash(runtime), before);
    // A query outside the grammar is refused and leaves an empty output.
    let unknown = [0x81u8, 0x07];
    let mut refused = ArcaByteBuffer::empty();
    assert_ne!(
        unsafe {
            arca_runtime_read(
                runtime,
                unknown.as_ptr(),
                unknown.len() as u64,
                &mut refused,
            )
        },
        ARCA_STATUS_OK
    );
    assert!(refused.ptr.is_null());
    // Pointer rules.
    let mut out = ArcaByteBuffer::empty();
    assert_eq!(
        unsafe { arca_runtime_read(ptr::null(), query.as_ptr(), query.len() as u64, &mut out) },
        ARCA_STATUS_NULL_POINTER
    );
    assert_eq!(
        unsafe { arca_runtime_read(runtime, query.as_ptr(), query.len() as u64, ptr::null_mut()) },
        ARCA_STATUS_NULL_POINTER
    );
    assert_eq!(
        unsafe { arca_runtime_read(runtime, ptr::null(), 2, &mut out) },
        ARCA_STATUS_NULL_POINTER
    );
    let mut runtime = runtime;
    assert_eq!(
        unsafe { arca_runtime_destroy(&mut runtime) },
        ARCA_STATUS_OK
    );
}

#[test]
fn every_commit_result_of_the_typed_entry_points_carries_created_cbor() {
    let runtime = new_runtime(ACTOR);
    let text_id = create_root_text(runtime);
    // The typed comment command reports the thread that it created.
    typed_insert(runtime, text_id, 0, "abcd");
    let mut result = ArcaCommitResult::default();
    assert_eq!(
        unsafe {
            arca_runtime_create_text_comment(
                runtime,
                id(text_id),
                0,
                2,
                b"note".as_ptr(),
                4,
                b"alice".as_ptr(),
                5,
                ptr::null(),
                0,
                &mut result,
            )
        },
        ARCA_STATUS_OK
    );
    let comment = take_commit(result);
    assert!(matches!(
        decode_created_identities(&comment.created)
            .unwrap()
            .as_slice(),
        [CreatedIdentity::Comment(_)]
    ));
    // A typed insert reports nothing, as an empty definite array.
    let insert = typed_insert(runtime, text_id, 4, "ab");
    assert_eq!(insert.created, vec![0x80]);
    // An undo commit carries the field too.
    let mut result = ArcaCommitResult::default();
    assert_eq!(
        unsafe {
            arca_runtime_undo_change(
                runtime,
                ArcaHash32 {
                    bytes: insert.change_id,
                },
                &mut result,
            )
        },
        ARCA_STATUS_OK
    );
    assert_eq!(take_commit(result).created, vec![0x80]);
    let mut runtime = runtime;
    unsafe { arca_runtime_destroy(&mut runtime) };
}

// ---------------------------------------------------------------------------------------------
// The F1 conformance suite through the generic C ABI surface (failure list item T15).

mod conformance {
    use super::*;
    use collab_conformance::host_surface::{
        replay_host_scenario_reads, run_generic_conformance_suite, HostSurface, ReadSurface,
        RustHostSurface, SurfaceApply, SurfaceCommit, SurfaceError, SurfaceStep,
    };
    use collab_types::{ActorId, AnchorAssociation, ChangeId, ComponentId};
    use std::ffi::CStr;

    /// The C ABI as a host surface: every write goes through the generic entry points with
    /// canonical CBOR host commands, and every result is read from the ABI structs.
    struct FfiSurface;

    fn error(status: u32) -> SurfaceError {
        let name = unsafe { CStr::from_ptr(arca_status_code_name(status)) }
            .to_str()
            .unwrap()
            .to_owned();
        SurfaceError(name)
    }

    fn commit_of(result: Commit) -> SurfaceCommit {
        SurfaceCommit {
            change_id_hex: collab_types::ChangeId::from_bytes(result.change_id).to_hex(),
            outbound_change: result.outbound,
            patches_cbor: result.patches,
            state_hash_hex: collab_types::KernelStateHash::from_bytes(result.state_hash).to_hex(),
            created: decode_created_identities(&result.created).unwrap(),
        }
    }

    impl HostSurface for FfiSurface {
        type Runtime = *mut ArcaRuntime;

        fn new_runtime(&mut self, actor: ActorId) -> Self::Runtime {
            new_runtime(*actor.as_bytes())
        }

        fn restore_runtime(&mut self, snapshot: &[u8], actor: ActorId) -> Self::Runtime {
            let mut runtime = ptr::null_mut();
            assert_eq!(
                unsafe {
                    arca_runtime_from_snapshot(
                        snapshot.as_ptr(),
                        snapshot.len() as u64,
                        id(*actor.as_bytes()),
                        &mut runtime,
                    )
                },
                ARCA_STATUS_OK
            );
            runtime
        }

        fn dispose(&mut self, mut runtime: Self::Runtime) {
            assert_eq!(
                unsafe { arca_runtime_destroy(&mut runtime) },
                ARCA_STATUS_OK
            );
        }

        fn transact(
            &mut self,
            runtime: &mut Self::Runtime,
            undoable: bool,
            host_command: &[u8],
        ) -> Result<SurfaceCommit, SurfaceError> {
            host_transact(*runtime, u8::from(undoable), host_command)
                .map(commit_of)
                .map_err(error)
        }

        fn begin(
            &mut self,
            runtime: &mut Self::Runtime,
            undoable: bool,
        ) -> Result<u64, SurfaceError> {
            let mut handle = 0u64;
            match unsafe {
                arca_runtime_begin_transaction(*runtime, u8::from(undoable), &mut handle)
            } {
                ARCA_STATUS_OK => Ok(handle),
                status => Err(error(status)),
            }
        }

        fn execute(
            &mut self,
            runtime: &mut Self::Runtime,
            transaction: u64,
            host_command: &[u8],
        ) -> Result<SurfaceStep, SurfaceError> {
            host_step(*runtime, transaction, host_command)
                .map(|(patches, created)| SurfaceStep {
                    patches_cbor: patches,
                    created: decode_created_identities(&created).unwrap(),
                })
                .map_err(error)
        }

        fn commit(
            &mut self,
            runtime: &mut Self::Runtime,
            transaction: u64,
        ) -> Result<SurfaceCommit, SurfaceError> {
            let mut result = ArcaCommitResult::default();
            match unsafe { arca_runtime_commit_transaction(*runtime, transaction, &mut result) } {
                ARCA_STATUS_OK => Ok(commit_of(take_commit(result))),
                status => Err(error(status)),
            }
        }

        fn abort(&mut self, runtime: &mut Self::Runtime, transaction: u64) {
            unsafe { arca_runtime_abort_transaction(*runtime, transaction) };
        }

        fn apply_change(
            &mut self,
            runtime: &mut Self::Runtime,
            change: &[u8],
        ) -> Result<SurfaceApply, SurfaceError> {
            let mut result = ArcaApplyResult::default();
            let status = unsafe {
                arca_runtime_apply_change(
                    *runtime,
                    change.as_ptr(),
                    change.len() as u64,
                    &mut result,
                )
            };
            if status != ARCA_STATUS_OK {
                return Err(error(status));
            }
            let applied = SurfaceApply {
                accepted_changes: result.accepted_changes as usize,
                pending_changes: result.pending_changes as usize,
                patches_cbor: buffer_bytes(&result.patch_list_cbor),
                state_hash_hex: collab_types::KernelStateHash::from_bytes(result.state_hash.bytes)
                    .to_hex(),
            };
            unsafe { arca_apply_result_free(&mut result) };
            Ok(applied)
        }

        fn undo_change(
            &mut self,
            runtime: &mut Self::Runtime,
            change_id_hex: &str,
        ) -> Result<SurfaceCommit, SurfaceError> {
            let target = ChangeId::from_hex(change_id_hex).unwrap();
            let mut result = ArcaCommitResult::default();
            match unsafe {
                arca_runtime_undo_change(
                    *runtime,
                    ArcaHash32 {
                        bytes: *target.as_bytes(),
                    },
                    &mut result,
                )
            } {
                ARCA_STATUS_OK => Ok(commit_of(take_commit(result))),
                status => Err(error(status)),
            }
        }

        fn visible_text(&mut self, runtime: &mut Self::Runtime, text_id: TextId) -> String {
            visible_text(*runtime, *text_id.as_bytes())
        }

        fn state_hash_hex(&mut self, runtime: &mut Self::Runtime) -> String {
            collab_types::KernelStateHash::from_bytes(state_hash(*runtime)).to_hex()
        }

        fn snapshot_blob(&mut self, runtime: &mut Self::Runtime) -> Vec<u8> {
            let mut artifact = ArcaSnapshotArtifact::default();
            assert_eq!(
                unsafe { arca_runtime_snapshot(*runtime, &mut artifact) },
                ARCA_STATUS_OK
            );
            let blob = buffer_bytes(&artifact.snapshot_blob_bytes);
            unsafe { arca_snapshot_artifact_free(&mut artifact) };
            blob
        }

        fn registry_keys(&mut self, runtime: &mut Self::Runtime) -> Vec<u8> {
            let mut buffer = ArcaByteBuffer::empty();
            assert_eq!(
                unsafe { arca_runtime_registry_keys(*runtime, &mut buffer) },
                ARCA_STATUS_OK
            );
            let keys = buffer_bytes(&buffer);
            unsafe { arca_buffer_free(&mut buffer) };
            keys
        }

        fn anchor_at(
            &mut self,
            runtime: &mut Self::Runtime,
            text_id: TextId,
            scalar_index: usize,
            association: AnchorAssociation,
        ) -> Vec<u8> {
            let mut buffer = ArcaByteBuffer::empty();
            let association = match association {
                AnchorAssociation::BeforeConcurrent => ARCA_ANCHOR_ASSOC_BEFORE_CONCURRENT,
                AnchorAssociation::AfterConcurrent => ARCA_ANCHOR_ASSOC_AFTER_CONCURRENT,
            };
            assert_eq!(
                unsafe {
                    arca_runtime_anchor_at(
                        *runtime,
                        id(*text_id.as_bytes()),
                        scalar_index as u64,
                        association,
                        &mut buffer,
                    )
                },
                ARCA_STATUS_OK
            );
            let bytes = buffer_bytes(&buffer);
            unsafe { arca_buffer_free(&mut buffer) };
            bytes
        }

        fn resolve_anchor(&mut self, runtime: &mut Self::Runtime, anchor: &[u8]) -> usize {
            let mut resolved = 0u64;
            assert_eq!(
                unsafe {
                    arca_runtime_resolve_anchor(
                        *runtime,
                        anchor.as_ptr(),
                        anchor.len() as u64,
                        &mut resolved,
                    )
                },
                ARCA_STATUS_OK
            );
            resolved as usize
        }

        fn text_block_order(&mut self, runtime: &mut Self::Runtime) -> Vec<ComponentId> {
            let mut buffer = ArcaByteBuffer::empty();
            assert_eq!(
                unsafe { arca_runtime_text_block_order(*runtime, &mut buffer) },
                ARCA_STATUS_OK
            );
            let bytes = buffer_bytes(&buffer);
            unsafe { arca_buffer_free(&mut buffer) };
            bytes
                .chunks(16)
                .map(|chunk| ComponentId::try_from_slice(chunk).unwrap())
                .collect()
        }
    }

    impl ReadSurface for FfiSurface {
        fn read(
            &mut self,
            runtime: &mut Self::Runtime,
            query: &[u8],
        ) -> Result<Vec<u8>, SurfaceError> {
            let mut view = ArcaByteBuffer::empty();
            let status = unsafe {
                arca_runtime_read(*runtime, query.as_ptr(), query.len() as u64, &mut view)
            };
            if status != ARCA_STATUS_OK {
                assert!(view.ptr.is_null());
                return Err(error(status));
            }
            let bytes = buffer_bytes(&view);
            unsafe { arca_buffer_free(&mut view) };
            Ok(bytes)
        }
    }

    #[test]
    fn f1_c_abi_generic_surface_drives_every_vector_to_the_reference_digests_and_the_pin() {
        let generic = run_generic_conformance_suite(&mut FfiSurface);
        assert_eq!(generic.len(), 29);
        // Equal to the Rust generic run, the reference run, and the frozen pin by value.
        assert_eq!(generic, run_generic_conformance_suite(&mut RustHostSurface));
        assert_eq!(
            generic,
            collab_conformance::run_connector_conformance_suite()
        );
        assert_eq!(
            generic,
            collab_conformance::pinned_connector_digests(),
            "the C ABI generic surface must equal the frozen pin by value"
        );
    }

    #[test]
    fn c3_c_abi_replays_the_host_scenarios_from_their_bytes() {
        assert_eq!(
            collab_conformance::host_surface::replay_host_scenarios(&mut FfiSurface),
            1
        );
    }

    #[test]
    fn step2_c_abi_answers_the_recorded_reads_with_the_recorded_bytes() {
        assert_eq!(replay_host_scenario_reads(&mut FfiSurface), 35);
    }
}
