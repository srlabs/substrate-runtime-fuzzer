//! Externalities shared by all the fuzzing harnesses of this repository.
//!
//! This file is compiled once per workspace (`templates` and `runtimes`), each time
//! against that workspace's version of the Substrate primitives.
//!
//! The harnesses use [`FuzzExternalities`], which is backed by `JournalExt`.
//! Compared to `BasicExternalities`, `JournalExt` is built for throughput:
//!
//! 1. **Immutable shared base.** The start state is stored once and never copied or
//!    mutated. Each execution only records its own writes in a small overlay, and
//!    resetting between executions clears that overlay instead of cloning the state.
//! 2. **Undo journal for transactions.** There is a single flat overlay. Opening a
//!    storage transaction pushes a mark; every write inside it logs the previous
//!    overlay entry; rollback replays the log backwards; commit is (almost) free.
//! 3. **Hashed point lookups.** Reads and writes of a single key go through hash maps.
//!    The ordered views that iteration needs are kept on the side: always for the
//!    base, and only once an execution iterates for the overlay.
//! 4. **No trie.** `storage_root` returns a dummy hash, where `BasicExternalities`
//!    builds a trie of the whole state every time a block is finalized.

mod weight_check;

pub use weight_check::WeightCheck;

use codec::{Compact, CompactLen, Decode, Encode};
use core::any::{Any, TypeId};
use sp_core::{
    storage::{
        well_known_keys::is_child_storage_key, ChildInfo, StateVersion, Storage, TrackedStorageKey,
    },
    Blake2Hasher, Hasher,
};
use sp_externalities::{
    Error, Extension, ExtensionStore, Extensions, Externalities, MultiRemovalResults,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    hash::{BuildHasherDefault, Hasher as StdHasher},
    ops::Bound,
};

/// The externalities the harnesses run their inputs in.
pub struct FuzzExternalities(JournalExt);

impl FuzzExternalities {
    /// Externalities whose start state is `genesis`.
    #[must_use]
    pub fn new(genesis: &Storage) -> Self {
        Self(JournalExt::new(genesis))
    }

    /// Run `f` on the start state. What it writes is gone at the next call.
    pub fn execute_with<R>(&mut self, f: impl FnOnce() -> R) -> R {
        self.0.reset();
        // A panic in the previous execution may have left the meter running.
        self.0.meter.on = false;
        self.0.execute_with(f)
    }

    /// Run `f` on the start state, and make the resulting state the new start state.
    ///
    /// This is meant for the work that every input would otherwise repeat, such as
    /// initializing the first block.
    pub fn advance_start(&mut self, f: impl FnOnce()) {
        self.execute_with(f);
        self.0.rebase();
    }
}

/// The storage accesses of a piece of runtime code, as [`metered`] measured them.
///
/// The counts follow the rules of the benchmarks that weights come from, erring on
/// the low side, so that they are a lower bound of what a weight has to pay for:
///
/// - a key counts once, however many times it is accessed;
/// - a read counts only if it has to go to the database: reading back a key that the
///   measured code wrote before is free;
/// - a write counts only if it is still there at the end: what a storage transaction
///   rolls back is free;
/// - looking for the next key is free, and so is everything about whitelisted keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageUsage {
    /// The number of keys read from the database.
    pub reads: u64,
    /// The number of keys written to or deleted from the database.
    pub writes: u64,
    /// The total size of the values read from the database, all of which a proof of
    /// the execution has to contain.
    pub read_bytes: u64,
    /// With [`Metering::trace`], the accesses behind the counts, in order.
    pub trace: Vec<Access>,
}

/// One entry of [`StorageUsage::trace`], with the key it is about. The key of a child
/// storage comes after the length (4 bytes) and the storage key of that child storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    /// A read that counts.
    Read(Vec<u8>),
    /// A write. It counts once per key, unless undone.
    Write(Vec<u8>),
    /// A rollback undid a write.
    Undo(Vec<u8>),
}

/// What [`metered`] is to leave out, and whether it is to keep a trace.
#[derive(Clone, Copy, Debug, Default)]
pub struct Metering<'a> {
    /// Keys of the top-level storage whose accesses do not count.
    pub ignored_keys: &'a [Vec<u8>],
    /// The same, for all the keys starting with one of these.
    pub ignored_prefixes: &'a [Vec<u8>],
    /// Fill [`StorageUsage::trace`]. This is slow, and meant for looking into a finding.
    pub trace: bool,
}

/// Run `f` and measure its storage accesses.
///
/// This is to be called from inside [`FuzzExternalities::execute_with`], and it does
/// not nest.
///
/// # Panics
///
/// If it is called outside of [`FuzzExternalities::execute_with`], or from inside `f`.
pub fn metered<R>(metering: Metering, f: impl FnOnce() -> R) -> (R, StorageUsage) {
    fn meter<R>(f: impl FnOnce(&mut Meter) -> R) -> R {
        sp_externalities::with_externalities(|ext| {
            let meter = ext
                .extension_by_type_id(TypeId::of::<Meter>())
                .and_then(|meter| meter.downcast_mut::<Meter>())
                .expect("the externalities are not those of `FuzzExternalities`");
            f(meter)
        })
        .expect("`metered` is called outside of `FuzzExternalities::execute_with`")
    }
    meter(|meter| meter.start(metering));
    let result = f();
    (result, meter(Meter::stop))
}

// The fuzzers catch the panics of the harness closure, which holds a `FuzzExternalities`.
// A panic can leave it half-written, and that is fine: every execution starts by
// dropping whatever the previous one wrote.
impl std::panic::UnwindSafe for FuzzExternalities {}
impl std::panic::RefUnwindSafe for FuzzExternalities {}

/// The non-empty child storages, in a comparable form.
#[cfg(test)]
fn children(storage: &Storage) -> BTreeMap<&Key, &Map> {
    storage
        .children_default
        .iter()
        .filter(|(_, child)| !child.data.is_empty())
        .map(|(key, child)| (key, &child.data))
        .collect()
}

type Key = Vec<u8>;
type Value = Vec<u8>;
type Map = BTreeMap<Key, Value>;
/// An overlay entry: a write (`Some`) or a deletion (`None`).
type Entry = Option<Value>;

const DUMMY_HASH: [u8; 32] = [0u8; 32];

fn after(key: &[u8]) -> (Bound<&[u8]>, Bound<&[u8]>) {
    (Bound::Excluded(key), Bound::Unbounded)
}

/// A fast, non-cryptographic hasher for storage keys (the algorithm of `rustc-hash`).
/// Most storage keys are already hashes, and a fuzzer has no use for `SipHash`'s
/// resistance to collision attacks.
#[derive(Default)]
struct KeyHasher(u64);

impl KeyHasher {
    const K: u64 = 0xf135_7aea_2e62_a9c5;

    #[inline]
    fn add(&mut self, word: u64) {
        self.0 = (self.0 ^ word).wrapping_mul(Self::K);
    }
}

impl StdHasher for KeyHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rest) = bytes.as_chunks::<8>();
        for chunk in chunks {
            self.add(u64::from_le_bytes(*chunk));
        }
        if !rest.is_empty() {
            let mut word = [0u8; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(word));
        }
    }

    #[inline]
    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        // The multiplication leaves the entropy in the high bits, and the hash map
        // takes its bucket index from the low ones.
        self.0.rotate_left(26)
    }
}

type Hashed<V> = HashMap<Key, V, BuildHasherDefault<KeyHasher>>;

/// Counts the storage accesses for [`metered`]. Keys are tracked by their hash: a
/// collision can only make the counts lower, and they are a lower bound already.
#[derive(Default)]
struct Meter {
    on: bool,
    ignored: HashSet<u64, BuildHasherDefault<KeyHasher>>,
    ignored_prefixes: Vec<Key>,
    trace: Option<Vec<Access>>,
    /// The keys read from the database.
    read: HashSet<u64, BuildHasherDefault<KeyHasher>>,
    /// The keys written, with how many of their writes no rollback has undone yet.
    written: HashMap<u64, u32, BuildHasherDefault<KeyHasher>>,
    read_bytes: u64,
}

impl Meter {
    fn id(child: bool, key: &[u8]) -> u64 {
        let mut hasher = KeyHasher::default();
        hasher.write(key);
        hasher.write_usize(usize::from(child));
        hasher.finish()
    }

    fn start(&mut self, metering: Metering) {
        assert!(!self.on, "`metered` does not nest");
        self.on = true;
        self.ignored.clear();
        self.ignored
            .extend(metering.ignored_keys.iter().map(|key| Self::id(false, key)));
        self.ignored_prefixes.clear();
        self.ignored_prefixes
            .extend_from_slice(metering.ignored_prefixes);
        self.trace = metering.trace.then(Vec::new);
        self.read.clear();
        self.written.clear();
        self.read_bytes = 0;
    }

    fn stop(&mut self) -> StorageUsage {
        self.on = false;
        StorageUsage {
            reads: self.read.len() as u64,
            writes: self.written.len() as u64,
            read_bytes: self.read_bytes,
            trace: self.trace.take().unwrap_or_default(),
        }
    }

    /// The identifier of `key`, unless its accesses do not count.
    #[inline]
    fn counted(&self, child: bool, key: &[u8]) -> Option<u64> {
        let id = Self::id(child, key);
        let ignored = self.ignored.contains(&id)
            || (!child && self.ignored_prefixes.iter().any(|p| key.starts_with(p)));
        (!ignored).then_some(id)
    }

    /// A read of `key`, that found a value of `len` bytes (0 if the value itself is
    /// not needed).
    #[inline]
    fn on_read(&mut self, child: bool, key: &[u8], len: usize) {
        if !self.on {
            return;
        }
        let Some(id) = self.counted(child, key) else {
            return;
        };
        if !self.written.contains_key(&id) && self.read.insert(id) {
            self.read_bytes += len as u64;
            if let Some(trace) = &mut self.trace {
                trace.push(Access::Read(key.to_vec()));
            }
        }
    }

    #[inline]
    fn on_write(&mut self, child: bool, key: &[u8]) {
        if !self.on {
            return;
        }
        let Some(id) = self.counted(child, key) else {
            return;
        };
        *self.written.entry(id).or_default() += 1;
        if let Some(trace) = &mut self.trace {
            trace.push(Access::Write(key.to_vec()));
        }
    }

    /// A rollback undid one write of `key`.
    fn on_undo(&mut self, child: bool, key: &[u8]) {
        if !self.on {
            return;
        }
        // The write is not there if it predates the measurement.
        let id = Self::id(child, key);
        if let Some(count) = self.written.get_mut(&id) {
            *count -= 1;
            if *count == 0 {
                self.written.remove(&id);
            }
            if let Some(trace) = &mut self.trace {
                trace.push(Access::Undo(key.to_vec()));
            }
        }
    }
}

/// A key-value space: an immutable base plus an overlay of pending writes.
/// In the overlay, `Some(v)` is a write and `None` is a deletion.
struct Space {
    /// The base, in key order, for iteration.
    base: Map,
    /// The base again, for point lookups.
    index: Hashed<Value>,
    overlay: Hashed<Entry>,
    /// The keys of `overlay`, in order. Built by the first iteration of an execution
    /// and kept up to date from then on, so that executions that never iterate do
    /// not pay for it.
    order: Option<BTreeSet<Key>>,
}

impl Space {
    fn new(base: Map) -> Self {
        Self {
            index: base.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            base,
            overlay: Hashed::default(),
            order: None,
        }
    }

    /// The currently visible value.
    #[inline]
    fn get(&self, key: &[u8]) -> Option<&Value> {
        match self.overlay.get(key) {
            Some(v) => v.as_ref(),
            None => self.index.get(key),
        }
    }

    /// The overlay entry for `key`, if this execution wrote to it.
    #[inline]
    fn overlay_mut(&mut self, key: &[u8]) -> Option<&mut Option<Value>> {
        self.overlay.get_mut(key)
    }

    /// Write into the overlay, returning the previous overlay entry.
    #[inline]
    fn put(&mut self, key: Key, value: Option<Value>) -> Option<Entry> {
        if let Some(order) = &mut self.order {
            if !self.overlay.contains_key(&key) {
                order.insert(key.clone());
            }
        }
        self.overlay.insert(key, value)
    }

    /// Drop the overlay entry for `key`, making the base visible again.
    fn unput(&mut self, key: &[u8]) {
        self.overlay.remove(key);
        if let Some(order) = &mut self.order {
            order.remove(key);
        }
    }

    /// The smallest visible key strictly greater than `key`.
    fn next_key(&mut self, key: &[u8]) -> Option<Key> {
        let overlay = &self.overlay;
        let order = self
            .order
            .get_or_insert_with(|| overlay.keys().cloned().collect());
        let mut base = self.base.range::<[u8], _>(after(key)).map(|(k, _)| k);
        let mut over = order.range::<[u8], _>(after(key)).map(|k| (k, &overlay[k]));
        let (mut b, mut o) = (base.next(), over.next());
        loop {
            match (b, o) {
                (None, None) => return None,
                // Only in base: visible, unless the overlay says otherwise, and it does not.
                (Some(bk), None) => return Some(bk.clone()),
                (Some(bk), Some((ok, _))) if bk < ok => return Some(bk.clone()),
                (bk, Some((ok, ov))) => {
                    if ov.is_some() {
                        return Some(ok.clone());
                    }
                    // Deleted in the overlay: skip it, in the base too if it is there.
                    if bk == Some(ok) {
                        b = base.next();
                    }
                    o = over.next();
                }
            }
        }
    }

    /// Forget all writes.
    fn reset(&mut self) {
        self.overlay.clear();
        self.order = None;
    }

    /// Replace the base with the currently visible state.
    fn rebase(&mut self) {
        *self = Self::new(self.materialize());
    }

    /// The currently visible state.
    fn materialize(&self) -> Map {
        let mut out = self.base.clone();
        for (k, v) in &self.overlay {
            match v {
                Some(v) => out.insert(k.clone(), v.clone()),
                None => out.remove(k),
            };
        }
        out
    }
}

/// How to revert one write.
enum Undo {
    /// Restore the previous overlay entry (`None`: there was none).
    Put {
        child: bool,
        key: Key,
        prev: Option<Entry>,
    },
    /// Revert an in-place append on a top-level value: restore its length and its
    /// compact length prefix. This keeps `System::Events` appends O(element).
    Truncate {
        key: Key,
        len: usize,
        prefix: [u8; 5],
        prefix_len: usize,
    },
}

/// See the crate documentation.
struct JournalExt {
    top: Space,
    /// All child tries in one space, keyed by `child_key(storage_key, key)`.
    children: Space,
    /// Child infos seen, by storage key, to rebuild a `Storage`.
    child_infos: BTreeMap<Key, ChildInfo>,
    journal: Vec<Undo>,
    /// Journal length at the start of each open transaction.
    marks: Vec<usize>,
    extensions: Extensions,
    meter: Meter,
}

/// Length-prefix the storage key so that no child's keys are a prefix of another's,
/// while the order of keys inside one child is preserved.
fn child_key(storage_key: &[u8], key: &[u8]) -> Key {
    let mut out = Vec::with_capacity(4 + storage_key.len() + key.len());
    out.extend_from_slice(&u32::try_from(storage_key.len()).unwrap().to_be_bytes());
    out.extend_from_slice(storage_key);
    out.extend_from_slice(key);
    out
}

fn removed(count: u32) -> MultiRemovalResults {
    MultiRemovalResults {
        maybe_cursor: None,
        backend: count,
        unique: count,
        loops: count,
    }
}

impl JournalExt {
    fn new(storage: &Storage) -> Self {
        let mut children = Map::new();
        let mut child_infos = BTreeMap::new();
        for (storage_key, child) in &storage.children_default {
            child_infos.insert(storage_key.clone(), child.child_info.clone());
            for (k, v) in &child.data {
                children.insert(child_key(storage_key, k), v.clone());
            }
        }
        Self {
            top: Space::new(storage.top.clone()),
            children: Space::new(children),
            child_infos,
            journal: Vec::new(),
            marks: Vec::new(),
            extensions: Extensions::default(),
            meter: Meter::default(),
        }
    }

    /// Forget everything written since the base was set. Allocations are kept.
    fn reset(&mut self) {
        self.top.reset();
        self.children.reset();
        self.journal.clear();
        self.marks.clear();
    }

    /// Make the current state the new base, as if it were the genesis.
    fn rebase(&mut self) {
        self.top.rebase();
        self.children.rebase();
        self.journal.clear();
        self.marks.clear();
    }

    fn execute_with<R>(&mut self, f: impl FnOnce() -> R) -> R {
        sp_externalities::set_and_run_with_externalities(self, f)
    }

    /// The currently visible state.
    #[cfg(test)]
    fn to_storage(&self) -> Storage {
        let mut children_default: BTreeMap<Key, sp_core::storage::StorageChild> = BTreeMap::new();
        for (k, v) in self.children.materialize() {
            let n = u32::from_be_bytes(k[..4].try_into().unwrap()) as usize;
            let (storage_key, key) = k[4..].split_at(n);
            children_default
                .entry(storage_key.to_vec())
                .or_insert_with(|| sp_core::storage::StorageChild {
                    data: BTreeMap::new(),
                    child_info: self.child_infos[storage_key].clone(),
                })
                .data
                .insert(key.to_vec(), v);
        }
        Storage {
            top: self.top.materialize(),
            children_default: children_default.into_iter().collect(),
        }
    }

    #[inline]
    fn space(&mut self, child: bool) -> &mut Space {
        if child {
            &mut self.children
        } else {
            &mut self.top
        }
    }

    #[inline]
    fn write(&mut self, child: bool, key: Key, value: Option<Value>) {
        self.meter.on_write(child, &key);
        if self.marks.is_empty() {
            self.space(child).put(key, value);
        } else {
            let prev = self.space(child).put(key.clone(), value);
            self.journal.push(Undo::Put { child, key, prev });
        }
    }

    /// Delete every visible key of the space starting with `prefix`.
    fn clear(&mut self, child: bool, prefix: &[u8]) -> u32 {
        let mut keys = Vec::new();
        if self.space(child).get(prefix).is_some() {
            keys.push(prefix.to_vec());
        }
        let mut cursor = prefix.to_vec();
        while let Some(next) = self.space(child).next_key(&cursor) {
            if !next.starts_with(prefix) {
                break;
            }
            keys.push(next.clone());
            cursor = next;
        }
        let count = u32::try_from(keys.len()).unwrap();
        for key in keys {
            self.write(child, key, None);
        }
        count
    }

    /// The currently visible value, as a metered read. `sized` tells whether the caller
    /// gets to see the value, as opposed to its hash or its existence.
    #[inline]
    fn read(&mut self, child: bool, key: &[u8], sized: bool) -> Option<&Value> {
        let value = if child {
            self.children.get(key)
        } else {
            self.top.get(key)
        };
        let len = if sized { value.map_or(0, Vec::len) } else { 0 };
        self.meter.on_read(child, key, len);
        value
    }

    fn note_child(&mut self, child_info: &ChildInfo) {
        if !self.child_infos.contains_key(child_info.storage_key()) {
            self.child_infos
                .insert(child_info.storage_key().to_vec(), child_info.clone());
        }
    }
}

impl Externalities for JournalExt {
    fn set_offchain_storage(&mut self, _key: &[u8], _value: Option<&[u8]>) {}

    fn storage(&mut self, key: &[u8]) -> Option<Value> {
        self.read(false, key, true).cloned()
    }

    fn storage_hash(&mut self, key: &[u8]) -> Option<Vec<u8>> {
        self.read(false, key, false)
            .map(|v| Blake2Hasher::hash(v).as_ref().to_vec())
    }

    fn child_storage(&mut self, child_info: &ChildInfo, key: &[u8]) -> Option<Value> {
        self.read(true, &child_key(child_info.storage_key(), key), true)
            .cloned()
    }

    fn child_storage_hash(&mut self, child_info: &ChildInfo, key: &[u8]) -> Option<Vec<u8>> {
        self.read(true, &child_key(child_info.storage_key(), key), false)
            .map(|v| Blake2Hasher::hash(v).as_ref().to_vec())
    }

    fn exists_storage(&mut self, key: &[u8]) -> bool {
        self.read(false, key, false).is_some()
    }

    fn next_storage_key(&mut self, key: &[u8]) -> Option<Key> {
        self.top.next_key(key)
    }

    fn next_child_storage_key(&mut self, child_info: &ChildInfo, key: &[u8]) -> Option<Key> {
        let prefix_len = 4 + child_info.storage_key().len();
        let full = child_key(child_info.storage_key(), key);
        let next = self.children.next_key(&full)?;
        next.starts_with(&full[..prefix_len])
            .then(|| next[prefix_len..].to_vec())
    }

    fn kill_child_storage(
        &mut self,
        child_info: &ChildInfo,
        _maybe_limit: Option<u32>,
        _maybe_cursor: Option<&[u8]>,
    ) -> MultiRemovalResults {
        let prefix = child_key(child_info.storage_key(), &[]);
        removed(self.clear(true, &prefix))
    }

    fn clear_prefix(
        &mut self,
        prefix: &[u8],
        _maybe_limit: Option<u32>,
        _maybe_cursor: Option<&[u8]>,
    ) -> MultiRemovalResults {
        if is_child_storage_key(prefix) {
            return MultiRemovalResults {
                maybe_cursor: Some(prefix.to_vec()),
                backend: 0,
                unique: 0,
                loops: 0,
            };
        }
        removed(self.clear(false, prefix))
    }

    fn clear_child_prefix(
        &mut self,
        child_info: &ChildInfo,
        prefix: &[u8],
        _maybe_limit: Option<u32>,
        _maybe_cursor: Option<&[u8]>,
    ) -> MultiRemovalResults {
        let prefix = child_key(child_info.storage_key(), prefix);
        removed(self.clear(true, &prefix))
    }

    fn place_storage(&mut self, key: Key, value: Option<Value>) {
        if is_child_storage_key(&key) {
            return;
        }
        self.write(false, key, value);
    }

    fn place_child_storage(&mut self, child_info: &ChildInfo, key: Key, value: Option<Value>) {
        self.note_child(child_info);
        let key = child_key(child_info.storage_key(), &key);
        self.write(true, key, value);
    }

    fn storage_root(&mut self, _state_version: StateVersion) -> Vec<u8> {
        DUMMY_HASH.to_vec()
    }

    fn child_storage_root(
        &mut self,
        _child_info: &ChildInfo,
        _state_version: StateVersion,
    ) -> Vec<u8> {
        DUMMY_HASH.to_vec()
    }

    fn storage_append(&mut self, key: Key, element: Value) {
        // Fast path: this execution already owns the value, and the length prefix
        // keeps its width. Append in place and log how to shrink it back.
        if let Some(Some(value)) = self.top.overlay_mut(&key) {
            if let Ok(Compact(len)) = Compact::<u32>::decode(&mut &value[..]) {
                let prefix_len = Compact::<u32>::compact_len(&len);
                if len < u32::MAX && Compact::<u32>::compact_len(&(len + 1)) == prefix_len {
                    let old_len = value.len();
                    let mut prefix = [0u8; 5];
                    prefix[..prefix_len].copy_from_slice(&value[..prefix_len]);
                    Compact(len + 1).using_encoded(|e| value[..prefix_len].copy_from_slice(e));
                    value.extend_from_slice(&element);
                    self.meter.on_write(false, &key);
                    if !self.marks.is_empty() {
                        self.journal.push(Undo::Truncate {
                            key,
                            len: old_len,
                            prefix,
                            prefix_len,
                        });
                    }
                    return;
                }
            }
        }
        // Appending to a value takes reading it first.
        let mut value = self.read(false, &key, true).cloned().unwrap_or_default();
        append_to_storage_vec(&mut value, &element);
        self.write(false, key, Some(value));
    }

    fn storage_start_transaction(&mut self) {
        self.marks.push(self.journal.len());
    }

    fn storage_rollback_transaction(&mut self) -> Result<(), ()> {
        let mark = self.marks.pop().ok_or(())?;
        while self.journal.len() > mark {
            match self.journal.pop().expect("length checked above") {
                Undo::Put { child, key, prev } => {
                    self.meter.on_undo(child, &key);
                    match prev {
                        Some(prev) => {
                            self.space(child).put(key, prev);
                        }
                        None => self.space(child).unput(&key),
                    }
                }
                Undo::Truncate {
                    key,
                    len,
                    prefix,
                    prefix_len,
                } => {
                    let Some(Some(value)) = self.top.overlay_mut(&key) else {
                        unreachable!("an appended value stays in the overlay until undone")
                    };
                    value.truncate(len);
                    self.meter.on_undo(false, &key);
                    value[..prefix_len].copy_from_slice(&prefix[..prefix_len]);
                }
            }
        }
        Ok(())
    }

    fn storage_commit_transaction(&mut self) -> Result<(), ()> {
        self.marks.pop().ok_or(())?;
        // The writes now belong to the parent transaction, which may still roll back.
        // Without a parent, nothing can undo them anymore.
        if self.marks.is_empty() {
            self.journal.clear();
        }
        Ok(())
    }

    fn wipe(&mut self) {}

    fn commit(&mut self) {}

    fn read_write_count(&self) -> (u32, u32, u32, u32) {
        unimplemented!("read_write_count is not supported in JournalExt")
    }

    fn reset_read_write_count(&mut self) {
        unimplemented!("reset_read_write_count is not supported in JournalExt")
    }

    fn get_whitelist(&self) -> Vec<TrackedStorageKey> {
        unimplemented!("get_whitelist is not supported in JournalExt")
    }

    fn set_whitelist(&mut self, _: Vec<TrackedStorageKey>) {
        unimplemented!("set_whitelist is not supported in JournalExt")
    }

    fn get_read_and_written_keys(&self) -> Vec<(Vec<u8>, u32, u32, bool)> {
        unimplemented!("get_read_and_written_keys is not supported in JournalExt")
    }
}

impl ExtensionStore for JournalExt {
    fn extension_by_type_id(&mut self, type_id: TypeId) -> Option<&mut dyn Any> {
        // Not an extension, but this is the one way from the runtime side of the
        // externalities to the concrete type behind them. See `metered`.
        if type_id == TypeId::of::<Meter>() {
            return Some(&mut self.meter);
        }
        self.extensions.get_mut(type_id)
    }

    fn register_extension_with_type_id(
        &mut self,
        type_id: TypeId,
        extension: Box<dyn Extension>,
    ) -> Result<(), Error> {
        self.extensions.register_with_type_id(type_id, extension)
    }

    fn deregister_extension_by_type_id(&mut self, type_id: TypeId) -> Result<(), Error> {
        if self.extensions.deregister(type_id) {
            Ok(())
        } else {
            Err(Error::ExtensionIsNotRegistered(type_id))
        }
    }
}

/// Append a SCALE-encoded element to a SCALE-encoded `Vec<T>` stored as raw bytes.
fn append_to_storage_vec(current: &mut Vec<u8>, element: &[u8]) {
    if current.is_empty() {
        Compact(1u32).encode_to(current);
        current.extend_from_slice(element);
        return;
    }

    let Ok(Compact(old_len)) = <Compact<u32>>::decode(&mut &current[..]) else {
        // Not a valid encoded Vec – overwrite with single-element vec.
        current.clear();
        Compact(1u32).encode_to(current);
        current.extend_from_slice(element);
        return;
    };

    let old_prefix_len = Compact::<u32>::compact_len(&old_len);
    let new_len = old_len.saturating_add(1);
    let new_prefix_len = Compact::<u32>::compact_len(&new_len);

    if old_prefix_len == new_prefix_len {
        // Prefix stays the same width – update in-place and append.
        let mut buf = Vec::with_capacity(new_prefix_len);
        Compact(new_len).encode_to(&mut buf);
        current[..new_prefix_len].copy_from_slice(&buf);
        current.extend_from_slice(element);
    } else {
        // Prefix grew – rebuild.
        let items = current[old_prefix_len..].to_vec();
        current.clear();
        Compact(new_len).encode_to(current);
        current.extend_from_slice(&items);
        current.extend_from_slice(element);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp_core::storage::StorageChild;
    use sp_state_machine::BasicExternalities;

    /// Drive `BasicExternalities` and a `JournalExt` with the same random operations
    /// and require the same answers and the same final state.
    fn differential(seed: u64) {
        let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move |n: u64| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng % n
        };
        let key = |n: u64| vec![b'k', (n / 4) as u8, (n % 4) as u8];
        let child = ChildInfo::new_default(b"c");

        let mut genesis = Storage::default();
        for i in 0..8 {
            genesis.top.insert(key(i * 2), vec![4, i as u8]);
        }
        genesis.children_default.insert(
            child.storage_key().to_vec(),
            StorageChild {
                data: (0..4).map(|i| (key(i * 3), vec![i as u8])).collect(),
                child_info: child.clone(),
            },
        );

        let mut a = BasicExternalities::new(genesis.clone());
        let mut b = JournalExt::new(&genesis);
        let mut depth = 0;
        for _ in 0..2000 {
            let k = key(next(24));
            let v = vec![next(250) as u8; next(3) as usize];
            match next(16) {
                0 | 1 => assert_eq!(a.storage(&k), b.storage(&k)),
                2 => assert_eq!(a.next_storage_key(&k), b.next_storage_key(&k)),
                3 | 4 => {
                    a.place_storage(k.clone(), Some(v.clone()));
                    b.place_storage(k, Some(v));
                }
                5 => {
                    a.place_storage(k.clone(), None);
                    b.place_storage(k, None);
                }
                6 | 7 => {
                    a.storage_append(k.clone(), v.clone());
                    b.storage_append(k, v);
                }
                8 => {
                    let p = &k[..2];
                    let (x, y) = (a.clear_prefix(p, None, None), b.clear_prefix(p, None, None));
                    assert_eq!(x.unique, y.unique);
                }
                9 if depth < 5 => {
                    depth += 1;
                    a.storage_start_transaction();
                    b.storage_start_transaction();
                }
                10 if depth > 0 => {
                    depth -= 1;
                    a.storage_commit_transaction().unwrap();
                    b.storage_commit_transaction().unwrap();
                }
                11 if depth > 0 => {
                    depth -= 1;
                    a.storage_rollback_transaction().unwrap();
                    b.storage_rollback_transaction().unwrap();
                }
                12 => {
                    a.place_child_storage(&child, k.clone(), Some(v.clone()));
                    b.place_child_storage(&child, k, Some(v));
                }
                13 => {
                    assert_eq!(a.child_storage(&child, &k), b.child_storage(&child, &k));
                    assert_eq!(
                        a.next_child_storage_key(&child, &k),
                        b.next_child_storage_key(&child, &k)
                    );
                }
                14 => {
                    let p = &k[..2];
                    let x = a.clear_child_prefix(&child, p, None, None);
                    let y = b.clear_child_prefix(&child, p, None, None);
                    assert_eq!(x.unique, y.unique);
                }
                15 if next(8) == 0 => {
                    let x = a.kill_child_storage(&child, None, None);
                    let y = b.kill_child_storage(&child, None, None);
                    assert_eq!(x.unique, y.unique);
                }
                _ => {}
            }
        }
        while depth > 0 {
            depth -= 1;
            a.storage_commit_transaction().unwrap();
            b.storage_commit_transaction().unwrap();
        }
        let (a, b) = (a.into_storages(), b.to_storage());
        assert_eq!(a.top, b.top);
        let data = |s: &Storage| {
            s.children_default
                .get(child.storage_key())
                .map(|c| c.data.clone())
                .unwrap_or_default()
        };
        assert_eq!(data(&a), data(&b));
    }

    #[test]
    fn matches_basic_externalities() {
        (0..300).for_each(differential);
    }

    #[test]
    fn meters_storage_accesses() {
        use sp_externalities::with_externalities as with;

        let mut genesis = Storage::default();
        genesis.top.insert(b"a".to_vec(), vec![0; 10]);
        genesis.top.insert(b"b".to_vec(), vec![0; 20]);
        genesis.top.insert(b"p1".to_vec(), vec![0; 30]);
        genesis.top.insert(b"p2".to_vec(), vec![0; 30]);
        genesis.top.insert(b"w".to_vec(), vec![0; 40]);
        let mut ext = FuzzExternalities::new(&genesis);

        let usage = ext.execute_with(|| {
            // Not measured.
            with(|ext| ext.storage(b"a")).unwrap();
            let metering = Metering {
                ignored_keys: &[b"w".to_vec()],
                ignored_prefixes: &[b"x".to_vec()],
                trace: true,
            };
            metered(metering, || {
                with(|ext| {
                    // Two reads of the same key, a read of a missing key, and
                    // a read of a whitelisted one.
                    ext.storage(b"a");
                    ext.storage(b"a");
                    ext.storage(b"missing");
                    ext.storage(b"w");
                    ext.storage(b"xyz");
                    ext.place_storage(b"xyz".to_vec(), Some(vec![1]));
                    ext.place_storage(b"w".to_vec(), None);
                    // Iteration is free, the removal of two keys is not.
                    ext.next_storage_key(b"a");
                    let _ = ext.clear_prefix(b"p", None, None);
                    // A write, and a read of what was written.
                    ext.place_storage(b"c".to_vec(), Some(vec![1]));
                    ext.storage(b"c");
                    // A write that is rolled back, and a read of what it wrote to.
                    ext.storage_start_transaction();
                    ext.place_storage(b"b".to_vec(), Some(vec![1]));
                    ext.place_storage(b"c".to_vec(), Some(vec![2]));
                    ext.storage_rollback_transaction().unwrap();
                    ext.storage(b"b");
                    // A write that is committed, inside a transaction that is too.
                    ext.storage_start_transaction();
                    ext.storage_start_transaction();
                    ext.place_storage(b"d".to_vec(), Some(vec![1]));
                    ext.storage_commit_transaction().unwrap();
                    ext.storage_commit_transaction().unwrap();
                })
                .unwrap();
            })
            .1
        });
        // Reads: a, missing, b. Writes: p1, p2, c, d. Bytes: a, b.
        assert_eq!((usage.reads, usage.writes, usage.read_bytes), (3, 4, 30));
        let key = |k: &[u8]| k.to_vec();
        assert_eq!(
            usage.trace,
            [
                Access::Read(key(b"a")),
                Access::Read(key(b"missing")),
                Access::Write(key(b"p1")),
                Access::Write(key(b"p2")),
                Access::Write(key(b"c")),
                Access::Write(key(b"b")),
                Access::Write(key(b"c")),
                Access::Undo(key(b"c")),
                Access::Undo(key(b"b")),
                Access::Read(key(b"b")),
                Access::Write(key(b"d")),
            ]
        );
    }
}
