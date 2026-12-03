//! Staged overlays over the materialized stores (RM4.2 item 1 split; RM4.6 P3, BK5).
//!
//! A change is staged before it is installed. The stores hold `Arc` entries, so an overlay holds only
//! the entries that the change touched: the first write to an entry clones that one entry from the
//! base into the overlay, reads go to the overlay first and then to the base, a successful change
//! installs the touched entries into the base (the entry `Arc` moves; nothing is cloned), and a failed
//! change drops the overlay and leaves the base as it was. No code path clones a base map, the whole
//! runtime, or an entry that the change did not touch.

use super::*;
use collab_snapshot::instrumentation::{count, Counter};
use collab_snapshot::{CommentEntry, TextEntry};

#[derive(Debug, Clone, Default)]
pub(crate) struct MaterializedState {
    pub(crate) texts: SharedMap<TextId, TextEntry>,
    pub(crate) comments: SharedMap<CommentId, CommentEntry>,
    pub(crate) component_kernel: collab_snapshot::kernel::ComponentKernelMetadata,
}

#[derive(Clone, Copy)]
pub(crate) struct MaterializedRefs<'a> {
    pub(crate) texts: &'a BTreeMap<TextId, TextEntry>,
    pub(crate) comments: &'a BTreeMap<CommentId, CommentEntry>,
    pub(crate) component_kernel: &'a collab_snapshot::kernel::ComponentKernelMetadata,
}

pub(crate) struct MaterializedRefsMut<'a> {
    pub(crate) texts: CowWrite<'a, TextId, ProductionTextState>,
    pub(crate) comments: CowWrite<'a, CommentId, CommentThread>,
    pub(crate) component_kernel: &'a mut collab_snapshot::kernel::ComponentKernelMetadata,
}

impl<'a> MaterializedRefsMut<'a> {
    /// Construct a write view over the runtime's Arc-backed stores that writes the stores in place:
    /// the rebuild paths, which build a new state and install it whole. A store copies its outer
    /// map only when a write finds it shared, and an entry only when it is touched.
    pub(crate) fn shared(
        component_kernel: &'a mut collab_snapshot::kernel::ComponentKernelMetadata,
        texts: &'a mut SharedMap<TextId, TextEntry>,
        comments: &'a mut SharedMap<CommentId, CommentEntry>,
    ) -> Self {
        MaterializedRefsMut {
            component_kernel,
            texts: CowWrite::Shared(texts),
            comments: CowWrite::Shared(comments),
        }
    }

    pub(crate) fn reborrow(&mut self) -> MaterializedRefsMut<'_> {
        MaterializedRefsMut {
            texts: self.texts.reborrow(),
            comments: self.comments.reborrow(),
            component_kernel: &mut *self.component_kernel,
        }
    }
}

/// The entries that one staged change wrote over a base map: only the touched or created entries.
/// Dropping the overlay leaves the base identical to its state before the change; `install` moves
/// the entries into the base.
#[derive(Debug, Clone)]
pub(crate) struct Overlay<K: Ord, V> {
    pub(crate) entries: BTreeMap<K, Arc<V>>,
}

// Manual `Default`: an empty overlay needs no `V: Default` or `K: Default` bound.
impl<K: Ord, V> Default for Overlay<K, V> {
    fn default() -> Self {
        Overlay {
            entries: BTreeMap::new(),
        }
    }
}

impl<K: Ord + Clone, V> Overlay<K, V> {
    /// Moves the touched entries into `store`. The `Arc` of each entry moves, so no entry is cloned.
    /// The outer map is written in place while `store` has one owner; a store that a snapshot handle
    /// still shares copies its outer map once (one pointer per entry), which is counted.
    pub(crate) fn install(self, store: &mut SharedMap<K, Arc<V>>)
    where
        V: Clone,
    {
        if self.entries.is_empty() {
            return;
        }
        if store.is_shared() {
            count(Counter::SpineCopies);
        }
        store.make_mut().extend(self.entries);
    }
}

/// The staged overlays of one change over the texts and the comments. The kernel stores stage in
/// the layers of the kernel itself (`ComponentKernelMetadata::begin_window` and `KernelLayers`).
#[derive(Debug, Clone, Default)]
pub(crate) struct Stage {
    pub(crate) texts: Overlay<TextId, ProductionTextState>,
    pub(crate) comments: Overlay<CommentId, CommentThread>,
}

impl Stage {
    /// The write view of the stage over the stores: the overlays absorb every write, and the
    /// `base` maps are only read.
    pub(crate) fn refs_mut<'a>(
        &'a mut self,
        component_kernel: &'a mut collab_snapshot::kernel::ComponentKernelMetadata,
        texts: &'a SharedMap<TextId, TextEntry>,
        comments: &'a SharedMap<CommentId, CommentEntry>,
    ) -> MaterializedRefsMut<'a> {
        MaterializedRefsMut {
            component_kernel,
            texts: CowWrite::Overlay {
                base: texts.as_map(),
                overlay: &mut self.texts.entries,
            },
            comments: CowWrite::Overlay {
                base: comments.as_map(),
                overlay: &mut self.comments.entries,
            },
        }
    }

    /// The read view of the stage over the stores.
    pub(crate) fn reads<'a>(
        &'a self,
        texts: &'a SharedMap<TextId, TextEntry>,
        comments: &'a SharedMap<CommentId, CommentEntry>,
    ) -> (
        CowRead<'a, TextId, ProductionTextState>,
        CowRead<'a, CommentId, CommentThread>,
    ) {
        (
            CowRead::Overlay {
                base: texts.as_map(),
                overlay: &self.texts.entries,
            },
            CowRead::Overlay {
                base: comments.as_map(),
                overlay: &self.comments.entries,
            },
        )
    }

    /// Installs every touched entry into the stores.
    pub(crate) fn install(
        self,
        texts: &mut SharedMap<TextId, TextEntry>,
        comments: &mut SharedMap<CommentId, CommentEntry>,
    ) {
        self.texts.install(texts);
        self.comments.install(comments);
    }
}

/// Immutable copy-on-write read view: either a live base map directly, or a base map masked by the
/// overlay of a staged change. Reads outside a staged change use `Base` and never observe overlay
/// state.
pub(crate) enum CowRead<'a, K: Ord, V> {
    Base(&'a BTreeMap<K, Arc<V>>),
    Overlay {
        base: &'a BTreeMap<K, Arc<V>>,
        overlay: &'a BTreeMap<K, Arc<V>>,
    },
}

// Manual Copy/Clone: the view holds only shared references, so it is always copyable regardless
// of the `K`/`V` types (the derive would over-constrain with `K: Copy, V: Copy`).
impl<K: Ord, V> Clone for CowRead<'_, K, V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K: Ord, V> Copy for CowRead<'_, K, V> {}

impl<'a, K: Ord, V> CowRead<'a, K, V> {
    pub(crate) fn get(&self, key: &K) -> Option<&'a V> {
        match self {
            CowRead::Base(base) => base.get(key).map(|entry| &**entry),
            CowRead::Overlay { base, overlay } => overlay
                .get(key)
                .or_else(|| base.get(key))
                .map(|entry| &**entry),
        }
    }

    pub(crate) fn contains_key(&self, key: &K) -> bool {
        match self {
            CowRead::Base(base) => base.contains_key(key),
            CowRead::Overlay { base, overlay } => {
                overlay.contains_key(key) || base.contains_key(key)
            }
        }
    }
}

/// Mutable copy-on-write write view: either an Arc-backed materialized store written in place, or a
/// base map with the overlay of a staged change that absorbs every mutation while leaving the base
/// untouched.
pub(crate) enum CowWrite<'a, K: Ord, V> {
    Shared(&'a mut SharedMap<K, Arc<V>>),
    Overlay {
        base: &'a BTreeMap<K, Arc<V>>,
        overlay: &'a mut BTreeMap<K, Arc<V>>,
    },
}

impl<K: Ord + Clone, V: Clone> CowWrite<'_, K, V> {
    pub(crate) fn reborrow(&mut self) -> CowWrite<'_, K, V> {
        match self {
            CowWrite::Shared(shared) => CowWrite::Shared(&mut **shared),
            CowWrite::Overlay { base, overlay } => CowWrite::Overlay {
                base: *base,
                overlay: &mut **overlay,
            },
        }
    }

    pub(crate) fn as_read(&self) -> CowRead<'_, K, V> {
        match self {
            CowWrite::Shared(shared) => CowRead::Base(shared.as_map()),
            CowWrite::Overlay { base, overlay } => CowRead::Overlay { base, overlay },
        }
    }

    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.as_read().contains_key(key)
    }

    pub(crate) fn insert(&mut self, key: K, value: V) {
        match self {
            CowWrite::Shared(shared) => {
                shared.make_mut().insert(key, Arc::new(value));
            }
            CowWrite::Overlay { overlay, .. } => {
                overlay.insert(key, Arc::new(value));
            }
        }
    }

    /// Copy-on-write mutable access: the first touch copies the handle of the base entry into the
    /// overlay and makes it unique, which clones that one entry; later writes are in place.
    pub(crate) fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        match self {
            CowWrite::Shared(shared) => {
                if !shared.as_map().contains_key(key) {
                    return None;
                }
                shared.make_mut().get_mut(key).map(Arc::make_mut)
            }
            CowWrite::Overlay { base, overlay } => {
                if !overlay.contains_key(key) {
                    let base_entry = base.get(key)?;
                    overlay.insert(key.clone(), overlay_copy(base_entry));
                }
                overlay.get_mut(key).map(Arc::make_mut)
            }
        }
    }

    /// Copy-on-write equivalent of `BTreeMap::entry(..).or_insert_with(..)` over the merged view: an
    /// existing base entry is copied into the overlay before mutation, otherwise the default is
    /// inserted.
    pub(crate) fn get_or_insert_with(&mut self, key: K, default: impl FnOnce() -> V) -> &mut V {
        match self {
            CowWrite::Shared(shared) => Arc::make_mut(
                shared
                    .make_mut()
                    .entry(key)
                    .or_insert_with(|| Arc::new(default())),
            ),
            CowWrite::Overlay { base, overlay } => {
                if !overlay.contains_key(&key) {
                    match base.get(&key) {
                        Some(base_entry) => {
                            overlay.insert(key.clone(), overlay_copy(base_entry));
                        }
                        None => {
                            overlay.insert(key.clone(), Arc::new(default()));
                        }
                    }
                }
                Arc::make_mut(
                    overlay
                        .get_mut(&key)
                        .expect("the overlay entry was just inserted"),
                )
            }
        }
    }
}

/// Bundle of copy-on-write read views of the stores that command lowering and patch computation read:
/// the kernel (as staged, when a transaction has mounted its layers), the texts, and the comment
/// threads.
#[derive(Clone, Copy)]
pub(crate) struct MaterializedCowReads<'a> {
    pub(crate) component_kernel: &'a collab_snapshot::kernel::ComponentKernelMetadata,
    pub(crate) texts: CowRead<'a, TextId, ProductionTextState>,
    pub(crate) comments: CowRead<'a, CommentId, CommentThread>,
}

/// Copies the handle of a base entry into a staged overlay on its first touch. The entry itself is
/// cloned when the copy is first written (`Arc::make_mut`), so one touched entry costs one clone.
fn overlay_copy<V>(entry: &Arc<V>) -> Arc<V> {
    #[cfg(test)]
    crate::count_value_clone();
    Arc::clone(entry)
}
