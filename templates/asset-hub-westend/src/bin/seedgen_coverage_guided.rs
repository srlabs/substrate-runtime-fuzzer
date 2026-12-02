#![warn(clippy::pedantic)]
#![allow(clippy::too_many_lines)]

//! Hand-crafted seeds for the asset-hub-westend fuzzer, targeting code regions that
//! coverage of the fuzzing corpus showed as never executed (pallet-assets minting,
//! asset-conversion pools, NFTs/Uniques items, multisig, proxy, vesting, staking,
//! nomination pools, XCM transfers, referenda, recovery, revive ERC20 precompiles).
//!
//! Usage: `cargo run --bin seedgen_coverage_guided -- <out_dir>`

use asset_hub_westend_runtime::{Runtime, RuntimeCall};
use codec::{Compact, Encode};
use frame_support::{weights::Weight, BoundedVec};
use sp_runtime::{traits::BlakeTwo256, traits::Hash, MultiAddress};
use std::{env, fs, path::PathBuf};
use xcm::latest::prelude::*;

const UNITS: u128 = 1_000_000_000_000;
const CENTS: u128 = UNITS / 100;

type AccountId = sp_runtime::AccountId32;

fn account(idx: u8) -> AccountId {
    [idx; 32].into()
}

fn lookup(idx: u8) -> MultiAddress<AccountId, ()> {
    MultiAddress::Id(account(idx))
}

/// One extrinsic in the fuzzer's input format: `(advance_block, origin, call)`.
fn ext(advance_block: bool, origin: u8, call: RuntimeCall) -> Vec<u8> {
    (advance_block, origin, call).encode()
}

fn bvec<S: frame_support::traits::Get<u32>>(v: &[u8]) -> BoundedVec<u8, S> {
    v.to_vec().try_into().expect("fits")
}

fn remark(n: u8) -> RuntimeCall {
    RuntimeCall::System(frame_system::Call::remark_with_event { remark: vec![n; 4] })
}

fn advance_blocks(d: &mut Vec<u8>, n: u32) {
    for _ in 0..n {
        d.extend(ext(
            true,
            4,
            RuntimeCall::System(frame_system::Call::remark { remark: vec![] }),
        ));
    }
}

fn main() {
    let out_dir: PathBuf = env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("seedgen"), PathBuf::from);
    fs::create_dir_all(&out_dir).expect("create out dir");
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        ("assets_lifecycle", assets_lifecycle()),
        ("asset_conversion_pool", asset_conversion_pool()),
        ("nfts_lifecycle", nfts_lifecycle()),
        ("uniques_lifecycle", uniques_lifecycle()),
        ("multisig_flow", multisig_flow()),
        ("proxy_flow", proxy_flow()),
        ("vesting_flow", vesting_flow()),
        ("staking_and_pools", staking_and_pools()),
        ("xcm_transfers", xcm_transfers()),
        ("referenda_voting", referenda_voting()),
        ("recovery_flow", recovery_flow()),
        ("revive_erc20", revive_erc20()),
        ("revive_evm_contract", revive_evm_contract()),
        ("nfts_pre_signed", nfts_pre_signed()),
    ];
    let mut seeds = seeds;
    if let Some(pvm) = pvm_blob() {
        seeds.push(("revive_pvm_erc20", revive_pvm_erc20(&pvm)));
    } else {
        eprintln!("PolkaVM blob not found, skipping revive_pvm_erc20 (set PVM_BLOB)");
    }
    for (name, data) in &seeds {
        fs::write(out_dir.join(format!("{name}.seed")), data).expect("write seed");
    }
    println!("wrote {} seeds to {}", seeds.len(), out_dir.display());
}

// ─── pallet-assets (trust-backed, instance 50) ───────────────────────────────

type AssetsCall = pallet_assets::Call<Runtime, pallet_assets::Instance1>;

fn assets(c: AssetsCall) -> RuntimeCall {
    RuntimeCall::Assets(c)
}

fn create_and_mint(d: &mut Vec<u8>, id: u32, to: &[u8], amount: u128) {
    d.extend(ext(
        false,
        0,
        assets(AssetsCall::create {
            id: Compact(id),
            admin: lookup(0),
            min_balance: 1,
        }),
    ));
    for &who in to {
        d.extend(ext(
            false,
            0,
            assets(AssetsCall::mint {
                id: Compact(id),
                beneficiary: lookup(who),
                amount,
            }),
        ));
    }
}

fn assets_lifecycle() -> Vec<u8> {
    let id = || Compact(1u32);
    let mut d = Vec::new();
    create_and_mint(&mut d, 1, &[0, 1], 1_000_000);
    let calls: Vec<(u8, AssetsCall)> = vec![
        (
            0,
            AssetsCall::set_metadata {
                id: id(),
                name: b"Token".to_vec(),
                symbol: b"TOK".to_vec(),
                decimals: 12,
            },
        ),
        (
            0,
            AssetsCall::transfer {
                id: id(),
                target: lookup(2),
                amount: 1_000,
            },
        ),
        (
            1,
            AssetsCall::transfer_keep_alive {
                id: id(),
                target: lookup(2),
                amount: 500,
            },
        ),
        (
            0,
            AssetsCall::approve_transfer {
                id: id(),
                delegate: lookup(3),
                amount: 400,
            },
        ),
        (
            3,
            AssetsCall::transfer_approved {
                id: id(),
                owner: lookup(0),
                destination: lookup(4),
                amount: 100,
            },
        ),
        (
            0,
            AssetsCall::cancel_approval {
                id: id(),
                delegate: lookup(3),
            },
        ),
        (
            0,
            AssetsCall::freeze {
                id: id(),
                who: lookup(1),
            },
        ),
        (
            0,
            AssetsCall::thaw {
                id: id(),
                who: lookup(1),
            },
        ),
        (3, AssetsCall::touch { id: id() }),
        (
            0,
            AssetsCall::touch_other {
                id: id(),
                who: lookup(4),
            },
        ),
        (
            0,
            AssetsCall::block {
                id: id(),
                who: lookup(4),
            },
        ),
        (
            3,
            AssetsCall::refund {
                id: id(),
                allow_burn: true,
            },
        ),
        (
            0,
            AssetsCall::burn {
                id: id(),
                who: lookup(2),
                amount: 200,
            },
        ),
        (
            2,
            AssetsCall::transfer_all {
                id: id(),
                dest: lookup(1),
                keep_alive: false,
            },
        ),
        (
            0,
            AssetsCall::set_min_balance {
                id: id(),
                min_balance: 2,
            },
        ),
        (0, AssetsCall::freeze_asset { id: id() }),
        (0, AssetsCall::thaw_asset { id: id() }),
        (
            0,
            AssetsCall::set_team {
                id: id(),
                issuer: lookup(1),
                admin: lookup(1),
                freezer: lookup(1),
            },
        ),
        (
            0,
            AssetsCall::transfer_ownership {
                id: id(),
                owner: lookup(1),
            },
        ),
        (1, AssetsCall::clear_metadata { id: id() }),
        (1, AssetsCall::start_destroy { id: id() }),
        (1, AssetsCall::destroy_accounts { id: id() }),
        (1, AssetsCall::destroy_approvals { id: id() }),
        (1, AssetsCall::finish_destroy { id: id() }),
    ];
    for (i, (who, c)) in calls.into_iter().enumerate() {
        d.extend(ext(i == 10, who, assets(c)));
    }
    d
}

// ─── Asset conversion (native <-> asset 2) ───────────────────────────────────

fn native() -> Box<Location> {
    Box::new(Location::parent())
}

fn trust_backed(id: u128) -> Box<Location> {
    Box::new(Location::new(0, [PalletInstance(50), GeneralIndex(id)]))
}

fn asset_conversion_pool() -> Vec<u8> {
    use pallet_asset_conversion::Call as C;
    let ac = |c: C<Runtime>| RuntimeCall::AssetConversion(c);
    let mut d = Vec::new();
    create_and_mint(&mut d, 2, &[0, 1], 1_000_000 * UNITS);
    d.extend(ext(
        false,
        0,
        ac(C::create_pool {
            asset1: native(),
            asset2: trust_backed(2),
        }),
    ));
    d.extend(ext(
        false,
        0,
        ac(C::add_liquidity {
            asset1: native(),
            asset2: trust_backed(2),
            amount1_desired: 10_000 * UNITS,
            amount2_desired: 100_000 * UNITS,
            amount1_min: 1,
            amount2_min: 1,
            mint_to: account(0),
        }),
    ));
    d.extend(ext(
        true,
        1,
        ac(C::add_liquidity {
            asset1: native(),
            asset2: trust_backed(2),
            amount1_desired: 1_000 * UNITS,
            amount2_desired: 10_000 * UNITS,
            amount1_min: 1,
            amount2_min: 1,
            mint_to: account(1),
        }),
    ));
    d.extend(ext(
        false,
        2,
        ac(C::swap_exact_tokens_for_tokens {
            path: vec![native(), trust_backed(2)],
            amount_in: 10 * UNITS,
            amount_out_min: 1,
            send_to: account(2),
            keep_alive: true,
        }),
    ));
    d.extend(ext(
        false,
        1,
        ac(C::swap_tokens_for_exact_tokens {
            path: vec![trust_backed(2), native()],
            amount_out: 5 * UNITS,
            amount_in_max: 1_000 * UNITS,
            send_to: account(3),
            keep_alive: false,
        }),
    ));
    d.extend(ext(
        false,
        3,
        ac(C::touch {
            asset1: native(),
            asset2: trust_backed(2),
        }),
    ));
    d.extend(ext(
        true,
        0,
        ac(C::remove_liquidity {
            asset1: native(),
            asset2: trust_backed(2),
            lp_token_burn: 1_000 * UNITS,
            amount1_min_receive: 1,
            amount2_min_receive: 1,
            withdraw_to: account(0),
        }),
    ));
    d
}

// ─── NFTs ────────────────────────────────────────────────────────────────────

fn nfts_lifecycle() -> Vec<u8> {
    use pallet_nfts::{
        AttributeNamespace, Call, CollectionConfig, CollectionSettings, ItemSettings, MintSettings,
        MintType, MintWitness, PriceDirection, PriceWithDirection,
    };
    let nfts = |c: Call<Runtime>| RuntimeCall::Nfts(c);
    let default_config = CollectionConfig {
        settings: CollectionSettings::all_enabled(),
        max_supply: Some(100),
        mint_settings: MintSettings {
            mint_type: MintType::Issuer,
            price: None,
            start_block: None,
            end_block: None,
            default_item_settings: ItemSettings::all_enabled(),
        },
    };
    let holder_config = CollectionConfig {
        mint_settings: MintSettings {
            mint_type: MintType::HolderOf(0),
            price: Some(UNITS),
            ..default_config.mint_settings
        },
        ..default_config
    };
    let price = Some(PriceWithDirection {
        amount: UNITS,
        direction: PriceDirection::Send,
    });
    let calls: Vec<(bool, u8, Call<Runtime>)> = vec![
        (
            false,
            0,
            Call::create {
                admin: lookup(0),
                config: default_config,
            },
        ),
        (
            false,
            0,
            Call::mint {
                collection: 0,
                item: 0,
                mint_to: lookup(0),
                witness_data: None,
            },
        ),
        (
            false,
            0,
            Call::mint {
                collection: 0,
                item: 1,
                mint_to: lookup(1),
                witness_data: None,
            },
        ),
        (
            false,
            0,
            Call::set_collection_metadata {
                collection: 0,
                data: bvec(b"collection"),
            },
        ),
        (
            false,
            0,
            Call::set_metadata {
                collection: 0,
                item: 0,
                data: bvec(b"item zero"),
            },
        ),
        (
            false,
            0,
            Call::set_attribute {
                collection: 0,
                maybe_item: Some(0),
                namespace: AttributeNamespace::CollectionOwner,
                key: bvec(b"key"),
                value: bvec(b"value"),
            },
        ),
        (
            false,
            0,
            Call::set_attribute {
                collection: 0,
                maybe_item: Some(0),
                namespace: AttributeNamespace::ItemOwner,
                key: bvec(b"owner-key"),
                value: bvec(b"v"),
            },
        ),
        (
            false,
            0,
            Call::approve_item_attributes {
                collection: 0,
                item: 0,
                delegate: lookup(2),
            },
        ),
        (
            false,
            2,
            Call::set_attribute {
                collection: 0,
                maybe_item: Some(0),
                namespace: AttributeNamespace::Account(account(2)),
                key: bvec(b"delegated"),
                value: bvec(b"v"),
            },
        ),
        (
            true,
            0,
            Call::approve_transfer {
                collection: 0,
                item: 0,
                delegate: lookup(2),
                maybe_deadline: Some(1_000),
            },
        ),
        (
            false,
            2,
            Call::transfer {
                collection: 0,
                item: 0,
                dest: lookup(3),
            },
        ),
        (
            false,
            3,
            Call::set_price {
                collection: 0,
                item: 0,
                price: Some(10 * UNITS),
                whitelisted_buyer: None,
            },
        ),
        (
            false,
            4,
            Call::buy_item {
                collection: 0,
                item: 0,
                bid_price: 10 * UNITS,
            },
        ),
        (
            true,
            1,
            Call::create_swap {
                offered_collection: 0,
                offered_item: 1,
                desired_collection: 0,
                maybe_desired_item: Some(0),
                maybe_price: price.clone(),
                duration: 5,
            },
        ),
        (
            false,
            4,
            Call::claim_swap {
                send_collection: 0,
                send_item: 0,
                receive_collection: 0,
                receive_item: 1,
                witness_price: price,
            },
        ),
        (
            true,
            0,
            Call::create {
                admin: lookup(0),
                config: holder_config,
            },
        ),
        (
            false,
            4,
            Call::mint {
                collection: 1,
                item: 7,
                mint_to: lookup(4),
                witness_data: Some(MintWitness {
                    owned_item: Some(1),
                    mint_price: Some(UNITS),
                }),
            },
        ),
        (
            false,
            0,
            Call::lock_item_transfer {
                collection: 0,
                item: 0,
            },
        ),
        (
            false,
            0,
            Call::unlock_item_transfer {
                collection: 0,
                item: 0,
            },
        ),
        (
            false,
            1,
            Call::clear_attribute {
                collection: 0,
                maybe_item: Some(0),
                namespace: AttributeNamespace::ItemOwner,
                key: bvec(b"owner-key"),
            },
        ),
        (
            false,
            1,
            Call::burn {
                collection: 0,
                item: 0,
            },
        ),
    ];
    let mut d = Vec::new();
    for (adv, who, c) in calls {
        d.extend(ext(adv, who, nfts(c)));
    }
    d
}

// ─── Uniques ─────────────────────────────────────────────────────────────────

fn uniques_lifecycle() -> Vec<u8> {
    use pallet_uniques::{Call, DestroyWitness};
    let u = |c: Call<Runtime>| RuntimeCall::Uniques(c);
    let calls: Vec<(bool, u8, Call<Runtime>)> = vec![
        (
            false,
            0,
            Call::create {
                collection: 5,
                admin: lookup(0),
            },
        ),
        (
            false,
            0,
            Call::mint {
                collection: 5,
                item: 0,
                owner: lookup(0),
            },
        ),
        (
            false,
            0,
            Call::mint {
                collection: 5,
                item: 1,
                owner: lookup(1),
            },
        ),
        (
            false,
            0,
            Call::set_collection_metadata {
                collection: 5,
                data: bvec(b"coll"),
                is_frozen: false,
            },
        ),
        (
            false,
            0,
            Call::set_metadata {
                collection: 5,
                item: 0,
                data: bvec(b"item"),
                is_frozen: false,
            },
        ),
        (
            false,
            0,
            Call::set_attribute {
                collection: 5,
                maybe_item: Some(0),
                key: bvec(b"k"),
                value: bvec(b"v"),
            },
        ),
        (
            false,
            0,
            Call::approve_transfer {
                collection: 5,
                item: 0,
                delegate: lookup(2),
            },
        ),
        (
            true,
            2,
            Call::transfer {
                collection: 5,
                item: 0,
                dest: lookup(3),
            },
        ),
        (
            false,
            3,
            Call::set_price {
                collection: 5,
                item: 0,
                price: Some(5 * UNITS),
                whitelisted_buyer: None,
            },
        ),
        (
            false,
            4,
            Call::buy_item {
                collection: 5,
                item: 0,
                bid_price: 5 * UNITS,
            },
        ),
        (
            false,
            0,
            Call::freeze {
                collection: 5,
                item: 1,
            },
        ),
        (
            false,
            0,
            Call::thaw {
                collection: 5,
                item: 1,
            },
        ),
        (false, 0, Call::freeze_collection { collection: 5 }),
        (false, 0, Call::thaw_collection { collection: 5 }),
        (
            false,
            0,
            Call::clear_attribute {
                collection: 5,
                maybe_item: Some(0),
                key: bvec(b"k"),
            },
        ),
        (
            false,
            0,
            Call::redeposit {
                collection: 5,
                items: vec![0, 1],
            },
        ),
        (
            false,
            1,
            Call::set_accept_ownership {
                maybe_collection: Some(5),
            },
        ),
        (
            false,
            0,
            Call::transfer_ownership {
                collection: 5,
                new_owner: lookup(1),
            },
        ),
        (
            true,
            1,
            Call::burn {
                collection: 5,
                item: 1,
                check_owner: None,
            },
        ),
        (
            false,
            1,
            Call::clear_metadata {
                collection: 5,
                item: 0,
            },
        ),
        (
            false,
            0,
            Call::burn {
                collection: 5,
                item: 0,
                check_owner: Some(lookup(4)),
            },
        ),
        (
            false,
            1,
            Call::destroy {
                collection: 5,
                witness: DestroyWitness {
                    items: 0,
                    item_metadatas: 0,
                    attributes: 0,
                },
            },
        ),
    ];
    let mut d = Vec::new();
    for (adv, who, c) in calls {
        d.extend(ext(adv, who, u(c)));
    }
    d
}

// ─── Multisig ────────────────────────────────────────────────────────────────
//
// The harness dispatches calls directly, so the extrinsic index of every
// timepoint is 0 and its height is the current block.

fn multisig_flow() -> Vec<u8> {
    use pallet_multisig::{Call, Timepoint};
    let ms = |c: Call<Runtime>| RuntimeCall::Multisig(c);
    let inner = RuntimeCall::Balances(pallet_balances::Call::transfer_keep_alive {
        dest: lookup(4),
        value: UNITS,
    });
    let hash: [u8; 32] = BlakeTwo256::hash(&inner.encode()).into();
    let w = Weight::from_parts(10_000_000_000, 1_000_000);
    let others = |me: u8| -> Vec<AccountId> {
        let mut v: Vec<AccountId> = (0..3u8).filter(|&i| i != me).map(account).collect();
        v.sort();
        v
    };
    let tp = |height: u32| Some(Timepoint { height, index: 0 });
    let mut d = Vec::new();
    // Fund the 2-of-3 multisig account so the inner transfer can succeed.
    let mut all: Vec<AccountId> = (0..3u8).map(account).collect();
    all.sort();
    let multi = pallet_multisig::Pallet::<Runtime>::multi_account_id(&all, 2);
    d.extend(ext(
        false,
        3,
        RuntimeCall::Balances(pallet_balances::Call::transfer_keep_alive {
            dest: MultiAddress::Id(multi),
            value: 100 * UNITS,
        }),
    ));
    // Block 1: account 0 opens with approve_as_multi; block 2: account 1 executes.
    d.extend(ext(
        false,
        0,
        ms(Call::approve_as_multi {
            threshold: 2,
            other_signatories: others(0),
            maybe_timepoint: None,
            call_hash: hash,
            max_weight: w,
        }),
    ));
    d.extend(ext(
        true,
        1,
        ms(Call::as_multi {
            threshold: 2,
            other_signatories: others(1),
            maybe_timepoint: tp(1),
            call: Box::new(inner.clone()),
            max_weight: w,
        }),
    ));
    // Second operation: open with as_multi, poke, then cancel.
    d.extend(ext(
        false,
        2,
        ms(Call::as_multi {
            threshold: 2,
            other_signatories: others(2),
            maybe_timepoint: None,
            call: Box::new(inner),
            max_weight: w,
        }),
    ));
    d.extend(ext(
        false,
        2,
        ms(Call::poke_deposit {
            threshold: 2,
            other_signatories: others(2),
            call_hash: hash,
        }),
    ));
    d.extend(ext(
        false,
        2,
        ms(Call::cancel_as_multi {
            threshold: 2,
            other_signatories: others(2),
            timepoint: Timepoint {
                height: 2,
                index: 0,
            },
            call_hash: hash,
        }),
    ));
    d.extend(ext(
        false,
        0,
        ms(Call::as_multi_threshold_1 {
            other_signatories: others(0),
            call: Box::new(remark(1)),
        }),
    ));
    d
}

// ─── Proxy ───────────────────────────────────────────────────────────────────

fn proxy_flow() -> Vec<u8> {
    use asset_hub_westend_runtime::ProxyType;
    use pallet_proxy::Call;
    let px = |c: Call<Runtime>| RuntimeCall::Proxy(c);
    let inner = RuntimeCall::Balances(pallet_balances::Call::transfer_keep_alive {
        dest: lookup(3),
        value: UNITS,
    });
    let hash = BlakeTwo256::hash(&inner.encode());
    let calls: Vec<(bool, u8, Call<Runtime>)> = vec![
        (
            false,
            0,
            Call::add_proxy {
                delegate: lookup(1),
                proxy_type: ProxyType::Any,
                delay: 0,
            },
        ),
        (
            false,
            1,
            Call::proxy {
                real: lookup(0),
                force_proxy_type: None,
                call: Box::new(inner.clone()),
            },
        ),
        (
            false,
            0,
            Call::add_proxy {
                delegate: lookup(2),
                proxy_type: ProxyType::NonTransfer,
                delay: 1,
            },
        ),
        (
            false,
            2,
            Call::announce {
                real: lookup(0),
                call_hash: hash,
            },
        ),
        (
            true,
            3,
            Call::proxy_announced {
                delegate: lookup(2),
                real: lookup(0),
                force_proxy_type: None,
                call: Box::new(inner),
            },
        ),
        (
            false,
            2,
            Call::remove_announcement {
                real: lookup(0),
                call_hash: hash,
            },
        ),
        (false, 0, Call::poke_deposit {}),
        (
            false,
            0,
            Call::remove_proxy {
                delegate: lookup(2),
                proxy_type: ProxyType::NonTransfer,
                delay: 1,
            },
        ),
        (
            false,
            3,
            Call::create_pure {
                proxy_type: ProxyType::Any,
                delay: 0,
                index: 0,
            },
        ),
        (false, 0, Call::remove_proxies {}),
    ];
    let mut d = Vec::new();
    for (adv, who, c) in calls {
        d.extend(ext(adv, who, px(c)));
    }
    // Kill the pure proxy from the pure account itself, via proxy.
    let pure = pallet_proxy::Pallet::<Runtime>::pure_account(
        &account(3),
        &ProxyType::Any,
        0,
        Some((2, 0)),
    );
    d.extend(ext(
        true,
        3,
        px(Call::proxy {
            real: MultiAddress::Id(pure),
            force_proxy_type: None,
            call: Box::new(px(Call::kill_pure {
                spawner: lookup(3),
                proxy_type: ProxyType::Any,
                index: 0,
                height: 2,
                ext_index: 0,
            })),
        }),
    ));
    d
}

// ─── Vesting ─────────────────────────────────────────────────────────────────

fn vesting_flow() -> Vec<u8> {
    use pallet_vesting::{Call, VestingInfo};
    let v = |c: Call<Runtime>| RuntimeCall::Vesting(c);
    let mut d = Vec::new();
    for (i, start) in [0u32, 3].into_iter().enumerate() {
        d.extend(ext(
            false,
            0,
            v(Call::vested_transfer {
                target: lookup(1),
                schedule: VestingInfo::new(1_000 * CENTS * (i as u128 + 1), 10 * CENTS, start),
            }),
        ));
    }
    d.extend(ext(true, 1, v(Call::vest {})));
    d.extend(ext(
        true,
        2,
        v(Call::vest_other {
            target: lookup(1),
        }),
    ));
    d.extend(ext(
        false,
        1,
        v(Call::merge_schedules {
            schedule1_index: 0,
            schedule2_index: 1,
        }),
    ));
    d.extend(ext(
        false,
        1,
        RuntimeCall::Balances(pallet_balances::Call::transfer_all {
            dest: lookup(2),
            keep_alive: true,
        }),
    ));
    d
}

// ─── Staking-async and nomination pools ──────────────────────────────────────

fn staking_and_pools() -> Vec<u8> {
    use pallet_nomination_pools::{BondExtra, Call as P, ClaimPermission};
    use pallet_staking_async::{Call as S, RewardDestination, ValidatorPrefs};
    let s = |c: S<Runtime>| RuntimeCall::Staking(c);
    let p = |c: P<Runtime>| RuntimeCall::NominationPools(c);
    let mut d = Vec::new();
    d.extend(ext(
        false,
        0,
        s(S::bond {
            value: 10_000 * UNITS,
            payee: RewardDestination::Staked,
        }),
    ));
    d.extend(ext(
        false,
        0,
        s(S::validate {
            prefs: ValidatorPrefs::default(),
        }),
    ));
    d.extend(ext(
        false,
        1,
        s(S::bond {
            value: 5_000 * UNITS,
            payee: RewardDestination::Account(account(1)),
        }),
    ));
    d.extend(ext(
        false,
        1,
        s(S::nominate {
            targets: vec![lookup(0)],
        }),
    ));
    d.extend(ext(
        false,
        1,
        s(S::bond_extra {
            max_additional: 100 * UNITS,
        }),
    ));
    d.extend(ext(
        false,
        1,
        s(S::set_payee {
            payee: RewardDestination::Stash,
        }),
    ));
    d.extend(ext(
        true,
        1,
        s(S::unbond {
            value: 50 * UNITS,
        }),
    ));
    d.extend(ext(
        false,
        1,
        s(S::rebond {
            value: 10 * UNITS,
        }),
    ));
    d.extend(ext(false, 1, s(S::chill {})));
    // Nomination pool: account 2 creates, 3 joins, nominate validator 0.
    d.extend(ext(
        false,
        2,
        p(P::create {
            amount: 1_000 * UNITS,
            root: lookup(2),
            nominator: lookup(2),
            bouncer: lookup(2),
        }),
    ));
    d.extend(ext(
        false,
        3,
        p(P::join {
            amount: 500 * UNITS,
            pool_id: 1,
        }),
    ));
    d.extend(ext(
        false,
        2,
        p(P::nominate {
            pool_id: 1,
            validators: vec![account(0)],
        }),
    ));
    d.extend(ext(
        false,
        2,
        p(P::set_metadata {
            pool_id: 1,
            metadata: b"pool".to_vec(),
        }),
    ));
    d.extend(ext(
        false,
        2,
        p(P::set_commission {
            pool_id: 1,
            new_commission: Some((sp_runtime::Perbill::from_percent(5), account(2))),
        }),
    ));
    d.extend(ext(
        false,
        3,
        p(P::bond_extra {
            extra: BondExtra::FreeBalance(10 * UNITS),
        }),
    ));
    d.extend(ext(
        false,
        3,
        p(P::set_claim_permission {
            permission: ClaimPermission::PermissionlessAll,
        }),
    ));
    d.extend(ext(true, 3, p(P::claim_payout {})));
    d.extend(ext(
        false,
        3,
        p(P::unbond {
            member_account: lookup(3),
            unbonding_points: 100 * UNITS,
        }),
    ));
    d.extend(ext(
        false,
        2,
        p(P::pool_withdraw_unbonded {
            pool_id: 1,
            num_slashing_spans: 0,
        }),
    ));
    d.extend(ext(
        false,
        2,
        p(P::claim_commission { pool_id: 1 }),
    ));
    d.extend(ext(false, 2, p(P::chill { pool_id: 1 })));
    d.extend(ext(
        false,
        4,
        s(S::chill_other {
            stash: account(0),
        }),
    ));
    d
}

// ─── XCM ─────────────────────────────────────────────────────────────────────

fn xcm_transfers() -> Vec<u8> {
    use pallet_xcm::Call;
    let x = |c: Call<Runtime>| RuntimeCall::PolkadotXcm(c);
    let beneficiary = |idx: u8| -> Box<xcm::VersionedLocation> {
        Box::new(
            Location::new(
                0,
                [AccountId32 {
                    network: None,
                    id: [idx; 32],
                }],
            )
            .into(),
        )
    };
    let native_assets = |amount: u128| -> Box<xcm::VersionedAssets> {
        Box::new(Assets::from(vec![(Location::parent(), amount).into()]).into())
    };
    let relay: Box<xcm::VersionedLocation> = Box::new(Location::parent().into());
    let sibling = |id: u32| -> Box<xcm::VersionedLocation> {
        Box::new(Location::new(1, [Parachain(id)]).into())
    };
    let mut d = Vec::new();
    d.extend(ext(
        false,
        0,
        x(Call::limited_teleport_assets {
            dest: relay.clone(),
            beneficiary: beneficiary(1),
            assets: native_assets(10 * UNITS),
            fee_asset_item: 0,
            weight_limit: WeightLimit::Unlimited,
        }),
    ));
    d.extend(ext(
        false,
        0,
        x(Call::transfer_assets {
            dest: sibling(1001),
            beneficiary: beneficiary(2),
            assets: native_assets(10 * UNITS),
            fee_asset_item: 0,
            weight_limit: WeightLimit::Unlimited,
        }),
    ));
    d.extend(ext(
        false,
        1,
        x(Call::limited_reserve_transfer_assets {
            dest: sibling(1004),
            beneficiary: beneficiary(3),
            assets: native_assets(5 * UNITS),
            fee_asset_item: 0,
            weight_limit: WeightLimit::Unlimited,
        }),
    ));
    // Local execute: withdraw, pay for execution, deposit to account 3.
    let program: Xcm<RuntimeCall> = Xcm(vec![
        WithdrawAsset((Location::parent(), 10 * UNITS).into()),
        BuyExecution {
            fees: (Location::parent(), UNITS).into(),
            weight_limit: Unlimited,
        },
        DepositAsset {
            assets: AllCounted(1).into(),
            beneficiary: Location::new(
                0,
                [AccountId32 {
                    network: None,
                    id: [3; 32],
                }],
            ),
        },
    ]);
    d.extend(ext(
        true,
        2,
        x(Call::execute {
            message: Box::new(xcm::VersionedXcm::from(program)),
            max_weight: Weight::from_parts(10_000_000_000, 1_000_000),
        }),
    ));
    // Trap assets (no deposit), then claim them back.
    let trap: Xcm<RuntimeCall> = Xcm(vec![WithdrawAsset(
        (Location::parent(), 2 * UNITS).into(),
    )]);
    d.extend(ext(
        false,
        2,
        x(Call::execute {
            message: Box::new(xcm::VersionedXcm::from(trap)),
            max_weight: Weight::from_parts(10_000_000_000, 1_000_000),
        }),
    ));
    d.extend(ext(
        false,
        2,
        x(Call::claim_assets {
            assets: native_assets(2 * UNITS),
            beneficiary: beneficiary(2),
        }),
    ));
    // Send a message to the relay chain from a signed origin.
    let msg: Xcm<()> = Xcm(vec![ClearOrigin]);
    d.extend(ext(
        false,
        3,
        x(Call::send {
            dest: relay,
            message: Box::new(xcm::VersionedXcm::from(msg)),
        }),
    ));
    d.extend(ext(
        false,
        0,
        x(Call::add_authorized_alias {
            aliaser: sibling(1001),
            expires: None,
        }),
    ));
    d.extend(ext(
        false,
        0,
        x(Call::remove_authorized_alias {
            aliaser: sibling(1001),
        }),
    ));
    d
}

// ─── Referenda + conviction voting ───────────────────────────────────────────

fn referenda_voting() -> Vec<u8> {
    use pallet_conviction_voting::{AccountVote, Call as CV, Conviction, Vote};
    use pallet_referenda::Call as R;
    let r = |c: R<Runtime>| RuntimeCall::Referenda(c);
    let cv = |c: CV<Runtime>| RuntimeCall::ConvictionVoting(c);
    let origin: asset_hub_westend_runtime::OriginCaller =
        frame_system::RawOrigin::<AccountId>::Root.into();
    let proposal = frame_support::traits::Bounded::Inline(bvec(&remark(9).encode()));
    let mut d = Vec::new();
    d.extend(ext(
        false,
        0,
        r(R::submit {
            proposal_origin: Box::new(origin),
            proposal,
            enactment_moment: frame_support::traits::schedule::DispatchTime::After(1),
        }),
    ));
    d.extend(ext(false, 1, r(R::place_decision_deposit { index: 0 })));
    d.extend(ext(
        false,
        0,
        r(R::set_metadata {
            index: 0,
            maybe_hash: None,
        }),
    ));
    let standard = |aye, balance| AccountVote::Standard {
        vote: Vote {
            aye,
            conviction: Conviction::Locked1x,
        },
        balance,
    };
    d.extend(ext(
        false,
        2,
        cv(CV::vote {
            poll_index: 0,
            vote: standard(true, 1_000 * UNITS),
        }),
    ));
    d.extend(ext(
        false,
        3,
        cv(CV::vote {
            poll_index: 0,
            vote: AccountVote::Split {
                aye: 10 * UNITS,
                nay: 5 * UNITS,
            },
        }),
    ));
    d.extend(ext(
        false,
        4,
        cv(CV::delegate {
            class: 0,
            to: lookup(2),
            conviction: Conviction::Locked2x,
            balance: 100 * UNITS,
        }),
    ));
    advance_blocks(&mut d, 3);
    d.extend(ext(false, 4, cv(CV::undelegate { class: 0 })));
    d.extend(ext(
        false,
        3,
        cv(CV::remove_vote {
            class: Some(0),
            index: 0,
        }),
    ));
    d.extend(ext(
        false,
        3,
        cv(CV::unlock {
            class: 0,
            target: lookup(3),
        }),
    ));
    d.extend(ext(false, 1, r(R::refund_decision_deposit { index: 0 })));
    d
}

// ─── Recovery (friend groups) ────────────────────────────────────────────────

fn recovery_flow() -> Vec<u8> {
    use pallet_recovery::{Call, FriendGroup};
    let rc = |c: Call<Runtime>| RuntimeCall::Recovery(c);
    let mut friends = vec![account(1), account(2), account(3)];
    friends.sort();
    let group = FriendGroup {
        friends: friends.try_into().expect("fits"),
        friends_needed: 2,
        inheritor: account(4),
        inheritance_delay: 1,
        inheritance_priority: 0,
        cancel_delay: 1,
    };
    let mut d = Vec::new();
    d.extend(ext(
        false,
        0,
        rc(Call::set_friend_groups {
            friend_groups: vec![group],
        }),
    ));
    for (i, who) in [1u8, 2, 3].into_iter().enumerate() {
        let c = if i == 0 {
            Call::initiate_attempt {
                lost: lookup(0),
                friend_group_index: 0,
            }
        } else {
            Call::approve_attempt {
                lost: lookup(0),
                friend_group_index: 0,
            }
        };
        d.extend(ext(false, who, rc(c)));
    }
    advance_blocks(&mut d, 2);
    d.extend(ext(
        true,
        1,
        rc(Call::finish_attempt {
            lost: lookup(0),
            friend_group_index: 0,
        }),
    ));
    d.extend(ext(
        false,
        4,
        rc(Call::control_inherited_account {
            recovered: lookup(0),
            call: Box::new(RuntimeCall::Balances(
                pallet_balances::Call::transfer_keep_alive {
                    dest: lookup(4),
                    value: UNITS,
                },
            )),
        }),
    ));
    d.extend(ext(false, 0, rc(Call::revoke_inheritor {})));
    d
}

// ─── Revive: ERC20 precompile over trust-backed assets ──────────────────────

fn evm_address(idx: u8) -> sp_core::H160 {
    use pallet_revive::AddressMapper;
    pallet_revive::AccountId32Mapper::<Runtime>::to_address(&account(idx))
}

fn alloy_address(idx: u8) -> pallet_revive::precompiles::alloy::primitives::Address {
    pallet_revive::precompiles::alloy::primitives::Address::from(evm_address(idx).0)
}

/// ERC20 precompile for `asset_id` of an `InlineIdConfig<prefix>` assets instance.
fn erc20_address(prefix: u16, asset_id: u32) -> sp_core::H160 {
    let mut a = [0u8; 20];
    a[..4].copy_from_slice(&asset_id.to_be_bytes());
    a[16..18].copy_from_slice(&prefix.to_be_bytes());
    sp_core::H160(a)
}

fn revive_call(dest: sp_core::H160, data: Vec<u8>) -> RuntimeCall {
    RuntimeCall::Revive(pallet_revive::Call::call {
        dest,
        value: 0,
        weight_limit: Weight::from_parts(20_000_000_000, 1_000_000),
        storage_deposit_limit: 100 * UNITS,
        data,
    })
}

fn revive_erc20() -> Vec<u8> {
    use ethereum_standards::IERC20;
    use pallet_revive::precompiles::alloy::{primitives::U256, sol_types::SolCall};
    let token = erc20_address(0x0120, 1);
    let mut d = Vec::new();
    for who in 0..3u8 {
        d.extend(ext(
            false,
            who,
            RuntimeCall::Revive(pallet_revive::Call::map_account {}),
        ));
    }
    create_and_mint(&mut d, 1, &[0], 1_000_000);
    d.extend(ext(
        false,
        0,
        assets(AssetsCall::set_metadata {
            id: Compact(1),
            name: b"Token".to_vec(),
            symbol: b"TOK".to_vec(),
            decimals: 12,
        }),
    ));
    let erc20: Vec<(u8, Vec<u8>)> = vec![
        (0, IERC20::totalSupplyCall {}.abi_encode()),
        (
            0,
            IERC20::balanceOfCall {
                account: alloy_address(0),
            }
            .abi_encode(),
        ),
        (0, IERC20::nameCall {}.abi_encode()),
        (0, IERC20::symbolCall {}.abi_encode()),
        (0, IERC20::decimalsCall {}.abi_encode()),
        (
            0,
            IERC20::transferCall {
                to: alloy_address(1),
                value: U256::from(1_000u64),
            }
            .abi_encode(),
        ),
        (
            0,
            IERC20::approveCall {
                spender: alloy_address(2),
                value: U256::from(500u64),
            }
            .abi_encode(),
        ),
        (
            0,
            IERC20::allowanceCall {
                owner: alloy_address(0),
                spender: alloy_address(2),
            }
            .abi_encode(),
        ),
        (
            2,
            IERC20::transferFromCall {
                from: alloy_address(0),
                to: alloy_address(1),
                value: U256::from(200u64),
            }
            .abi_encode(),
        ),
        (
            1,
            IERC20::transferCall {
                to: alloy_address(2),
                value: U256::from(1_200u64),
            }
            .abi_encode(),
        ),
    ];
    for (i, (who, data)) in erc20.into_iter().enumerate() {
        d.extend(ext(i == 0, who, revive_call(token, data)));
    }
    d
}

// ─── Revive: hand-assembled EVM contract ─────────────────────────────────────
//
// Init code: SSTORE(5, 1), then return the runtime. Runtime (any calldata):
// SSTORE/SLOAD slot 0, LOG1, CALL caller with 1 wei, STATICCALL the asset-1 ERC20
// precompile (totalSupply), RETURNDATACOPY, CREATE and CREATE2 of an empty child,
// BALANCE/EXTCODESIZE/EXTCODEHASH/SELFBALANCE, TSTORE/TLOAD, MCOPY; calldata[0]
// == 0xff selfdestructs to the caller, 0xfe reverts, otherwise returns 32 bytes.
// Assembled by a small script; the ERC20 address for asset 1 is baked in.
const EVM_INIT_CODE: &str = "600160055560b1601160003960b16000f360003560005560005460005260aa60206000a160006000600060006001335af1506318160ddd60e01b60405260206060600460407300000001000000000000000000000000012000005afa503d600060603e6460006000f36080526005609b6000f05060426005609b6000f550333150303b50303f504750600760015d60015c50602060006101005e60003560f81c60ff146100a85760003560f81c60fe146100ab5760206000f35b33ff5b60046000fd";

fn hex_decode(h: &str) -> Vec<u8> {
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).expect("hex"))
        .collect()
}

fn revive_weight() -> Weight {
    Weight::from_parts(100_000_000_000, 3_000_000)
}

fn calldata(first: u8) -> Vec<u8> {
    let mut v = vec![0x11u8; 32];
    v[0] = first;
    v
}

fn revive_evm_contract() -> Vec<u8> {
    use pallet_revive::Call;
    let code = hex_decode(EVM_INIT_CODE);
    let salt = [1u8; 32];
    let addr = pallet_revive::create2(&evm_address(0), &code, &[], &salt);
    let call = |data: Vec<u8>, value: u128| {
        RuntimeCall::Revive(Call::call {
            dest: addr,
            value,
            weight_limit: revive_weight(),
            storage_deposit_limit: 100 * UNITS,
            data,
        })
    };
    let mut d = Vec::new();
    for who in 0..2u8 {
        d.extend(ext(false, who, RuntimeCall::Revive(Call::map_account {})));
    }
    create_and_mint(&mut d, 1, &[0], 1_000_000);
    d.extend(ext(
        false,
        0,
        RuntimeCall::Revive(Call::instantiate_with_code {
            value: UNITS,
            weight_limit: revive_weight(),
            storage_deposit_limit: 100 * UNITS,
            code,
            data: vec![],
            salt: Some(salt),
        }),
    ));
    d.extend(ext(true, 1, call(calldata(0x01), 0)));
    d.extend(ext(false, 1, call(calldata(0x02), UNITS)));
    d.extend(ext(false, 1, call(calldata(0xfe), 0)));
    d.extend(ext(false, 0, call(calldata(0xff), 0)));
    d.extend(ext(true, 1, call(calldata(0x03), 0)));
    d
}

// ─── Revive: PolkaVM ERC20 (blob from the polkadot-sdk zombienet tests) ─────

fn pvm_blob() -> Option<Vec<u8>> {
    let path = env::var("PVM_BLOB").map_or_else(
        |_| {
            PathBuf::from(env::var("HOME").unwrap_or_default()).join(
                ".cargo/git/checkouts/polkadot-sdk-dee0edd6eefa0594/ab6dc25/polkadot/\
                 zombienet-sdk-tests/tests/parachains/contract.polkavm",
            )
        },
        PathBuf::from,
    );
    fs::read(path).ok()
}

fn abi_word_address(idx: u8) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[12..].copy_from_slice(&evm_address(idx).0);
    w
}

fn revive_pvm_erc20(blob: &[u8]) -> Vec<u8> {
    use pallet_revive::Call;
    let salt = [2u8; 32];
    let addr = pallet_revive::create2(&evm_address(0), blob, &[], &salt);
    let salt2 = [3u8; 32];
    let addr2 = pallet_revive::create2(&evm_address(1), blob, &[], &salt2);
    let call = |dest, data: Vec<u8>| {
        RuntimeCall::Revive(Call::call {
            dest,
            value: 0,
            weight_limit: revive_weight(),
            storage_deposit_limit: 100 * UNITS,
            data,
        })
    };
    let mint = |n: u64| {
        let mut v = vec![0xa0, 0x71, 0x2d, 0x68];
        let mut w = [0u8; 32];
        w[24..].copy_from_slice(&n.to_be_bytes());
        v.extend_from_slice(&w);
        v
    };
    let transfer = |to: u8, n: u64| {
        let mut v = vec![0xa9, 0x05, 0x9c, 0xbb];
        v.extend_from_slice(&abi_word_address(to));
        let mut w = [0u8; 32];
        w[24..].copy_from_slice(&n.to_be_bytes());
        v.extend_from_slice(&w);
        v
    };
    let mut d = Vec::new();
    for who in 0..3u8 {
        d.extend(ext(false, who, RuntimeCall::Revive(Call::map_account {})));
    }
    d.extend(ext(
        false,
        0,
        RuntimeCall::Revive(Call::instantiate_with_code {
            value: 0,
            weight_limit: revive_weight(),
            storage_deposit_limit: 1_000 * UNITS,
            code: blob.to_vec(),
            data: vec![],
            salt: Some(salt),
        }),
    ));
    d.extend(ext(true, 0, call(addr, mint(100))));
    d.extend(ext(false, 0, call(addr, transfer(1, 50))));
    d.extend(ext(false, 1, call(addr, transfer(2, 20))));
    d.extend(ext(false, 2, call(addr, transfer(0, 500))));
    // Second instance from the stored code hash.
    let code_hash = sp_core::H256(pallet_revive::keccak_256(blob));
    d.extend(ext(
        true,
        1,
        RuntimeCall::Revive(Call::instantiate {
            value: 0,
            weight_limit: revive_weight(),
            storage_deposit_limit: 1_000 * UNITS,
            code_hash,
            data: vec![],
            salt: Some(salt2),
        }),
    ));
    d.extend(ext(false, 1, call(addr2, mint(7))));
    d.extend(ext(false, 2, RuntimeCall::Revive(Call::remove_code { code_hash })));
    d
}

// ─── NFTs: pre-signed mint and attributes ────────────────────────────────────
//
// The fuzzer accounts are `[i; 32]` with no known private key, so the collection
// admin (= issuer) is //Alice, whose key we have. Account 1 submits the
// pre-signed mint and then the pre-signed attributes as the item owner.

fn nfts_pre_signed() -> Vec<u8> {
    use pallet_nfts::{
        AttributeNamespace, Call, CollectionConfig, CollectionSettings, ItemSettings, MintSettings,
        MintType, PreSignedAttributes, PreSignedMint,
    };
    use sp_core::Pair;
    let alice = sp_core::sr25519::Pair::from_string("//Alice", None).expect("dev key");
    let alice_id: AccountId = alice.public().into();
    let sign = |data: &[u8]| sp_runtime::MultiSignature::Sr25519(alice.sign(data));
    let nfts = |c: Call<Runtime>| RuntimeCall::Nfts(c);
    let config = CollectionConfig {
        settings: CollectionSettings::all_enabled(),
        max_supply: None,
        mint_settings: MintSettings {
            mint_type: MintType::Issuer,
            price: None,
            start_block: None,
            end_block: None,
            default_item_settings: ItemSettings::all_enabled(),
        },
    };
    let mint = PreSignedMint {
        collection: 0u32,
        item: 0u32,
        attributes: vec![(b"a".to_vec(), b"1".to_vec()), (b"b".to_vec(), b"2".to_vec())],
        metadata: b"pre-signed".to_vec(),
        only_account: Some(account(1)),
        deadline: 100_000u32,
        mint_price: Some(UNITS),
    };
    let mint_sig = sign(&mint.encode());
    let attrs = PreSignedAttributes {
        collection: 0u32,
        item: 0u32,
        attributes: vec![(b"c".to_vec(), b"3".to_vec())],
        namespace: AttributeNamespace::CollectionOwner,
        deadline: 100_000u32,
    };
    let attrs_sig = sign(&attrs.encode());
    let mut d = Vec::new();
    d.extend(ext(
        false,
        0,
        nfts(Call::create {
            admin: MultiAddress::Id(alice_id.clone()),
            config,
        }),
    ));
    d.extend(ext(
        false,
        1,
        nfts(Call::mint_pre_signed {
            mint_data: Box::new(mint),
            signature: mint_sig,
            signer: alice_id.clone(),
        }),
    ));
    d.extend(ext(
        true,
        1,
        nfts(Call::set_attributes_pre_signed {
            data: attrs,
            signature: attrs_sig,
            signer: alice_id,
        }),
    ));
    d.extend(ext(
        false,
        1,
        nfts(Call::transfer {
            collection: 0,
            item: 0,
            dest: lookup(2),
        }),
    ));
    d.extend(ext(
        false,
        2,
        nfts(Call::burn {
            collection: 0,
            item: 0,
        }),
    ));
    d
}
