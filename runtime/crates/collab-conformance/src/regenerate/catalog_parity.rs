//! Deterministic multi-actor concurrent conformance histories for `catalog-parity-v1-goldens.json`
//! (RM8a; ADR-0023 §7 and ADR-0024 Decisions 1–5).
//!
//! Every family is described as an explicit 3- or 4-step history across 2 or 3 distinct actors
//! with at least one causal dependency edge and at least one concurrent branch. Each family is
//! executed through `histories::execute` and verified across all `N!` delivery permutations
//! (`histories::merged`) before encoding its canonical state, snapshot blob, read queries/views
//! (`ReadQuery` tags `1..=8`), and derived table/chart projections.

use std::collections::{BTreeMap, BTreeSet};

use collab_history::{encode_read_query, ReadQuery};
use collab_types::inline_catalog::InlineKind;
use collab_types::{
    AuthoringPrivileges, CanonicalValue, CommentStatus, DatasetCellValue, DatasetFieldType,
    DefinitionKey, MarkBoundaryMode, MarkValue, PlacementTarget, ProtectedAction,
    ProtectedDefinitionRule, ScopePolicyV1, ScopeRootLeading, ScopeRootLeadingEntry,
    ScopeRootPolicy, TextPolicyOverride,
};
use serde_json::{json, Value};

use super::histories::{self, Act, Beside, Definition, Executed, History, Label, Step, Where};
use super::{derived_definition, hex_string, pretty};

const OBSERVER: [u8; 16] = [0xee; 16];

fn doc_id(n: u8) -> [u8; 16] {
    [0xd0, 0x08, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, n]
}

fn scope_id(n: u8) -> [u8; 16] {
    [0x5c, 0x08, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, n]
}

fn actor_id(tag: u8) -> [u8; 16] {
    [tag; 16]
}

fn txt(s: &str) -> CanonicalValue {
    CanonicalValue::Text(s.to_owned())
}

fn int(v: i128) -> CanonicalValue {
    CanonicalValue::Int(v)
}

fn boolean(v: bool) -> CanonicalValue {
    CanonicalValue::Bool(v)
}

fn obj(entries: Vec<(&str, CanonicalValue)>) -> CanonicalValue {
    CanonicalValue::Map(
        entries
            .into_iter()
            .map(|(k, v)| (CanonicalValue::Text(k.to_owned()), v))
            .collect(),
    )
}

fn blob_ref(
    seed: u8,
    byte_length: i128,
    media_type: &str,
    external_url: Option<&str>,
) -> CanonicalValue {
    let mut entries = vec![
        ("sha256", CanonicalValue::Bytes(vec![seed; 32])),
        ("byte_length", int(byte_length)),
        ("media_type", txt(media_type)),
    ];
    if let Some(url) = external_url {
        entries.push(("external_url", txt(url)));
    }
    obj(entries)
}

fn set_state(component: Label, field: &'static str, value: CanonicalValue) -> Act {
    Act::SetField {
        component,
        field,
        key: None,
        value: MarkValue::Set(value),
    }
}

fn clear_state(component: Label, field: &'static str) -> Act {
    Act::SetField {
        component,
        field,
        key: None,
        value: MarkValue::Clear,
    }
}

fn set_map(component: Label, field: &'static str, key: &str, value: CanonicalValue) -> Act {
    Act::SetField {
        component,
        field,
        key: Some(key.to_owned()),
        value: MarkValue::Set(value),
    }
}

fn clear_map(component: Label, field: &'static str, key: &str) -> Act {
    Act::SetField {
        component,
        field,
        key: Some(key.to_owned()),
        value: MarkValue::Clear,
    }
}

fn create_official(
    label: Label,
    type_id: &'static str,
    fields: Vec<(&'static str, CanonicalValue)>,
) -> Act {
    Act::CreateGeneric {
        label,
        definition: Definition::Official(type_id, 1),
        fields,
        references: vec![],
    }
}

fn create_with_source(
    label: Label,
    type_id: &'static str,
    fields: Vec<(&'static str, CanonicalValue)>,
    source: Label,
) -> Act {
    Act::CreateGeneric {
        label,
        definition: Definition::Official(type_id, 1),
        fields,
        references: vec![("source", source)],
    }
}

fn attach_root(component: Label, before: Beside, after: Beside) -> Act {
    Act::Attach {
        component,
        to: Where::Root,
        before,
        after,
    }
}

fn attach_slot(
    component: Label,
    parent: Label,
    slot: &'static str,
    before: Beside,
    after: Beside,
) -> Act {
    Act::Attach {
        component,
        to: Where::Slot(parent, slot),
        before,
        after,
    }
}

enum ReadSpec {
    Component(&'static str, Label),
    RootChildren(&'static str),
    SlotChildren(&'static str, Label, &'static str),
    FamilyChildren(&'static str, Label, &'static str, Label),
    Text(&'static str, Label),
    CommentIds(&'static str),
    Comment(&'static str, Label),
    RootTexts(&'static str),
    ResolveReference(&'static str, Label, &'static str),
    EffectiveRegistry(&'static str),
    ScopePolicy(&'static str),
}

impl ReadSpec {
    fn id(&self) -> &'static str {
        match self {
            Self::Component(id, _)
            | Self::RootChildren(id)
            | Self::SlotChildren(id, _, _)
            | Self::FamilyChildren(id, _, _, _)
            | Self::Text(id, _)
            | Self::CommentIds(id)
            | Self::Comment(id, _)
            | Self::RootTexts(id)
            | Self::ResolveReference(id, _, _)
            | Self::EffectiveRegistry(id)
            | Self::ScopePolicy(id) => id,
        }
    }

    fn query(&self, executed: &Executed) -> Result<ReadQuery, String> {
        Ok(match self {
            Self::Component(_, label) => ReadQuery::Component(executed.component(label)?),
            Self::RootChildren(_) => ReadQuery::Children(PlacementTarget::ScopeRoot),
            Self::SlotChildren(_, parent, slot) => {
                ReadQuery::Children(PlacementTarget::ComponentSlot {
                    parent: executed.component(parent)?,
                    slot: (*slot).to_owned(),
                })
            }
            Self::FamilyChildren(_, parent, prefix, key) => {
                ReadQuery::Children(PlacementTarget::ComponentSlot {
                    parent: executed.component(parent)?,
                    slot: format!("{prefix}:{}", executed.component(key)?.to_hex()),
                })
            }
            Self::Text(_, label) => ReadQuery::Text(executed.text(label)?),
            Self::CommentIds(_) => ReadQuery::CommentIds,
            Self::Comment(_, label) => ReadQuery::Comment(executed.comment(label)?),
            Self::RootTexts(_) => ReadQuery::RootTexts,
            Self::ResolveReference(_, label, field) => ReadQuery::ResolveReference {
                component_id: executed.component(label)?,
                field: (*field).to_owned(),
            },
            Self::EffectiveRegistry(_) => ReadQuery::EffectiveRegistry,
            Self::ScopePolicy(_) => ReadQuery::ScopePolicy,
        })
    }
}

struct FamilySpec {
    id: &'static str,
    category: &'static str,
    subject: &'static str,
    history: History,
    reads: Vec<ReadSpec>,
    table_projections: Vec<Label>,
    chart_projections: Vec<Label>,
    chart_projection_errors: Vec<(Label, &'static str)>,
}

fn slot_spec(allowed: &[(&str, u32)], max: Option<i128>) -> CanonicalValue {
    let allowed_definitions = allowed
        .iter()
        .map(|(type_id, schema_version)| {
            obj(vec![
                ("schema_version", int((*schema_version).into())),
                ("type_id", txt(type_id)),
            ])
        })
        .collect();
    obj(vec![
        (
            "allowed_definitions",
            CanonicalValue::Array(allowed_definitions),
        ),
        ("max", max.map_or(CanonicalValue::Null, int)),
        ("min", int(0)),
    ])
}

fn irrumpe_wide_columns_manifest() -> Result<CanonicalValue, String> {
    let mut manifest =
        derived_definition(("core.column-group", 1), "irrumpe.wide-columns", 1, None)?;
    let CanonicalValue::Map(entries) = &mut manifest else {
        return Err("wide-columns manifest must be a map".into());
    };
    for (k, v) in entries.iter_mut() {
        if k == &CanonicalValue::Text("slots".into()) {
            *v = obj(vec![("columns", slot_spec(&[("core.column", 1)], Some(8)))]);
        }
    }
    Ok(manifest)
}

fn irrumpe_gallery_manifest() -> Result<CanonicalValue, String> {
    let mut manifest = derived_definition(("core.image", 1), "irrumpe.gallery", 1, None)?;
    let CanonicalValue::Map(entries) = &mut manifest else {
        return Err("gallery manifest must be a map".into());
    };
    let caption_field = obj(vec![
        ("kind", txt("owned_resource")),
        ("state_class", txt("replicated")),
        ("required", boolean(true)),
        ("primitive", txt("RText")),
        ("text_policy", txt("rich")),
    ]);
    let layout_field = obj(vec![
        ("kind", txt("profile_state")),
        ("state_class", txt("replicated")),
        ("required", boolean(false)),
        ("immutable", boolean(false)),
        (
            "value_schema",
            obj(vec![
                ("type", txt("text")),
                (
                    "enum",
                    CanonicalValue::Array(vec![txt("grid"), txt("masonry")]),
                ),
            ]),
        ),
    ]);
    for (k, v) in entries.iter_mut() {
        if k == &CanonicalValue::Text("fields".into()) {
            *v = obj(vec![
                ("caption", caption_field.clone()),
                ("layout", layout_field.clone()),
            ]);
        } else if k == &CanonicalValue::Text("slots".into()) {
            *v = obj(vec![("items", slot_spec(&[("core.image", 1)], Some(12)))]);
        }
    }
    Ok(manifest)
}

fn wave1_section_manifest() -> Result<CanonicalValue, String> {
    let mut manifest = derived_definition(("core.callout", 1), "com.example.section", 1, None)?;
    let CanonicalValue::Map(entries) = &mut manifest else {
        return Err("section manifest must be a map".into());
    };
    let section_key_field = obj(vec![
        ("kind", txt("profile_state")),
        ("state_class", txt("replicated")),
        ("required", boolean(true)),
        ("immutable", boolean(true)),
        ("unique_among_siblings", boolean(true)),
        (
            "value_schema",
            obj(vec![("type", txt("text")), ("max_bytes", int(64))]),
        ),
    ]);
    let title_field = obj(vec![
        ("kind", txt("owned_resource")),
        ("state_class", txt("replicated")),
        ("required", boolean(true)),
        ("primitive", txt("RText")),
        ("text_policy", txt("rich")),
        (
            "allowed_marks",
            CanonicalValue::Array(vec![txt("core.bold")]),
        ),
        ("allowed_inlines", CanonicalValue::Array(vec![])),
    ]);
    let content_slot = obj(vec![
        ("allowed_definitions", CanonicalValue::Array(vec![])),
        (
            "allowed_capabilities",
            CanonicalValue::Array(vec![txt("core.flow-block")]),
        ),
        ("max", CanonicalValue::Null),
        ("min", int(0)),
    ]);
    for (k, v) in entries.iter_mut() {
        if k == &CanonicalValue::Text("capabilities".into()) {
            *v = CanonicalValue::Array(vec![txt("core.container")]);
        } else if k == &CanonicalValue::Text("fields".into()) {
            *v = obj(vec![
                ("section_key", section_key_field.clone()),
                ("title", title_field.clone()),
            ]);
        } else if k == &CanonicalValue::Text("slots".into()) {
            *v = obj(vec![("content", content_slot.clone())]);
        }
    }
    Ok(manifest)
}

fn wave1_flow_card_manifest() -> Result<CanonicalValue, String> {
    let mut manifest = derived_definition(("core.paragraph", 1), "com.example.flow-card", 1, None)?;
    let CanonicalValue::Map(entries) = &mut manifest else {
        return Err("flow-card manifest must be a map".into());
    };
    let title_field = obj(vec![
        ("kind", txt("owned_resource")),
        ("state_class", txt("replicated")),
        ("required", boolean(true)),
        ("primitive", txt("RText")),
        ("text_policy", txt("rich")),
        (
            "allowed_marks",
            CanonicalValue::Array(vec![txt("core.italic")]),
        ),
        ("allowed_inlines", CanonicalValue::Array(vec![])),
    ]);
    for (k, v) in entries.iter_mut() {
        if k == &CanonicalValue::Text("fields".into()) {
            *v = obj(vec![("title", title_field.clone())]);
        }
    }
    Ok(manifest)
}

fn mark_family(
    num: u8,
    id: &'static str,
    key: &'static str,
    val_a: CanonicalValue,
    val_b: CanonicalValue,
) -> FamilySpec {
    let p = "p";
    FamilySpec {
        id,
        category: "mark",
        subject: key,
        history: History {
            case: id,
            document: doc_id(num),
            scope: scope_id(num),
            steps: vec![
                Step {
                    label: "setup",
                    actor: actor_id(0x40),
                    observes: vec![],
                    sequence: 1,
                    depends_on: vec![],
                    acts: vec![
                        create_official(p, "core.paragraph", vec![]),
                        attach_root(p, Beside::Start, Beside::End),
                        Act::Insert {
                            component: p,
                            scalar_index: 0,
                            text: "abcdefghij",
                        },
                    ],
                },
                Step {
                    label: "set-high",
                    actor: actor_id(0xf0),
                    observes: vec!["setup"],
                    sequence: 1,
                    depends_on: vec!["setup"],
                    acts: vec![
                        Act::Mark {
                            component: p,
                            start: 1,
                            end: 5,
                            key,
                            value: Some(val_a.clone()),
                            mode: MarkBoundaryMode::Fixed,
                        },
                        Act::Mark {
                            component: p,
                            start: 6,
                            end: 9,
                            key,
                            value: Some(val_a),
                            mode: MarkBoundaryMode::Expanding,
                        },
                    ],
                },
                Step {
                    label: "causal-override",
                    actor: actor_id(0x10),
                    observes: vec!["setup", "set-high"],
                    sequence: 1,
                    depends_on: vec!["set-high"],
                    acts: vec![
                        Act::Mark {
                            component: p,
                            start: 2,
                            end: 4,
                            key,
                            value: None,
                            mode: MarkBoundaryMode::Fixed,
                        },
                        Act::Mark {
                            component: p,
                            start: 6,
                            end: 8,
                            key,
                            value: Some(val_b.clone()),
                            mode: MarkBoundaryMode::Expanding,
                        },
                    ],
                },
                Step {
                    label: "concurrent-branch",
                    actor: actor_id(0x80),
                    observes: vec!["setup"],
                    sequence: 1,
                    depends_on: vec!["setup"],
                    acts: vec![
                        Act::Insert {
                            component: p,
                            scalar_index: 1,
                            text: "L",
                        },
                        Act::Insert {
                            component: p,
                            scalar_index: 10,
                            text: "R",
                        },
                        Act::Mark {
                            component: p,
                            start: 4,
                            end: 8,
                            key,
                            value: Some(val_b),
                            mode: MarkBoundaryMode::Fixed,
                        },
                    ],
                },
            ],
        },
        reads: vec![
            ReadSpec::Component("paragraph", p),
            ReadSpec::Text("paragraph-text", p),
        ],
        table_projections: vec![],
        chart_projections: vec![],
        chart_projection_errors: vec![],
    }
}

fn definition_families() -> Result<Vec<FamilySpec>, String> {
    let families = vec![
        // 1. core.audio@1
        FamilySpec {
            id: "def-core-audio-v1",
            category: "definition",
            subject: "core.audio@1",
            history: History {
                case: "def-core-audio-v1",
                document: doc_id(1),
                scope: scope_id(1),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "audio",
                                "core.audio",
                                vec![
                                    ("url", txt("https://example.test/audio.mp3")),
                                    ("provider", txt("self")),
                                    ("align", txt("center")),
                                    (
                                        "blob",
                                        blob_ref(
                                            0xa1,
                                            4096,
                                            "audio/mpeg",
                                            Some("https://cdn.example.test/a1.mp3"),
                                        ),
                                    ),
                                ],
                            ),
                            attach_root("audio", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "audio",
                                scalar_index: 0,
                                text: "Intro clip",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("audio", "source_url", txt("https://example.test/raw/a1")),
                            set_state("audio", "align", txt("right")),
                            Act::Insert {
                                component: "audio",
                                scalar_index: 10,
                                text: " (stereo)",
                            },
                            Act::Mark {
                                component: "audio",
                                start: 0,
                                end: 5,
                                key: "core.bold",
                                value: Some(boolean(true)),
                                mode: MarkBoundaryMode::Fixed,
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("audio", "align", txt("left")),
                            set_state("audio", "line_height", txt("1.5")),
                            Act::Insert {
                                component: "audio",
                                scalar_index: 0,
                                text: "Audio: ",
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("audio", "audio"),
                ReadSpec::RootChildren("root"),
                ReadSpec::Text("caption", "audio"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 2. core.blockquote@1
        FamilySpec {
            id: "def-core-blockquote-v1",
            category: "definition",
            subject: "core.blockquote@1",
            history: History {
                case: "def-core-blockquote-v1",
                document: doc_id(2),
                scope: scope_id(2),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "bq",
                                "core.blockquote",
                                vec![("indent", int(1)), ("text_align", txt("start"))],
                            ),
                            create_official("p1", "core.paragraph", vec![]),
                            attach_root("bq", Beside::Start, Beside::End),
                            attach_slot("p1", "bq", "content", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "p1",
                                scalar_index: 0,
                                text: "Quote body",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            create_official("p2", "core.paragraph", vec![]),
                            attach_slot(
                                "p2",
                                "bq",
                                "content",
                                Beside::Component("p1"),
                                Beside::End,
                            ),
                            Act::Insert {
                                component: "p2",
                                scalar_index: 0,
                                text: "Attribution",
                            },
                            set_state("bq", "text_align", txt("center")),
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("bq", "text_align", txt("right")),
                            set_state("bq", "list_type", txt("bulleted")),
                            Act::Insert {
                                component: "p1",
                                scalar_index: 10,
                                text: " — edited",
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("blockquote", "bq"),
                ReadSpec::SlotChildren("blockquote-content", "bq", "content"),
                ReadSpec::Component("p1", "p1"),
                ReadSpec::Text("p1-text", "p1"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 3. core.callout@1
        FamilySpec {
            id: "def-core-callout-v1",
            category: "definition",
            subject: "core.callout@1",
            history: History {
                case: "def-core-callout-v1",
                document: doc_id(3),
                scope: scope_id(3),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "callout",
                                "core.callout",
                                vec![
                                    ("variant", txt("info")),
                                    ("icon", txt("bulb")),
                                    ("background_color", txt("#EEF6FF")),
                                ],
                            ),
                            create_official("p1", "core.paragraph", vec![]),
                            attach_root("callout", Beside::Start, Beside::End),
                            attach_slot("p1", "callout", "content", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "p1",
                                scalar_index: 0,
                                text: "Note text",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("callout", "variant", txt("warning")),
                            set_state("callout", "background_color", txt("rgb(255, 248, 220)")),
                            Act::Insert {
                                component: "p1",
                                scalar_index: 9,
                                text: "!",
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("callout", "variant", txt("tip")),
                            set_state("callout", "icon", txt("star")),
                            create_official("p2", "core.paragraph", vec![]),
                            attach_slot(
                                "p2",
                                "callout",
                                "content",
                                Beside::Component("p1"),
                                Beside::End,
                            ),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("callout", "callout"),
                ReadSpec::SlotChildren("callout-content", "callout", "content"),
                ReadSpec::Text("p1-text", "p1"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 4. core.chart-view@1 (valid chart_projection v1 + rule V2 column type mismatch error)
        FamilySpec {
            id: "def-core-chart-view-v1",
            category: "definition",
            subject: "core.chart-view@1",
            history: History {
                case: "def-core-chart-view-v1",
                document: doc_id(4),
                scope: scope_id(4),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            Act::Dataset {
                                label: "ds",
                                fields: vec![
                                    ("label", DatasetFieldType::Text),
                                    ("amount", DatasetFieldType::Int),
                                ],
                            },
                            attach_root("ds", Beside::Start, Beside::End),
                            Act::CellValue {
                                dataset: "ds",
                                row: "r1",
                                field: "label",
                                value: DatasetCellValue::Text("Q1".into()),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "r1",
                                field: "amount",
                                value: DatasetCellValue::Int(120),
                            },
                            create_with_source(
                                "chart_ok",
                                "core.chart-view",
                                vec![
                                    ("label_field", txt("label")),
                                    ("value_field", txt("amount")),
                                ],
                                "ds",
                            ),
                            attach_root("chart_ok", Beside::Component("ds"), Beside::End),
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::CellValue {
                                dataset: "ds",
                                row: "r2",
                                field: "label",
                                value: DatasetCellValue::Text("Q2".into()),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "r2",
                                field: "amount",
                                value: DatasetCellValue::Int(250),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "r1",
                                field: "amount",
                                value: DatasetCellValue::Int(135),
                            },
                            create_with_source(
                                "chart_bad",
                                "core.chart-view",
                                vec![
                                    ("label_field", txt("amount")),
                                    ("value_field", txt("label")),
                                ],
                                "ds",
                            ),
                            attach_root("chart_bad", Beside::Component("chart_ok"), Beside::End),
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::CellValue {
                                dataset: "ds",
                                row: "r1",
                                field: "amount",
                                value: DatasetCellValue::Int(140),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "r3",
                                field: "label",
                                value: DatasetCellValue::Text("Q3".into()),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "r3",
                                field: "amount",
                                value: DatasetCellValue::Int(90),
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("chart-ok", "chart_ok"),
                ReadSpec::Component("chart-bad", "chart_bad"),
                ReadSpec::ResolveReference("chart-ok-source", "chart_ok", "source"),
                ReadSpec::ResolveReference("chart-bad-source", "chart_bad", "source"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec!["chart_ok"],
            chart_projection_errors: vec![("chart_bad", "InvalidRange")],
        },
        // 5. core.code-block@1 (plain text policy)
        FamilySpec {
            id: "def-core-code-block-v1",
            category: "definition",
            subject: "core.code-block@1",
            history: History {
                case: "def-core-code-block-v1",
                document: doc_id(5),
                scope: scope_id(5),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "cb",
                                "core.code-block",
                                vec![("language", txt("rust"))],
                            ),
                            attach_root("cb", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "cb",
                                scalar_index: 0,
                                text: "fn main() {}",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("cb", "language", txt("typescript")),
                            set_state("cb", "line_height", txt("1.4")),
                            Act::Insert {
                                component: "cb",
                                scalar_index: 12,
                                text: "\nprintln!();",
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("cb", "language", txt("swift")),
                            set_state("cb", "indent", int(2)),
                            Act::Insert {
                                component: "cb",
                                scalar_index: 0,
                                text: "// doc\n",
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("code-block", "cb"),
                ReadSpec::Text("code-text", "cb"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 6. core.column-group@1 (max=5 6th-column skip diagnostic)
        FamilySpec {
            id: "def-core-column-group-v1",
            category: "definition",
            subject: "core.column-group@1",
            history: History {
                case: "def-core-column-group-v1",
                document: doc_id(6),
                scope: scope_id(6),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("cg", "core.column-group", vec![]),
                            create_official("c1", "core.column", vec![("width", txt("20%"))]),
                            create_official("c2", "core.column", vec![("width", txt("20%"))]),
                            create_official("c3", "core.column", vec![("width", txt("20%"))]),
                            attach_root("cg", Beside::Start, Beside::End),
                            attach_slot("c1", "cg", "columns", Beside::Start, Beside::End),
                            attach_slot(
                                "c2",
                                "cg",
                                "columns",
                                Beside::Component("c1"),
                                Beside::End,
                            ),
                            attach_slot(
                                "c3",
                                "cg",
                                "columns",
                                Beside::Component("c2"),
                                Beside::End,
                            ),
                        ],
                    },
                    Step {
                        label: "add-two",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            create_official("c4", "core.column", vec![("width", txt("20%"))]),
                            create_official("c5", "core.column", vec![("width", txt("20%"))]),
                            attach_slot(
                                "c4",
                                "cg",
                                "columns",
                                Beside::Component("c3"),
                                Beside::End,
                            ),
                            attach_slot(
                                "c5",
                                "cg",
                                "columns",
                                Beside::Component("c4"),
                                Beside::End,
                            ),
                        ],
                    },
                    Step {
                        label: "add-sixth",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            create_official("c6", "core.column", vec![("width", txt("10%"))]),
                            attach_slot(
                                "c6",
                                "cg",
                                "columns",
                                Beside::Component("c3"),
                                Beside::End,
                            ),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("column-group", "cg"),
                ReadSpec::SlotChildren("columns", "cg", "columns"),
                ReadSpec::Component("sixth-column", "c6"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 7. core.column@1 (decimal_percent width + root_placeable: false ForgeRootAttach diagnostic)
        FamilySpec {
            id: "def-core-column-v1",
            category: "definition",
            subject: "core.column@1",
            history: History {
                case: "def-core-column-v1",
                document: doc_id(7),
                scope: scope_id(7),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("cg", "core.column-group", vec![]),
                            create_official("col", "core.column", vec![("width", txt("50%"))]),
                            create_official("p1", "core.paragraph", vec![]),
                            attach_root("cg", Beside::Start, Beside::End),
                            attach_slot("col", "cg", "columns", Beside::Start, Beside::End),
                            attach_slot("p1", "col", "content", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "p1",
                                scalar_index: 0,
                                text: "Left col",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("col", "width", txt("33.33%")),
                            create_official("p2", "core.paragraph", vec![]),
                            attach_slot(
                                "p2",
                                "col",
                                "content",
                                Beside::Component("p1"),
                                Beside::End,
                            ),
                            Act::Insert {
                                component: "p2",
                                scalar_index: 0,
                                text: "Item 2",
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("col", "width", txt("66.67%")),
                            create_official(
                                "orphan_col",
                                "core.column",
                                vec![("width", txt("25%"))],
                            ),
                            Act::ForgeRootAttach("orphan_col"),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("column", "col"),
                ReadSpec::SlotChildren("column-content", "col", "content"),
                ReadSpec::Component("orphan-column", "orphan_col"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 8. core.dataset@1
        FamilySpec {
            id: "def-core-dataset-v1",
            category: "definition",
            subject: "core.dataset@1",
            history: History {
                case: "def-core-dataset-v1",
                document: doc_id(8),
                scope: scope_id(8),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            Act::Dataset {
                                label: "ds",
                                fields: vec![
                                    ("title", DatasetFieldType::Text),
                                    ("count", DatasetFieldType::Int),
                                ],
                            },
                            attach_root("ds", Beside::Start, Beside::End),
                            Act::CellValue {
                                dataset: "ds",
                                row: "row1",
                                field: "title",
                                value: DatasetCellValue::Text("Alpha".into()),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "row1",
                                field: "count",
                                value: DatasetCellValue::Int(10),
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::CellValue {
                                dataset: "ds",
                                row: "row1",
                                field: "count",
                                value: DatasetCellValue::Int(20),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "row2",
                                field: "title",
                                value: DatasetCellValue::Text("Beta".into()),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "row2",
                                field: "count",
                                value: DatasetCellValue::Int(5),
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::CellValue {
                                dataset: "ds",
                                row: "row1",
                                field: "count",
                                value: DatasetCellValue::Int(30),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "row1",
                                field: "title",
                                value: DatasetCellValue::Text("Alpha-2".into()),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "row3",
                                field: "title",
                                value: DatasetCellValue::Text("Gamma".into()),
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("dataset", "ds"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 9. core.details@1 (summary max=1 skip diagnostic + open local-field omission)
        FamilySpec {
            id: "def-core-details-v1",
            category: "definition",
            subject: "core.details@1",
            history: History {
                case: "def-core-details-v1",
                document: doc_id(9),
                scope: scope_id(9),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("det", "core.details", vec![("indent", int(1))]),
                            create_official("body1", "core.paragraph", vec![]),
                            attach_root("det", Beside::Start, Beside::End),
                            attach_slot("body1", "det", "content", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "body1",
                                scalar_index: 0,
                                text: "Details body",
                            },
                        ],
                    },
                    Step {
                        label: "summary-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            create_official("sum1", "core.heading", vec![("level", int(3))]),
                            attach_slot("sum1", "det", "summary", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "sum1",
                                scalar_index: 0,
                                text: "Summary A",
                            },
                            set_state("det", "text_align", txt("left")),
                        ],
                    },
                    Step {
                        label: "summary-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            create_official("sum2", "core.paragraph", vec![]),
                            attach_slot("sum2", "det", "summary", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "sum2",
                                scalar_index: 0,
                                text: "Summary B",
                            },
                            set_state("det", "text_align", txt("justify")),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("details", "det"),
                ReadSpec::SlotChildren("summary", "det", "summary"),
                ReadSpec::SlotChildren("content", "det", "content"),
                ReadSpec::Component("summary-winner", "sum1"),
                ReadSpec::Component("summary-skipped", "sum2"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 10. core.equation@1 (plain text policy)
        FamilySpec {
            id: "def-core-equation-v1",
            category: "definition",
            subject: "core.equation@1",
            history: History {
                case: "def-core-equation-v1",
                document: doc_id(10),
                scope: scope_id(10),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("eq", "core.equation", vec![]),
                            attach_root("eq", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "eq",
                                scalar_index: 0,
                                text: "\\int_0^1 x^2 dx",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![Act::Insert {
                            component: "eq",
                            scalar_index: 15,
                            text: " = \\frac{1}{3}",
                        }],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![Act::Insert {
                            component: "eq",
                            scalar_index: 0,
                            text: "I = ",
                        }],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("equation", "eq"),
                ReadSpec::Text("tex", "eq"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 11. core.excalidraw@1 (concurrent elements profile_map add/update/clear + fractional index + files blob-reference)
        FamilySpec {
            id: "def-core-excalidraw-v1",
            category: "definition",
            subject: "core.excalidraw@1",
            history: History {
                case: "def-core-excalidraw-v1",
                document: doc_id(11),
                scope: scope_id(11),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "ex",
                                "core.excalidraw",
                                vec![(
                                    "app_state",
                                    obj(vec![
                                        ("viewBackgroundColor", txt("#ffffff")),
                                        ("gridSize", int(20)),
                                    ]),
                                )],
                            ),
                            attach_root("ex", Beside::Start, Beside::End),
                            set_map(
                                "ex",
                                "elements",
                                "el-1",
                                obj(vec![
                                    ("id", txt("el-1")),
                                    ("type", txt("rectangle")),
                                    ("index", txt("a0")),
                                    ("x", txt("10.5")),
                                    ("y", txt("-4.25")),
                                ]),
                            ),
                            set_map(
                                "ex",
                                "elements",
                                "el-2",
                                obj(vec![
                                    ("id", txt("el-2")),
                                    ("type", txt("ellipse")),
                                    ("index", txt("a1")),
                                    ("x", int(100)),
                                    ("y", int(50)),
                                ]),
                            ),
                            set_map(
                                "ex",
                                "files",
                                "file-1",
                                blob_ref(0xe1, 2048, "image/png", None),
                            ),
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_map(
                                "ex",
                                "elements",
                                "el-1",
                                obj(vec![
                                    ("id", txt("el-1")),
                                    ("type", txt("rectangle")),
                                    ("index", txt("a0")),
                                    ("x", txt("12.75")),
                                    ("y", txt("-4.25")),
                                ]),
                            ),
                            clear_map("ex", "elements", "el-2"),
                            set_map(
                                "ex",
                                "elements",
                                "el-3",
                                obj(vec![
                                    ("id", txt("el-3")),
                                    ("type", txt("arrow")),
                                    ("index", txt("a0V")),
                                ]),
                            ),
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_map(
                                "ex",
                                "elements",
                                "el-1",
                                obj(vec![
                                    ("id", txt("el-1")),
                                    ("type", txt("rectangle")),
                                    ("index", txt("a0")),
                                    ("x", txt("15.25")),
                                    ("y", txt("-4.25")),
                                ]),
                            ),
                            set_map(
                                "ex",
                                "elements",
                                "el-2",
                                obj(vec![
                                    ("id", txt("el-2")),
                                    ("type", txt("ellipse")),
                                    ("index", txt("a2")),
                                    ("x", int(120)),
                                    ("y", int(60)),
                                ]),
                            ),
                            set_map(
                                "ex",
                                "files",
                                "file-2",
                                blob_ref(
                                    0xe2,
                                    512,
                                    "image/svg+xml",
                                    Some("https://cdn.example.test/e2.svg"),
                                ),
                            ),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("excalidraw", "ex"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 12. core.file@1
        FamilySpec {
            id: "def-core-file-v1",
            category: "definition",
            subject: "core.file@1",
            history: History {
                case: "def-core-file-v1",
                document: doc_id(12),
                scope: scope_id(12),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "file",
                                "core.file",
                                vec![
                                    ("name", txt("spec.pdf")),
                                    ("url", txt("https://example.test/spec.pdf")),
                                    ("width", txt("480")),
                                    ("align", txt("left")),
                                    ("blob", blob_ref(0xf1, 8192, "application/pdf", None)),
                                ],
                            ),
                            attach_root("file", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "file",
                                scalar_index: 0,
                                text: "Specification PDF",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("file", "name", txt("spec-v2.pdf")),
                            set_state("file", "width", txt("640.5")),
                            Act::Insert {
                                component: "file",
                                scalar_index: 17,
                                text: " v2",
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("file", "name", txt("spec-final.pdf")),
                            set_state("file", "align", txt("center")),
                            set_state("file", "text_indent", int(-2)),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("file", "file"),
                ReadSpec::Text("caption", "file"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 13. core.footnote-definition@1
        FamilySpec {
            id: "def-core-footnote-definition-v1",
            category: "definition",
            subject: "core.footnote-definition@1",
            history: History {
                case: "def-core-footnote-definition-v1",
                document: doc_id(13),
                scope: scope_id(13),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "fn1",
                                "core.footnote-definition",
                                vec![("identifier", txt("fn-1"))],
                            ),
                            create_official("p1", "core.paragraph", vec![]),
                            attach_root("fn1", Beside::Start, Beside::End),
                            attach_slot("p1", "fn1", "content", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "p1",
                                scalar_index: 0,
                                text: "Primary citation",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Insert {
                                component: "p1",
                                scalar_index: 16,
                                text: " (2026)",
                            },
                            create_official("p2", "core.paragraph", vec![]),
                            attach_slot(
                                "p2",
                                "fn1",
                                "content",
                                Beside::Component("p1"),
                                Beside::End,
                            ),
                            Act::Insert {
                                component: "p2",
                                scalar_index: 0,
                                text: "Second paragraph",
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Insert {
                                component: "p1",
                                scalar_index: 0,
                                text: "See: ",
                            },
                            set_state("p1", "indent", int(1)),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("footnote", "fn1"),
                ReadSpec::SlotChildren("footnote-content", "fn1", "content"),
                ReadSpec::Text("p1-text", "p1"),
                ReadSpec::Text("p2-text", "p2"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 14. core.heading@1
        FamilySpec {
            id: "def-core-heading-v1",
            category: "definition",
            subject: "core.heading@1",
            history: History {
                case: "def-core-heading-v1",
                document: doc_id(14),
                scope: scope_id(14),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("h", "core.heading", vec![("level", int(1))]),
                            attach_root("h", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "h",
                                scalar_index: 0,
                                text: "Chapter One",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("h", "level", int(2)),
                            set_state("h", "text_align", txt("center")),
                            Act::Insert {
                                component: "h",
                                scalar_index: 11,
                                text: " — Draft",
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("h", "level", int(3)),
                            set_state("h", "line_height", txt("1.25")),
                            Act::Mark {
                                component: "h",
                                start: 0,
                                end: 7,
                                key: "core.bold",
                                value: Some(boolean(true)),
                                mode: MarkBoundaryMode::Fixed,
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("heading", "h"),
                ReadSpec::Text("heading-text", "h"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 15. core.horizontal-rule@1
        FamilySpec {
            id: "def-core-horizontal-rule-v1",
            category: "definition",
            subject: "core.horizontal-rule@1",
            history: History {
                case: "def-core-horizontal-rule-v1",
                document: doc_id(15),
                scope: scope_id(15),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("p1", "core.paragraph", vec![]),
                            create_official("hr", "core.horizontal-rule", vec![]),
                            create_official("p2", "core.paragraph", vec![]),
                            attach_root("p1", Beside::Start, Beside::End),
                            attach_root("hr", Beside::Component("p1"), Beside::End),
                            attach_root("p2", Beside::Component("hr"), Beside::End),
                            Act::Insert {
                                component: "p1",
                                scalar_index: 0,
                                text: "Above",
                            },
                            Act::Insert {
                                component: "p2",
                                scalar_index: 0,
                                text: "Below",
                            },
                        ],
                    },
                    Step {
                        label: "move-hr",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Move {
                                component: "hr",
                                to: Where::Root,
                                before: Beside::Start,
                                after: Beside::Component("p1"),
                            },
                            create_official("hr2", "core.horizontal-rule", vec![]),
                            attach_root("hr2", Beside::Component("p2"), Beside::End),
                        ],
                    },
                    Step {
                        label: "tombstone-hr",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![Act::Tombstone("hr")],
                    },
                    Step {
                        label: "restore-hr",
                        actor: actor_id(0x02),
                        observes: vec!["tombstone-hr"],
                        sequence: 2,
                        depends_on: vec!["move-hr", "tombstone-hr"],
                        acts: vec![Act::Restore {
                            component: "hr",
                            to: Where::Root,
                            before: Beside::Component("p1"),
                            after: Beside::Component("p2"),
                        }],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("hr", "hr"),
                ReadSpec::Component("hr2", "hr2"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 16. core.image@1
        FamilySpec {
            id: "def-core-image-v1",
            category: "definition",
            subject: "core.image@1",
            history: History {
                case: "def-core-image-v1",
                document: doc_id(16),
                scope: scope_id(16),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "img",
                                "core.image",
                                vec![
                                    ("url", txt("https://example.test/diagram.png")),
                                    ("width", txt("800")),
                                    ("align", txt("center")),
                                    ("blob", blob_ref(0x16, 16384, "image/png", None)),
                                ],
                            ),
                            attach_root("img", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "img",
                                scalar_index: 0,
                                text: "System diagram",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("img", "width", txt("1024.5")),
                            set_state("img", "align", txt("right")),
                            Act::Mark {
                                component: "img",
                                start: 0,
                                end: 6,
                                key: "core.italic",
                                value: Some(boolean(true)),
                                mode: MarkBoundaryMode::Fixed,
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("img", "width", txt("960")),
                            set_state("img", "align", txt("left")),
                            Act::Insert {
                                component: "img",
                                scalar_index: 0,
                                text: "Fig 1: ",
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("image", "img"),
                ReadSpec::Text("caption", "img"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 17. core.media-embed@1
        FamilySpec {
            id: "def-core-media-embed-v1",
            category: "definition",
            subject: "core.media-embed@1",
            history: History {
                case: "def-core-media-embed-v1",
                document: doc_id(17),
                scope: scope_id(17),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "emb",
                                "core.media-embed",
                                vec![
                                    ("url", txt("https://example.test/embed/42")),
                                    ("provider", txt("youtube")),
                                    ("source_url", txt("https://example.test/watch?v=42")),
                                    ("source_kind", txt("iframe")),
                                    ("width", txt("640")),
                                    ("align", txt("center")),
                                ],
                            ),
                            attach_root("emb", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "emb",
                                scalar_index: 0,
                                text: "Demo video",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("emb", "source_kind", txt("url")),
                            set_state("emb", "width", txt("720")),
                            Act::Insert {
                                component: "emb",
                                scalar_index: 10,
                                text: " (HD)",
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("emb", "source_kind", txt("allowlisted_snippet")),
                            set_state("emb", "align", txt("right")),
                            set_state("emb", "line_height", txt("1.3")),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("media-embed", "emb"),
                ReadSpec::Text("caption", "emb"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 18. core.paragraph@1
        FamilySpec {
            id: "def-core-paragraph-v1",
            category: "definition",
            subject: "core.paragraph@1",
            history: History {
                case: "def-core-paragraph-v1",
                document: doc_id(18),
                scope: scope_id(18),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("p", "core.paragraph", vec![]),
                            attach_root("p", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "p",
                                scalar_index: 0,
                                text: "Hello world",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Insert {
                                component: "p",
                                scalar_index: 5,
                                text: " brave",
                            },
                            set_state("p", "text_align", txt("justify")),
                            Act::Mark {
                                component: "p",
                                start: 0,
                                end: 5,
                                key: "core.bold",
                                value: Some(boolean(true)),
                                mode: MarkBoundaryMode::Fixed,
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Delete {
                                component: "p",
                                start: 6,
                                end: 11,
                            },
                            Act::Insert {
                                component: "p",
                                scalar_index: 6,
                                text: "ArcaNine",
                            },
                            set_state("p", "indent", int(2)),
                            set_state("p", "text_align", txt("start")),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("paragraph", "p"),
                ReadSpec::Text("text", "p"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 19. core.table-column@1 (F3 column tombstone hiding cells & refusing new cell attach + restore + root_placeable: false)
        FamilySpec {
            id: "def-core-table-column-v1",
            category: "definition",
            subject: "core.table-column@1",
            history: History {
                case: "def-core-table-column-v1",
                document: doc_id(19),
                scope: scope_id(19),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x02),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("tbl", "core.table", vec![]),
                            create_official("c1", "core.table-column", vec![("width", txt("120"))]),
                            create_official("c2", "core.table-column", vec![("width", txt("180"))]),
                            create_official("r1", "core.table-row", vec![]),
                            create_official("p1", "core.paragraph", vec![]),
                            create_official("p2", "core.paragraph", vec![]),
                            attach_root("tbl", Beside::Start, Beside::End),
                            attach_slot("c1", "tbl", "columns", Beside::Start, Beside::End),
                            attach_slot(
                                "c2",
                                "tbl",
                                "columns",
                                Beside::Component("c1"),
                                Beside::End,
                            ),
                            attach_slot("r1", "tbl", "rows", Beside::Start, Beside::End),
                            Act::Attach {
                                component: "p1",
                                to: Where::Family("r1", "cell", "c1"),
                                before: Beside::Start,
                                after: Beside::End,
                            },
                            Act::Attach {
                                component: "p2",
                                to: Where::Family("r1", "cell", "c2"),
                                before: Beside::Start,
                                after: Beside::End,
                            },
                            Act::Insert {
                                component: "p1",
                                scalar_index: 0,
                                text: "Col1",
                            },
                            Act::Insert {
                                component: "p2",
                                scalar_index: 0,
                                text: "Col2",
                            },
                        ],
                    },
                    Step {
                        label: "tombstone-col",
                        actor: actor_id(0x01),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![Act::Tombstone("c2"), set_state("c1", "width", txt("150"))],
                    },
                    Step {
                        label: "concurrent-cell-and-root",
                        actor: actor_id(0x02),
                        observes: vec![],
                        sequence: 2,
                        depends_on: vec!["setup"],
                        acts: vec![
                            create_official("p3", "core.paragraph", vec![]),
                            Act::Attach {
                                component: "p3",
                                to: Where::Family("r1", "cell", "c2"),
                                before: Beside::Component("p2"),
                                after: Beside::End,
                            },
                            create_official(
                                "orphan_col",
                                "core.table-column",
                                vec![("width", txt("90"))],
                            ),
                            Act::ForgeRootAttach("orphan_col"),
                        ],
                    },
                    Step {
                        label: "restore-col",
                        actor: actor_id(0x03),
                        observes: vec!["setup", "tombstone-col"],
                        sequence: 1,
                        depends_on: vec!["tombstone-col"],
                        acts: vec![
                            Act::Restore {
                                component: "c2",
                                to: Where::Slot("tbl", "columns"),
                                before: Beside::Component("c1"),
                                after: Beside::End,
                            },
                            set_state("c2", "width", txt("200.5")),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("table", "tbl"),
                ReadSpec::SlotChildren("columns", "tbl", "columns"),
                ReadSpec::Component("c1", "c1"),
                ReadSpec::Component("c2", "c2"),
                ReadSpec::Component("p2-preserved", "p2"),
                ReadSpec::Component("p3-refused", "p3"),
                ReadSpec::Component("orphan-col", "orphan_col"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 20. core.table-row@1 (height, cell_attributes, slot family cell, root_placeable: false)
        FamilySpec {
            id: "def-core-table-row-v1",
            category: "definition",
            subject: "core.table-row@1",
            history: History {
                case: "def-core-table-row-v1",
                document: doc_id(20),
                scope: scope_id(20),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("tbl", "core.table", vec![]),
                            create_official("c1", "core.table-column", vec![]),
                            create_official("c2", "core.table-column", vec![]),
                            create_official("r1", "core.table-row", vec![("height", txt("36.5"))]),
                            create_official("p1", "core.paragraph", vec![]),
                            attach_root("tbl", Beside::Start, Beside::End),
                            attach_slot("c1", "tbl", "columns", Beside::Start, Beside::End),
                            attach_slot(
                                "c2",
                                "tbl",
                                "columns",
                                Beside::Component("c1"),
                                Beside::End,
                            ),
                            attach_slot("r1", "tbl", "rows", Beside::Start, Beside::End),
                            Act::Attach {
                                component: "p1",
                                to: Where::Family("r1", "cell", "c1"),
                                before: Beside::Start,
                                after: Beside::End,
                            },
                            Act::Insert {
                                component: "p1",
                                scalar_index: 0,
                                text: "Header 1",
                            },
                            Act::SetMapKeyByComponent {
                                component: "r1",
                                field: "cell_attributes",
                                key_component: "c1",
                                value: MarkValue::Set(obj(vec![
                                    ("header", boolean(true)),
                                    ("background", txt("#F5F5F5")),
                                    (
                                        "borders",
                                        obj(vec![(
                                            "bottom",
                                            obj(vec![("color", txt("#ccc")), ("width", int(1))]),
                                        )]),
                                    ),
                                ])),
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("r1", "height", txt("42")),
                            Act::SetMapKeyByComponent {
                                component: "r1",
                                field: "cell_attributes",
                                key_component: "c2",
                                value: MarkValue::Set(obj(vec![
                                    ("header", boolean(true)),
                                    ("col_span", int(1)),
                                    ("row_span", int(1)),
                                ])),
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("r1", "height", txt("48.25")),
                            create_official("orphan_row", "core.table-row", vec![]),
                            Act::ForgeRootAttach("orphan_row"),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("row", "r1"),
                ReadSpec::FamilyChildren("cell-c1", "r1", "cell", "c1"),
                ReadSpec::Component("orphan-row", "orphan_row"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 21. core.table@1 (M1–M3 merge/split + F4 row tombstone/restore cascade)
        FamilySpec {
            id: "def-core-table-v1",
            category: "definition",
            subject: "core.table@1",
            history: History {
                case: "def-core-table-v1",
                document: doc_id(21),
                scope: scope_id(21),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "tbl",
                                "core.table",
                                vec![("margin_left", txt("12.5"))],
                            ),
                            create_official("c1", "core.table-column", vec![("width", txt("160"))]),
                            create_official("c2", "core.table-column", vec![("width", txt("160"))]),
                            create_official("r1", "core.table-row", vec![]),
                            create_official("r2", "core.table-row", vec![]),
                            create_official("p11", "core.paragraph", vec![]),
                            create_official("p12", "core.paragraph", vec![]),
                            create_official("p21", "core.paragraph", vec![]),
                            attach_root("tbl", Beside::Start, Beside::End),
                            attach_slot("c1", "tbl", "columns", Beside::Start, Beside::End),
                            attach_slot(
                                "c2",
                                "tbl",
                                "columns",
                                Beside::Component("c1"),
                                Beside::End,
                            ),
                            attach_slot("r1", "tbl", "rows", Beside::Start, Beside::End),
                            attach_slot("r2", "tbl", "rows", Beside::Component("r1"), Beside::End),
                            Act::Attach {
                                component: "p11",
                                to: Where::Family("r1", "cell", "c1"),
                                before: Beside::Start,
                                after: Beside::End,
                            },
                            Act::Attach {
                                component: "p12",
                                to: Where::Family("r1", "cell", "c2"),
                                before: Beside::Start,
                                after: Beside::End,
                            },
                            Act::Attach {
                                component: "p21",
                                to: Where::Family("r2", "cell", "c1"),
                                before: Beside::Start,
                                after: Beside::End,
                            },
                            Act::Insert {
                                component: "p11",
                                scalar_index: 0,
                                text: "A1",
                            },
                            Act::Insert {
                                component: "p12",
                                scalar_index: 0,
                                text: "B1",
                            },
                            Act::Insert {
                                component: "p21",
                                scalar_index: 0,
                                text: "A2",
                            },
                            Act::SetMapKeyByComponent {
                                component: "r1",
                                field: "cell_attributes",
                                key_component: "c1",
                                value: MarkValue::Set(obj(vec![("header", boolean(true))])),
                            },
                            Act::SetMapKeyByComponent {
                                component: "r1",
                                field: "cell_attributes",
                                key_component: "c2",
                                value: MarkValue::Set(obj(vec![("background", txt("#eeeeee"))])),
                            },
                        ],
                    },
                    Step {
                        label: "merge-cells",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 2,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Move {
                                component: "p12",
                                to: Where::Family("r1", "cell", "c1"),
                                before: Beside::Component("p11"),
                                after: Beside::End,
                            },
                            Act::SetMapKeyByComponent {
                                component: "r1",
                                field: "cell_attributes",
                                key_component: "c2",
                                value: MarkValue::Clear,
                            },
                            Act::SetMapKeyByComponent {
                                component: "r1",
                                field: "cell_attributes",
                                key_component: "c1",
                                value: MarkValue::Set(obj(vec![
                                    ("header", boolean(true)),
                                    ("col_span", int(2)),
                                    ("row_span", int(1)),
                                ])),
                            },
                            set_state("tbl", "margin_left", txt("16")),
                        ],
                    },
                    Step {
                        label: "split-cell",
                        actor: actor_id(0x02),
                        observes: vec!["setup", "merge-cells"],
                        sequence: 1,
                        depends_on: vec!["merge-cells"],
                        acts: vec![Act::SetMapKeyByComponent {
                            component: "r1",
                            field: "cell_attributes",
                            key_component: "c1",
                            value: MarkValue::Set(obj(vec![
                                ("header", boolean(true)),
                                ("col_span", int(1)),
                                ("row_span", int(1)),
                            ])),
                        }],
                    },
                    Step {
                        label: "row-cascade",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Tombstone("r2"),
                            Act::Restore {
                                component: "r2",
                                to: Where::Slot("tbl", "rows"),
                                before: Beside::Component("r1"),
                                after: Beside::End,
                            },
                            set_state("tbl", "margin_left", txt("24.5")),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("table", "tbl"),
                ReadSpec::SlotChildren("columns", "tbl", "columns"),
                ReadSpec::SlotChildren("rows", "tbl", "rows"),
                ReadSpec::Component("r1", "r1"),
                ReadSpec::FamilyChildren("r1-c1", "r1", "cell", "c1"),
                ReadSpec::FamilyChildren("r1-c2", "r1", "cell", "c2"),
                ReadSpec::Component("r2", "r2"),
                ReadSpec::FamilyChildren("r2-c1", "r2", "cell", "c1"),
                ReadSpec::Component("p12", "p12"),
                ReadSpec::Component("p21", "p21"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 22. core.table-view@1 (table_projection v1 + ResolveReference tag 7)
        FamilySpec {
            id: "def-core-table-view-v1",
            category: "definition",
            subject: "core.table-view@1",
            history: History {
                case: "def-core-table-view-v1",
                document: doc_id(22),
                scope: scope_id(22),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            Act::Dataset {
                                label: "ds",
                                fields: vec![
                                    ("item", DatasetFieldType::Text),
                                    ("qty", DatasetFieldType::Int),
                                ],
                            },
                            create_with_source("tv", "core.table-view", vec![], "ds"),
                            attach_root("ds", Beside::Start, Beside::End),
                            attach_root("tv", Beside::Component("ds"), Beside::End),
                            Act::CellValue {
                                dataset: "ds",
                                row: "r1",
                                field: "item",
                                value: DatasetCellValue::Text("Widget".into()),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "r1",
                                field: "qty",
                                value: DatasetCellValue::Int(3),
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::CellValue {
                                dataset: "ds",
                                row: "r2",
                                field: "item",
                                value: DatasetCellValue::Text("Gadget".into()),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "r2",
                                field: "qty",
                                value: DatasetCellValue::Int(7),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "r1",
                                field: "qty",
                                value: DatasetCellValue::Int(4),
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::CellValue {
                                dataset: "ds",
                                row: "r1",
                                field: "qty",
                                value: DatasetCellValue::Int(5),
                            },
                            Act::CellValue {
                                dataset: "ds",
                                row: "r3",
                                field: "item",
                                value: DatasetCellValue::Text("Sprocket".into()),
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("table-view", "tv"),
                ReadSpec::Component("dataset", "ds"),
                ReadSpec::ResolveReference("source-ref", "tv", "source"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec!["tv"],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 23. core.toc@1
        FamilySpec {
            id: "def-core-toc-v1",
            category: "definition",
            subject: "core.toc@1",
            history: History {
                case: "def-core-toc-v1",
                document: doc_id(23),
                scope: scope_id(23),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("toc", "core.toc", vec![]),
                            create_official("h1", "core.heading", vec![("level", int(1))]),
                            create_official("p1", "core.paragraph", vec![]),
                            create_official("h2", "core.heading", vec![("level", int(2))]),
                            attach_root("toc", Beside::Start, Beside::End),
                            attach_root("h1", Beside::Component("toc"), Beside::End),
                            attach_root("p1", Beside::Component("h1"), Beside::End),
                            attach_root("h2", Beside::Component("p1"), Beside::End),
                            Act::Insert {
                                component: "h1",
                                scalar_index: 0,
                                text: "Intro",
                            },
                            Act::Insert {
                                component: "p1",
                                scalar_index: 0,
                                text: "Body",
                            },
                            Act::Insert {
                                component: "h2",
                                scalar_index: 0,
                                text: "Section A",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            create_official("h3", "core.heading", vec![("level", int(3))]),
                            attach_root("h3", Beside::Component("h2"), Beside::End),
                            Act::Insert {
                                component: "h3",
                                scalar_index: 0,
                                text: "Detail 1",
                            },
                            Act::Insert {
                                component: "h2",
                                scalar_index: 9,
                                text: " (Updated)",
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("h1", "level", int(2)),
                            create_official("h4", "core.heading", vec![("level", int(1))]),
                            attach_root("h4", Beside::Component("p1"), Beside::Component("h2")),
                            Act::Insert {
                                component: "h4",
                                scalar_index: 0,
                                text: "Overview",
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("toc", "toc"),
                ReadSpec::RootChildren("root"),
                ReadSpec::Component("h1", "h1"),
                ReadSpec::Text("h1-text", "h1"),
                ReadSpec::Component("h2", "h2"),
                ReadSpec::Text("h2-text", "h2"),
                ReadSpec::Component("h3", "h3"),
                ReadSpec::Text("h3-text", "h3"),
                ReadSpec::Component("h4", "h4"),
                ReadSpec::Text("h4-text", "h4"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 24. core.video@1
        FamilySpec {
            id: "def-core-video-v1",
            category: "definition",
            subject: "core.video@1",
            history: History {
                case: "def-core-video-v1",
                document: doc_id(24),
                scope: scope_id(24),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "vid",
                                "core.video",
                                vec![
                                    ("url", txt("https://example.test/clip.mp4")),
                                    ("provider", txt("self")),
                                    ("width", txt("1280")),
                                    ("align", txt("center")),
                                    ("blob", blob_ref(0x24, 65536, "video/mp4", None)),
                                ],
                            ),
                            attach_root("vid", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "vid",
                                scalar_index: 0,
                                text: "Walkthrough",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("vid", "width", txt("1920")),
                            set_state("vid", "align", txt("left")),
                            Act::Insert {
                                component: "vid",
                                scalar_index: 11,
                                text: " (1080p)",
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("vid", "width", txt("1600.5")),
                            set_state(
                                "vid",
                                "source_url",
                                txt("https://example.test/raw/clip.mp4"),
                            ),
                            Act::Insert {
                                component: "vid",
                                scalar_index: 0,
                                text: "Clip: ",
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("video", "vid"),
                ReadSpec::Text("caption", "vid"),
                ReadSpec::RootChildren("root"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
    ];
    Ok(families)
}

fn inline_families() -> Vec<FamilySpec> {
    vec![
        // 25. core.date
        FamilySpec {
            id: "inline-core-date-v1",
            category: "inline",
            subject: "core.date",
            history: History {
                case: "inline-core-date-v1",
                document: doc_id(25),
                scope: scope_id(25),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("p", "core.paragraph", vec![]),
                            attach_root("p", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "p",
                                scalar_index: 0,
                                text: "Due \u{1F4C5} soon",
                            },
                            Act::InsertInline {
                                component: "p",
                                scalar_index: 5,
                                kind: InlineKind::Date,
                                value: obj(vec![("value", txt("2026-11-25"))]),
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Insert {
                                component: "p",
                                scalar_index: 11,
                                text: " (urgent)",
                            },
                            Act::Mark {
                                component: "p",
                                start: 5,
                                end: 6,
                                key: "core.bold",
                                value: Some(boolean(true)),
                                mode: MarkBoundaryMode::Fixed,
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::InsertInline {
                                component: "p",
                                scalar_index: 5,
                                kind: InlineKind::Date,
                                value: obj(vec![("value", txt("2026-12-01"))]),
                            },
                            Act::Delete {
                                component: "p",
                                start: 8,
                                end: 12,
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("paragraph", "p"),
                ReadSpec::Text("text", "p"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 26. core.footnote-reference
        FamilySpec {
            id: "inline-core-footnote-reference-v1",
            category: "inline",
            subject: "core.footnote-reference",
            history: History {
                case: "inline-core-footnote-reference-v1",
                document: doc_id(26),
                scope: scope_id(26),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("p", "core.paragraph", vec![]),
                            create_official(
                                "fn1",
                                "core.footnote-definition",
                                vec![("identifier", txt("note-1"))],
                            ),
                            attach_root("p", Beside::Start, Beside::End),
                            attach_root("fn1", Beside::Component("p"), Beside::End),
                            Act::Insert {
                                component: "p",
                                scalar_index: 0,
                                text: "Claim \u{e9}\u{1F4D6}",
                            },
                            Act::InsertInline {
                                component: "p",
                                scalar_index: 8,
                                kind: InlineKind::FootnoteReference,
                                value: obj(vec![("identifier", txt("note-1"))]),
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Insert {
                                component: "p",
                                scalar_index: 9,
                                text: " verified",
                            },
                            Act::Mark {
                                component: "p",
                                start: 8,
                                end: 9,
                                key: "core.superscript",
                                value: Some(boolean(true)),
                                mode: MarkBoundaryMode::Fixed,
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::InsertInline {
                                component: "p",
                                scalar_index: 8,
                                kind: InlineKind::FootnoteReference,
                                value: obj(vec![("identifier", txt("note-2"))]),
                            },
                            Act::Insert {
                                component: "p",
                                scalar_index: 0,
                                text: "A ",
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("paragraph", "p"),
                ReadSpec::Text("text", "p"),
                ReadSpec::Component("footnote", "fn1"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 27. core.inline-equation (including empty tex: "")
        FamilySpec {
            id: "inline-core-inline-equation-v1",
            category: "inline",
            subject: "core.inline-equation",
            history: History {
                case: "inline-core-inline-equation-v1",
                document: doc_id(27),
                scope: scope_id(27),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("p", "core.paragraph", vec![]),
                            attach_root("p", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "p",
                                scalar_index: 0,
                                text: "Formula \u{1F9EE} = ",
                            },
                            Act::InsertInline {
                                component: "p",
                                scalar_index: 12,
                                kind: InlineKind::InlineEquation,
                                value: obj(vec![("tex", txt(""))]),
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::InsertInline {
                                component: "p",
                                scalar_index: 13,
                                kind: InlineKind::InlineEquation,
                                value: obj(vec![("tex", txt("a^2 + b^2 = c^2"))]),
                            },
                            Act::Mark {
                                component: "p",
                                start: 12,
                                end: 13,
                                key: "core.highlight",
                                value: Some(boolean(true)),
                                mode: MarkBoundaryMode::Fixed,
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Insert {
                                component: "p",
                                scalar_index: 0,
                                text: "See ",
                            },
                            Act::InsertInline {
                                component: "p",
                                scalar_index: 14,
                                kind: InlineKind::InlineEquation,
                                value: obj(vec![("tex", txt("E=mc^2"))]),
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("paragraph", "p"),
                ReadSpec::Text("text", "p"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 28. core.mention (markable inline spans, surrounding concurrent insert/delete, UTF-16)
        FamilySpec {
            id: "inline-core-mention-v1",
            category: "inline",
            subject: "core.mention",
            history: History {
                case: "inline-core-mention-v1",
                document: doc_id(28),
                scope: scope_id(28),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("p", "core.paragraph", vec![]),
                            attach_root("p", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "p",
                                scalar_index: 0,
                                text: "Hi \u{1F44B} ",
                            },
                            Act::InsertInline {
                                component: "p",
                                scalar_index: 5,
                                kind: InlineKind::Mention,
                                value: obj(vec![("ref", txt("user:ada")), ("label", txt("Ada"))]),
                            },
                            Act::Insert {
                                component: "p",
                                scalar_index: 6,
                                text: " check this",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Mark {
                                component: "p",
                                start: 5,
                                end: 6,
                                key: "core.bold",
                                value: Some(boolean(true)),
                                mode: MarkBoundaryMode::Expanding,
                            },
                            Act::Mark {
                                component: "p",
                                start: 5,
                                end: 6,
                                key: "core.link",
                                value: Some(obj(vec![("url", txt("https://example.test/u/ada"))])),
                                mode: MarkBoundaryMode::Fixed,
                            },
                            Act::Delete {
                                component: "p",
                                start: 6,
                                end: 12,
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Insert {
                                component: "p",
                                scalar_index: 6,
                                text: " please",
                            },
                            Act::InsertInline {
                                component: "p",
                                scalar_index: 5,
                                kind: InlineKind::Mention,
                                value: obj(vec![("ref", txt("user:bob"))]),
                            },
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("paragraph", "p"),
                ReadSpec::Text("text", "p"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
    ]
}

fn mark_families() -> Vec<FamilySpec> {
    vec![
        mark_family(
            29,
            "mark-core-background-color-v1",
            "core.background-color",
            txt("#FFEEAA"),
            txt("rgb(200, 230, 255)"),
        ),
        mark_family(
            30,
            "mark-core-bold-v1",
            "core.bold",
            boolean(true),
            boolean(true),
        ),
        mark_family(
            31,
            "mark-core-code-v1",
            "core.code",
            boolean(true),
            boolean(true),
        ),
        mark_family(
            32,
            "mark-core-color-v1",
            "core.color",
            txt("#CC0000"),
            txt("hsl(210, 50%, 40%)"),
        ),
        mark_family(
            33,
            "mark-core-font-family-v1",
            "core.font-family",
            txt("Georgia, serif"),
            txt("JetBrains Mono, monospace"),
        ),
        mark_family(
            34,
            "mark-core-font-size-v1",
            "core.font-size",
            txt("14px"),
            txt("1.25rem"),
        ),
        mark_family(
            35,
            "mark-core-highlight-v1",
            "core.highlight",
            boolean(true),
            boolean(true),
        ),
        mark_family(
            36,
            "mark-core-italic-v1",
            "core.italic",
            boolean(true),
            boolean(true),
        ),
        mark_family(
            37,
            "mark-core-kbd-v1",
            "core.kbd",
            boolean(true),
            boolean(true),
        ),
        mark_family(
            38,
            "mark-core-link-v1",
            "core.link",
            obj(vec![
                ("url", txt("https://example.test/a")),
                ("target", txt("_blank")),
            ]),
            obj(vec![("url", txt("https://example.test/b"))]),
        ),
        mark_family(
            39,
            "mark-core-strikethrough-v1",
            "core.strikethrough",
            boolean(true),
            boolean(true),
        ),
        mark_family(
            40,
            "mark-core-subscript-v1",
            "core.subscript",
            boolean(true),
            boolean(true),
        ),
        mark_family(
            41,
            "mark-core-superscript-v1",
            "core.superscript",
            boolean(true),
            boolean(true),
        ),
        mark_family(
            42,
            "mark-core-underline-v1",
            "core.underline",
            boolean(true),
            boolean(true),
        ),
    ]
}

fn block_style_families() -> Vec<FamilySpec> {
    vec![
        // 43. style-indent-v1 (0..=16)
        FamilySpec {
            id: "style-indent-v1",
            category: "block-style",
            subject: "indent",
            history: History {
                case: "style-indent-v1",
                document: doc_id(43),
                scope: scope_id(43),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("p1", "core.paragraph", vec![("indent", int(0))]),
                            create_official("p2", "core.paragraph", vec![("indent", int(10))]),
                            attach_root("p1", Beside::Start, Beside::End),
                            attach_root("p2", Beside::Component("p1"), Beside::End),
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("p1", "indent", int(16)),
                            clear_state("p2", "indent"),
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("p1", "indent", int(4)),
                            set_state("p2", "indent", int(12)),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("p1", "p1"),
                ReadSpec::Component("p2", "p2"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 44. style-line-height-v1 (positive_decimal)
        FamilySpec {
            id: "style-line-height-v1",
            category: "block-style",
            subject: "line_height",
            history: History {
                case: "style-line-height-v1",
                document: doc_id(44),
                scope: scope_id(44),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "p1",
                                "core.paragraph",
                                vec![("line_height", txt("1"))],
                            ),
                            create_official(
                                "h1",
                                "core.heading",
                                vec![("level", int(2)), ("line_height", txt("1.5"))],
                            ),
                            attach_root("p1", Beside::Start, Beside::End),
                            attach_root("h1", Beside::Component("p1"), Beside::End),
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("p1", "line_height", txt("2.25")),
                            clear_state("h1", "line_height"),
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("p1", "line_height", txt("1.75")),
                            set_state("h1", "line_height", txt("0.95")),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("p1", "p1"),
                ReadSpec::Component("h1", "h1"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 45. style-text-align-v1 (6-way enum: start, left, center, right, end, justify)
        FamilySpec {
            id: "style-text-align-v1",
            category: "block-style",
            subject: "text_align",
            history: History {
                case: "style-text-align-v1",
                document: doc_id(45),
                scope: scope_id(45),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "p1",
                                "core.paragraph",
                                vec![("text_align", txt("start"))],
                            ),
                            create_official(
                                "p2",
                                "core.paragraph",
                                vec![("text_align", txt("left"))],
                            ),
                            create_official(
                                "p3",
                                "core.paragraph",
                                vec![("text_align", txt("center"))],
                            ),
                            attach_root("p1", Beside::Start, Beside::End),
                            attach_root("p2", Beside::Component("p1"), Beside::End),
                            attach_root("p3", Beside::Component("p2"), Beside::End),
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("p1", "text_align", txt("right")),
                            set_state("p2", "text_align", txt("end")),
                            clear_state("p3", "text_align"),
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("p1", "text_align", txt("justify")),
                            clear_state("p2", "text_align"),
                            set_state("p3", "text_align", txt("end")),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("p1", "p1"),
                ReadSpec::Component("p2", "p2"),
                ReadSpec::Component("p3", "p3"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 46. style-text-indent-v1 (-16..=16)
        FamilySpec {
            id: "style-text-indent-v1",
            category: "block-style",
            subject: "text_indent",
            history: History {
                case: "style-text-indent-v1",
                document: doc_id(46),
                scope: scope_id(46),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official("p1", "core.paragraph", vec![("text_indent", int(0))]),
                            create_official(
                                "p2",
                                "core.paragraph",
                                vec![("text_indent", int(-16))],
                            ),
                            attach_root("p1", Beside::Start, Beside::End),
                            attach_root("p2", Beside::Component("p1"), Beside::End),
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("p1", "text_indent", int(16)),
                            clear_state("p2", "text_indent"),
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("p1", "text_indent", int(-4)),
                            set_state("p2", "text_indent", int(8)),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::Component("p1", "p1"),
                ReadSpec::Component("p2", "p2"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
    ]
}

fn cross_cutting_families() -> Result<Vec<FamilySpec>, String> {
    let gallery = irrumpe_gallery_manifest()?;
    let wide_cols = irrumpe_wide_columns_manifest()?;

    Ok(vec![
        // 47. cross-comments-concurrency-v1 (80, concurrent 81 Kahn min, concurrent 82 status, anchor shift/collapse, RootTexts tag 6)
        FamilySpec {
            id: "cross-comments-concurrency-v1",
            category: "cross-cutting",
            subject: "comments",
            history: History {
                case: "cross-comments-concurrency-v1",
                document: doc_id(47),
                scope: scope_id(47),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            Act::RootText { label: "rt" },
                            Act::Insert {
                                component: "rt",
                                scalar_index: 0,
                                text: "Free note",
                            },
                            create_official("p", "core.paragraph", vec![]),
                            attach_root("p", Beside::Start, Beside::End),
                            Act::Insert {
                                component: "p",
                                scalar_index: 0,
                                text: "Alpha Beta Gamma",
                            },
                            Act::Comment {
                                label: "c1",
                                text: "p",
                                start: 6,
                                end: 10,
                                body: "Needs review",
                            },
                            Act::Comment {
                                label: "c2",
                                text: "p",
                                start: 11,
                                end: 16,
                                body: "Check typo",
                            },
                        ],
                    },
                    Step {
                        label: "reply-resolve",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Reply {
                                comment: "c1",
                                body: "Looks good",
                            },
                            Act::Status {
                                comment: "c1",
                                status: CommentStatus::Resolved,
                            },
                            Act::Insert {
                                component: "p",
                                scalar_index: 0,
                                text: "New ",
                            },
                        ],
                    },
                    Step {
                        label: "reply-reopen",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            Act::Reply {
                                comment: "c1",
                                body: "One more edit",
                            },
                            Act::Status {
                                comment: "c1",
                                status: CommentStatus::Open,
                            },
                            Act::Delete {
                                component: "p",
                                start: 11,
                                end: 16,
                            },
                        ],
                    },
                    Step {
                        label: "followup",
                        actor: actor_id(0x02),
                        observes: vec!["reply-reopen"],
                        sequence: 2,
                        depends_on: vec!["reply-resolve", "reply-reopen"],
                        acts: vec![Act::Reply {
                            comment: "c1",
                            body: "Final note",
                        }],
                    },
                ],
            },
            reads: vec![
                ReadSpec::CommentIds("comment-ids"),
                ReadSpec::Comment("comment-c1", "c1"),
                ReadSpec::Comment("comment-c2", "c2"),
                ReadSpec::Text("paragraph-text", "p"),
                ReadSpec::RootTexts("root-texts"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 48. cross-custom-manifest-bk11-v1 (131 custom irrumpe.gallery@1 & irrumpe.wide-columns@1 max=8 + EffectiveRegistry tag 8)
        FamilySpec {
            id: "cross-custom-manifest-bk11-v1",
            category: "cross-cutting",
            subject: "custom-manifests",
            history: History {
                case: "cross-custom-manifest-bk11-v1",
                document: doc_id(48),
                scope: scope_id(48),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            Act::Append(vec![gallery.clone(), wide_cols.clone()]),
                            Act::CreateGeneric {
                                label: "gal",
                                definition: Definition::Custom(gallery),
                                fields: vec![("layout", txt("grid"))],
                                references: vec![],
                            },
                            Act::CreateGeneric {
                                label: "wc",
                                definition: Definition::Custom(wide_cols),
                                fields: vec![],
                                references: vec![],
                            },
                            create_official(
                                "img1",
                                "core.image",
                                vec![("url", txt("https://example.test/1.png"))],
                            ),
                            create_official("c1", "core.column", vec![("width", txt("12.5%"))]),
                            create_official("c2", "core.column", vec![("width", txt("12.5%"))]),
                            create_official("c3", "core.column", vec![("width", txt("12.5%"))]),
                            create_official("c4", "core.column", vec![("width", txt("12.5%"))]),
                            attach_root("gal", Beside::Start, Beside::End),
                            attach_root("wc", Beside::Component("gal"), Beside::End),
                            attach_slot("img1", "gal", "items", Beside::Start, Beside::End),
                            attach_slot("c1", "wc", "columns", Beside::Start, Beside::End),
                            attach_slot(
                                "c2",
                                "wc",
                                "columns",
                                Beside::Component("c1"),
                                Beside::End,
                            ),
                            attach_slot(
                                "c3",
                                "wc",
                                "columns",
                                Beside::Component("c2"),
                                Beside::End,
                            ),
                            attach_slot(
                                "c4",
                                "wc",
                                "columns",
                                Beside::Component("c3"),
                                Beside::End,
                            ),
                        ],
                    },
                    Step {
                        label: "add-cols-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            create_official("c5", "core.column", vec![("width", txt("12.5%"))]),
                            create_official("c6", "core.column", vec![("width", txt("12.5%"))]),
                            attach_slot(
                                "c5",
                                "wc",
                                "columns",
                                Beside::Component("c4"),
                                Beside::End,
                            ),
                            attach_slot(
                                "c6",
                                "wc",
                                "columns",
                                Beside::Component("c5"),
                                Beside::End,
                            ),
                            set_state("gal", "layout", txt("masonry")),
                            Act::Insert {
                                component: "gal",
                                scalar_index: 0,
                                text: "Gallery title",
                            },
                        ],
                    },
                    Step {
                        label: "add-cols-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            create_official("c7", "core.column", vec![("width", txt("12.5%"))]),
                            create_official("c8", "core.column", vec![("width", txt("12.5%"))]),
                            attach_slot(
                                "c7",
                                "wc",
                                "columns",
                                Beside::Component("c4"),
                                Beside::End,
                            ),
                            attach_slot(
                                "c8",
                                "wc",
                                "columns",
                                Beside::Component("c7"),
                                Beside::End,
                            ),
                            create_official(
                                "img2",
                                "core.image",
                                vec![("url", txt("https://example.test/2.png"))],
                            ),
                            attach_slot(
                                "img2",
                                "gal",
                                "items",
                                Beside::Component("img1"),
                                Beside::End,
                            ),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::EffectiveRegistry("effective-registry"),
                ReadSpec::Component("gallery", "gal"),
                ReadSpec::SlotChildren("gallery-items", "gal", "items"),
                ReadSpec::Text("gallery-caption", "gal"),
                ReadSpec::Component("wide-columns", "wc"),
                ReadSpec::SlotChildren("wide-columns-children", "wc", "columns"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        // 49. cross-flat-list-ordinals-v1 (ADR-0023 Decision 3 L1–L3)
        FamilySpec {
            id: "cross-flat-list-ordinals-v1",
            category: "cross-cutting",
            subject: "flat-lists",
            history: History {
                case: "cross-flat-list-ordinals-v1",
                document: doc_id(49),
                scope: scope_id(49),
                steps: vec![
                    Step {
                        label: "setup",
                        actor: actor_id(0x01),
                        observes: vec![],
                        sequence: 1,
                        depends_on: vec![],
                        acts: vec![
                            create_official(
                                "i1",
                                "core.paragraph",
                                vec![
                                    ("list_type", txt("numbered")),
                                    ("list_id", txt("L1")),
                                    ("list_start", int(1)),
                                    ("indent", int(0)),
                                    ("checked", boolean(true)),
                                    (
                                        "list_levels",
                                        CanonicalValue::Array(vec![
                                            obj(vec![("start", int(1)), ("restart_after", int(0))]),
                                            obj(vec![("start", int(1)), ("restart_after", int(0))]),
                                        ]),
                                    ),
                                ],
                            ),
                            create_official(
                                "i2",
                                "core.paragraph",
                                vec![
                                    ("list_type", txt("numbered")),
                                    ("list_id", txt("L1")),
                                    ("indent", int(1)),
                                ],
                            ),
                            create_official(
                                "i3",
                                "core.paragraph",
                                vec![
                                    ("indent", int(0)),
                                    ("list_start", int(99)),
                                    ("checked", boolean(true)),
                                ],
                            ),
                            create_official(
                                "i4",
                                "core.paragraph",
                                vec![
                                    ("list_type", txt("numbered")),
                                    ("list_id", txt("L1")),
                                    ("indent", int(0)),
                                    ("list_restart", int(5)),
                                ],
                            ),
                            attach_root("i1", Beside::Start, Beside::End),
                            attach_root("i2", Beside::Component("i1"), Beside::End),
                            attach_root("i3", Beside::Component("i2"), Beside::End),
                            attach_root("i4", Beside::Component("i3"), Beside::End),
                            Act::Insert {
                                component: "i1",
                                scalar_index: 0,
                                text: "First",
                            },
                            Act::Insert {
                                component: "i2",
                                scalar_index: 0,
                                text: "Nested one",
                            },
                            Act::Insert {
                                component: "i3",
                                scalar_index: 0,
                                text: "Plain break",
                            },
                            Act::Insert {
                                component: "i4",
                                scalar_index: 0,
                                text: "Restarted",
                            },
                        ],
                    },
                    Step {
                        label: "edit-a",
                        actor: actor_id(0x02),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            create_official(
                                "i5",
                                "core.paragraph",
                                vec![
                                    ("list_type", txt("numbered")),
                                    ("list_id", txt("L1")),
                                    ("indent", int(0)),
                                ],
                            ),
                            create_official(
                                "i6",
                                "core.paragraph",
                                vec![
                                    ("list_type", txt("task")),
                                    ("list_id", txt("T1")),
                                    ("indent", int(0)),
                                    ("checked", boolean(true)),
                                ],
                            ),
                            attach_root("i5", Beside::Component("i4"), Beside::End),
                            attach_root("i6", Beside::Component("i5"), Beside::End),
                            Act::Insert {
                                component: "i5",
                                scalar_index: 0,
                                text: "Next numbered",
                            },
                            Act::Insert {
                                component: "i6",
                                scalar_index: 0,
                                text: "Done task",
                            },
                        ],
                    },
                    Step {
                        label: "edit-b",
                        actor: actor_id(0x03),
                        observes: vec!["setup"],
                        sequence: 1,
                        depends_on: vec!["setup"],
                        acts: vec![
                            set_state("i2", "list_style", txt("lower-alpha")),
                            create_official(
                                "i7",
                                "core.paragraph",
                                vec![
                                    ("list_type", txt("numbered")),
                                    ("list_id", txt("L1")),
                                    ("indent", int(1)),
                                ],
                            ),
                            attach_root("i7", Beside::Component("i2"), Beside::Component("i3")),
                            Act::Insert {
                                component: "i7",
                                scalar_index: 0,
                                text: "Nested two",
                            },
                            set_state("i4", "list_restart", int(10)),
                        ],
                    },
                ],
            },
            reads: vec![
                ReadSpec::RootChildren("root"),
                ReadSpec::Component("i1", "i1"),
                ReadSpec::Component("i2", "i2"),
                ReadSpec::Component("i3", "i3"),
                ReadSpec::Component("i4", "i4"),
                ReadSpec::Component("i5", "i5"),
                ReadSpec::Component("i6", "i6"),
                ReadSpec::Component("i7", "i7"),
                ReadSpec::Text("i1-text", "i1"),
                ReadSpec::Text("i4-text", "i4"),
            ],
            table_projections: vec![],
            chart_projections: vec![],
            chart_projection_errors: vec![],
        },
        {
            // Family 50: Wave 1 ADR-0027 scope policy (op 132), Addition B leading area,
            // unique_among_siblings concurrent collision (DuplicateSiblingKey = 5), custom
            // allowed_marks/allowed_inlines, empty allowed_definitions + allowed_capabilities,
            // protected_definitions + standard editor editing flow content inside section,
            // and ReadQuery::ScopePolicy (tag 9, non-null).
            let section_manifest = wave1_section_manifest()?;
            let section_policy = ScopePolicyV1 {
                scope_root: Some(ScopeRootPolicy {
                    allowed_definitions: vec![DefinitionKey {
                        type_id: "com.example.section".into(),
                        schema_version: 1,
                    }],
                    allowed_capabilities: vec![],
                    max: Some(8),
                    leading: Some(ScopeRootLeading {
                        entries: vec![
                            ScopeRootLeadingEntry {
                                definition: DefinitionKey {
                                    type_id: "core.heading".into(),
                                    schema_version: 1,
                                },
                                field_equals: BTreeMap::from([(
                                    "level".into(),
                                    CanonicalValue::Int(1),
                                )]),
                                empty_texts: BTreeSet::new(),
                            },
                            ScopeRootLeadingEntry {
                                definition: DefinitionKey {
                                    type_id: "core.paragraph".into(),
                                    schema_version: 1,
                                },
                                field_equals: BTreeMap::new(),
                                empty_texts: BTreeSet::from(["text".into()]),
                            },
                        ],
                        max: 2,
                    }),
                }),
                protected_definitions: vec![ProtectedDefinitionRule {
                    definition: DefinitionKey {
                        type_id: "com.example.section".into(),
                        schema_version: 1,
                    },
                    protected_actions: BTreeSet::from([
                        ProtectedAction::Create,
                        ProtectedAction::Attach,
                        ProtectedAction::Move,
                        ProtectedAction::Detach,
                        ProtectedAction::Tombstone,
                        ProtectedAction::Restore,
                    ]),
                    protected_fields: BTreeSet::from(["section_key".into()]),
                }],
                text_policy_overrides: vec![TextPolicyOverride {
                    definition: DefinitionKey {
                        type_id: "core.heading".into(),
                        schema_version: 1,
                    },
                    field: "text".into(),
                    allowed_marks: Some(BTreeSet::from(["core.bold".into()])),
                    allowed_inlines: Some(BTreeSet::new()),
                }],
            };
            FamilySpec {
                id: "cross-wave1-scope-policy-and-uniqueness-v1",
                category: "cross-cutting",
                subject: "scope-policy-leading-uniqueness",
                history: History {
                    case: "cross-wave1-scope-policy-and-uniqueness-v1",
                    document: doc_id(50),
                    scope: scope_id(50),
                    steps: vec![
                        Step {
                            label: "setup",
                            actor: actor_id(0x01),
                            observes: vec![],
                            sequence: 1,
                            depends_on: vec![],
                            acts: vec![
                                Act::SetAuthoringPrivileges(AuthoringPrivileges::structural()),
                                Act::Append(vec![section_manifest.clone()]),
                                Act::SetScopePolicy(section_policy),
                                create_official("h1", "core.heading", vec![("level", int(1))]),
                                attach_root("h1", Beside::Start, Beside::End),
                                Act::Insert {
                                    component: "h1",
                                    scalar_index: 0,
                                    text: "Document Title",
                                },
                                Act::Mark {
                                    component: "h1",
                                    start: 0,
                                    end: 8,
                                    key: "core.bold",
                                    value: Some(boolean(true)),
                                    mode: MarkBoundaryMode::Fixed,
                                },
                                create_official("lead_p", "core.paragraph", vec![]),
                                attach_root("lead_p", Beside::Component("h1"), Beside::End),
                            ],
                        },
                        Step {
                            label: "branch-a",
                            actor: actor_id(0x02),
                            observes: vec!["setup"],
                            sequence: 1,
                            depends_on: vec!["setup"],
                            acts: vec![
                                Act::SetAuthoringPrivileges(AuthoringPrivileges::structural()),
                                Act::CreateGeneric {
                                    label: "sec_a",
                                    definition: Definition::Custom(section_manifest.clone()),
                                    fields: vec![("section_key", txt("intro"))],
                                    references: vec![],
                                },
                                attach_root("sec_a", Beside::Component("lead_p"), Beside::End),
                                Act::Insert {
                                    component: "sec_a",
                                    scalar_index: 0,
                                    text: "Intro A",
                                },
                                Act::Mark {
                                    component: "sec_a",
                                    start: 0,
                                    end: 5,
                                    key: "core.bold",
                                    value: Some(boolean(true)),
                                    mode: MarkBoundaryMode::Fixed,
                                },
                                create_official("p_a", "core.paragraph", vec![]),
                                attach_slot("p_a", "sec_a", "content", Beside::Start, Beside::End),
                                Act::Insert {
                                    component: "p_a",
                                    scalar_index: 0,
                                    text: "Inside section",
                                },
                            ],
                        },
                        Step {
                            label: "branch-b",
                            actor: actor_id(0x03),
                            observes: vec!["setup"],
                            sequence: 1,
                            depends_on: vec!["setup"],
                            acts: vec![
                                Act::SetAuthoringPrivileges(AuthoringPrivileges::structural()),
                                Act::CreateGeneric {
                                    label: "sec_outro",
                                    definition: Definition::Custom(section_manifest.clone()),
                                    fields: vec![("section_key", txt("outro"))],
                                    references: vec![],
                                },
                                attach_root("sec_outro", Beside::Component("lead_p"), Beside::End),
                                Act::CreateGeneric {
                                    label: "sec_b",
                                    definition: Definition::Custom(section_manifest),
                                    fields: vec![("section_key", txt("intro"))],
                                    references: vec![],
                                },
                                attach_root("sec_b", Beside::Component("sec_outro"), Beside::End),
                            ],
                        },
                        Step {
                            label: "edit-body",
                            actor: actor_id(0x02),
                            observes: vec!["branch-b"],
                            sequence: 2,
                            depends_on: vec!["branch-a", "branch-b"],
                            acts: vec![
                                Act::SetAuthoringPrivileges(AuthoringPrivileges::standard()),
                                Act::Insert {
                                    component: "p_a",
                                    scalar_index: 14,
                                    text: "!",
                                },
                            ],
                        },
                    ],
                },
                reads: vec![
                    ReadSpec::ScopePolicy("scope-policy"),
                    ReadSpec::RootChildren("root"),
                    ReadSpec::Component("sec-a", "sec_a"),
                    ReadSpec::Component("sec-b", "sec_b"),
                    ReadSpec::Component("sec-outro", "sec_outro"),
                    ReadSpec::SlotChildren("sec-a-content", "sec_a", "content"),
                    ReadSpec::Text("h1-text", "h1"),
                    ReadSpec::Text("sec-a-title", "sec_a"),
                    ReadSpec::Text("p-a-text", "p_a"),
                    ReadSpec::EffectiveRegistry("effective-registry"),
                ],
                table_projections: vec![],
                chart_projections: vec![],
                chart_projection_errors: vec![],
            }
        },
        {
            // Family 51: Wave 1 ADR-0028 capability-based slot admission inside official
            // containers (`core.callout@1.content` and `core.blockquote@1.content` admitting
            // custom `com.example.flow-card@1` carrying `core.flow-block`), custom
            // `allowed_marks` (`core.italic`), ADR-0023 Amendment 1 media fields (`alt`,
            // `asset_ref`, `width: "50%"` and `"640"` and `"75%"`), and null `ReadQuery::ScopePolicy`.
            let card_manifest = wave1_flow_card_manifest()?;
            FamilySpec {
                id: "cross-wave1-capabilities-and-media-v1",
                category: "cross-cutting",
                subject: "capabilities-and-media",
                history: History {
                    case: "cross-wave1-capabilities-and-media-v1",
                    document: doc_id(51),
                    scope: scope_id(51),
                    steps: vec![
                        Step {
                            label: "setup",
                            actor: actor_id(0x01),
                            observes: vec![],
                            sequence: 1,
                            depends_on: vec![],
                            acts: vec![
                                Act::Append(vec![card_manifest.clone()]),
                                create_official("callout", "core.callout", vec![]),
                                create_official("quote", "core.blockquote", vec![]),
                                attach_root("callout", Beside::Start, Beside::End),
                                attach_root("quote", Beside::Component("callout"), Beside::End),
                            ],
                        },
                        Step {
                            label: "branch-a",
                            actor: actor_id(0x02),
                            observes: vec!["setup"],
                            sequence: 1,
                            depends_on: vec!["setup"],
                            acts: vec![
                                Act::CreateGeneric {
                                    label: "card_a",
                                    definition: Definition::Custom(card_manifest.clone()),
                                    fields: vec![],
                                    references: vec![],
                                },
                                attach_slot(
                                    "card_a",
                                    "callout",
                                    "content",
                                    Beside::Start,
                                    Beside::End,
                                ),
                                Act::Insert {
                                    component: "card_a",
                                    scalar_index: 0,
                                    text: "Flow Card",
                                },
                                Act::Mark {
                                    component: "card_a",
                                    start: 0,
                                    end: 4,
                                    key: "core.italic",
                                    value: Some(boolean(true)),
                                    mode: MarkBoundaryMode::Fixed,
                                },
                                create_official(
                                    "img",
                                    "core.image",
                                    vec![
                                        ("url", txt("https://example.com/hero.png")),
                                        ("alt", txt("Hero diagram")),
                                        ("asset_ref", txt("asset://hero-1")),
                                        ("width", txt("50%")),
                                    ],
                                ),
                                attach_slot(
                                    "img",
                                    "callout",
                                    "content",
                                    Beside::Component("card_a"),
                                    Beside::End,
                                ),
                                create_official(
                                    "vid",
                                    "core.video",
                                    vec![
                                        ("url", txt("https://example.com/clip.mp4")),
                                        ("alt", txt("Demo video")),
                                        ("asset_ref", txt("asset://clip-2")),
                                        ("width", txt("640")),
                                    ],
                                ),
                                attach_slot("vid", "quote", "content", Beside::Start, Beside::End),
                            ],
                        },
                        Step {
                            label: "branch-b",
                            actor: actor_id(0x03),
                            observes: vec!["setup"],
                            sequence: 1,
                            depends_on: vec!["setup"],
                            acts: vec![
                                Act::CreateGeneric {
                                    label: "card_b",
                                    definition: Definition::Custom(card_manifest),
                                    fields: vec![],
                                    references: vec![],
                                },
                                attach_slot(
                                    "card_b",
                                    "quote",
                                    "content",
                                    Beside::Start,
                                    Beside::End,
                                ),
                                create_official(
                                    "aud",
                                    "core.audio",
                                    vec![
                                        ("url", txt("https://example.com/track.mp3")),
                                        ("alt", txt("Podcast episode")),
                                        ("asset_ref", txt("asset://track-3")),
                                    ],
                                ),
                                attach_slot(
                                    "aud",
                                    "quote",
                                    "content",
                                    Beside::Component("card_b"),
                                    Beside::End,
                                ),
                                create_official(
                                    "fil",
                                    "core.file",
                                    vec![
                                        ("url", txt("https://example.com/spec.pdf")),
                                        ("name", txt("spec.pdf")),
                                        ("alt", txt("Design spec PDF")),
                                        ("asset_ref", txt("asset://spec-4")),
                                        ("width", txt("75%")),
                                    ],
                                ),
                                attach_root("fil", Beside::Component("quote"), Beside::End),
                            ],
                        },
                    ],
                },
                reads: vec![
                    ReadSpec::ScopePolicy("scope-policy"),
                    ReadSpec::RootChildren("root"),
                    ReadSpec::SlotChildren("callout-content", "callout", "content"),
                    ReadSpec::SlotChildren("quote-content", "quote", "content"),
                    ReadSpec::Component("card-a", "card_a"),
                    ReadSpec::Text("card-a-title", "card_a"),
                    ReadSpec::Component("img", "img"),
                    ReadSpec::Component("vid", "vid"),
                    ReadSpec::Component("aud", "aud"),
                    ReadSpec::Component("fil", "fil"),
                    ReadSpec::EffectiveRegistry("effective-registry"),
                ],
                table_projections: vec![],
                chart_projections: vec![],
                chart_projection_errors: vec![],
            }
        },
    ])
}

fn all_families() -> Result<Vec<FamilySpec>, String> {
    let mut families = definition_families()?;
    families.extend(inline_families());
    families.extend(mark_families());
    families.extend(block_style_families());
    families.extend(cross_cutting_families()?);
    families.sort_by(|a, b| a.id.cmp(b.id));
    if families.len() != 51 {
        return Err(format!(
            "expected exactly 51 catalog parity families, got {}",
            families.len()
        ));
    }
    Ok(families)
}

/// Builds the complete `tests/conformance/vectors/catalog-parity-v1-goldens.json` text from
/// the 51 explicit multi-actor histories, verifying `N!` permutation convergence for every family.
pub fn catalog_parity_output() -> Result<String, String> {
    let specs = all_families()?;
    let mut rendered_families: Vec<Value> = Vec::with_capacity(specs.len());

    for spec in specs {
        let executed = histories::execute(&spec.history)?;
        let merged = histories::merged(&spec.history, &executed, OBSERVER)?;
        let snapshot = merged.current_snapshot();
        let canonical_state = snapshot
            .canonical_state_bytes()
            .map_err(|e| format!("{}: canonical_state: {e:?}", spec.id))?;
        let kernel_state_hash = snapshot
            .state_hash()
            .map_err(|e| format!("{}: state_hash: {e:?}", spec.id))?
            .to_hex();
        let snapshot_blob = snapshot
            .snapshot_blob_bytes()
            .map_err(|e| format!("{}: snapshot_blob_bytes: {e:?}", spec.id))?;
        let snapshot_blob_hash = snapshot
            .snapshot_blob_hash()
            .map_err(|e| format!("{}: snapshot_blob_hash: {e:?}", spec.id))?
            .to_hex();

        let changes: Vec<Value> = executed
            .steps
            .iter()
            .map(|step| {
                json!({
                    "id": step.label,
                    "change_id": step.change_id.to_hex(),
                    "canonical_cbor_hex": hex_string(&step.change),
                })
            })
            .collect();

        let mut reads: Vec<Value> = Vec::with_capacity(spec.reads.len());
        for read_spec in &spec.reads {
            let query = read_spec.query(&executed)?;
            let query_bytes = encode_read_query(&query)
                .map_err(|e| format!("{}/{}: encode_read_query: {e:?}", spec.id, read_spec.id()))?;
            let view_bytes = merged
                .read(&query_bytes)
                .map_err(|e| format!("{}/{}: read: {e:?}", spec.id, read_spec.id()))?;
            reads.push(json!({
                "id": read_spec.id(),
                "query_cbor_hex": hex_string(&query_bytes),
                "view_cbor_hex": hex_string(&view_bytes),
            }));
        }

        let mut entry = serde_json::Map::new();
        entry.insert("id".into(), json!(spec.id));
        entry.insert("category".into(), json!(spec.category));
        entry.insert("subject".into(), json!(spec.subject));
        entry.insert(
            "document_id_hex".into(),
            json!(hex_string(&spec.history.document)),
        );
        entry.insert(
            "scope_id_hex".into(),
            json!(hex_string(&spec.history.scope)),
        );
        entry.insert("changes".into(), Value::Array(changes));
        entry.insert(
            "canonical_state_hex".into(),
            json!(hex_string(&canonical_state)),
        );
        entry.insert("kernel_state_hash".into(), json!(kernel_state_hash));
        entry.insert(
            "snapshot_blob_hex".into(),
            json!(hex_string(&snapshot_blob)),
        );
        entry.insert("snapshot_blob_hash".into(), json!(snapshot_blob_hash));
        entry.insert("reads".into(), Value::Array(reads));

        if !spec.table_projections.is_empty() {
            let mut tps = Vec::with_capacity(spec.table_projections.len());
            for label in &spec.table_projections {
                let comp_id = executed.component(label)?;
                let proj = merged
                    .table_projection(comp_id)
                    .map_err(|e| format!("{}/{label}: table_projection: {e:?}", spec.id))?;
                let bytes = proj
                    .encode_v1()
                    .map_err(|e| format!("{}/{label}: table_projection encode: {e:?}", spec.id))?;
                tps.push(json!({
                    "component_id_hex": comp_id.to_hex(),
                    "projection_cbor_hex": hex_string(&bytes),
                }));
            }
            entry.insert("table_projections".into(), Value::Array(tps));
        }

        if !spec.chart_projections.is_empty() {
            let mut cps = Vec::with_capacity(spec.chart_projections.len());
            for label in &spec.chart_projections {
                let comp_id = executed.component(label)?;
                let proj = merged
                    .chart_projection(comp_id)
                    .map_err(|e| format!("{}/{label}: chart_projection: {e:?}", spec.id))?;
                let bytes = proj
                    .encode_v1()
                    .map_err(|e| format!("{}/{label}: chart_projection encode: {e:?}", spec.id))?;
                cps.push(json!({
                    "component_id_hex": comp_id.to_hex(),
                    "projection_cbor_hex": hex_string(&bytes),
                }));
            }
            entry.insert("chart_projections".into(), Value::Array(cps));
        }

        if !spec.chart_projection_errors.is_empty() {
            let mut cpes = Vec::with_capacity(spec.chart_projection_errors.len());
            for (label, expected_code) in &spec.chart_projection_errors {
                let comp_id = executed.component(label)?;
                let err = merged.chart_projection(comp_id).err().ok_or_else(|| {
                    format!("{}/{label}: expected chart_projection error", spec.id)
                })?;
                if err.code() != *expected_code {
                    return Err(format!(
                        "{}/{label}: expected chart_projection error {expected_code}, got {}",
                        spec.id,
                        err.code()
                    ));
                }
                cpes.push(json!({
                    "component_id_hex": comp_id.to_hex(),
                    "expected_error": expected_code,
                }));
            }
            entry.insert("chart_projection_errors".into(), Value::Array(cpes));
        }

        rendered_families.push(Value::Object(entry));
    }

    let root = json!({
        "format_version": 1,
        "description": "Predefined block catalog conformance vectors at Plate.js parity plus Wave 1 contract extensions (ADR-0023 §7 & Amd. 1, ADR-0024 Decisions 1–5, ADR-0027, ADR-0028): 51 multi-actor concurrent families covering all 24 official definitions, 4 inline kinds, 14 marks, 4 block styles, and 5 cross-cutting scenarios, verified across every N! delivery permutation.",
        "families": rendered_families,
    });
    pretty(&root)
}
