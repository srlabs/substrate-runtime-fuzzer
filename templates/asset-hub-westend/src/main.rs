#![warn(clippy::pedantic)]
use asset_hub_westend_runtime::{
    AllPalletsWithSystem, Balances, Executive, ParachainSystem, Runtime, RuntimeCall,
    RuntimeOrigin, Timestamp,
};
use codec::{DecodeLimit, Encode};
use cumulus_primitives_core::relay_chain::Header;
use frame_support::{
    dispatch::GetDispatchInfo,
    pallet_prelude::Weight,
    traits::{IntegrityTest, TryState, TryStateSelect},
    weights::constants::WEIGHT_REF_TIME_PER_SECOND,
};
use frame_system::Account;
use pallet_balances::{Freezes, Holds, InactiveIssuance, TotalIssuance};
use parachains_common::{AccountId, Balance};
use sp_consensus_aura::{Slot, AURA_ENGINE_ID};
use sp_runtime::{
    testing::H256,
    traits::{Dispatchable, Header as _},
    Digest, DigestItem, Storage,
};
use sp_state_machine::BasicExternalities;
use std::{
    iter,
    time::{Duration, Instant},
};

/// Asset Hub Westend slot duration (`testnet_parachains_constants::westend::consensus`).
const SLOT_DURATION: u64 = 24_000;
/// Asset Hub Westend para id.
const PARA_ID: u32 = 1000;

fn main() {
    let accounts: Vec<AccountId> = (0..5).map(|i| [i; 32].into()).collect();
    let genesis = generate_genesis(&accounts);

    ziggy::fuzz!(|data: &[u8]| {
        process_input(&accounts, &genesis, data);
    });
}

fn generate_genesis(accounts: &[AccountId]) -> Storage {
    use asset_hub_westend_runtime::{
        BalancesConfig, CollatorSelectionConfig, Dap, ExistentialDeposit, ParachainInfoConfig,
        PolkadotXcmConfig, RuntimeGenesisConfig, SessionConfig, SessionKeys,
    };
    use sp_authority_discovery::AuthorityId as AuthorityDiscoveryId;
    use sp_consensus_aura::sr25519::AuthorityId as AuraId;
    use sp_runtime::{app_crypto::ByteArray, BuildStorage};

    let initial_authorities: Vec<(AccountId, AuraId, AuthorityDiscoveryId)> = vec![(
        [0; 32].into(),
        AuraId::from_slice(&[0; 32]).unwrap(),
        AuthorityDiscoveryId::from_slice(&[0; 32]).unwrap(),
    )];

    let ed = ExistentialDeposit::get();
    let mut balances: Vec<(AccountId, Balance)> =
        accounts.iter().cloned().map(|k| (k, 1 << 60)).collect();
    // Mirrors the runtime's genesis preset: the DAP buffer pays signed-phase rewards with
    // `Preservation::Preserve`, and the staging account must exist to receive deposits.
    balances.push((
        Dap::buffer_account(),
        ed + asset_hub_westend_runtime::staking::RewardBase::get() * 1_000,
    ));
    balances.push((Dap::staging_account(), ed));

    RuntimeGenesisConfig {
        balances: BalancesConfig {
            balances,
            dev_accounts: None,
        },
        parachain_info: ParachainInfoConfig {
            parachain_id: PARA_ID.into(),
            ..Default::default()
        },
        session: SessionConfig {
            keys: initial_authorities
                .iter()
                .map(|x| {
                    (
                        x.0.clone(),
                        x.0.clone(),
                        SessionKeys {
                            aura: x.1.clone(),
                            authority_discovery: x.2.clone(),
                        },
                    )
                })
                .collect::<Vec<_>>(),
            non_authority_keys: vec![],
        },
        collator_selection: CollatorSelectionConfig {
            invulnerables: initial_authorities.iter().map(|x| x.0.clone()).collect(),
            candidacy_bond: ed * 16,
            desired_candidates: 1,
        },
        polkadot_xcm: PolkadotXcmConfig {
            safe_xcm_version: Some(5),
            ..Default::default()
        },
        ..Default::default()
    }
    .build_storage()
    .unwrap()
}

#[allow(dead_code)]
fn recursively_find_call(call: RuntimeCall, matches_on: fn(&RuntimeCall) -> bool) -> bool {
    if let RuntimeCall::Utility(
        pallet_utility::Call::batch { calls }
        | pallet_utility::Call::force_batch { calls }
        | pallet_utility::Call::batch_all { calls },
    ) = call
    {
        for call in calls {
            if recursively_find_call(call, matches_on) {
                return true;
            }
        }
    } else if let RuntimeCall::Utility(pallet_utility::Call::if_else { main, fallback }) = call {
        return recursively_find_call(*main, matches_on)
            || recursively_find_call(*fallback, matches_on);
    } else if let RuntimeCall::Multisig(pallet_multisig::Call::as_multi_threshold_1 {
        call, ..
    })
    | RuntimeCall::Utility(
        pallet_utility::Call::as_derivative { call, .. }
        | pallet_utility::Call::dispatch_as { call, .. }
        | pallet_utility::Call::with_weight { call, .. }
        | pallet_utility::Call::dispatch_as_fallible { call, .. },
    )
    | RuntimeCall::Sudo(
        pallet_sudo::Call::sudo { call }
        | pallet_sudo::Call::sudo_as { call, .. }
        | pallet_sudo::Call::sudo_unchecked_weight { call, .. },
    )
    | RuntimeCall::Revive(
        pallet_revive::Call::dispatch_as_fallback_account { call, .. }
        | pallet_revive::Call::eth_substrate_call { call, .. },
    )
    | RuntimeCall::Recovery(pallet_recovery::Call::control_inherited_account {
        call,
        ..
    })
    | RuntimeCall::Whitelist(
        pallet_whitelist::Call::dispatch_whitelisted_call_with_preimage { call, .. },
    )
    | RuntimeCall::Proxy(
        pallet_proxy::Call::proxy { call, .. } | pallet_proxy::Call::proxy_announced { call, .. },
    ) = call
    {
        return recursively_find_call(*call, matches_on);
    } else if matches_on(&call) {
        return true;
    }
    false
}

/// Calls the fuzzer must not execute. Each entry needs a justification
/// (see CRASHES.md for the analysis behind each one).
fn call_filter(_call: &RuntimeCall) -> bool {
    false
}

fn process_input(accounts: &[AccountId], genesis: &Storage, data: &[u8]) {
    // We build the list of extrinsics we will execute
    let mut extrinsic_data = data;
    // Vec<(advance_block, origin, extrinsic)>
    let extrinsics: Vec<(bool, u8, RuntimeCall)> =
        iter::from_fn(|| DecodeLimit::decode_with_depth_limit(64, &mut extrinsic_data).ok())
            .filter(|(_, _, x): &(_, _, RuntimeCall)| {
                !recursively_find_call(x.clone(), call_filter)
            })
            .collect();
    if extrinsics.is_empty() {
        return;
    }

    let mut block: u32 = 1;
    let mut weight: Weight = Weight::zero();
    let mut elapsed: Duration = Duration::ZERO;

    BasicExternalities::execute_with_storage(&mut genesis.clone(), || {
        let initial_active_issuance = active_issuance();
        // Native balance sitting in the XCM asset trap (see `trapped_native_delta`).
        let mut trapped_native: i128 = 0;

        initialize_block(block, None);

        for (advance_block, origin, extrinsic) in extrinsics {
            if advance_block {
                let prev_header = finalize_block(elapsed);
                trapped_native += trapped_native_delta();

                block += 1;
                weight = Weight::zero();
                elapsed = Duration::ZERO;

                initialize_block(block, Some(&prev_header));
            }

            let pre_weight = extrinsic.get_dispatch_info().call_weight;
            let cumulative_weight = weight.saturating_add(pre_weight);
            if cumulative_weight.ref_time() >= 2 * WEIGHT_REF_TIME_PER_SECOND {
                #[cfg(not(feature = "fuzzing"))]
                println!("Extrinsic would exhaust block weight, skipping");
                continue;
            }
            weight = cumulative_weight;

            let origin = accounts[origin as usize % accounts.len()].clone();

            #[cfg(not(feature = "fuzzing"))]
            println!("\n    origin:     {origin:?}");
            #[cfg(not(feature = "fuzzing"))]
            println!("    call:       {extrinsic:?}");

            let now = Instant::now();
            let res = extrinsic.dispatch(RuntimeOrigin::signed(origin));
            elapsed += now.elapsed();

            #[cfg(not(feature = "fuzzing"))]
            println!("    result:     {res:?}");

            let actual_weight = res.unwrap_or_else(|e| e.post_info).actual_weight;
            let post_weight = actual_weight.unwrap_or_default();
            assert!(
                pre_weight.ref_time().saturating_mul(2) >= post_weight.ref_time(),
                "Pre-dispatch weight ref time ({}) is smaller than post-dispatch weight ref time ({})",
                pre_weight.ref_time(),
                post_weight.ref_time()
            );
            assert!(
                pre_weight.proof_size().saturating_mul(2) >= post_weight.proof_size(),
                "Pre-dispatch weight proof size ({}) is smaller than post-dispatch weight proof size ({})",
                pre_weight.proof_size(),
                post_weight.proof_size()
            );
        }

        finalize_block(elapsed);
        trapped_native += trapped_native_delta();

        check_invariants(block, initial_active_issuance, trapped_native);
    });
}

fn initialize_block(block: u32, prev_header: Option<&Header>) {
    #[cfg(not(feature = "fuzzing"))]
    println!("\ninitializing block {block}");

    let pre_digest = Digest {
        logs: vec![DigestItem::PreRuntime(
            AURA_ENGINE_ID,
            Slot::from(u64::from(block)).encode(),
        )],
    };
    let parent_header = &Header::new(
        block,
        H256::default(),
        H256::default(),
        prev_header.map(Header::hash).unwrap_or_default(),
        pre_digest,
    );
    Executive::initialize_block(parent_header);

    #[cfg(not(feature = "fuzzing"))]
    println!("  setting timestamp");
    Timestamp::set(RuntimeOrigin::none(), u64::from(block) * SLOT_DURATION).unwrap();

    #[cfg(not(feature = "fuzzing"))]
    println!("  setting parachain validation data");
    let parachain_validation_data = {
        use cumulus_pallet_parachain_system::parachain_inherent::BasicParachainInherentData;
        use cumulus_primitives_core::relay_chain::HeadData;
        use cumulus_test_relay_sproof_builder::RelayStateSproofBuilder;

        let parent_head = HeadData(prev_header.unwrap_or(parent_header).encode());
        let mut sproof_builder = RelayStateSproofBuilder {
            para_id: PARA_ID.into(),
            // Para slots are 24s, relay slots are 6s.
            current_slot: cumulus_primitives_core::relay_chain::Slot::from(4 * u64::from(block)),
            included_para_head: Some(parent_head.clone()),
            ..Default::default()
        };
        // Sibling system parachains Asset Hub Westend may target via XCMP.
        //   1001 Collectives / 1002 BridgeHub / 1004 People / 1005 Coretime
        for para_id in [1001u32, 1002, 1004, 1005] {
            let ch = sproof_builder
                .upsert_outbound_channel(cumulus_primitives_core::ParaId::from(para_id));
            ch.max_capacity = 1024;
            ch.max_total_size = 1 << 20;
            ch.max_message_size = 102_400;
        }

        let relay_parent_offset = 1;
        let (relay_parent_storage_root, relay_chain_state, relay_parent_descendants) =
            sproof_builder.into_state_root_proof_and_descendants(relay_parent_offset);
        BasicParachainInherentData {
            validation_data: polkadot_primitives::PersistedValidationData {
                parent_head,
                relay_parent_number: block,
                relay_parent_storage_root,
                max_pov_size: 1000,
            },
            relay_chain_state,
            collator_peer_id: None,
            relay_parent_descendants,
        }
    };
    let inbound_message_data = {
        use cumulus_pallet_parachain_system::parachain_inherent::{
            AbridgedInboundMessagesCollection, InboundMessagesData,
        };
        InboundMessagesData::new(
            AbridgedInboundMessagesCollection::default(),
            AbridgedInboundMessagesCollection::default(),
        )
    };
    ParachainSystem::set_validation_data(
        RuntimeOrigin::none(),
        parachain_validation_data,
        inbound_message_data,
    )
    .unwrap();
}

fn finalize_block(elapsed: Duration) -> Header {
    #[cfg(not(feature = "fuzzing"))]
    println!("\n  time spent: {elapsed:?}");
    assert!(elapsed.as_secs() <= 2, "block execution took too much time");

    #[cfg(not(feature = "fuzzing"))]
    println!("\n  finalizing block");
    Executive::finalize_block()
}

/// Total issuance minus inactive issuance. pallet-revive mints one existential deposit into every
/// new contract and immediately deactivates it (`deposit_payment.rs`, `init_contract`), so total
/// issuance legitimately grows on contract creation while active issuance does not.
fn active_issuance() -> Balance {
    TotalIssuance::<Runtime>::get().saturating_sub(InactiveIssuance::<Runtime>::get())
}

/// Net native amount trapped by XCM in the block just finalized (trapped minus claimed).
/// `pallet_xcm::drop_assets` forgets the holding imbalance instead of burning it, so trapped funds
/// stay in total issuance without belonging to any account until they are claimed back.
/// `AssetTraps` only stores hashes, so the amounts are recovered from the block's events, which
/// survive until the next `initialize_block`.
fn trapped_native_delta() -> i128 {
    use asset_hub_westend_runtime::RuntimeEvent;
    use xcm::latest::{Assets, Fungibility, Location};
    let native = |assets: &xcm::VersionedAssets| -> i128 {
        let assets: Assets = assets
            .clone()
            .try_into()
            .expect("trapped assets convert to latest");
        assets
            .inner()
            .iter()
            .filter(|a| a.id.0 == Location::parent())
            .map(|a| match a.fun {
                Fungibility::Fungible(x) => i128::try_from(x).unwrap(),
                Fungibility::NonFungible(_) => 0,
            })
            .sum()
    };
    frame_system::Pallet::<Runtime>::read_events_no_consensus()
        .map(|r| match &r.event {
            RuntimeEvent::PolkadotXcm(pallet_xcm::Event::AssetsTrapped { assets, .. }) => {
                native(assets)
            }
            RuntimeEvent::PolkadotXcm(pallet_xcm::Event::AssetsClaimed { assets, .. }) => {
                -native(assets)
            }
            _ => 0,
        })
        .sum()
}

fn check_invariants(block: u32, initial_active_issuance: Balance, trapped_native: i128) {
    let mut counted_free: Balance = 0;
    let mut counted_reserved: Balance = 0;
    for (account, info) in Account::<Runtime>::iter() {
        let consumers = info.consumers;
        let providers = info.providers;
        assert!(!(consumers > 0 && providers == 0), "Invalid c/p state");
        counted_free += info.data.free;
        counted_reserved += info.data.reserved;
        let max_lock: Balance = Balances::locks(&account)
            .iter()
            .map(|l| l.amount)
            .max()
            .unwrap_or_default();
        let max_freeze: Balance = Freezes::<Runtime>::get(&account)
            .iter()
            .map(|f| f.amount)
            .max()
            .unwrap_or_default();
        assert_eq!(
            info.data.frozen,
            max_lock.max(max_freeze),
            "Frozen balance should be the max of the max lock and max freeze"
        );
        let sum_holds: Balance = Holds::<Runtime>::get(&account)
            .iter()
            .map(|l| l.amount)
            .sum();
        assert!(
            sum_holds <= info.data.reserved,
            "Sum of all holds ({sum_holds}) should be less than or equal to reserved balance {}",
            info.data.reserved
        );
    }
    let total_issuance = TotalIssuance::<Runtime>::get();
    // Trapped XCM assets are still part of total issuance (see `trapped_native_delta`).
    let trapped_native =
        Balance::try_from(trapped_native).expect("more native claimed than trapped");
    let counted_issuance = counted_free + counted_reserved + trapped_native;
    // Balance can leave the chain via XCM, so we cannot require equality here.
    assert!(
        total_issuance <= counted_issuance,
        "Total issuance ({total_issuance}) exceeds counted issuance ({counted_issuance})"
    );
    let active_issuance = active_issuance();
    assert!(
        active_issuance <= initial_active_issuance,
        "Active issuance ({active_issuance}) grew from initial ({initial_active_issuance})"
    );
    // We run all developer-defined integrity tests
    AllPalletsWithSystem::integrity_test();
    AllPalletsWithSystem::try_state(block, TryStateSelect::All).unwrap();
}
