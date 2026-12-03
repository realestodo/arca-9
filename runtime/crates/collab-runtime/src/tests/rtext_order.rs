//! Runtime tests: the order of a restored replica is the order of a live one (RM4.7 review fix,
//! X1).
//!
//! The RM4.7 review found a history H1 (eight operations by eight actors, every origin honest in the
//! view of its author) in which a replica restored from a snapshot ordered the text differently
//! from a replica that applied the same changes live, with equal state hashes, and the planner found
//! the smaller history H0 (seven inserts by seven actors). Here both are built the way a host builds
//! them: typed `InsertText` commands on real replicas, one change each. The text of H1 by SPEC-005 is
//! `Z0YXPQWE` and the text of H0 is `vuyxpqw` (derived by hand in `collab-text`,
//! `rebuild_order_tests`).

use super::*;
use crate::document::DocumentRuntime;
use collab_snapshot::Snapshot;

const H1_TEXT: &str = "Z0YXPQWE";

fn replica_actor(number: u32) -> ActorId {
    ActorId::from_hex(&format!("{number:032x}")).unwrap()
}

/// A replica forked from `base` as the actor `number`, after it applied `changes`.
fn fork(base: &DocumentRuntime, number: u32, changes: &[&Vec<u8>]) -> DocumentRuntime {
    let mut replica = base.clone();
    replica.set_actor(replica_actor(number));
    for change in changes {
        replica.apply_change(change).unwrap();
    }
    replica
}

/// One change that inserts `text` at the scalar index `at` of the root text.
fn type_at(replica: &mut DocumentRuntime, text_id: TextId, at: usize, text: &str) -> Vec<u8> {
    replica
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: at,
                text: text.into(),
            }],
        )
        .unwrap()
        .outbound_change
}

fn restore(runtime: &DocumentRuntime, number: u32) -> DocumentRuntime {
    let bytes = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    DocumentRuntime::from_snapshot(
        Snapshot::decode_canonical(&bytes).unwrap(),
        replica_actor(number),
    )
    .unwrap()
}

#[test]
fn h1_typed_on_real_replicas_reads_the_same_live_and_after_a_snapshot_restore() {
    let mut base = DocumentRuntime::new(
        DocumentId::from_bytes([0x71; 16]),
        ScopeId::from_bytes([0x72; 16]),
        replica_actor(100),
    );
    let text_id = seed_root(&mut base, "E");

    // Z and W: concurrent, each before E.
    let mut author_z = fork(&base, 11, &[]);
    let change_z = type_at(&mut author_z, text_id, 0, "Z");
    let mut author_w = fork(&base, 12, &[]);
    let change_w = type_at(&mut author_w, text_id, 0, "W");
    // Q saw E, Z, and W: between Z and W.
    let mut author_q = fork(&base, 1, &[&change_z, &change_w]);
    let change_q = type_at(&mut author_q, text_id, 1, "Q");
    // P0 and P saw E and Z: between Z and E, concurrently.
    let mut author_p0 = fork(&base, 2, &[&change_z]);
    let change_p0 = type_at(&mut author_p0, text_id, 1, "0");
    let mut author_p = fork(&base, 3, &[&change_z]);
    let change_p = type_at(&mut author_p, text_id, 1, "P");
    // X saw E, Z, P0, and P: between P0 and P.
    let mut author_x = fork(&base, 20, &[&change_z, &change_p0, &change_p]);
    let change_x = type_at(&mut author_x, text_id, 2, "X");
    // Y saw E, Z, W, P0, and Q: between P0 and Q.
    let mut author_y = fork(&base, 21, &[&change_z, &change_w, &change_p0, &change_q]);
    let change_y = type_at(&mut author_y, text_id, 2, "Y");
    assert_eq!(author_x.text(text_id).unwrap().visible_text(), "Z0XPE");
    assert_eq!(author_y.text(text_id).unwrap().visible_text(), "Z0YQWE");

    // A live observer applies every change.
    let all = [
        &change_z, &change_w, &change_q, &change_p0, &change_p, &change_x, &change_y,
    ];
    let mut observer = fork(&base, 99, &[]);
    for change in all {
        observer.apply_change(change).unwrap();
    }
    assert_eq!(observer.text(text_id).unwrap().visible_text(), H1_TEXT);

    // A replica restored from the snapshot of the observer reads the same text and has the same
    // state hash.
    let restored = restore(&observer, 98);
    assert_eq!(
        restored.text(text_id).unwrap().visible_text(),
        H1_TEXT,
        "the restored replica orders H1 as the live observer does"
    );
    assert_eq!(
        restored.state_hash().unwrap(),
        observer.state_hash().unwrap()
    );
    // Every author, once it has received everything, reads the same.
    for author in [&author_x, &author_y, &author_z] {
        let mut replica = author.clone();
        replica.set_actor(replica_actor(50));
        for change in all {
            // An author already holds its own change, and a duplicate delivery is a no-op.
            let _ = replica.apply_change(change);
        }
        assert_eq!(replica.text(text_id).unwrap().visible_text(), H1_TEXT);
    }

    // A later honest insert between Y and X, authored on the live order, is admitted by the live
    // replica and by the restored replica, and both read the same text and the same state hash.
    let mut late = fork(&observer, 60, &[]);
    let between = H1_TEXT.chars().position(|c| c == 'Y').unwrap() + 1;
    assert_eq!(&H1_TEXT[between..=between], "X");
    let change_late = type_at(&mut late, text_id, between, "!");
    assert_eq!(late.text(text_id).unwrap().visible_text(), "Z0Y!XPQWE");

    let mut live = observer.clone();
    live.apply_change(&change_late).unwrap();
    let mut restored = restored;
    restored.apply_change(&change_late).unwrap();
    assert_eq!(live.text(text_id).unwrap().visible_text(), "Z0Y!XPQWE");
    assert_eq!(
        restored.text(text_id).unwrap().visible_text(),
        "Z0Y!XPQWE",
        "the restored replica places the late insert between Y and X"
    );
    assert_eq!(restored.state_hash().unwrap(), live.state_hash().unwrap());
    assert_eq!(
        restore(&live, 97).text(text_id).unwrap().visible_text(),
        "Z0Y!XPQWE"
    );
}

const H0_TEXT: &str = "vuyxpqw";

/// H0, the smallest honest history that an AtomId-ranked rebuild orders differently from a live replica
/// (seven inserts, each by its own actor; the numbers are the actor identities), through real
/// replicas. The root text is created empty first, so v and w, which saw nothing else, type into it
/// concurrently.
#[test]
fn h0_typed_on_real_replicas_reads_the_same_live_and_after_a_snapshot_restore() {
    let mut base = DocumentRuntime::new(
        DocumentId::from_bytes([0x73; 16]),
        ScopeId::from_bytes([0x74; 16]),
        replica_actor(100),
    );
    let text_id = create_root(&mut base);

    // v and w: concurrent, each into the empty text.
    let mut author_v = fork(&base, 4, &[]);
    let change_v = type_at(&mut author_v, text_id, 0, "v");
    let mut author_w = fork(&base, 5, &[]);
    let change_w = type_at(&mut author_w, text_id, 0, "w");
    // u and p saw v: after v, concurrently.
    let mut author_u = fork(&base, 2, &[&change_v]);
    let change_u = type_at(&mut author_u, text_id, 1, "u");
    let mut author_p = fork(&base, 3, &[&change_v]);
    let change_p = type_at(&mut author_p, text_id, 1, "p");
    // q saw v and w: between them.
    let mut author_q = fork(&base, 1, &[&change_v, &change_w]);
    let change_q = type_at(&mut author_q, text_id, 1, "q");
    // x saw v, u, and p: between u and p.
    let mut author_x = fork(&base, 6, &[&change_v, &change_u, &change_p]);
    let change_x = type_at(&mut author_x, text_id, 2, "x");
    // y saw v, w, u, and q: between u and q.
    let mut author_y = fork(&base, 7, &[&change_v, &change_w, &change_u, &change_q]);
    let change_y = type_at(&mut author_y, text_id, 2, "y");
    assert_eq!(author_x.text(text_id).unwrap().visible_text(), "vuxp");
    assert_eq!(author_y.text(text_id).unwrap().visible_text(), "vuyqw");

    let all = [
        &change_v, &change_w, &change_u, &change_p, &change_q, &change_x, &change_y,
    ];
    let mut observer = fork(&base, 99, &[]);
    for change in all {
        observer.apply_change(change).unwrap();
    }
    assert_eq!(observer.text(text_id).unwrap().visible_text(), H0_TEXT);

    let restored = restore(&observer, 98);
    assert_eq!(
        restored.text(text_id).unwrap().visible_text(),
        H0_TEXT,
        "the restored replica orders H0 as the live observer does"
    );
    assert_eq!(
        restored.state_hash().unwrap(),
        observer.state_hash().unwrap()
    );
    for author in [&author_x, &author_y, &author_v] {
        let mut replica = author.clone();
        replica.set_actor(replica_actor(50));
        for change in all {
            let _ = replica.apply_change(change);
        }
        assert_eq!(replica.text(text_id).unwrap().visible_text(), H0_TEXT);
    }

    // A later honest insert between y and x is admitted live and by the restored replica.
    let mut late = fork(&observer, 60, &[]);
    let between = H0_TEXT.chars().position(|c| c == 'y').unwrap() + 1;
    assert_eq!(&H0_TEXT[between..=between], "x");
    let change_late = type_at(&mut late, text_id, between, "!");
    assert_eq!(late.text(text_id).unwrap().visible_text(), "vuy!xpqw");
    let mut live = observer.clone();
    live.apply_change(&change_late).unwrap();
    let mut restored = restored;
    restored.apply_change(&change_late).unwrap();
    assert_eq!(live.text(text_id).unwrap().visible_text(), "vuy!xpqw");
    assert_eq!(
        restored.text(text_id).unwrap().visible_text(),
        "vuy!xpqw",
        "the restored replica places the late insert between y and x"
    );
    assert_eq!(restored.state_hash().unwrap(), live.state_hash().unwrap());
}
