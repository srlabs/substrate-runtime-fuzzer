#![warn(clippy::pedantic)]
use codec::{DecodeLimit, Encode};
use coretime_kusama_runtime::{
    AllPalletsWithSystem, Balances, Broker, Executive, ParachainSystem, Runtime, RuntimeCall,
    RuntimeOrigin, Timestamp,
};
use cumulus_primitives_core::relay_chain::Header;
use frame_support::{
    dispatch::GetDispatchInfo,
    pallet_prelude::Weight,
    traits::{IntegrityTest, TryState, TryStateSelect},
    weights::constants::WEIGHT_REF_TIME_PER_SECOND,
};
use frame_system::Account;
use fuzzing_common::FuzzExternalities;
use pallet_balances::{Freezes, Holds, TotalIssuance};
use pallet_broker::{ConfigRecord, ConfigRecordOf, CoreIndex, CoreMask, Timeslice};
use parachains_common::{AccountId, Balance, SLOT_DURATION};
use sp_consensus_aura::{Slot, AURA_ENGINE_ID};
use sp_runtime::{
    testing::H256,
    traits::{AccountIdConversion, Dispatchable, Header as _},
    Digest, DigestItem, Perbill, Storage,
};
use sp_state_machine::BasicExternalities;
use std::{
    collections::HashMap,
    iter,
    time::{Duration, Instant},
};
use system_parachains_constants::kusama::currency::UNITS;

fn main() {
    let accounts: Vec<AccountId> = (0..5).map(|i| [i; 32].into()).collect();
    let mut ext = FuzzExternalities::new(&generate_genesis(&accounts));

    // What does not depend on the input is done once, here, instead of for every input.
    let initial_total_issuance = ext.execute_with(TotalIssuance::<Runtime>::get);
    ext.execute_with(AllPalletsWithSystem::integrity_test);

    ziggy::fuzz!(|data: &[u8]| {
        process_input(&accounts, &mut ext, initial_total_issuance, data);
    });
}

fn generate_genesis(accounts: &[AccountId]) -> Storage {
    use coretime_kusama_runtime::BuildStorage;
    use coretime_kusama_runtime::{
        AuraConfig, AuraExtConfig, BalancesConfig, BrokerConfig, CollatorSelectionConfig,
        ParachainInfoConfig, ParachainSystemConfig, PolkadotXcmConfig, RuntimeGenesisConfig,
        SessionConfig, SessionKeys, SystemConfig, TransactionPaymentConfig,
    };
    use sp_application_crypto::ByteArray;
    use sp_consensus_aura::sr25519::AuthorityId as AuraId;

    let initial_authorities: Vec<(AccountId, AuraId)> =
        vec![([0; 32].into(), AuraId::from_slice(&[0; 32]).unwrap())];

    let mut storage = RuntimeGenesisConfig {
        system: SystemConfig::default(),
        balances: BalancesConfig {
            // Configure endowed accounts with initial balance of 1 << 60.
            balances: accounts.iter().cloned().map(|k| (k, 1 << 60)).collect(),
            dev_accounts: None,
        },
        aura: AuraConfig::default(),
        broker: BrokerConfig::default(),
        session: SessionConfig {
            keys: initial_authorities
                .iter()
                .map(|x| (x.0.clone(), x.0.clone(), SessionKeys { aura: x.1.clone() }))
                .collect::<Vec<_>>(),
            non_authority_keys: vec![],
        },
        collator_selection: CollatorSelectionConfig {
            invulnerables: initial_authorities.iter().map(|x| x.0.clone()).collect(),
            candidacy_bond: 1 << 57,
            desired_candidates: 1,
        },
        aura_ext: AuraExtConfig::default(),
        parachain_info: ParachainInfoConfig::default(),
        parachain_system: ParachainSystemConfig::default(),
        polkadot_xcm: PolkadotXcmConfig::default(),
        transaction_payment: TransactionPaymentConfig::default(),
    }
    .build_storage()
    .unwrap();

    BasicExternalities::execute_with_storage(&mut storage, || {
        initialize_block(1, None);
        Broker::configure(RuntimeOrigin::root(), new_config()).unwrap();
        Broker::start_sales(RuntimeOrigin::root(), 10 * UNITS, 1).unwrap();

        initialize_block(2, Some(&finalize_block(Duration::ZERO)));
    });

    storage
}

fn new_config() -> ConfigRecordOf<Runtime> {
    ConfigRecord {
        advance_notice: 1,
        interlude_length: 1,
        leadin_length: 2,
        ideal_bulk_proportion: Perbill::from_percent(100),
        limit_cores_offered: None,
        region_length: 3,
        renewal_bump: Perbill::from_percent(3),
        contribution_timeout: 1,
    }
}

fn recursively_find_call(call: RuntimeCall, matches_on: fn(RuntimeCall) -> bool) -> bool {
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
    | RuntimeCall::Utility(pallet_utility::Call::as_derivative { call, .. })
    | RuntimeCall::Proxy(pallet_proxy::Call::proxy { call, .. }) = call
    {
        return recursively_find_call(*call, matches_on);
    } else if matches_on(call) {
        return true;
    }
    false
}

fn process_input(
    accounts: &[AccountId],
    ext: &mut FuzzExternalities,
    initial_total_issuance: Balance,
    data: &[u8],
) {
    // We build the list of extrinsics we will execute
    let mut extrinsic_data = data;
    // Vec<(advance_block, origin, extrinsic)>
    let extrinsics: Vec<(bool, u8, RuntimeCall)> =
        iter::from_fn(|| DecodeLimit::decode_with_depth_limit(64, &mut extrinsic_data).ok())
            .filter(|(_, _, x): &(_, _, RuntimeCall)| {
                !recursively_find_call(x.clone(), |call| {
                    matches!(&call, RuntimeCall::System(_))
                        || matches!(
                            &call,
                            RuntimeCall::PolkadotXcm(pallet_xcm::Call::execute { .. })
                        )
                })
            })
            .collect();
    if extrinsics.is_empty() {
        return;
    }

    let mut block: u32 = 2;
    let mut weight: Weight = Weight::zero();
    let mut elapsed: Duration = Duration::ZERO;

    ext.execute_with(|| {
        for (advance_block, origin, extrinsic) in extrinsics {
            if advance_block {
                let prev_header = finalize_block(elapsed);

                // We update our state variables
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

            let origin = accounts[usize::from(origin) % accounts.len()].clone();

            #[cfg(not(feature = "fuzzing"))]
            println!("\n    origin:     {origin:?}");
            #[cfg(not(feature = "fuzzing"))]
            println!("    call:       {extrinsic:?}");

            let now = Instant::now(); // We get the current time for timing purposes.
            let res = extrinsic.dispatch(RuntimeOrigin::signed(origin));
            elapsed += now.elapsed();

            #[cfg(not(feature = "fuzzing"))]
            println!("    result:     {res:?}");

            let actual_weight = res.unwrap_or_else(|e| e.post_info).actual_weight;
            let post_weight = actual_weight.unwrap_or_default();
            assert!(pre_weight.ref_time().saturating_mul(2) >= post_weight.ref_time(), "Pre-dispatch weight ref time ({}) is smaller than post-dispatch weight ref time ({})", pre_weight.ref_time(), post_weight.ref_time());
            assert!(pre_weight.proof_size().saturating_mul(2) >= post_weight.proof_size(), "Pre-dispatch weight proof size ({}) is smaller than post-dispatch weight proof size ({})", pre_weight.proof_size(), post_weight.proof_size());
        }

        finalize_block(elapsed);

        check_invariants(block, initial_total_issuance);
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
    let parent_header = Header::new(
        block,
        H256::default(),
        H256::default(),
        prev_header.map(Header::hash).unwrap_or_default(),
        pre_digest,
    );

    Executive::initialize_block(&parent_header);
    Timestamp::set(RuntimeOrigin::none(), u64::from(block) * SLOT_DURATION).unwrap();

    #[cfg(not(feature = "fuzzing"))]
    println!("  setting parachain validation data");
    let parachain_validation_data = {
        use cumulus_primitives_core::{relay_chain::HeadData, PersistedValidationData};
        // use cumulus_primitives_parachain_inherent::BasicParachainInherentData;
        use cumulus_pallet_parachain_system::parachain_inherent::BasicParachainInherentData;
        use cumulus_test_relay_sproof_builder::RelayStateSproofBuilder;

        let parent_head = HeadData(prev_header.unwrap_or(&parent_header).encode());
        let mut sproof_builder = RelayStateSproofBuilder {
            para_id: 100.into(),
            current_slot: Slot::from(2 * u64::from(block)),
            included_para_head: Some(parent_head.clone()),
            ..Default::default()
        };
        // Sibling system parachains Coretime-Kusama may target via XCMP.
        //   1000  AssetHub   /  1001  Collectives
        //   1002  BridgeHub  /  1004  People
        let outbound_parachains: &[u32] = &[1000, 1001, 1002, 1004];
        for &para_id in outbound_parachains {
            let ch = sproof_builder
                .upsert_outbound_channel(cumulus_primitives_core::ParaId::from(para_id));
            ch.max_capacity = 1024;
            ch.max_total_size = 1 << 20; // 1 MiB
            ch.max_message_size = 102_400; // 100 KiB, relay-chain default
        }

        let relay_parent_offset = 1;
        let (relay_parent_storage_root, relay_chain_state, relay_parent_descendants) =
            sproof_builder.into_state_root_proof_and_descendants(relay_parent_offset);
        BasicParachainInherentData {
            validation_data: PersistedValidationData {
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

    // We have to send 1 DOT to the coretime burn address because of a defensive assertion that cannot be
    // reached in a real-world environment.
    let coretime_burn_account: AccountId =
        frame_support::PalletId(*b"py/ctbrn").into_account_truncating();
    let coretime_burn_address = coretime_burn_account.into();
    // The transfer may result an error if there are insufficient funds in the account,
    // but in that case, we just don't transfer to coretime burn address
    let _ = Balances::transfer_keep_alive(
        RuntimeOrigin::signed([0; 32].into()),
        coretime_burn_address,
        UNITS,
    );
}

fn finalize_block(elapsed: Duration) -> Header {
    #[cfg(not(feature = "fuzzing"))]
    println!("\n  time spent: {elapsed:?}");
    assert!(elapsed.as_secs() <= 2, "block execution took too much time");

    #[cfg(not(feature = "fuzzing"))]
    println!("finalizing block");
    Executive::finalize_block()
}

fn check_invariants(block: u32, initial_total_issuance: Balance) {
    let mut counted_free = 0;
    let mut counted_reserved = 0;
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
        let max_freeze = Freezes::<Runtime>::get(&account)
            .iter()
            .map(|freeze| freeze.amount)
            .max()
            .unwrap_or(0);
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
    let counted_issuance = counted_free + counted_reserved;
    assert!(
        total_issuance >= counted_issuance,
        "Inconsistent total issuance: {total_issuance} but counted {counted_issuance}"
    );
    assert!(
        total_issuance <= initial_total_issuance,
        "Total issuance {total_issuance} greater than initial issuance {initial_total_issuance}"
    );
    // Broker invariants
    let status =
        pallet_broker::Status::<Runtime>::get().expect("Broker pallet should always have a status");
    let sale_info = pallet_broker::SaleInfo::<Runtime>::get()
        .expect("Broker pallet should always have a sale info");
    assert!(
        sale_info.first_core <= status.core_count,
        "Sale info first_core too large"
    );
    assert!(
        sale_info.cores_sold <= sale_info.cores_offered,
        "Sale info cores mismatch"
    );
    let regions: Vec<pallet_broker::RegionId> = pallet_broker::Regions::<Runtime>::iter()
        .map(|n| n.0)
        .collect();
    let mut masks: std::collections::HashMap<(Timeslice, CoreIndex), CoreMask> = HashMap::default();
    for region in regions {
        let region_record = pallet_broker::Regions::<Runtime>::get(region)
            .expect("Region id should have a region record");
        for region_timeslice in region.begin..region_record.end {
            let mut existing_mask = *masks
                .get(&(region_timeslice, region.core))
                .unwrap_or(&CoreMask::void());
            assert_eq!(existing_mask ^ region.mask, existing_mask | region.mask);
            existing_mask |= region.mask;
            masks.insert((region_timeslice, region.core), existing_mask);
        }
    }
    AllPalletsWithSystem::try_state(block, TryStateSelect::All).unwrap();
}
