//! C4 (step 1 of the roadmap of 15-11-2026): every `core.generic.v1` definition of the official
//! catalog (ADR-0023 decision 1) is usable. A component of each is created, placed where its
//! definition allows, and written; invalid values are refused; the document is restored from its
//! snapshot and replicated. This proves the registry file in use. The conformance families per
//! definition, with projections on every surface, are RM8.

use super::*;
use collab_snapshot::kernel::{ComponentProfile, ComponentRegistry};
use collab_types::BlockRef;
use std::collections::BTreeSet;

/// One authored document: the runtime, its outbound changes, the last child of each target, and
/// the type identifiers that it created.
struct Doc {
    runtime: DocumentRuntime,
    changes: Vec<Vec<u8>>,
    last_child: BTreeMap<PlacementTarget, ComponentId>,
    created_types: BTreeSet<String>,
}

fn slot(parent: ComponentId, name: &str) -> PlacementTarget {
    PlacementTarget::ComponentSlot {
        parent,
        slot: name.into(),
    }
}

/// A blob reference (ADR-0023 decision 5), with its keys in canonical order.
fn blob() -> CanonicalValue {
    map(vec![
        ("sha256", CanonicalValue::Bytes(vec![7; 32])),
        ("media_type", t("image/png")),
        ("byte_length", i(1024)),
    ])
}

impl Doc {
    fn new() -> Self {
        Self {
            runtime: runtime(0x61),
            changes: Vec::new(),
            last_child: BTreeMap::new(),
            created_types: BTreeSet::new(),
        }
    }

    fn commit(&mut self, what: &str, commands: &[Command]) -> Vec<CreatedIdentity> {
        let result = self
            .runtime
            .transact(TransactionMetadata::default(), commands)
            .unwrap_or_else(|error| panic!("{what}: {error:?}"));
        self.changes.push(result.outbound_change.clone());
        result.created
    }

    /// A command that the runtime must refuse, leaving the state as it was.
    fn refuse(&mut self, what: &str, command: Command) {
        let before = self.runtime.state_hash().unwrap();
        assert!(
            self.runtime
                .transact(TransactionMetadata::default(), &[command])
                .is_err(),
            "{what} must be refused"
        );
        assert_eq!(
            self.runtime.state_hash().unwrap(),
            before,
            "{what}: a refused command changes nothing"
        );
    }

    fn create_command(type_id: &str, fields: Vec<(&str, CanonicalValue)>) -> Command {
        Command::CreateComponent {
            definition: official_key(type_id),
            initial_fields: fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
            references: BTreeMap::new(),
        }
    }

    /// Creates a component of an official definition and places it as the last child of
    /// `target`.
    fn place(
        &mut self,
        type_id: &str,
        fields: Vec<(&str, CanonicalValue)>,
        target: PlacementTarget,
    ) -> ComponentId {
        let created = self.commit(
            &format!("create {type_id}"),
            &[Self::create_command(type_id, fields)],
        );
        let component_id = match created.first() {
            Some(CreatedIdentity::Component(component_id)) => *component_id,
            other => panic!("create {type_id} reports its component first: {other:?}"),
        };
        let before = self
            .last_child
            .get(&target)
            .map_or(BlockRef::Start, |last| BlockRef::Component(*last));
        self.commit(
            &format!("attach {type_id} to {target:?}"),
            &[Command::AttachComponent {
                component_id,
                target: target.clone(),
                before,
                after: BlockRef::End,
            }],
        );
        self.last_child.insert(target, component_id);
        self.created_types.insert(type_id.to_owned());
        component_id
    }

    fn set(&mut self, component_id: ComponentId, field: &str, value: CanonicalValue) {
        self.commit(
            &format!("set {field}"),
            &[set_field(component_id, field, None, MarkValue::Set(value))],
        );
    }

    fn set_key(
        &mut self,
        component_id: ComponentId,
        field: &str,
        key: &str,
        value: CanonicalValue,
    ) {
        self.commit(
            &format!("set {field}[{key}]"),
            &[set_field(
                component_id,
                field,
                Some(key),
                MarkValue::Set(value),
            )],
        );
    }

    fn refuse_set(&mut self, component_id: ComponentId, field: &str, value: CanonicalValue) {
        self.refuse(
            &format!("set {field} to {value:?}"),
            set_field(component_id, field, None, MarkValue::Set(value)),
        );
    }
}

#[test]
fn every_generic_official_definition_is_created_placed_written_restored_and_replicated() {
    let mut doc = Doc::new();
    let root = PlacementTarget::ScopeRoot;

    // Text blocks: the block styles (decision 4) and the list fields (decision 3).
    let paragraph = doc.place("core.paragraph", vec![], root.clone());
    for (field, value) in [
        ("text_align", t("justify")),
        ("line_height", t("1.5")),
        ("indent", i(2)),
        ("text_indent", i(-1)),
        ("list_type", t("task")),
        ("list_style", t("disc")),
        ("list_id", t("list-a")),
        ("list_start", i(3)),
        ("list_restart", i(1)),
        ("checked", b(true)),
        (
            "list_levels",
            array(vec![
                map(vec![("start", i(1))]),
                map(vec![("restart_after", i(2))]),
            ]),
        ),
    ] {
        doc.set(paragraph, field, value);
    }
    let heading = doc.place("core.heading", vec![("level", i(2))], root.clone());
    doc.set(heading, "text_align", t("center"));

    // The closed formats and bounds refuse what the ADR excludes.
    doc.refuse_set(paragraph, "line_height", t("01.5"));
    doc.refuse_set(paragraph, "line_height", t("0"));
    doc.refuse_set(paragraph, "indent", i(17));
    doc.refuse_set(paragraph, "text_indent", i(-17));
    doc.refuse_set(paragraph, "text_align", t("middle"));
    doc.refuse_set(paragraph, "list_type", t("ordered"));
    doc.refuse_set(heading, "level", i(7));

    // Containers hold flow blocks.
    let quote = doc.place("core.blockquote", vec![], root.clone());
    doc.place("core.paragraph", vec![], slot(quote, "content"));
    doc.set(quote, "indent", i(1));
    doc.place("core.horizontal-rule", vec![], root.clone());
    let callout = doc.place(
        "core.callout",
        vec![
            ("variant", t("warning")),
            ("icon", t("!")),
            ("background_color", t("#fff3cd")),
        ],
        root.clone(),
    );
    doc.place("core.paragraph", vec![], slot(callout, "content"));
    doc.refuse_set(callout, "background_color", t("caf\u{e9}"));
    let code = doc.place(
        "core.code-block",
        vec![("language", t("rust"))],
        root.clone(),
    );
    doc.set(code, "indent", i(1));

    // Columns: a group holds columns, and a column holds flow blocks.
    let group = doc.place("core.column-group", vec![], root.clone());
    for width in ["40%", "60%"] {
        let column = doc.place(
            "core.column",
            vec![("width", t(width))],
            slot(group, "columns"),
        );
        doc.place("core.paragraph", vec![], slot(column, "content"));
        doc.refuse_set(column, "width", t("40"));
    }

    // Details: one summary block and a body.
    let details = doc.place("core.details", vec![], root.clone());
    doc.place(
        "core.heading",
        vec![("level", i(3))],
        slot(details, "summary"),
    );
    doc.place("core.paragraph", vec![], slot(details, "content"));

    doc.place("core.equation", vec![], root.clone());
    let drawing = doc.place(
        "core.excalidraw",
        vec![("app_state", map(vec![("theme", t("light"))]))],
        root.clone(),
    );
    doc.set_key(
        drawing,
        "elements",
        "el-1",
        map(vec![
            ("x", i(10)),
            ("id", t("el-1")),
            ("type", t("rectangle")),
            ("index", t("a0")),
            ("width", t("12.5")),
        ]),
    );
    doc.set_key(drawing, "files", "file-1", blob());
    // An element without its fractional index is refused (decision 4).
    doc.refuse(
        "an element without index",
        set_field(
            drawing,
            "elements",
            Some("el-2"),
            MarkValue::Set(map(vec![("id", t("el-2")), ("type", t("ellipse"))])),
        ),
    );

    let footnote = doc.place(
        "core.footnote-definition",
        vec![("identifier", t("fn-1"))],
        root.clone(),
    );
    doc.place("core.paragraph", vec![], slot(footnote, "content"));
    // The identifier is immutable after the creation, and it is a token without whitespace.
    doc.refuse_set(footnote, "identifier", t("fn-2"));
    doc.refuse(
        "a footnote identifier with a space",
        Doc::create_command("core.footnote-definition", vec![("identifier", t("fn 3"))]),
    );
    doc.refuse(
        "a footnote without its identifier",
        Doc::create_command("core.footnote-definition", vec![]),
    );

    // Media: a blob reference, the embed fields, and the decimal width.
    for media in ["core.image", "core.video", "core.audio", "core.file"] {
        let component = doc.place(
            media,
            vec![
                ("blob", blob()),
                ("url", t("https://example.com/asset")),
                ("align", t("center")),
            ],
            root.clone(),
        );
        if media == "core.audio" {
            // Audio has no width (decision 1).
            doc.refuse_set(component, "width", t("320"));
        } else {
            doc.set(component, "width", t("320"));
            doc.refuse_set(component, "width", t("320.50"));
        }
        if media == "core.file" {
            doc.set(component, "name", t("report.pdf"));
        }
        doc.refuse_set(component, "align", t("justify"));
    }
    let embed = doc.place(
        "core.media-embed",
        vec![
            ("url", t("https://example.com/video")),
            ("source_kind", t("iframe")),
        ],
        root.clone(),
    );
    doc.set(embed, "provider", t("example"));
    doc.refuse_set(embed, "source_kind", t("script"));
    doc.refuse(
        "an embed without its url",
        Doc::create_command("core.media-embed", vec![]),
    );

    // A document table: columns and rows are components, and a cell is the slot family of a row,
    // keyed by a column (decision 2).
    let table = doc.place("core.table", vec![("margin_left", t("0"))], root.clone());
    let column_a = doc.place(
        "core.table-column",
        vec![("width", t("120"))],
        slot(table, "columns"),
    );
    let column_b = doc.place("core.table-column", vec![], slot(table, "columns"));
    let row = doc.place(
        "core.table-row",
        vec![("height", t("24.5"))],
        slot(table, "rows"),
    );
    let cell_a = slot(row, &format!("cell:{}", column_a.to_hex()));
    let cell_b = slot(row, &format!("cell:{}", column_b.to_hex()));
    let in_cell_a = doc.place("core.paragraph", vec![], cell_a.clone());
    let in_cell_b = doc.place("core.heading", vec![("level", i(4))], cell_b.clone());
    doc.set_key(
        row,
        "cell_attributes",
        &column_a.to_hex(),
        map(vec![
            ("header", b(true)),
            ("col_span", i(2)),
            ("background", t("#eeeeee")),
        ]),
    );
    doc.refuse(
        "a column span of zero",
        set_field(
            row,
            "cell_attributes",
            Some(&column_b.to_hex()),
            MarkValue::Set(map(vec![("col_span", i(0))])),
        ),
    );
    doc.refuse_set(row, "height", t("0"));

    doc.place("core.toc", vec![], root.clone());

    // Review finding R10: rules that the walk above did not reach.
    doc.refuse(
        "a heading without its level",
        Doc::create_command("core.heading", vec![]),
    );
    doc.refuse_set(
        paragraph,
        "list_levels",
        array((0..10).map(|_| map(vec![("start", i(1))])).collect()),
    );
    doc.refuse_set(callout, "background_color", t(&"a".repeat(65)));
    // A column is not root placeable, and the columns slot of a group admits only columns.
    let loose_column = match doc
        .commit(
            "create a loose column",
            &[Doc::create_command("core.column", vec![])],
        )
        .first()
    {
        Some(CreatedIdentity::Component(component_id)) => *component_id,
        other => panic!("the loose column reports its component first: {other:?}"),
    };
    doc.refuse(
        "a column at the root",
        Command::AttachComponent {
            component_id: loose_column,
            target: root.clone(),
            before: BlockRef::Component(doc.last_child[&root]),
            after: BlockRef::End,
        },
    );
    let stray_heading = match doc
        .commit(
            "create a stray heading",
            &[Doc::create_command("core.heading", vec![("level", i(2))])],
        )
        .first()
    {
        Some(CreatedIdentity::Component(component_id)) => *component_id,
        other => panic!("the stray heading reports its component first: {other:?}"),
    };
    let group_columns = slot(group, "columns");
    doc.refuse(
        "a heading in the columns of a group",
        Command::AttachComponent {
            component_id: stray_heading,
            target: group_columns.clone(),
            before: BlockRef::Component(doc.last_child[&group_columns]),
            after: BlockRef::End,
        },
    );

    // Every generic definition of the official set was created and placed.
    let generic: BTreeSet<String> = ComponentRegistry::official()
        .definitions()
        .filter(|definition| definition.profile() == ComponentProfile::Generic)
        .map(|definition| definition.key().type_id.clone())
        .collect();
    assert_eq!(generic.len(), 21);
    assert_eq!(doc.created_types, generic);

    // The placement is what the commands asked for, with no skipped placement.
    let state = doc.runtime.component_state().unwrap();
    assert!(
        state.placement_diagnostics().is_empty(),
        "no placement was skipped: {:?}",
        state.placement_diagnostics()
    );
    assert_eq!(state.slot_children(&root).len(), 18);
    assert_eq!(state.slot_children(&root)[0], paragraph);
    assert_eq!(state.slot_children(&root)[1], heading);
    assert_eq!(
        state.slot_children(&slot(table, "columns")),
        [column_a, column_b]
    );
    assert_eq!(state.slot_children(&slot(table, "rows")), [row]);
    assert_eq!(state.slot_children(&cell_a), [in_cell_a]);
    assert_eq!(state.slot_children(&cell_b), [in_cell_b]);
    assert_eq!(state.slot_children(&slot(group, "columns")).len(), 2);
    assert_eq!(state.slot_children(&slot(details, "summary")).len(), 1);
    let expected_hash = doc.runtime.state_hash().unwrap();

    // The document is restored from its snapshot with the same state.
    let snapshot = doc
        .runtime
        .current_snapshot()
        .snapshot_blob_bytes()
        .unwrap();
    let restored = DocumentRuntime::from_snapshot(
        collab_snapshot::Snapshot::decode_canonical(&snapshot).expect("the snapshot is admitted"),
        ActorId::from_bytes([0x62; 16]),
    )
    .unwrap();
    assert_eq!(restored.state_hash().unwrap(), expected_hash);
    assert_eq!(
        restored.component_state().unwrap().all_slot_children(),
        state.all_slot_children()
    );

    // A replica converges in delivery order and in reverse order.
    let mut ordered = runtime(0x63);
    for change in &doc.changes {
        ordered.apply_change(change).unwrap();
    }
    assert_eq!(ordered.state_hash().unwrap(), expected_hash);
    let mut reversed = runtime(0x64);
    for change in doc.changes.iter().rev() {
        reversed.apply_change(change).unwrap();
    }
    assert_eq!(reversed.state_hash().unwrap(), expected_hash);
}

#[test]
fn the_only_child_of_every_official_slot_can_leave_it() {
    // Owner decision 16-11-2026: every slot of the official catalog has minimum 0. ADR-0018
    // enforces a minimum when a child leaves a slot, so with a minimum above zero the only child
    // of such a slot could not be detached, moved, or tombstoned.
    let mut doc = Doc::new();
    let root = PlacementTarget::ScopeRoot;
    let group = doc.place("core.column-group", vec![], root.clone());
    let column = doc.place(
        "core.column",
        vec![("width", t("50%"))],
        slot(group, "columns"),
    );
    let body = doc.place("core.paragraph", vec![], slot(column, "content"));
    let details = doc.place("core.details", vec![], root.clone());
    let summary = doc.place("core.paragraph", vec![], slot(details, "summary"));
    let table = doc.place("core.table", vec![], root.clone());
    let table_column = doc.place("core.table-column", vec![], slot(table, "columns"));
    for (what, component_id, target) in [
        ("the only block of a column", body, slot(column, "content")),
        ("the only column of a group", column, slot(group, "columns")),
        (
            "the summary of a details",
            summary,
            slot(details, "summary"),
        ),
        (
            "the only column of a table",
            table_column,
            slot(table, "columns"),
        ),
    ] {
        doc.commit(
            &format!("detach {what}"),
            &[Command::DetachComponent { component_id }],
        );
        assert_eq!(
            doc.runtime.children_view(&target).unwrap(),
            Vec::<ComponentId>::new(),
            "{what} left its slot"
        );
    }
    let mut replica = runtime(0x62);
    for change in &doc.changes {
        replica.apply_change(change).unwrap();
    }
    assert_eq!(
        replica.state_hash().unwrap(),
        doc.runtime.state_hash().unwrap(),
        "a replica converges"
    );
}

#[test]
fn core_toc_supports_optional_ascii_color_field_and_set_field() {
    use collab_history::FieldView;

    let mut doc = Doc::new();
    let root = PlacementTarget::ScopeRoot;

    // 1. core.toc@1 remains valid with no initial fields and accepts SetField("color", ...).
    let toc = doc.place("core.toc", vec![], root.clone());
    assert_eq!(
        doc.runtime.component_view(toc).unwrap().fields.get("color"),
        Some(&FieldView::Value(None))
    );

    doc.set(toc, "color", t("#2563eb"));
    assert_eq!(
        doc.runtime.component_view(toc).unwrap().fields.get("color"),
        Some(&FieldView::Value(Some(t("#2563eb"))))
    );

    // Exact 64-byte printable ASCII boundary passes.
    let max_ascii = "a".repeat(64);
    doc.set(toc, "color", t(&max_ascii));
    assert_eq!(
        doc.runtime.component_view(toc).unwrap().fields.get("color"),
        Some(&FieldView::Value(Some(t(&max_ascii))))
    );

    // Clearing optional color succeeds.
    doc.commit(
        "clear core.toc color",
        &[set_field(toc, "color", None, MarkValue::Clear)],
    );
    assert_eq!(
        doc.runtime.component_view(toc).unwrap().fields.get("color"),
        Some(&FieldView::Value(None))
    );

    // 2. Initial color on CreateComponent succeeds.
    let colored_toc = doc.place("core.toc", vec![("color", t("rgb(16, 185, 129)"))], root);
    assert_eq!(
        doc.runtime
            .component_view(colored_toc)
            .unwrap()
            .fields
            .get("color"),
        Some(&FieldView::Value(Some(t("rgb(16, 185, 129)"))))
    );

    // 3. Invalid color values are rejected cleanly without mutating state.
    doc.refuse_set(toc, "color", t(&"a".repeat(65)));
    doc.refuse_set(toc, "color", t(""));
    doc.refuse_set(toc, "color", t("caf\u{00e9}"));
    doc.refuse_set(toc, "color", t("red\nblue"));
    doc.refuse_set(toc, "color", i(42));

    // 4. Replicate to a second runtime and verify convergence.
    let mut replica = runtime(0x63);
    for change in &doc.changes {
        replica.apply_change(change).unwrap();
    }
    assert_eq!(
        replica.state_hash().unwrap(),
        doc.runtime.state_hash().unwrap()
    );
}
