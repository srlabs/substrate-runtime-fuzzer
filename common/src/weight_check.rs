//! A check that the weight of a call pays for the storage accesses the call makes.

use crate::{metered, Access, Metering, StorageUsage};
use core::fmt::Debug;
use frame_metadata::{RuntimeMetadata, RuntimeMetadataPrefixed};
use frame_support::{
    dispatch::DispatchResultWithPostInfo,
    storage::{storage_prefix, transactional::TRANSACTION_LEVEL_KEY},
    traits::{GetCallMetadata, WhitelistedStorageKeys},
    weights::{RuntimeDbWeight, Weight},
};
use sp_core::storage::well_known_keys::{EXTRINSIC_INDEX, INTRABLOCK_ENTROPY};

/// Checks that the weight a call is charged pays for the storage accesses it makes.
///
/// The accesses are measured with [`metered`], which gives a lower bound of what the
/// benchmark of the call would count for this very execution, and benchmarks are meant
/// to cover the worst case.
///
/// Many do not quite: the typical benchmark misses a few accesses, for instance by
/// sending funds to the caller, whose account is whitelisted. This check is after the
/// calls whose work grows with something their weight ignores, so it tolerates both a
/// factor, which holds for batches of calls too, and a few accesses, for the calls that
/// are charged next to nothing.
///
/// With the `WEIGHT_AUDIT` environment variable set, an underweight call is printed,
/// along with its storage accesses, instead of being a panic.
pub struct WeightCheck {
    db_weight: RuntimeDbWeight,
    /// The last one is the account of the origin of the call being measured.
    ignored_keys: Vec<Vec<u8>>,
    ignored_prefixes: Vec<Vec<u8>>,
    audit: bool,
    /// The prefix and the name of every storage item of the runtime.
    names: Vec<(Vec<u8>, String)>,
}

impl WeightCheck {
    /// The weight that is tolerated is this many times the weight that is charged...
    const TOLERANCE_FACTOR: u64 = 2;
    /// ... plus this many writes...
    const TOLERANCE_WRITES: u64 = 5;
    /// ... and this many bytes of proof.
    const TOLERANCE_PROOF_SIZE: u64 = 1024;

    /// A check for the runtime with these pallets (`AllPalletsWithSystem`), database
    /// weights (`frame_system::Config::DbWeight`) and metadata (`Runtime::metadata()`).
    ///
    /// Getting the metadata reads the storage, so this is to be called from inside
    /// `FuzzExternalities::execute_with`.
    ///
    /// Like the benchmarks, it ignores the accesses to the keys that the pallets
    /// whitelist, and to the account of the origin.
    #[must_use]
    pub fn new<Pallets: WhitelistedStorageKeys>(
        db_weight: RuntimeDbWeight,
        metadata: &RuntimeMetadataPrefixed,
    ) -> Self {
        let mut ignored_keys: Vec<Vec<u8>> = Pallets::whitelisted_storage_keys()
            .into_iter()
            .map(|tracked| tracked.key)
            .collect();
        ignored_keys.push(TRANSACTION_LEVEL_KEY.to_vec());
        ignored_keys.push(EXTRINSIC_INDEX.to_vec());
        ignored_keys.push(INTRABLOCK_ENTROPY.to_vec());
        // The account of the origin.
        ignored_keys.push(Vec::new());

        let mut names = Vec::new();
        // Without names, the keys are printed as they are.
        if let RuntimeMetadata::V14(metadata) = &metadata.1 {
            for storage in metadata.pallets.iter().filter_map(|p| p.storage.as_ref()) {
                for entry in &storage.entries {
                    names.push((
                        storage_prefix(storage.prefix.as_bytes(), entry.name.as_bytes()).to_vec(),
                        format!("{}.{}", storage.prefix, entry.name),
                    ));
                }
            }
        }

        Self {
            db_weight,
            ignored_keys,
            ignored_prefixes: Vec::new(),
            audit: std::env::var_os("WEIGHT_AUDIT").is_some(),
            names,
        }
    }

    /// Ignore the accesses to this key of the top-level storage, which the benchmarks
    /// of the runtime whitelist on top of what its pallets do.
    #[must_use]
    pub fn ignore_key(mut self, key: Vec<u8>) -> Self {
        let origin = self.ignored_keys.len() - 1;
        self.ignored_keys.insert(origin, key);
        self
    }

    /// Ignore the accesses to this storage item.
    ///
    /// This is for what `BaseCallFilter` reads for each call, nested ones included.
    /// No call weight covers that, by design, and so the benchmarks dispatch without
    /// the filter.
    #[must_use]
    pub fn ignore_storage(mut self, pallet: &str, item: &str) -> Self {
        self.ignored_prefixes
            .push(storage_prefix(pallet.as_bytes(), item.as_bytes()).to_vec());
        self
    }

    /// Run `dispatch`, which dispatches a call from the origin whose account is stored
    /// at `origin_account` (`frame_system::Account::hashed_key_for`), and measure its
    /// storage accesses.
    ///
    /// This is to be called from inside `FuzzExternalities::execute_with`.
    pub fn metered<R>(
        &mut self,
        origin_account: Vec<u8>,
        dispatch: impl FnOnce() -> R,
    ) -> (R, StorageUsage) {
        *self.ignored_keys.last_mut().expect("never empty") = origin_account;
        let metering = Metering {
            ignored_keys: &self.ignored_keys,
            ignored_prefixes: &self.ignored_prefixes,
            trace: self.audit,
        };
        metered(metering, dispatch)
    }

    /// Check a call that [`Self::metered`] measured: `pre_weight` is its pre-dispatch
    /// weight, `result` what its dispatch returned, and `usage` what it accessed.
    ///
    /// `known` tells whether the call is known to be underweight, and so not worth
    /// reporting again.
    ///
    /// # Panics
    ///
    /// If the call is underweight, unless auditing.
    pub fn check<Call: GetCallMetadata + Debug>(
        &self,
        call: &Call,
        pre_weight: Weight,
        result: &DispatchResultWithPostInfo,
        usage: &StorageUsage,
        known: impl FnOnce() -> bool,
    ) {
        let actual_weight = match result {
            Ok(post_info) => post_info.actual_weight,
            Err(error) => error.post_info.actual_weight,
        };
        // A call is never charged more than its pre-dispatch weight.
        let charged = actual_weight.map_or(pre_weight, |actual| actual.min(pre_weight));
        let needed = Weight::from_parts(
            self.db_weight
                .reads_writes(usage.reads, usage.writes)
                .ref_time(),
            usage.read_bytes,
        );
        let tolerated = charged
            .saturating_mul(Self::TOLERANCE_FACTOR)
            .saturating_add(Weight::from_parts(
                self.db_weight.writes(Self::TOLERANCE_WRITES).ref_time(),
                Self::TOLERANCE_PROOF_SIZE,
            ));
        if needed.all_lte(tolerated) || known() {
            return;
        }

        let metadata = call.get_call_metadata();
        let message = format!(
            "underweight call {}.{}{}: charged ref time {} and proof size {}, but {} reads and {} writes cost ref time {}, and the values read take {} bytes of proof",
            metadata.pallet_name,
            metadata.function_name,
            if result.is_err() { " (failing)" } else { "" },
            charged.ref_time(),
            charged.proof_size(),
            usage.reads,
            usage.writes,
            needed.ref_time(),
            needed.proof_size(),
        );
        assert!(self.audit, "{message}\n{call:?}");
        println!("{message}");
        for access in &usage.trace {
            let (kind, key) = match access {
                Access::Read(key) => ("read", key),
                Access::Write(key) => ("write", key),
                Access::Undo(key) => ("undo", key),
            };
            let name = self
                .names
                .iter()
                .find(|(prefix, _)| key.starts_with(prefix))
                .map_or_else(|| format!("{key:02x?}"), |(_, name)| name.clone());
            println!("    {kind} {name}");
        }
    }
}
