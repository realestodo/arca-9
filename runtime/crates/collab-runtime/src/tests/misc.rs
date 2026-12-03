//! Runtime tests: misc (RM4.2 item 1 split).

use super::*;
use crate::document::DocumentRuntime;
use crate::overlay::CowWrite;

#[test]
fn missing_shared_key_does_not_activate_copy_on_write() {
    let mut shared: SharedMap<u8, std::sync::Arc<String>> =
        BTreeMap::from([(1, std::sync::Arc::new("present".to_owned()))]).into();
    let before = shared.share();
    let mut write = CowWrite::Shared(&mut shared);
    assert!(write.get_mut(&2).is_none());
    assert!(std::sync::Arc::ptr_eq(&before, &shared.share()));
}

#[test]
fn resolved_candidate_source_matches_actor_clock() {
    // RM4.5 R2c: the typed registers kept a resident source change per candidate, which this test
    // matched against the actor clock. A generic register holds OperationIds only, and the causal
    // relation of its candidates is derived from the accepted graph, so the equivalent guard is the
    // round trip: a snapshot of a dataset with concurrent candidates restores to the same state,
    // bytes, and candidates, and the restored replica keeps deriving the relation from its clock.
    let mut local = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let dataset_id = local
        .transact(
            TransactionMetadata::default(),
            &[local.dataset_command(&dataset_fields())],
        )
        .map(|result| created_component_of_commit(&result))
        .unwrap();
    local
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 1)],
        )
        .unwrap();

    let mut remote = local.clone();
    remote.set_actor(actor("00000000000000000000000000000002"));
    let remote_change = remote
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 2)],
        )
        .unwrap()
        .outbound_change;
    local.apply_change(&remote_change).unwrap();
    assert_eq!(
        local
            .dataset(dataset_id)
            .unwrap()
            .candidate_count("row", "score"),
        1,
        "the remote write descends from the local one and replaces it"
    );

    let mut concurrent = local.clone();
    concurrent.set_actor(actor("00000000000000000000000000000004"));
    let concurrent_change = concurrent
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 3)],
        )
        .unwrap()
        .outbound_change;
    let mut sibling = remote.clone();
    sibling.set_actor(actor("00000000000000000000000000000005"));
    let sibling_change = sibling
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 4)],
        )
        .unwrap()
        .outbound_change;
    local.apply_change(&concurrent_change).unwrap();
    local.apply_change(&sibling_change).unwrap();
    assert_eq!(
        local
            .dataset(dataset_id)
            .unwrap()
            .candidate_count("row", "score"),
        2
    );

    let blob = local.current_snapshot().snapshot_blob_bytes().unwrap();
    let decoded = Snapshot::decode_canonical(&blob).unwrap();
    let restored =
        DocumentRuntime::from_snapshot(decoded, actor("00000000000000000000000000000003")).unwrap();
    assert_eq!(restored.state_hash().unwrap(), local.state_hash().unwrap());
    assert_eq!(
        restored.generic_component(dataset_id),
        local.generic_component(dataset_id)
    );
    assert_eq!(
        restored.current_snapshot().snapshot_blob_bytes().unwrap(),
        blob
    );
}
