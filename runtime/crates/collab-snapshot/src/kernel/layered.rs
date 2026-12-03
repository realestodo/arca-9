//! A map with a shared base and a private layer (RM4.6 P3, BK5).
//!
//! The base is an `Arc` that only an install writes. Every write of a stage lands in the layer: a new
//! entry is inserted there, and the first write to an entry of the base clones that entry into the
//! layer (for an `Arc` entry, a pointer copy that the caller then makes unique, so the one deep clone
//! of a staged change is the touched entry). Reads go layer first, then base, and iteration is the
//! ordered merge of the two. An install moves the layer into the base (`absorb`), in place while the
//! base has one owner; a dropped layer leaves the base exactly as it was.

use std::collections::{btree_map, BTreeMap};
use std::iter::Peekable;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub(crate) struct Layered<K: Ord, V> {
    base: Arc<BTreeMap<K, V>>,
    layer: BTreeMap<K, V>,
}

impl<K: Ord, V> Default for Layered<K, V> {
    fn default() -> Self {
        Self {
            base: Arc::new(BTreeMap::new()),
            layer: BTreeMap::new(),
        }
    }
}

/// The ordered merge of a base and a layer: the entries of both, the layer's winning on equal keys.
pub(crate) struct Merged<'a, K, V> {
    base: Peekable<btree_map::Iter<'a, K, V>>,
    layer: Peekable<btree_map::Iter<'a, K, V>>,
}

impl<'a, K: Ord, V> Iterator for Merged<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        match (self.base.peek(), self.layer.peek()) {
            (None, None) => None,
            (Some(_), None) => self.base.next(),
            (None, Some(_)) => self.layer.next(),
            (Some((base_key, _)), Some((layer_key, _))) => match base_key.cmp(layer_key) {
                std::cmp::Ordering::Less => self.base.next(),
                std::cmp::Ordering::Greater => self.layer.next(),
                std::cmp::Ordering::Equal => {
                    self.base.next();
                    self.layer.next()
                }
            },
        }
    }
}

impl<K: Ord, V> Layered<K, V> {
    /// A map whose base is `base` and whose layer is empty.
    pub(crate) fn new(base: BTreeMap<K, V>) -> Self {
        Self {
            base: Arc::new(base),
            layer: BTreeMap::new(),
        }
    }

    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        self.layer.get(key).or_else(|| self.base.get(key))
    }

    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.layer.contains_key(key) || self.base.contains_key(key)
    }

    /// The number of entries: the base, and the layer entries that the base does not hold.
    pub(crate) fn len(&self) -> usize {
        self.base.len()
            + self
                .layer
                .keys()
                .filter(|key| !self.base.contains_key(*key))
                .count()
    }

    pub(crate) fn iter(&self) -> Merged<'_, K, V> {
        Merged {
            base: self.base.iter().peekable(),
            layer: self.layer.iter().peekable(),
        }
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &K> {
        self.iter().map(|(key, _)| key)
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.iter().map(|(_, value)| value)
    }

    /// Writes an entry into the layer.
    pub(crate) fn insert(&mut self, key: K, value: V) {
        self.layer.insert(key, value);
    }

    /// The shared base, for the sharing probe of the tests.
    #[cfg(any(test, feature = "clone-instrumentation"))]
    pub(crate) fn base_handle(&self) -> &Arc<BTreeMap<K, V>> {
        &self.base
    }

    /// Exchanges the layer with `other`: the mount and unmount of a staged layer.
    pub(crate) fn swap_layer(&mut self, other: &mut BTreeMap<K, V>) {
        std::mem::swap(&mut self.layer, other);
    }

    /// Whether the layer holds no entry.
    pub(crate) fn layer_is_empty(&self) -> bool {
        self.layer.is_empty()
    }

    /// Drops the layer: the staged writes are gone and the base is as it was.
    pub(crate) fn clear_layer(&mut self) {
        self.layer.clear();
    }
}

impl<K: Ord + Clone, V: Clone> Layered<K, V> {
    /// A mutable reference to the entry, which the first write copies from the base into the layer.
    pub(crate) fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        if !self.layer.contains_key(key) {
            let entry = self.base.get(key)?.clone();
            self.layer.insert(key.clone(), entry);
        }
        self.layer.get_mut(key)
    }

    /// Moves `layer` into the base. The base is written in place while it has one owner; otherwise
    /// its outer map is copied once (one pointer per entry), which is counted.
    pub(crate) fn absorb(&mut self, layer: BTreeMap<K, V>) {
        if layer.is_empty() {
            return;
        }
        crate::instrumentation::make_spine(&mut self.base).extend(layer);
    }

    /// Moves the own layer into the base.
    pub(crate) fn flatten(&mut self) {
        let layer = std::mem::take(&mut self.layer);
        self.absorb(layer);
    }
}

impl<K: Ord, V: PartialEq> PartialEq for Layered<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .zip(other.iter())
                .all(|((left_key, left), (right_key, right))| {
                    left_key == right_key && left == right
                })
    }
}

impl<K: Ord, V: Eq> Eq for Layered<K, V> {}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Layered<u32, Arc<String>> {
        Layered::new(BTreeMap::from([
            (1, Arc::new("one".to_owned())),
            (3, Arc::new("three".to_owned())),
            (5, Arc::new("five".to_owned())),
        ]))
    }

    #[test]
    fn reads_merge_the_layer_over_the_base_in_key_order() {
        let mut map = base();
        map.insert(2, Arc::new("two".to_owned()));
        map.insert(3, Arc::new("THREE".to_owned()));
        map.insert(9, Arc::new("nine".to_owned()));
        let merged: Vec<(u32, &str)> = map
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        assert_eq!(
            merged,
            vec![
                (1, "one"),
                (2, "two"),
                (3, "THREE"),
                (5, "five"),
                (9, "nine")
            ]
        );
        assert_eq!(
            map.len(),
            5,
            "a layer entry over a base key is not counted twice"
        );
        assert_eq!(map.get(&3).map(|value| value.as_str()), Some("THREE"));
        assert!(map.contains_key(&2) && !map.contains_key(&4));
        assert_eq!(map.keys().copied().collect::<Vec<_>>(), vec![1, 2, 3, 5, 9]);
    }

    #[test]
    fn a_first_write_clones_only_the_touched_entry_and_the_base_is_untouched() {
        let mut map = base();
        let untouched = Arc::clone(map.get(&1).unwrap());
        let touched = Arc::clone(map.get(&3).unwrap());
        let before = Arc::as_ptr(map.base_handle());
        Arc::make_mut(map.get_mut(&3).unwrap()).push('!');
        assert_eq!(map.get(&3).map(|value| value.as_str()), Some("three!"));
        assert_eq!(touched.as_str(), "three", "the base entry keeps its value");
        assert!(Arc::ptr_eq(&untouched, map.get(&1).unwrap()));
        assert_eq!(
            Arc::as_ptr(map.base_handle()),
            before,
            "the base is not copied"
        );
        assert!(map.get_mut(&4).is_none(), "a missing key is not created");
    }

    #[test]
    fn absorbing_the_layer_installs_it_in_place_and_a_dropped_layer_leaves_the_base() {
        let mut map = base();
        map.insert(2, Arc::new("two".to_owned()));
        let kept = map.clone();
        map.clear_layer();
        assert_eq!(map.len(), 3, "a dropped layer leaves the base as it was");
        assert_eq!(kept.len(), 4, "a clone keeps its own layer");

        // A unique base is written in place.
        let mut unique = base();
        let handle = Arc::as_ptr(unique.base_handle());
        let mut layer = BTreeMap::new();
        layer.insert(2, Arc::new("two".to_owned()));
        unique.absorb(layer);
        assert_eq!(Arc::as_ptr(unique.base_handle()), handle);
        assert_eq!(unique.len(), 4);

        // A shared base copies its outer map once, and the other holder still sees the old map.
        let holder = unique.clone();
        let mut layer = BTreeMap::new();
        layer.insert(7, Arc::new("seven".to_owned()));
        unique.absorb(layer);
        assert_ne!(
            Arc::as_ptr(unique.base_handle()),
            Arc::as_ptr(holder.base_handle())
        );
        assert_eq!(holder.len(), 4);
        assert_eq!(unique.len(), 5);
    }

    #[test]
    fn swapping_a_layer_in_and_out_moves_it_without_copying() {
        let mut map = base();
        let mut staged = BTreeMap::from([(2, Arc::new("two".to_owned()))]);
        map.swap_layer(&mut staged);
        assert!(map.contains_key(&2));
        assert!(staged.is_empty());
        map.swap_layer(&mut staged);
        assert!(!map.contains_key(&2));
        assert_eq!(staged.len(), 1);
    }

    #[test]
    fn equality_compares_the_merged_content() {
        let mut layered = base();
        layered.insert(1, Arc::new("one".to_owned()));
        let mut flat = base();
        flat.flatten();
        assert_eq!(
            layered, flat,
            "a layer that repeats the base is equal to the base"
        );
        layered.insert(2, Arc::new("two".to_owned()));
        assert_ne!(layered, flat);
    }
}
