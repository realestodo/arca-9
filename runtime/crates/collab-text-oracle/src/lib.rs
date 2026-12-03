//! Independent differential oracles for the production text model (RM4.2 item 2).
//!
//! `RTextState` and `ReferenceTextState` are deliberately naive or physically
//! different text models. The differential harness in `tests/differential.rs`
//! checks the production `collab_text::RunCompressedTextState` against them, so
//! their ordering, anchor, and mark logic must not be shared with production.
//! This crate is a dev-only reference: no production crate depends on it, and
//! `collab-text` has no dependency on it. `tools/validate_repo.py` enforces that
//! with `cargo tree`.

mod order;
mod reference;
mod rtext;

pub use reference::ReferenceTextState;
pub use rtext::RTextState;
