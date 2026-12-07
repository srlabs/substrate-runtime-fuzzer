#![warn(clippy::pedantic)]
#![allow(clippy::too_many_lines)]

//! Hand-crafted seeds targeting code regions the fuzzer had not reached,
//! identified by inspecting `cargo ziggy cover -t text` output.
//!
//! Usage: `cargo run --bin seedgen_coverage_guided -- <out_dir>`

use codec::Encode;
use frame_support::weights::Weight;
use kitchensink_runtime::RuntimeCall;
use node_primitives::AccountIndex;
use sp_runtime::MultiAddress;
use sp_runtime::{
    testing::H256,
    traits::{BlakeTwo256, Hash},
};
use std::{env, fs, path::PathBuf};

const MILLICENTS: u128 = 1_000_000_000;
const CENTS: u128 = 1_000 * MILLICENTS;
const DOLLARS: u128 = 100 * CENTS;

type AccountId = sp_runtime::AccountId32;

fn account(idx: u8) -> AccountId {
    [idx; 32].into()
}

fn lookup(idx: u8) -> MultiAddress<AccountId, AccountIndex> {
    MultiAddress::Id(account(idx))
}

/// One extrinsic in the fuzzer's input format: `(advance_block, origin, call)`.
fn ext(advance_block: bool, origin: u8, call: RuntimeCall) -> Vec<u8> {
    (advance_block, origin, call).encode()
}

fn main() {
    let out_dir: PathBuf = env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("seedgen"), PathBuf::from);
    fs::create_dir_all(&out_dir).expect("create out dir");
    let seeds = build_seeds();
    for (name, data) in &seeds {
        fs::write(out_dir.join(format!("{name}.seed")), data).expect("write seed");
    }
    println!("wrote {} seeds to {}", seeds.len(), out_dir.display());
}

fn build_seeds() -> Vec<(String, Vec<u8>)> {
    vec![
        ("nfts_lifecycle".into(), nfts_lifecycle()),
        ("uniques_lifecycle".into(), uniques_lifecycle()),
        (
            "identity_council_registrar".into(),
            identity_council_registrar(),
        ),
        ("democracy_fast_track".into(), democracy_fast_track()),
        ("nis_bids_intake".into(), nis_bids_intake()),
        ("tips_flow".into(), tips_flow()),
        ("root_via_democracy".into(), root_via_democracy()),
        ("society_council_founded".into(), society_council_founded()),
        ("revive_precompiles".into(), revive_precompiles()),
        (
            "alliance_fellowship_salary".into(),
            alliance_fellowship_salary(),
        ),
        (
            "treasury_multi_asset_bounties".into(),
            treasury_multi_asset_bounties(),
        ),
        ("psm_lifecycle".into(), psm_lifecycle()),
        ("scheduler_via_root".into(), scheduler_via_root()),
        ("vesting_schedules".into(), vesting_schedules()),
        ("ranked_polls_referenda".into(), ranked_polls_referenda()),
        ("broker_regions".into(), broker_regions()),
        (
            "whitelist_deferred_tx_pause".into(),
            whitelist_deferred_tx_pause(),
        ),
    ]
}

// ─── shared helpers ──────────────────────────────────────────────────────────

fn hash_of<E: Encode>(x: &E) -> H256 {
    BlakeTwo256::hash_of(x)
}

/// Large enough for any proposal dispatched here, small enough to stay well
/// under the harness' 2s-per-block weight cap.
fn weight_bound() -> Weight {
    Weight::from_parts(100_000_000_000, 10_000_000)
}

/// Council and Technical Committee both start with members accounts 0, 1, 2
/// (from the Elections / `TechnicalCommittee` genesis). A motion proposed by 0
/// with `threshold` and approved by members 0..threshold is closed
/// immediately, dispatching `call` with a `Members(threshold, 3)` origin.
#[derive(Clone, Copy)]
enum Collective {
    Council,
    Technical,
}

fn motion(d: &mut Vec<u8>, which: Collective, index: u32, threshold: u32, call: RuntimeCall) {
    let len = u32::try_from(call.encoded_size()).expect("fits");
    // stable2611: motions are keyed by hash_of(&(proposal, threshold)).
    let hash = hash_of(&(&call, threshold));
    let mk = |c: CollectiveCall| -> RuntimeCall {
        match which {
            Collective::Council => RuntimeCall::Council(c.council()),
            Collective::Technical => RuntimeCall::TechnicalCommittee(c.technical()),
        }
    };
    d.extend(ext(
        false,
        0,
        mk(CollectiveCall::Propose {
            threshold,
            call: Box::new(call),
            len,
        }),
    ));
    // The proposer does not get an implicit aye, so all `threshold` members vote.
    for voter in 0..threshold {
        d.extend(ext(
            false,
            u8::try_from(voter).expect("fits"),
            mk(CollectiveCall::Vote { hash, index }),
        ));
    }
    if threshold > 1 {
        d.extend(ext(
            false,
            1,
            mk(CollectiveCall::Close { hash, index, len }),
        ));
    }
}

/// Instance-agnostic description of the collective calls we use.
enum CollectiveCall {
    Propose {
        threshold: u32,
        call: Box<RuntimeCall>,
        len: u32,
    },
    Vote {
        hash: H256,
        index: u32,
    },
    Close {
        hash: H256,
        index: u32,
        len: u32,
    },
}

macro_rules! collective_call {
    ($name:ident, $inst:ty) => {
        fn $name(self) -> pallet_collective::Call<kitchensink_runtime::Runtime, $inst> {
            use pallet_collective::Call as C;
            match self {
                CollectiveCall::Propose {
                    threshold,
                    call,
                    len,
                } => C::propose {
                    threshold,
                    proposal: call,
                    length_bound: len,
                },
                CollectiveCall::Vote { hash, index } => C::vote {
                    proposal: hash,
                    index,
                    approve: true,
                },
                CollectiveCall::Close { hash, index, len } => C::close {
                    proposal_hash: hash,
                    index,
                    proposal_weight_bound: weight_bound(),
                    length_bound: len,
                },
            }
        }
    };
}

impl CollectiveCall {
    collective_call!(council, pallet_collective::Instance1);
    collective_call!(technical, pallet_collective::Instance2);
}

fn remark(n: u8) -> RuntimeCall {
    RuntimeCall::System(frame_system::Call::remark_with_event { remark: vec![n; 4] })
}

/// Advance `n` blocks with cheap no-op extrinsics.
fn advance_blocks(d: &mut Vec<u8>, n: u32) {
    for _ in 0..n {
        d.extend(ext(
            true,
            4,
            RuntimeCall::System(frame_system::Call::remark { remark: vec![] }),
        ));
    }
}

// ─── NFTs ────────────────────────────────────────────────────────────────────
//
// Coverage showed collections being created but never minted into: `do_mint`
// and everything downstream (attributes, metadata, approvals, buy/sell, swaps,
// burn) were at 0 hits. This seed walks a full item lifecycle on collection 0
// and a `HolderOf(0)` collection 1.

fn nfts(call: pallet_nfts::Call<kitchensink_runtime::Runtime>) -> RuntimeCall {
    RuntimeCall::Nfts(call)
}

fn bvec<const N: u32>(
    v: &[u8],
) -> frame_support::BoundedVec<u8, frame_support::traits::ConstU32<N>> {
    v.to_vec().try_into().expect("fits")
}

fn nfts_lifecycle() -> Vec<u8> {
    use pallet_nfts::{
        AttributeNamespace, Call, CollectionConfig, CollectionSettings, ItemSettings, MintSettings,
        MintType, MintWitness, PriceDirection, PriceWithDirection,
    };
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
            price: Some(DOLLARS),
            ..default_config.mint_settings
        },
        ..default_config
    };
    let mut d = Vec::new();
    // Collection 0, admin = account 0; items 0 and 1.
    d.extend(ext(
        false,
        0,
        nfts(Call::create {
            admin: lookup(0),
            config: default_config,
        }),
    ));
    d.extend(ext(
        false,
        0,
        nfts(Call::mint {
            collection: 0,
            item: 0,
            mint_to: lookup(0),
            witness_data: None,
        }),
    ));
    d.extend(ext(
        false,
        0,
        nfts(Call::mint {
            collection: 0,
            item: 1,
            mint_to: lookup(1),
            witness_data: None,
        }),
    ));
    d.extend(ext(
        false,
        0,
        nfts(Call::set_collection_metadata {
            collection: 0,
            data: bvec(b"collection"),
        }),
    ));
    d.extend(ext(
        false,
        0,
        nfts(Call::set_metadata {
            collection: 0,
            item: 0,
            data: bvec(b"item zero"),
        }),
    ));
    d.extend(ext(
        false,
        0,
        nfts(Call::set_attribute {
            collection: 0,
            maybe_item: Some(0),
            namespace: AttributeNamespace::CollectionOwner,
            key: bvec(b"key"),
            value: bvec(b"value"),
        }),
    ));
    d.extend(ext(
        false,
        0,
        nfts(Call::set_attribute {
            collection: 0,
            maybe_item: Some(0),
            namespace: AttributeNamespace::ItemOwner,
            key: bvec(b"owner-key"),
            value: bvec(b"v"),
        }),
    ));
    d.extend(ext(
        false,
        0,
        nfts(Call::approve_item_attributes {
            collection: 0,
            item: 0,
            delegate: lookup(2),
        }),
    ));
    d.extend(ext(
        false,
        2,
        nfts(Call::set_attribute {
            collection: 0,
            maybe_item: Some(0),
            namespace: AttributeNamespace::Account(account(2)),
            key: bvec(b"delegated"),
            value: bvec(b"v"),
        }),
    ));
    // Approved transfer, then sale.
    d.extend(ext(
        true,
        0,
        nfts(Call::approve_transfer {
            collection: 0,
            item: 0,
            delegate: lookup(2),
            maybe_deadline: Some(10),
        }),
    ));
    d.extend(ext(
        false,
        2,
        nfts(Call::transfer {
            collection: 0,
            item: 0,
            dest: lookup(3),
        }),
    ));
    d.extend(ext(
        false,
        3,
        nfts(Call::set_price {
            collection: 0,
            item: 0,
            price: Some(10 * DOLLARS),
            whitelisted_buyer: None,
        }),
    ));
    d.extend(ext(
        false,
        4,
        nfts(Call::buy_item {
            collection: 0,
            item: 0,
            bid_price: 10 * DOLLARS,
        }),
    ));
    // Swap item 1 (account 1) for item 0 (account 4) with a payment.
    let price = Some(PriceWithDirection {
        amount: DOLLARS,
        direction: PriceDirection::Send,
    });
    d.extend(ext(
        true,
        1,
        nfts(Call::create_swap {
            offered_collection: 0,
            offered_item: 1,
            desired_collection: 0,
            maybe_desired_item: Some(0),
            maybe_price: price.clone(),
            duration: 5,
        }),
    ));
    d.extend(ext(
        false,
        4,
        nfts(Call::claim_swap {
            send_collection: 0,
            send_item: 0,
            receive_collection: 0,
            receive_item: 1,
            witness_price: price,
        }),
    ));
    // Collection 1 mintable by holders of collection 0 items, with a price.
    d.extend(ext(
        true,
        0,
        nfts(Call::create {
            admin: lookup(0),
            config: holder_config,
        }),
    ));
    d.extend(ext(
        false,
        4,
        nfts(Call::mint {
            collection: 1,
            item: 7,
            mint_to: lookup(4),
            witness_data: Some(MintWitness {
                owned_item: Some(1),
                mint_price: Some(DOLLARS),
            }),
        }),
    ));
    // Freezer actions and burn.
    d.extend(ext(
        false,
        0,
        nfts(Call::lock_item_transfer {
            collection: 0,
            item: 0,
        }),
    ));
    d.extend(ext(
        false,
        0,
        nfts(Call::unlock_item_transfer {
            collection: 0,
            item: 0,
        }),
    ));
    d.extend(ext(
        false,
        1,
        nfts(Call::clear_attribute {
            collection: 0,
            maybe_item: Some(0),
            namespace: AttributeNamespace::ItemOwner,
            key: bvec(b"owner-key"),
        }),
    ));
    d.extend(ext(
        false,
        1,
        nfts(Call::burn {
            collection: 0,
            item: 0,
        }),
    ));
    d
}

// ─── Uniques ─────────────────────────────────────────────────────────────────
//
// Same situation as NFTs: `do_mint`, `do_transfer`, `do_buy_item`,
// `set_attribute`, `set_metadata` and `redeposit` had zero hits.

fn uniques(call: pallet_uniques::Call<kitchensink_runtime::Runtime>) -> RuntimeCall {
    RuntimeCall::Uniques(call)
}

fn uniques_lifecycle() -> Vec<u8> {
    use pallet_uniques::{Call, DestroyWitness};
    let mut d = Vec::new();
    d.extend(ext(
        false,
        0,
        uniques(Call::create {
            collection: 5,
            admin: lookup(0),
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::set_collection_max_supply {
            collection: 5,
            max_supply: 10,
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::mint {
            collection: 5,
            item: 0,
            owner: lookup(0),
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::mint {
            collection: 5,
            item: 1,
            owner: lookup(1),
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::mint {
            collection: 5,
            item: 2,
            owner: lookup(2),
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::set_collection_metadata {
            collection: 5,
            data: bvec(b"uniques"),
            is_frozen: false,
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::set_metadata {
            collection: 5,
            item: 0,
            data: bvec(b"zero"),
            is_frozen: false,
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::set_attribute {
            collection: 5,
            maybe_item: Some(0),
            key: bvec(b"k"),
            value: bvec(b"v"),
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::set_attribute {
            collection: 5,
            maybe_item: None,
            key: bvec(b"ck"),
            value: bvec(b"cv"),
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::approve_transfer {
            collection: 5,
            item: 0,
            delegate: lookup(3),
        }),
    ));
    d.extend(ext(
        true,
        3,
        uniques(Call::transfer {
            collection: 5,
            item: 0,
            dest: lookup(4),
        }),
    ));
    d.extend(ext(
        false,
        4,
        uniques(Call::set_price {
            collection: 5,
            item: 0,
            price: Some(5 * DOLLARS),
            whitelisted_buyer: Some(lookup(2)),
        }),
    ));
    d.extend(ext(
        false,
        2,
        uniques(Call::buy_item {
            collection: 5,
            item: 0,
            bid_price: 5 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::freeze {
            collection: 5,
            item: 1,
        }),
    ));
    d.extend(ext(
        false,
        1,
        uniques(Call::transfer {
            collection: 5,
            item: 1,
            dest: lookup(3),
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::thaw {
            collection: 5,
            item: 1,
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::freeze_collection { collection: 5 }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::thaw_collection { collection: 5 }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::set_team {
            collection: 5,
            issuer: lookup(1),
            admin: lookup(0),
            freezer: lookup(2),
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::redeposit {
            collection: 5,
            items: vec![0, 1, 2],
        }),
    ));
    d.extend(ext(
        false,
        3,
        uniques(Call::set_accept_ownership {
            maybe_collection: Some(5),
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::transfer_ownership {
            collection: 5,
            new_owner: lookup(3),
        }),
    ));
    d.extend(ext(
        true,
        3,
        uniques(Call::clear_attribute {
            collection: 5,
            maybe_item: Some(0),
            key: bvec(b"k"),
        }),
    ));
    d.extend(ext(
        false,
        3,
        uniques(Call::clear_metadata {
            collection: 5,
            item: 0,
        }),
    ));
    d.extend(ext(
        false,
        2,
        uniques(Call::burn {
            collection: 5,
            item: 0,
            check_owner: Some(lookup(2)),
        }),
    ));
    // Account 0 is still admin (set_team), so it may burn others' items.
    d.extend(ext(
        false,
        0,
        uniques(Call::burn {
            collection: 5,
            item: 1,
            check_owner: None,
        }),
    ));
    d.extend(ext(
        false,
        0,
        uniques(Call::burn {
            collection: 5,
            item: 2,
            check_owner: Some(lookup(2)),
        }),
    ));
    d.extend(ext(
        false,
        3,
        uniques(Call::destroy {
            collection: 5,
            witness: DestroyWitness {
                items: 0,
                item_metadatas: 0,
                attributes: 1,
            },
        }),
    ));
    d
}

// ─── Identity ────────────────────────────────────────────────────────────────
//
// Judgement/registrar code needs a registrar, which only Root or >1/2 of the
// Council can add. Council members are accounts 0..=2, so a 2-of-3 motion adds
// account 3 as registrar. Then: fees/fields, set_identity, request + provide
// judgement, sub-account management, cancel_request and kill_identity (also
// via Council motion).

fn identity(call: pallet_identity::Call<kitchensink_runtime::Runtime>) -> RuntimeCall {
    RuntimeCall::Identity(call)
}

fn raw(v: &[u8]) -> pallet_identity::Data {
    pallet_identity::Data::Raw(v.to_vec().try_into().expect("fits"))
}

fn identity_council_registrar() -> Vec<u8> {
    use pallet_identity::{legacy::IdentityInfo, Call, Judgement};
    let info = |name: &[u8]| IdentityInfo {
        additional: vec![(raw(b"matrix"), raw(name))].try_into().expect("fits"),
        display: raw(name),
        legal: raw(b"legal name"),
        web: raw(b"https://example.org"),
        riot: pallet_identity::Data::None,
        email: raw(b"a@example.org"),
        pgp_fingerprint: Some([7u8; 20]),
        image: pallet_identity::Data::BlakeTwo256([1u8; 32]),
        twitter: raw(b"@one"),
    };
    let info1 = info(b"one");
    let mut d = Vec::new();
    motion(
        &mut d,
        Collective::Council,
        0,
        2,
        identity(Call::add_registrar { account: lookup(3) }),
    );
    d.extend(ext(
        false,
        3,
        identity(Call::set_fee {
            index: 0,
            fee: DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        3,
        identity(Call::set_fields {
            index: 0,
            fields: 0b1_1111,
        }),
    ));
    d.extend(ext(
        false,
        1,
        identity(Call::set_identity {
            info: Box::new(info1.clone()),
        }),
    ));
    d.extend(ext(
        false,
        1,
        identity(Call::request_judgement {
            reg_index: 0,
            max_fee: 10 * DOLLARS,
        }),
    ));
    d.extend(ext(
        true,
        3,
        identity(Call::provide_judgement {
            reg_index: 0,
            target: lookup(1),
            judgement: Judgement::Reasonable,
            identity: hash_of(&info1),
        }),
    ));
    d.extend(ext(
        false,
        1,
        identity(Call::set_subs {
            subs: vec![(account(4), raw(b"four"))],
        }),
    ));
    d.extend(ext(
        false,
        1,
        identity(Call::add_sub {
            sub: lookup(2),
            data: raw(b"two"),
        }),
    ));
    d.extend(ext(
        false,
        1,
        identity(Call::rename_sub {
            sub: lookup(2),
            data: raw(b"deux"),
        }),
    ));
    d.extend(ext(false, 2, identity(Call::quit_sub {})));
    d.extend(ext(false, 1, identity(Call::remove_sub { sub: lookup(4) })));
    // Second identity: request then cancel, then killed by Council.
    d.extend(ext(
        true,
        4,
        identity(Call::set_identity {
            info: Box::new(info(b"four")),
        }),
    ));
    d.extend(ext(
        false,
        4,
        identity(Call::request_judgement {
            reg_index: 0,
            max_fee: 10 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        4,
        identity(Call::cancel_request { reg_index: 0 }),
    ));
    d.extend(ext(
        false,
        4,
        identity(Call::request_judgement {
            reg_index: 0,
            max_fee: 10 * DOLLARS,
        }),
    ));
    motion(
        &mut d,
        Collective::Council,
        1,
        2,
        identity(Call::kill_identity { target: lookup(4) }),
    );
    d.extend(ext(
        false,
        3,
        identity(Call::set_account_id {
            index: 0,
            new: lookup(2),
        }),
    ));
    d.extend(ext(false, 1, identity(Call::clear_identity {})));
    d
}

// ─── Democracy ───────────────────────────────────────────────────────────────
//
// `propose`, `delegate`, `set_metadata` and the whole referendum lifecycle
// had no hits (LaunchPeriod is 28 days). Here: a public proposal + second +
// metadata, then a Council (3/3) external majority proposal that the
// Technical Committee (3/3 = InstantOrigin) fast-tracks with a 2-block voting
// period. Votes (standard, split, delegated) are cast, the referendum is
// baked and enacted through the scheduler, and locks are cleaned up.

fn democracy(call: pallet_democracy::Call<kitchensink_runtime::Runtime>) -> RuntimeCall {
    RuntimeCall::Democracy(call)
}

fn inline(call: &RuntimeCall) -> frame_support::traits::Bounded<RuntimeCall, BlakeTwo256> {
    frame_support::traits::Bounded::Inline(call.encode().try_into().expect("small call"))
}

fn democracy_fast_track() -> Vec<u8> {
    use pallet_democracy::{AccountVote, Call, Conviction, MetadataOwner, Vote};
    let mut d = Vec::new();
    let metadata = b"democracy metadata".to_vec();
    d.extend(ext(
        false,
        3,
        RuntimeCall::Preimage(pallet_preimage::Call::note_preimage {
            bytes: metadata.clone(),
        }),
    ));
    d.extend(ext(
        false,
        3,
        democracy(Call::propose {
            proposal: inline(&remark(1)),
            value: 100 * DOLLARS,
        }),
    ));
    d.extend(ext(false, 4, democracy(Call::second { proposal: 0 })));
    d.extend(ext(
        false,
        3,
        democracy(Call::set_metadata {
            owner: MetadataOwner::Proposal(0),
            maybe_hash: Some(BlakeTwo256::hash(&metadata)),
        }),
    ));
    d.extend(ext(
        false,
        4,
        democracy(Call::delegate {
            to: lookup(3),
            conviction: Conviction::Locked2x,
            balance: 10 * DOLLARS,
        }),
    ));
    // External proposal by unanimous Council, fast-tracked by unanimous TC.
    let external = inline(&remark(2));
    let external_hash = external.hash();
    motion(
        &mut d,
        Collective::Council,
        0,
        3,
        democracy(Call::external_propose_majority { proposal: external }),
    );
    motion(
        &mut d,
        Collective::Technical,
        0,
        3,
        democracy(Call::fast_track {
            proposal_hash: external_hash,
            voting_period: 3,
            delay: 1,
        }),
    );
    let aye = AccountVote::Standard {
        vote: Vote {
            aye: true,
            conviction: Conviction::Locked1x,
        },
        balance: 1_000 * DOLLARS,
    };
    let nay = AccountVote::Standard {
        vote: Vote {
            aye: false,
            conviction: Conviction::None,
        },
        balance: 10 * DOLLARS,
    };
    d.extend(ext(
        false,
        1,
        democracy(Call::vote {
            ref_index: 0,
            vote: aye,
        }),
    ));
    d.extend(ext(
        false,
        2,
        democracy(Call::vote {
            ref_index: 0,
            vote: nay,
        }),
    ));
    d.extend(ext(
        false,
        3,
        democracy(Call::vote {
            ref_index: 0,
            vote: AccountVote::Split {
                aye: 50 * DOLLARS,
                nay: 20 * DOLLARS,
            },
        }),
    ));
    d.extend(ext(false, 2, democracy(Call::remove_vote { index: 0 })));
    // Let the referendum end (bake) and the enactment run via the scheduler.
    advance_blocks(&mut d, 6);
    d.extend(ext(false, 4, democracy(Call::undelegate {})));
    d.extend(ext(false, 1, democracy(Call::remove_vote { index: 0 })));
    d.extend(ext(false, 1, democracy(Call::unlock { target: lookup(1) })));
    d.extend(ext(
        false,
        3,
        democracy(Call::remove_other_vote {
            target: lookup(3),
            index: 0,
        }),
    ));
    d
}

// ─── NIS ─────────────────────────────────────────────────────────────────────
//
// Bids are placed into queues, one retracted, and after the 10-block
// IntakePeriod `process_queues` runs over the queues. Note: kitchensink sets
// `Target = Perquintill::zero()` (static), so intake never issues receipts and
// communify/privatize/thaw are unreachable; those calls are kept so that the
// fuzzer has them in place should the target ever change.

fn nis(call: pallet_nis::Call<kitchensink_runtime::Runtime>) -> RuntimeCall {
    RuntimeCall::Nis(call)
}

fn nis_bids_intake() -> Vec<u8> {
    use pallet_nis::Call;
    let mut d = Vec::new();
    d.extend(ext(
        false,
        1,
        nis(Call::place_bid {
            amount: 1_000 * DOLLARS,
            duration: 1,
        }),
    ));
    d.extend(ext(
        false,
        2,
        nis(Call::place_bid {
            amount: 200 * DOLLARS,
            duration: 1,
        }),
    ));
    d.extend(ext(
        false,
        2,
        nis(Call::place_bid {
            amount: 500 * DOLLARS,
            duration: 3,
        }),
    ));
    d.extend(ext(
        false,
        3,
        nis(Call::place_bid {
            amount: 100 * DOLLARS,
            duration: 2,
        }),
    ));
    d.extend(ext(
        false,
        3,
        nis(Call::retract_bid {
            amount: 100 * DOLLARS,
            duration: 2,
        }),
    ));
    d.extend(ext(false, 4, nis(Call::fund_deficit {})));
    advance_blocks(&mut d, 10);
    d.extend(ext(false, 1, nis(Call::communify { index: 0 })));
    d.extend(ext(false, 1, nis(Call::privatize { index: 0 })));
    d.extend(ext(false, 2, nis(Call::communify { index: 1 })));
    d.extend(ext(false, 2, nis(Call::thaw_communal { index: 1 })));
    d.extend(ext(
        false,
        1,
        nis(Call::thaw_private {
            index: 0,
            maybe_proportion: Some(sp_runtime::Perquintill::from_percent(50)),
        }),
    ));
    advance_blocks(&mut d, 10);
    d.extend(ext(false, 4, nis(Call::fund_deficit {})));
    d
}

// ─── Tips ────────────────────────────────────────────────────────────────────
//
// `report_awesome`, `tip_new` and tipping by multiple Elections members
// (accounts 0..=2 are the Tippers) had no hits. A tip is reported, tipped,
// retracted; a second tip reaches threshold, then gets slashed by a Council
// motion.

fn tips(call: pallet_tips::Call<kitchensink_runtime::Runtime>) -> RuntimeCall {
    RuntimeCall::Tips(call)
}

fn tip_hash(reason: &[u8], who: u8) -> H256 {
    hash_of(&(BlakeTwo256::hash(reason), account(who)))
}

fn tips_flow() -> Vec<u8> {
    use pallet_tips::Call;
    let mut d = Vec::new();
    let r1 = b"awesome work on the fuzzer".to_vec();
    let r2 = b"second tip".to_vec();
    let r3 = b"third tip".to_vec();
    d.extend(ext(
        false,
        3,
        tips(Call::report_awesome {
            reason: r1.clone(),
            who: lookup(4),
        }),
    ));
    d.extend(ext(
        false,
        0,
        tips(Call::tip {
            hash: tip_hash(&r1, 4),
            tip_value: 10 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        1,
        tips(Call::tip {
            hash: tip_hash(&r1, 4),
            tip_value: 12 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        3,
        tips(Call::retract_tip {
            hash: tip_hash(&r1, 4),
        }),
    ));
    d.extend(ext(
        true,
        0,
        tips(Call::tip_new {
            reason: r2.clone(),
            who: lookup(3),
            tip_value: 20 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        1,
        tips(Call::tip {
            hash: tip_hash(&r2, 3),
            tip_value: 30 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        2,
        tips(Call::tip {
            hash: tip_hash(&r2, 3),
            tip_value: 40 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        2,
        tips(Call::tip {
            hash: tip_hash(&r2, 3),
            tip_value: 45 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        4,
        tips(Call::close_tip {
            hash: tip_hash(&r2, 3),
        }),
    ));
    motion(
        &mut d,
        Collective::Council,
        0,
        2,
        tips(Call::slash_tip {
            hash: tip_hash(&r2, 3),
        }),
    );
    d.extend(ext(
        false,
        4,
        tips(Call::report_awesome {
            reason: r3.clone(),
            who: lookup(2),
        }),
    ));
    motion(
        &mut d,
        Collective::Council,
        1,
        2,
        tips(Call::slash_tip {
            hash: tip_hash(&r3, 2),
        }),
    );
    d
}

// ─── Root via Democracy ──────────────────────────────────────────────────────
//
// Several pallets are gated behind Root (Lottery, RankedCollective, Broker
// sales), which the fuzzer otherwise never obtains. The only Root path from
// signed origins is a Democracy referendum: Council (3/3) proposes an
// external majority motion, the Technical Committee (3/3 = InstantOrigin)
// fast-tracks it, and after the referendum passes the Scheduler dispatches it
// as Root. The proposal here is a `force_batch` of setup calls stored as a
// preimage; signed follow-ups then exercise the unlocked pallets.

fn root_via_democracy() -> Vec<u8> {
    let ranked = |c: pallet_ranked_collective::Call<kitchensink_runtime::Runtime>| {
        RuntimeCall::RankedCollective(c)
    };
    let lottery = |c: pallet_lottery::Call<kitchensink_runtime::Runtime>| RuntimeCall::Lottery(c);
    let broker = |c: pallet_broker::Call<kitchensink_runtime::Runtime>| RuntimeCall::Broker(c);
    let transfer = |to: u8| {
        RuntimeCall::Balances(pallet_balances::Call::transfer_keep_alive {
            dest: lookup(to),
            value: DOLLARS,
        })
    };
    let setup = RuntimeCall::Utility(pallet_utility::Call::force_batch {
        calls: vec![
            lottery(pallet_lottery::Call::set_calls {
                calls: vec![remark(0), transfer(0)],
            }),
            lottery(pallet_lottery::Call::start_lottery {
                price: DOLLARS,
                length: 6,
                delay: 2,
                repeat: true,
            }),
            ranked(pallet_ranked_collective::Call::add_member { who: lookup(1) }),
            ranked(pallet_ranked_collective::Call::add_member { who: lookup(2) }),
            ranked(pallet_ranked_collective::Call::add_member { who: lookup(3) }),
            ranked(pallet_ranked_collective::Call::promote_member { who: lookup(1) }),
            ranked(pallet_ranked_collective::Call::promote_member { who: lookup(1) }),
            ranked(pallet_ranked_collective::Call::demote_member { who: lookup(1) }),
            // Not included: `exchange_member` of a member never inducted into
            // CoreFellowship trips a `defensive!` in its swap handler (panics in
            // debug builds), see core-fellowship `RankedMembersSwapHandler::swapped`.
            ranked(pallet_ranked_collective::Call::remove_member {
                who: lookup(3),
                min_rank: 0,
            }),
            broker(pallet_broker::Call::request_core_count { core_count: 4 }),
            broker(pallet_broker::Call::set_lease {
                task: 1000,
                until: 100,
            }),
            broker(pallet_broker::Call::start_sales {
                end_price: DOLLARS,
                extra_cores: 2,
            }),
        ],
    });
    let mut d = Vec::new();
    enact_as_root(&mut d, 0, &setup);
    // Root setup has been enacted: use the unlocked pallets.
    for who in [2u8, 3, 4] {
        d.extend(ext(
            false,
            who,
            lottery(pallet_lottery::Call::buy_ticket {
                call: Box::new(remark(0)),
            }),
        ));
    }
    d.extend(ext(
        false,
        2,
        lottery(pallet_lottery::Call::buy_ticket {
            call: Box::new(transfer(0)),
        }),
    ));
    d.extend(ext(
        false,
        1,
        broker(pallet_broker::Call::purchase {
            price_limit: 1_000 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        1,
        broker(pallet_broker::Call::purchase_credit {
            amount: 10 * DOLLARS,
            beneficiary: account(1),
        }),
    ));
    advance_blocks(&mut d, 4);
    d.extend(ext(
        false,
        3,
        lottery(pallet_lottery::Call::buy_ticket {
            call: Box::new(remark(0)),
        }),
    ));
    d.extend(ext(
        false,
        2,
        broker(pallet_broker::Call::purchase {
            price_limit: 1_000 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        1,
        broker(pallet_broker::Call::renew { core: 0 }),
    ));
    advance_blocks(&mut d, 6);
    d
}

// ─── Society ─────────────────────────────────────────────────────────────────
//
// Society needs `found_society`, whose origin is >1/2 of the Council. After
// founding (founder = account 0): bids, a vouch, unbid, candidate votes across
// rotations, defender votes and the founder dissolving at the end.

fn society(call: pallet_society::Call<kitchensink_runtime::Runtime>) -> RuntimeCall {
    RuntimeCall::Society(call)
}

fn society_council_founded() -> Vec<u8> {
    use pallet_society::Call;
    let mut d = Vec::new();
    motion(
        &mut d,
        Collective::Council,
        0,
        2,
        society(Call::found_society {
            founder: lookup(0),
            max_members: 10,
            max_intake: 5,
            max_strikes: 3,
            candidate_deposit: 10 * DOLLARS,
            rules: b"be excellent".to_vec(),
        }),
    );
    d.extend(ext(
        false,
        3,
        society(Call::bid {
            value: 50 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        4,
        society(Call::bid {
            value: 20 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        0,
        society(Call::vouch {
            who: lookup(2),
            value: 30 * DOLLARS,
            tip: 5 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        1,
        society(Call::bid {
            value: 80 * DOLLARS,
        }),
    ));
    d.extend(ext(false, 1, society(Call::unbid {})));
    advance_blocks(&mut d, 2);
    d.extend(ext(
        false,
        0,
        society(Call::vote {
            candidate: lookup(3),
            approve: true,
        }),
    ));
    d.extend(ext(
        false,
        0,
        society(Call::vote {
            candidate: lookup(4),
            approve: false,
        }),
    ));
    d.extend(ext(
        false,
        0,
        society(Call::vote {
            candidate: lookup(2),
            approve: true,
        }),
    ));
    d.extend(ext(
        false,
        0,
        society(Call::defender_vote { approve: true }),
    ));
    d.extend(ext(false, 3, society(Call::claim_membership {})));
    d.extend(ext(false, 4, society(Call::resign_candidacy {})));
    d.extend(ext(false, 0, society(Call::unvouch {})));
    d.extend(ext(
        false,
        0,
        society(Call::set_parameters {
            max_members: 20,
            max_intake: 3,
            max_strikes: 2,
            candidate_deposit: 5 * DOLLARS,
        }),
    ));
    advance_blocks(&mut d, 2);
    d.extend(ext(false, 3, society(Call::payout {})));
    d.extend(ext(false, 3, society(Call::poke_deposit {})));
    d.extend(ext(false, 0, society(Call::punish_skeptic {})));
    d.extend(ext(
        false,
        4,
        society(Call::cleanup_candidacy {
            candidate: account(4),
            max: 10,
        }),
    ));
    d
}

// ─── Revive precompiles ──────────────────────────────────────────────────────
//
// Contract upload is filtered by the harness, but precompiles execute natively
// via `Revive::call`. Coverage showed the assets ERC20 precompile, vesting
// precompile, System precompile and most builtins (modexp, bn128, blake2f,
// sha256, ...) at 0%. This seed maps accounts, creates asset 1, and calls each
// precompile with well-formed ABI input. Vesting's `vestedTransfer` is
// deliberately left out, mirroring the harness filter on
// `Vesting::vested_transfer`.

fn evm_address(idx: u8) -> sp_core::H160 {
    use pallet_revive::AddressMapper;
    pallet_revive::AccountId32Mapper::<kitchensink_runtime::Runtime>::to_address(&account(idx))
}

fn alloy_address(idx: u8) -> pallet_revive::precompiles::alloy::primitives::Address {
    pallet_revive::precompiles::alloy::primitives::Address::from(evm_address(idx).0)
}

/// Builtin / fixed precompile address: suffix in bytes 16..20 (big-endian).
fn precompile_address(suffix: u32) -> sp_core::H160 {
    let mut a = [0u8; 20];
    a[16..].copy_from_slice(&suffix.to_be_bytes());
    sp_core::H160(a)
}

/// ERC20 precompile for `asset_id` of the `Prefix(prefix)` assets instance.
fn erc20_address(prefix: u16, asset_id: u32) -> sp_core::H160 {
    let mut a = precompile_address(u32::from(prefix) << 16).0;
    a[..4].copy_from_slice(&asset_id.to_be_bytes());
    sp_core::H160(a)
}

fn revive_call(dest: sp_core::H160, data: Vec<u8>) -> RuntimeCall {
    RuntimeCall::Revive(pallet_revive::Call::call {
        dest,
        value: 0,
        weight_limit: Weight::from_parts(20_000_000_000, 1_000_000),
        storage_deposit_limit: 100 * DOLLARS,
        data,
    })
}

fn word(v: u64) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[24..].copy_from_slice(&v.to_be_bytes());
    w
}

fn revive_precompiles() -> Vec<u8> {
    use ethereum_standards::IERC20;
    use pallet_revive::precompiles::alloy::{primitives::U256, sol_types::SolCall};
    use pallet_revive_uapi::precompiles::system::ISystem;
    use pallet_vesting_precompiles::IVesting;
    let assets = |c: pallet_assets::Call<
        kitchensink_runtime::Runtime,
        pallet_assets::Instance1,
    >| RuntimeCall::Assets(c);
    let token = erc20_address(0x1, 1);
    let mut d = Vec::new();
    for who in 0..3u8 {
        d.extend(ext(
            false,
            who,
            RuntimeCall::Revive(pallet_revive::Call::map_account {}),
        ));
    }
    d.extend(ext(
        false,
        0,
        assets(pallet_assets::Call::create {
            id: codec::Compact(1),
            admin: lookup(0),
            min_balance: 1,
        }),
    ));
    d.extend(ext(
        false,
        0,
        assets(pallet_assets::Call::mint {
            id: codec::Compact(1),
            beneficiary: lookup(0),
            amount: 1_000_000,
        }),
    ));
    d.extend(ext(
        false,
        0,
        assets(pallet_assets::Call::set_metadata {
            id: codec::Compact(1),
            name: b"Token".to_vec(),
            symbol: b"TOK".to_vec(),
            decimals: 12,
        }),
    ));
    // ERC20 precompile over pallet-assets.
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
    for (who, data) in erc20 {
        d.extend(ext(false, who, revive_call(token, data)));
    }
    // Builtin precompiles with well-formed inputs.
    let mut modexp = Vec::new();
    for v in [1u64, 1, 1, 0, 0, 0] {
        modexp.extend_from_slice(&word(v));
    }
    modexp.truncate(96);
    modexp.extend_from_slice(&[3, 5, 7]);
    let mut blake2f = 12u32.to_be_bytes().to_vec();
    blake2f.extend_from_slice(&[0x5a; 64 + 128]);
    blake2f.extend_from_slice(&[0u8; 16]);
    blake2f.push(1);
    let mut ecrecover = vec![0x11; 32];
    ecrecover.extend_from_slice(&word(27));
    ecrecover.extend_from_slice(&[0x22; 64]);
    let builtins: Vec<(u32, Vec<u8>)> = vec![
        (0x1, ecrecover),
        (0x2, b"sha256 input".to_vec()),
        (0x3, b"ripemd input".to_vec()),
        (0x4, b"identity input".to_vec()),
        (0x5, modexp),
        (0x6, vec![0u8; 128]),
        (0x7, vec![0u8; 96]),
        (0x8, vec![]),
        (0x9, blake2f),
        (0xa, vec![0u8; 192]),
        (0x100, vec![0u8; 160]),
    ];
    for (i, (addr, data)) in builtins.into_iter().enumerate() {
        d.extend(ext(i == 0, 1, revive_call(precompile_address(addr), data)));
    }
    // System precompile.
    let system = precompile_address(0x900);
    let sys: Vec<Vec<u8>> = vec![
        ISystem::hashBlake256Call {
            input: b"blake".to_vec().into(),
        }
        .abi_encode(),
        ISystem::hashBlake128Call {
            input: b"blake".to_vec().into(),
        }
        .abi_encode(),
        ISystem::toAccountIdCall {
            input: alloy_address(0),
        }
        .abi_encode(),
        ISystem::callerIsOriginCall {}.abi_encode(),
        ISystem::callerIsRootCall {}.abi_encode(),
        ISystem::originIsRootCall {}.abi_encode(),
        ISystem::minimumBalanceCall {}.abi_encode(),
        ISystem::ownCodeHashCall {}.abi_encode(),
        ISystem::weightLeftCall {}.abi_encode(),
        ISystem::ecdsaToEthAddressCall {
            publicKey: [2u8; 33],
        }
        .abi_encode(),
        ISystem::sr25519VerifyCall {
            signature: [1u8; 64],
            message: b"msg".to_vec().into(),
            publicKey: [3u8; 32].into(),
        }
        .abi_encode(),
    ];
    for (i, data) in sys.into_iter().enumerate() {
        d.extend(ext(i == 0, 2, revive_call(system, data)));
    }
    // Vesting precompile (no vestedTransfer, see above).
    let vesting = precompile_address(0x0902 << 16);
    let vest: Vec<Vec<u8>> = vec![
        IVesting::vestCall {}.abi_encode(),
        IVesting::vestingBalanceCall {}.abi_encode(),
        IVesting::vestingBalanceOfCall {
            target: alloy_address(1),
        }
        .abi_encode(),
        IVesting::vestOtherCall {
            target: alloy_address(1),
        }
        .abi_encode(),
    ];
    for (i, data) in vest.into_iter().enumerate() {
        d.extend(ext(i == 0, 0, revive_call(vesting, data)));
    }
    d
}

/// Get `call` dispatched as Root: note it as a preimage, have the Council
/// (3/3) propose it as an external majority referendum, the Technical
/// Committee (3/3) fast-track it with a 2-block voting period and 1-block
/// delay, vote aye, and advance until the Scheduler enacts it. Uses TC
/// proposal index 0 and Democracy referendum index 0.
fn enact_as_root(d: &mut Vec<u8>, council_index: u32, call: &RuntimeCall) {
    use pallet_democracy::{AccountVote, Call as D, Conviction, Vote};
    let encoded = call.encode();
    let hash = BlakeTwo256::hash(&encoded);
    let len = u32::try_from(encoded.len()).expect("fits");
    let proposal = frame_support::traits::Bounded::<RuntimeCall, BlakeTwo256>::Lookup { hash, len };
    d.extend(ext(
        false,
        0,
        RuntimeCall::Preimage(pallet_preimage::Call::note_preimage { bytes: encoded }),
    ));
    motion(
        d,
        Collective::Council,
        council_index,
        3,
        democracy(D::external_propose_majority { proposal }),
    );
    motion(
        d,
        Collective::Technical,
        0,
        3,
        democracy(D::fast_track {
            proposal_hash: hash,
            voting_period: 2,
            delay: 1,
        }),
    );
    let aye = AccountVote::Standard {
        vote: Vote {
            aye: true,
            conviction: Conviction::Locked3x,
        },
        balance: 1_000 * DOLLARS,
    };
    d.extend(ext(
        false,
        1,
        democracy(D::vote {
            ref_index: 0,
            vote: aye,
        }),
    ));
    advance_blocks(d, 4);
}

// ─── Alliance / CoreFellowship / Salary / AssetRate ─────────────────────────
//
// All need Root to bootstrap: Alliance `init_members`, RankedCollective
// members (which back CoreFellowship and Salary), CoreFellowship params, and
// AssetRate entries. After enactment, fellows run AllianceMotion proposals
// (elevate an ally, unscrupulous items, rule/announcement, kick), members
// import into CoreFellowship and submit evidence, and Salary cycles start.

fn alliance_fellowship_salary() -> Vec<u8> {
    use pallet_alliance::{Call as A, Cid, Multihash, UnscrupulousItem, Version};
    use pallet_core_fellowship::{Call as CF, ParamsType, Wish};
    use sp_runtime::FixedU128;
    let alliance = |c: A<kitchensink_runtime::Runtime>| RuntimeCall::Alliance(c);
    let fellowship = |c: CF<kitchensink_runtime::Runtime>| RuntimeCall::CoreFellowship(c);
    let salary = |c: pallet_salary::Call<kitchensink_runtime::Runtime>| RuntimeCall::Salary(c);
    let ranked = |c: pallet_ranked_collective::Call<kitchensink_runtime::Runtime>| {
        RuntimeCall::RankedCollective(c)
    };
    let rate = |c: pallet_asset_rate::Call<kitchensink_runtime::Runtime>| RuntimeCall::AssetRate(c);
    let per_rank =
        |v: u128| -> frame_support::BoundedVec<u128, _> { vec![v; 9].try_into().expect("9 ranks") };
    let per_rank_bn =
        |v: u32| -> frame_support::BoundedVec<u32, _> { vec![v; 9].try_into().expect("9 ranks") };
    let params = ParamsType {
        active_salary: per_rank(10 * DOLLARS),
        passive_salary: per_rank(DOLLARS),
        demotion_period: per_rank_bn(5),
        min_promotion_period: per_rank_bn(1),
        offboard_timeout: 3,
    };
    let kind = |id: Option<u32>| {
        Box::new(id.map_or(
            frame_support::traits::tokens::fungible::NativeOrWithId::Native,
            frame_support::traits::tokens::fungible::NativeOrWithId::WithId,
        ))
    };
    let setup = RuntimeCall::Utility(pallet_utility::Call::force_batch {
        calls: vec![
            alliance(A::init_members {
                fellows: vec![account(0), account(1), account(2)],
                allies: vec![account(3)],
            }),
            ranked(pallet_ranked_collective::Call::add_member { who: lookup(1) }),
            ranked(pallet_ranked_collective::Call::add_member { who: lookup(2) }),
            ranked(pallet_ranked_collective::Call::promote_member { who: lookup(1) }),
            ranked(pallet_ranked_collective::Call::promote_member { who: lookup(2) }),
            ranked(pallet_ranked_collective::Call::promote_member { who: lookup(1) }),
            fellowship(CF::set_params {
                params: Box::new(params),
            }),
            rate(pallet_asset_rate::Call::create {
                asset_kind: kind(Some(1)),
                rate: FixedU128::from_u32(2),
            }),
            rate(pallet_asset_rate::Call::create {
                asset_kind: kind(None),
                rate: FixedU128::from_u32(1),
            }),
            rate(pallet_asset_rate::Call::update {
                asset_kind: kind(Some(1)),
                rate: FixedU128::from_u32(3),
            }),
            rate(pallet_asset_rate::Call::remove {
                asset_kind: kind(None),
            }),
        ],
    });
    // Alliance requires every member to have Display + Web identity fields and
    // a good judgement: a Council motion adds registrar 3, who judges 0..=4.
    let mut d = Vec::new();
    motion(
        &mut d,
        Collective::Council,
        0,
        2,
        identity(pallet_identity::Call::add_registrar { account: lookup(3) }),
    );
    for who in 0..5u8 {
        let info =
            pallet_identity::legacy::IdentityInfo::<kitchensink_runtime::MaxAdditionalFields> {
                display: raw(&[b'm', who]),
                web: raw(b"https://alliance.example"),
                ..Default::default()
            };
        d.extend(ext(
            false,
            who,
            identity(pallet_identity::Call::set_identity {
                info: Box::new(info.clone()),
            }),
        ));
        d.extend(ext(
            false,
            who,
            identity(pallet_identity::Call::request_judgement {
                reg_index: 0,
                max_fee: 0,
            }),
        ));
        d.extend(ext(
            false,
            3,
            identity(pallet_identity::Call::provide_judgement {
                reg_index: 0,
                target: lookup(who),
                judgement: pallet_identity::Judgement::Reasonable,
                identity: hash_of(&info),
            }),
        ));
    }
    enact_as_root(&mut d, 1, &setup);
    // Alliance motions: fellows 0..=2 propose via `Alliance::propose`.
    let cid = Cid {
        version: Version::V1,
        codec: 0x55,
        hash: Multihash {
            code: 0x12,
            digest: vec![7u8; 32].try_into().expect("fits"),
        },
    };
    let alliance_motion = |d: &mut Vec<u8>, index: u32, call: RuntimeCall| {
        let threshold = 2u32;
        let len = u32::try_from(call.encoded_size()).expect("fits");
        let hash = hash_of(&(&call, threshold));
        d.extend(ext(
            false,
            0,
            alliance(A::propose {
                threshold,
                proposal: Box::new(call),
                length_bound: len,
            }),
        ));
        for voter in 0..threshold {
            d.extend(ext(
                false,
                u8::try_from(voter).expect("fits"),
                alliance(A::vote {
                    proposal: hash,
                    index,
                    approve: true,
                }),
            ));
        }
        d.extend(ext(
            false,
            1,
            alliance(A::close {
                proposal_hash: hash,
                index,
                proposal_weight_bound: weight_bound(),
                length_bound: len,
            }),
        ));
    };
    d.extend(ext(false, 4, alliance(A::join_alliance {})));
    alliance_motion(&mut d, 0, alliance(A::elevate_ally { ally: lookup(3) }));
    alliance_motion(&mut d, 1, alliance(A::set_rule { rule: cid.clone() }));
    alliance_motion(
        &mut d,
        2,
        alliance(A::announce {
            announcement: cid.clone(),
        }),
    );
    alliance_motion(
        &mut d,
        3,
        alliance(A::add_unscrupulous_items {
            items: vec![
                UnscrupulousItem::Website(
                    b"https://scam.example".to_vec().try_into().expect("fits"),
                ),
                UnscrupulousItem::AccountId(sp_runtime::AccountId32::new([9u8; 32])),
            ],
        }),
    );
    alliance_motion(
        &mut d,
        4,
        alliance(A::remove_announcement { announcement: cid }),
    );
    alliance_motion(&mut d, 5, alliance(A::kick_member { who: lookup(4) }));
    d.extend(ext(true, 2, alliance(A::give_retirement_notice {})));
    d.extend(ext(false, 2, alliance(A::retire {})));
    d.extend(ext(false, 1, alliance(A::abdicate_fellow_status {})));
    // CoreFellowship + Salary on top of the RankedCollective members.
    d.extend(ext(false, 1, fellowship(CF::import {})));
    d.extend(ext(false, 2, fellowship(CF::import {})));
    d.extend(ext(
        false,
        1,
        fellowship(CF::submit_evidence {
            wish: Wish::Promotion,
            evidence: b"did things".to_vec().try_into().expect("fits"),
        }),
    ));
    d.extend(ext(
        false,
        2,
        fellowship(CF::set_active { is_active: false }),
    ));
    d.extend(ext(false, 1, salary(pallet_salary::Call::init {})));
    d.extend(ext(false, 1, salary(pallet_salary::Call::induct {})));
    d.extend(ext(false, 2, salary(pallet_salary::Call::induct {})));
    advance_blocks(&mut d, 6);
    d.extend(ext(false, 3, fellowship(CF::bump { who: account(2) })));
    d.extend(ext(false, 1, salary(pallet_salary::Call::register {})));
    d.extend(ext(false, 1, salary(pallet_salary::Call::bump {})));
    d.extend(ext(false, 2, salary(pallet_salary::Call::check_payment {})));
    d
}

// ─── Treasury spends + multi-asset bounties ──────────────────────────────────
//
// Treasury `spend`/`payout`/`check_status` and the whole multi-asset bounty
// lifecycle require SpendOrigin (Root). The treasury account is funded, a Root
// referendum creates asset rates, spends and two funded bounties; then the
// spends are paid out and the bounty runs curator acceptance, a child bounty,
// awards and payouts, while the second bounty is closed by a Council motion.

fn treasury_multi_asset_bounties() -> Vec<u8> {
    use frame_support::traits::tokens::fungible::NativeOrWithId;
    use pallet_multi_asset_bounties::Call as B;
    use pallet_treasury::Call as T;
    use sp_runtime::FixedU128;
    let treasury = |c: T<kitchensink_runtime::Runtime>| RuntimeCall::Treasury(c);
    let bounties = |c: B<kitchensink_runtime::Runtime>| RuntimeCall::MultiAssetBounties(c);
    let rate = |c: pallet_asset_rate::Call<kitchensink_runtime::Runtime>| RuntimeCall::AssetRate(c);
    let treasury_account = pallet_treasury::Pallet::<kitchensink_runtime::Runtime>::account_id();
    let metadata = b"bounty description".to_vec();
    let metadata_hash = BlakeTwo256::hash(&metadata);
    let setup = RuntimeCall::Utility(pallet_utility::Call::force_batch {
        calls: vec![
            rate(pallet_asset_rate::Call::create {
                asset_kind: Box::new(NativeOrWithId::Native),
                rate: FixedU128::from_u32(1),
            }),
            treasury(T::spend {
                asset_kind: Box::new(NativeOrWithId::Native),
                amount: 50 * DOLLARS,
                beneficiary: Box::new(lookup(2)),
                valid_from: None,
            }),
            treasury(T::spend {
                asset_kind: Box::new(NativeOrWithId::Native),
                amount: 20 * DOLLARS,
                beneficiary: Box::new(lookup(3)),
                valid_from: Some(100),
            }),
            treasury(T::spend_local {
                amount: 10 * DOLLARS,
                beneficiary: lookup(4),
            }),
            treasury(T::remove_approval { proposal_id: 0 }),
            treasury(T::void_spend { index: 1 }),
            bounties(B::fund_bounty {
                asset_kind: Box::new(NativeOrWithId::Native),
                value: 1_000 * DOLLARS,
                curator: lookup(1),
                metadata: metadata_hash,
            }),
            bounties(B::fund_bounty {
                asset_kind: Box::new(NativeOrWithId::Native),
                value: 500 * DOLLARS,
                curator: lookup(2),
                metadata: metadata_hash,
            }),
        ],
    });
    let mut d = Vec::new();
    d.extend(ext(
        false,
        1,
        RuntimeCall::Balances(pallet_balances::Call::transfer_keep_alive {
            dest: MultiAddress::Id(treasury_account),
            value: 100_000 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        1,
        RuntimeCall::Preimage(pallet_preimage::Call::note_preimage { bytes: metadata }),
    ));
    enact_as_root(&mut d, 0, &setup);
    // Treasury spend payouts.
    d.extend(ext(false, 2, treasury(T::payout { index: 0 })));
    d.extend(ext(false, 2, treasury(T::check_status { index: 0 })));
    d.extend(ext(false, 3, treasury(T::payout { index: 1 })));
    // Bounty 0: funding check, curator, child bounty, awards, payouts.
    d.extend(ext(
        false,
        4,
        bounties(B::check_status {
            parent_bounty_id: 0,
            child_bounty_id: None,
        }),
    ));
    d.extend(ext(
        false,
        1,
        bounties(B::accept_curator {
            parent_bounty_id: 0,
            child_bounty_id: None,
        }),
    ));
    d.extend(ext(
        false,
        1,
        bounties(B::fund_child_bounty {
            parent_bounty_id: 0,
            value: 100 * DOLLARS,
            metadata: metadata_hash,
            curator: Some(lookup(3)),
        }),
    ));
    d.extend(ext(
        true,
        4,
        bounties(B::check_status {
            parent_bounty_id: 0,
            child_bounty_id: Some(0),
        }),
    ));
    d.extend(ext(
        false,
        3,
        bounties(B::accept_curator {
            parent_bounty_id: 0,
            child_bounty_id: Some(0),
        }),
    ));
    d.extend(ext(
        false,
        3,
        bounties(B::award_bounty {
            parent_bounty_id: 0,
            child_bounty_id: Some(0),
            beneficiary: lookup(4),
        }),
    ));
    d.extend(ext(
        false,
        4,
        bounties(B::check_status {
            parent_bounty_id: 0,
            child_bounty_id: Some(0),
        }),
    ));
    d.extend(ext(
        false,
        1,
        bounties(B::award_bounty {
            parent_bounty_id: 0,
            child_bounty_id: None,
            beneficiary: lookup(3),
        }),
    ));
    d.extend(ext(
        true,
        4,
        bounties(B::check_status {
            parent_bounty_id: 0,
            child_bounty_id: None,
        }),
    ));
    d.extend(ext(
        false,
        4,
        bounties(B::retry_payment {
            parent_bounty_id: 0,
            child_bounty_id: None,
        }),
    ));
    // Bounty 1: curator accepts then steps down; Council closes it.
    d.extend(ext(
        false,
        4,
        bounties(B::check_status {
            parent_bounty_id: 1,
            child_bounty_id: None,
        }),
    ));
    d.extend(ext(
        false,
        2,
        bounties(B::accept_curator {
            parent_bounty_id: 1,
            child_bounty_id: None,
        }),
    ));
    d.extend(ext(
        false,
        2,
        bounties(B::unassign_curator {
            parent_bounty_id: 1,
            child_bounty_id: None,
        }),
    ));
    motion(
        &mut d,
        Collective::Council,
        1,
        2,
        bounties(B::close_bounty {
            parent_bounty_id: 1,
            child_bounty_id: None,
        }),
    );
    d.extend(ext(
        true,
        4,
        bounties(B::check_status {
            parent_bounty_id: 1,
            child_bounty_id: None,
        }),
    ));
    d
}

// ─── raw calls for pallets this crate does not depend on ────────────────────

/// Build a `RuntimeCall` from its pallet index, call index and SCALE-encoded
/// arguments. Decoding validates the bytes against the runtime's call enum.
fn raw_call<P: frame_support::traits::PalletInfoAccess>(
    call_index: u8,
    args: &impl Encode,
) -> RuntimeCall {
    use codec::Decode;
    let mut v = vec![u8::try_from(P::index()).expect("fits"), call_index];
    args.encode_to(&mut v);
    RuntimeCall::decode(&mut &v[..]).expect("valid call encoding")
}

// ─── PSM (Peg Stability Module) ─────────────────────────────────────────────
//
// Coverage: pallet-psm at 535/597 lines never executed. `CreateOrigin` is
// `EnsureAssetOwner`, so a signed asset owner can create a PSM and use signed
// admins. This seed creates internal asset 100 (12 decimals) and externals
// 101 (6), 102 (18) and 103 (40, out of range), then walks create / add
// externals / fees / ceilings / mint / redeem / circuit breaker / admin
// changes, with error paths, and a second PSM on asset 9 that is removed.

fn psm_lifecycle() -> Vec<u8> {
    use codec::Compact;
    use kitchensink_runtime::{OriginCaller, Psm};
    use sp_runtime::Permill;
    const INTERNAL: u32 = 100;
    const EXT6: u32 = 101;
    const EXT18: u32 = 102;
    const FAR: u32 = 103;
    // pallet-psm call indices (stable2611).
    const MINT: u8 = 0;
    const REDEEM: u8 = 1;
    const CREATE_PSM: u8 = 2;
    const REMOVE_PSM: u8 = 3;
    const SET_MINTING_FEE: u8 = 4;
    const SET_REDEMPTION_FEE: u8 = 5;
    const SET_MAX_DEBT: u8 = 6;
    const SET_ASSET_STATUS: u8 = 7;
    const SET_CEILING: u8 = 8;
    const ADD_EXTERNAL: u8 = 9;
    const REMOVE_EXTERNAL: u8 = 10;
    const SET_FULL_ADMIN: u8 = 11;
    const SET_EMERGENCY_ADMIN: u8 = 12;
    // CircuitBreakerLevel variant indices.
    const ALL_ENABLED: u8 = 0;
    const MINTING_DISABLED: u8 = 1;
    const ALL_DISABLED: u8 = 2;

    let assets = |c: pallet_assets::Call<
        kitchensink_runtime::Runtime,
        pallet_assets::Instance1,
    >| RuntimeCall::Assets(c);
    let psm = |idx: u8, args: &dyn Fn(&mut Vec<u8>)| -> RuntimeCall {
        let mut a = Vec::new();
        args(&mut a);
        raw_call::<Psm>(idx, &RawArgs(a))
    };
    let signed = |i: u8| OriginCaller::system(frame_system::RawOrigin::Signed(account(i)));
    let create = |asset: u32, full: u8, emergency: u8, min_swap: u128| {
        psm(CREATE_PSM, &move |a| {
            asset.encode_to(a);
            signed(full).encode_to(a);
            signed(emergency).encode_to(a);
            account(3).encode_to(a);
            (1_000_000_000_000_000_000_u128).encode_to(a);
            min_swap.encode_to(a);
        })
    };
    let pair = |idx: u8, ext: u32| psm(idx, &move |a| (INTERNAL, ext).encode_to(a));
    let pair_fee =
        |idx: u8, ext: u32, fee: Permill| psm(idx, &move |a| (INTERNAL, ext, fee).encode_to(a));
    let status = |ext: u32, level: u8| {
        psm(SET_ASSET_STATUS, &move |a| {
            (INTERNAL, ext, level).encode_to(a);
        })
    };
    let swap = |idx: u8, ext: u32, amount: u128, max_fee: Permill| {
        psm(idx, &move |a| (INTERNAL, ext, amount, max_fee).encode_to(a))
    };

    let mut d = Vec::new();
    // Assets: owner/admin/issuer is account 0.
    for (id, decimals) in [(INTERNAL, 12u8), (EXT6, 6), (EXT18, 18), (FAR, 40)] {
        d.extend(ext(
            false,
            0,
            assets(pallet_assets::Call::create {
                id: Compact(id),
                admin: lookup(0),
                min_balance: 1,
            }),
        ));
        d.extend(ext(
            false,
            0,
            assets(pallet_assets::Call::set_metadata {
                id: Compact(id),
                name: b"psm".to_vec(),
                symbol: b"P".to_vec(),
                decimals,
            }),
        ));
    }
    for (id, amount) in [
        (EXT6, 1_000_000 * 1_000_000u128),
        (EXT18, 1_000 * 10u128.pow(18)),
    ] {
        for who in [1u8, 2] {
            d.extend(ext(
                false,
                0,
                assets(pallet_assets::Call::mint {
                    id: Compact(id),
                    beneficiary: lookup(who),
                    amount,
                }),
            ));
        }
    }
    // The PSM account needs a provider to hold non-sufficient external assets.
    let psm_account = pallet_psm_account(INTERNAL);
    d.extend(ext(
        false,
        0,
        RuntimeCall::Balances(pallet_balances::Call::transfer_keep_alive {
            dest: MultiAddress::Id(psm_account),
            value: 10 * DOLLARS,
        }),
    ));
    // Error paths: not the asset owner, zero min swap.
    d.extend(ext(false, 2, create(INTERNAL, 0, 1, 1_000)));
    d.extend(ext(false, 0, create(INTERNAL, 0, 1, 0)));
    // Create: full admin = account 0, emergency admin = account 1.
    d.extend(ext(false, 0, create(INTERNAL, 0, 1, 1_000)));
    d.extend(ext(false, 0, create(INTERNAL, 0, 1, 1_000))); // PsmAlreadyExists
    d.extend(ext(false, 0, pair(ADD_EXTERNAL, EXT6)));
    d.extend(ext(false, 0, pair(ADD_EXTERNAL, EXT18)));
    d.extend(ext(false, 0, pair(ADD_EXTERNAL, FAR))); // DecimalsRangeExceeded
    d.extend(ext(false, 1, pair(ADD_EXTERNAL, 9))); // emergency admin: InsufficientPrivilege
    d.extend(ext(
        false,
        0,
        pair_fee(SET_CEILING, EXT6, Permill::from_percent(60)),
    ));
    d.extend(ext(
        false,
        0,
        pair_fee(SET_CEILING, EXT18, Permill::from_percent(40)),
    ));
    d.extend(ext(
        false,
        0,
        pair_fee(SET_MINTING_FEE, EXT6, Permill::from_percent(1)),
    ));
    d.extend(ext(
        false,
        0,
        pair_fee(SET_REDEMPTION_FEE, EXT6, Permill::from_percent(2)),
    ));
    d.extend(ext(
        false,
        0,
        pair_fee(SET_MINTING_FEE, EXT18, Permill::from_parts(500)),
    ));
    d.extend(ext(
        false,
        0,
        pair_fee(SET_REDEMPTION_FEE, 9, Permill::from_percent(1)),
    )); // AssetNotApproved
        // Mint and redeem in both decimal directions, plus error paths.
    let five = Permill::from_percent(5);
    d.extend(ext(false, 1, swap(MINT, EXT6, 1_000 * 1_000_000, five)));
    d.extend(ext(false, 2, swap(MINT, EXT18, 50 * 10u128.pow(18), five)));
    d.extend(ext(
        false,
        1,
        swap(MINT, EXT6, 1_000 * 1_000_000, Permill::zero()),
    )); // FeeTooHigh
    d.extend(ext(false, 1, swap(MINT, EXT6, 1, five))); // below minimum
    d.extend(ext(false, 1, swap(MINT, FAR, 1_000, five))); // UnsupportedAsset
    d.extend(ext(true, 1, swap(REDEEM, EXT6, 400 * 10u128.pow(12), five)));
    d.extend(ext(
        false,
        2,
        swap(REDEEM, EXT18, 10 * 10u128.pow(12), five),
    ));
    d.extend(ext(
        false,
        2,
        swap(REDEEM, EXT6, 10_000 * 10u128.pow(12), five),
    )); // InsufficientReserve
        // Circuit breaker by the emergency admin.
    d.extend(ext(false, 1, status(EXT6, MINTING_DISABLED)));
    d.extend(ext(false, 1, swap(MINT, EXT6, 1_000 * 1_000_000, five))); // MintingStopped
    d.extend(ext(false, 1, swap(REDEEM, EXT6, 10 * 10u128.pow(12), five)));
    d.extend(ext(false, 1, status(EXT6, ALL_DISABLED)));
    d.extend(ext(false, 1, swap(REDEEM, EXT6, 10 * 10u128.pow(12), five))); // AllSwapsStopped
    d.extend(ext(false, 0, status(EXT6, ALL_ENABLED)));
    // Debt ceiling.
    d.extend(ext(
        false,
        0,
        psm(SET_MAX_DEBT, &|a| (INTERNAL, 1_000u128).encode_to(a)),
    ));
    d.extend(ext(false, 1, swap(MINT, EXT6, 1_000 * 1_000_000, five))); // ExceedsMaxPsmDebt
    d.extend(ext(
        false,
        0,
        psm(SET_MAX_DEBT, &|a| (INTERNAL, 10u128.pow(30)).encode_to(a)),
    ));
    // Removals with debt outstanding, then admin rotation.
    d.extend(ext(false, 0, pair(REMOVE_EXTERNAL, EXT18))); // AssetHasDebt
    d.extend(ext(false, 0, psm(REMOVE_PSM, &|a| INTERNAL.encode_to(a)))); // PsmHasDebt
    d.extend(ext(
        false,
        0,
        psm(SET_EMERGENCY_ADMIN, &move |a| {
            (INTERNAL, signed(2)).encode_to(a);
        }),
    ));
    d.extend(ext(
        false,
        0,
        psm(SET_FULL_ADMIN, &move |a| (INTERNAL, signed(4)).encode_to(a)),
    ));
    d.extend(ext(false, 0, pair_fee(SET_MINTING_FEE, EXT6, five))); // old admin: BadOrigin
    d.extend(ext(
        false,
        4,
        pair_fee(SET_MINTING_FEE, EXT6, Permill::zero()),
    ));
    // A second PSM on genesis asset 9 (owned by account 0), removed at once.
    d.extend(ext(
        true,
        0,
        psm(CREATE_PSM, &move |a| {
            9u32.encode_to(a);
            signed(0).encode_to(a);
            signed(0).encode_to(a);
            account(0).encode_to(a);
            1_000_000u128.encode_to(a);
            1u128.encode_to(a);
        }),
    ));
    d.extend(ext(false, 0, psm(REMOVE_PSM, &|a| 9u32.encode_to(a))));
    d
}

/// Pre-encoded argument bytes, appended verbatim (no length prefix).
struct RawArgs(Vec<u8>);

impl Encode for RawArgs {
    fn encode_to<T: codec::Output + ?Sized>(&self, dest: &mut T) {
        dest.write(&self.0);
    }
}

/// `pallet_psm::Pallet::psm_account`: blake2-256 of
/// `(PalletId::TYPE_ID, PsmPalletId, internal_asset)`, i.e. `(b"modl", b"py/pegsm", id)`.
fn pallet_psm_account(internal_asset: u32) -> AccountId {
    let entropy = (
        *b"modl",
        frame_support::PalletId(*b"py/pegsm"),
        internal_asset,
    )
        .using_encoded(sp_crypto_hashing::blake2_256);
    entropy.into()
}

// ─── Scheduler ───────────────────────────────────────────────────────────────
//
// Coverage: pallet-scheduler at 735/841 lines never executed; only the agenda
// service path used by Democracy enactment ran. `ScheduleOrigin` is Root, so
// a batch of scheduler calls is enacted through Democracy: periodic tasks, a
// named task that fails and is retried, a large call stored as a preimage,
// cancellations, and error paths. Then blocks advance so the agenda runs.

fn scheduler_via_root() -> Vec<u8> {
    use kitchensink_runtime::Scheduler;
    const SCHEDULE: u8 = 0;
    const SCHEDULE_NAMED: u8 = 2;
    const CANCEL_NAMED: u8 = 3;
    const SCHEDULE_AFTER: u8 = 4;
    const SCHEDULE_NAMED_AFTER: u8 = 5;
    const SET_RETRY_NAMED: u8 = 7;
    const CANCEL_RETRY_NAMED: u8 = 9;
    type Period = Option<(u32, u32)>;

    let after = |after: u32, periodic: Period, priority: u8, call: RuntimeCall| {
        raw_call::<Scheduler>(SCHEDULE_AFTER, &(after, periodic, priority, call))
    };
    let named_after = |id: u8, after: u32, periodic: Period, priority: u8, call: RuntimeCall| {
        raw_call::<Scheduler>(
            SCHEDULE_NAMED_AFTER,
            &([id; 32], after, periodic, priority, call),
        )
    };
    // Fails when dispatched (no referendum 99), so retries kick in.
    let failing =
        RuntimeCall::Democracy(pallet_democracy::Call::cancel_referendum { ref_index: 99 });
    // Over 128 bytes encoded: the scheduler stores it via the preimage pallet.
    let big = RuntimeCall::System(frame_system::Call::remark_with_event {
        remark: vec![7; 300],
    });

    let setup = RuntimeCall::Utility(pallet_utility::Call::force_batch {
        calls: vec![
            after(1, Some((2, 3)), 0, remark(1)),
            named_after(1, 2, None, 255, failing.clone()),
            raw_call::<Scheduler>(SET_RETRY_NAMED, &([1u8; 32], 2u8, 1u32)),
            named_after(2, 3, Some((1, 2)), 10, failing.clone()),
            raw_call::<Scheduler>(SET_RETRY_NAMED, &([2u8; 32], 1u8, 2u32)),
            raw_call::<Scheduler>(CANCEL_RETRY_NAMED, &[2u8; 32]),
            named_after(3, 10, None, 1, remark(3)),
            raw_call::<Scheduler>(CANCEL_NAMED, &[3u8; 32]),
            raw_call::<Scheduler>(CANCEL_NAMED, &[9u8; 32]), // NotFound
            named_after(1, 4, None, 0, remark(4)),           // FailedToSchedule (name taken)
            after(2, None, 128, big),
            after(3, None, 0, failing),
            // Absolute block in the past: TargetBlockNumberInPast.
            raw_call::<Scheduler>(SCHEDULE, &(1u32, None::<(u32, u32)>, 0u8, remark(5))),
            raw_call::<Scheduler>(
                SCHEDULE_NAMED,
                &([5u8; 32], 1u32, None::<(u32, u32)>, 0u8, remark(6)),
            ),
            // A scheduled task that itself schedules (nested Root dispatch).
            after(1, None, 0, after(1, None, 0, remark(8))),
        ],
    });
    let mut d = Vec::new();
    enact_as_root(&mut d, 0, &setup);
    advance_blocks(&mut d, 12);
    d
}

// ─── Vesting ─────────────────────────────────────────────────────────────────
//
// Coverage: pallet-vesting at 302/333 lines never executed in lib.rs. The
// harness filters `vested_transfer`, so no schedule ever exists. Root
// (`force_vested_transfer`) creates several schedules, including invalid ones,
// then the beneficiaries vest, merge schedules and hit the vesting lock.

fn vesting_schedules() -> Vec<u8> {
    use pallet_vesting::{Call as V, VestingInfo};
    let vesting = |c: V<kitchensink_runtime::Runtime>| RuntimeCall::Vesting(c);
    let force = |to: u8, locked: u128, per_block: u128, start: u32| {
        vesting(V::force_vested_transfer {
            source: lookup(0),
            target: lookup(to),
            schedule: VestingInfo::new(locked, per_block, start),
        })
    };
    let setup = RuntimeCall::Utility(pallet_utility::Call::force_batch {
        calls: vec![
            force(3, 1_000 * DOLLARS, 10 * DOLLARS, 1),
            force(3, 2_000 * DOLLARS, DOLLARS, 20),
            force(3, 500 * DOLLARS, 500 * DOLLARS, 0), // fully vested next block
            force(4, 1_000 * DOLLARS, 100 * DOLLARS, 5),
            force(4, 300 * DOLLARS, 3 * DOLLARS, 2),
            force(2, 1_000 * DOLLARS, 0, 1), // InvalidScheduleParams
            force(2, DOLLARS, DOLLARS, 1),   // AmountLow
            vesting(V::force_remove_vesting_schedule {
                target: lookup(4),
                schedule_index: 1,
            }),
            vesting(V::force_remove_vesting_schedule {
                target: lookup(4),
                schedule_index: 7, // InvalidScheduleParams
            }),
        ],
    });
    let mut d = Vec::new();
    enact_as_root(&mut d, 0, &setup);
    d.extend(ext(false, 3, vesting(V::vest {})));
    d.extend(ext(false, 1, vesting(V::vest_other { target: lookup(4) })));
    d.extend(ext(false, 2, vesting(V::vest {}))); // NotVesting
    d.extend(ext(
        false,
        3,
        vesting(V::merge_schedules {
            schedule1_index: 0,
            schedule2_index: 1,
        }),
    ));
    d.extend(ext(
        false,
        3,
        vesting(V::merge_schedules {
            schedule1_index: 0,
            schedule2_index: 0,
        }),
    ));
    d.extend(ext(
        false,
        3,
        vesting(V::merge_schedules {
            schedule1_index: 0,
            schedule2_index: 9,
        }),
    ));
    // Spending into the vesting lock fails, a small transfer succeeds.
    d.extend(ext(
        false,
        3,
        RuntimeCall::Balances(pallet_balances::Call::transfer_allow_death {
            dest: lookup(1),
            value: 9_999_000 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        4,
        RuntimeCall::Balances(pallet_balances::Call::transfer_keep_alive {
            dest: lookup(1),
            value: DOLLARS,
        }),
    ));
    advance_blocks(&mut d, 6);
    d.extend(ext(false, 4, vesting(V::vest {})));
    d.extend(ext(false, 2, vesting(V::vest_other { target: lookup(3) })));
    advance_blocks(&mut d, 3);
    d
}

// ─── RankedPolls (pallet-referenda Instance2) ───────────────────────────────
//
// Coverage: pallet-referenda at 529/616 lines never executed. The harness
// drops every `Referenda::submit` and any submit with a Root proposal origin,
// and the only track (0) maps from Root alone. Track origins are a dynamic
// parameter, so Root maps `Signed(2)` and `Signed(3)` to track 0; ranked
// members then submit, deposit, vote and let referenda prepare, queue (track 0
// has max_deciding 1), confirm, enact and time out.

fn ranked_polls_referenda() -> Vec<u8> {
    use frame_support::traits::schedule::DispatchTime;
    use kitchensink_runtime::{dynamic_params::referenda, OriginCaller, RuntimeParameters};
    use pallet_referenda::Call as R;
    type Polls = R<kitchensink_runtime::Runtime, pallet_referenda::Instance2>;
    let polls = |c: Polls| RuntimeCall::RankedPolls(c);
    let ranked = |c: pallet_ranked_collective::Call<kitchensink_runtime::Runtime>| {
        RuntimeCall::RankedCollective(c)
    };
    let signed = |who: u8| OriginCaller::system(frame_system::RawOrigin::Signed(account(who)));

    let origins = RuntimeParameters::Referenda(referenda::Parameters::Origins(
        referenda::Origins,
        Some(frame_support::BoundedVec::truncate_from(vec![
            (OriginCaller::system(frame_system::RawOrigin::Root), 0),
            (signed(2), 0),
            (signed(3), 0),
        ])),
    ));
    let setup = RuntimeCall::Utility(pallet_utility::Call::force_batch {
        calls: vec![
            raw_call::<kitchensink_runtime::Parameters>(0, &origins),
            ranked(pallet_ranked_collective::Call::add_member { who: lookup(1) }),
            ranked(pallet_ranked_collective::Call::add_member { who: lookup(2) }),
            ranked(pallet_ranked_collective::Call::add_member { who: lookup(3) }),
            ranked(pallet_ranked_collective::Call::promote_member { who: lookup(1) }),
            ranked(pallet_ranked_collective::Call::promote_member { who: lookup(1) }),
        ],
    });
    let submit = |who: u8, call: &RuntimeCall, after: u32| {
        polls(R::submit {
            proposal_origin: Box::new(signed(who)),
            proposal: inline(call),
            enactment_moment: DispatchTime::After(after),
        })
    };
    let vote = |poll: u32, aye: bool| ranked(pallet_ranked_collective::Call::vote { poll, aye });
    let metadata = b"ranked poll 1".to_vec();

    let mut d = Vec::new();
    enact_as_root(&mut d, 0, &setup);
    // #0: passes and is enacted as Signed(2).
    d.extend(ext(false, 2, submit(2, &remark(20), 1)));
    // #1: queued behind #0, then rejected.
    d.extend(ext(false, 3, submit(3, &remark(21), 2)));
    // #2: never gets a decision deposit, times out undecided eventually.
    d.extend(ext(
        false,
        2,
        submit(
            2,
            &RuntimeCall::Balances(pallet_balances::Call::transfer_keep_alive {
                dest: lookup(4),
                value: DOLLARS,
            }),
            1,
        ),
    ));
    // Unmapped origin: BadTrack (well, NoTrack).
    d.extend(ext(false, 4, submit(4, &remark(22), 1)));
    d.extend(ext(false, 3, polls(R::place_decision_deposit { index: 0 })));
    d.extend(ext(false, 2, polls(R::place_decision_deposit { index: 1 })));
    d.extend(ext(false, 2, polls(R::place_decision_deposit { index: 1 }))); // HasDeposit
    d.extend(ext(
        false,
        0,
        RuntimeCall::Preimage(pallet_preimage::Call::note_preimage {
            bytes: metadata.clone(),
        }),
    ));
    d.extend(ext(
        false,
        3,
        polls(R::set_metadata {
            index: 1,
            maybe_hash: Some(BlakeTwo256::hash(&metadata)),
        }),
    ));
    d.extend(ext(false, 1, vote(0, true)));
    d.extend(ext(false, 2, vote(0, true)));
    d.extend(ext(false, 3, vote(0, true)));
    d.extend(ext(false, 4, vote(0, true))); // NotMember
    d.extend(ext(false, 1, vote(1, false)));
    d.extend(ext(false, 2, vote(1, false)));
    d.extend(ext(false, 3, vote(1, true)));
    // Prepare (4) + confirm (2) + enactment, then #1 gets its turn.
    advance_blocks(&mut d, 8);
    d.extend(ext(false, 3, vote(1, false)));
    d.extend(ext(
        false,
        1,
        ranked(pallet_ranked_collective::Call::cleanup_poll {
            poll_index: 0,
            max: 10,
        }),
    ));
    d.extend(ext(
        false,
        3,
        polls(R::refund_decision_deposit { index: 0 }),
    ));
    d.extend(ext(
        false,
        2,
        polls(R::refund_submission_deposit { index: 0 }),
    ));
    advance_blocks(&mut d, 8);
    d.extend(ext(
        false,
        2,
        polls(R::refund_decision_deposit { index: 1 }),
    ));
    d.extend(ext(
        false,
        3,
        polls(R::set_metadata {
            index: 1,
            maybe_hash: None,
        }),
    ));
    advance_blocks(&mut d, 2);
    d
}

// ─── Broker regions ──────────────────────────────────────────────────────────
//
// Coverage: broker dispatchable_impls 420/524 and tick_impls 324/330 lines
// never executed in the corpus. Root configures short regions, reserves and
// leases cores and starts sales; then buyers partition, interlace, assign,
// pool, transfer and renew regions, and blocks advance through sale rotations
// so `do_tick` commits timeslices, processes the pool and revenue.

/// Timeslice at which regions bought in the first sale of `broker_regions`
/// begin (determined by the block in which the Root batch is enacted).
const BROKER_REGION_BEGIN: u32 = 6;

fn broker_regions() -> Vec<u8> {
    use pallet_broker::{
        Call as B, ConfigRecord, CoreAssignment, CoreMask, Finality, RegionId, ScheduleItem,
    };
    use sp_runtime::Perbill;
    let broker = |c: B<kitchensink_runtime::Runtime>| RuntimeCall::Broker(c);
    let region = |begin: u32, core: u16, mask: CoreMask| RegionId { begin, core, mask };
    let full = CoreMask::complete();
    let lo = CoreMask::from_chunk(0, 40);
    let hi = CoreMask::from_chunk(40, 80);
    let b = BROKER_REGION_BEGIN;

    let setup = RuntimeCall::Utility(pallet_utility::Call::force_batch {
        calls: vec![
            broker(B::configure {
                config: ConfigRecord {
                    advance_notice: 2,
                    interlude_length: 1,
                    leadin_length: 1,
                    region_length: 3,
                    ideal_bulk_proportion: Perbill::from_percent(50),
                    limit_cores_offered: None,
                    renewal_bump: Perbill::from_percent(10),
                    contribution_timeout: 3,
                },
            }),
            broker(B::reserve {
                workload: frame_support::BoundedVec::truncate_from(vec![ScheduleItem {
                    mask: full,
                    assignment: CoreAssignment::Pool,
                }]),
            }),
            broker(B::set_lease {
                task: 1000,
                until: 30,
            }),
            broker(B::start_sales {
                end_price: DOLLARS,
                extra_cores: 3,
            }),
        ],
    });
    let mut d = Vec::new();
    enact_as_root(&mut d, 0, &setup);
    advance_blocks(&mut d, 2); // interlude
                               // Cores 0 (reservation) and 1 (lease) are not for sale: 2, 3, 4 are.
    for who in [1u8, 2, 3] {
        d.extend(ext(
            false,
            who,
            broker(B::purchase {
                price_limit: 1_000 * DOLLARS,
            }),
        ));
    }
    d.extend(ext(
        false,
        4,
        broker(B::purchase {
            price_limit: 1_000 * DOLLARS,
        }),
    )); // SoldOut
    d.extend(ext(
        false,
        1,
        broker(B::partition {
            region_id: region(b, 2, full),
            pivot: 1,
        }),
    ));
    d.extend(ext(
        false,
        1,
        broker(B::interlace {
            region_id: region(b + 1, 2, full),
            pivot: lo,
        }),
    ));
    d.extend(ext(
        false,
        1,
        broker(B::assign {
            region_id: region(b, 2, full),
            task: 2000,
            finality: Finality::Provisional,
        }),
    ));
    d.extend(ext(
        false,
        1,
        broker(B::pool {
            region_id: region(b + 1, 2, lo),
            payee: account(1),
            finality: Finality::Final,
        }),
    ));
    d.extend(ext(
        false,
        1,
        broker(B::transfer {
            region_id: region(b + 1, 2, hi),
            new_owner: account(4),
        }),
    ));
    d.extend(ext(
        false,
        4,
        broker(B::assign {
            region_id: region(b + 1, 2, hi),
            task: 3000,
            finality: Finality::Final,
        }),
    ));
    d.extend(ext(
        false,
        2,
        broker(B::pool {
            region_id: region(b, 3, full),
            payee: account(2),
            finality: Finality::Final,
        }),
    ));
    d.extend(ext(
        false,
        3,
        broker(B::assign {
            region_id: region(b, 4, full),
            task: 4000,
            finality: Finality::Final,
        }),
    ));
    d.extend(ext(
        false,
        4,
        broker(B::purchase_credit {
            amount: 10 * DOLLARS,
            beneficiary: account(4),
        }),
    ));
    advance_blocks(&mut d, 6);
    d.extend(ext(false, 3, broker(B::renew { core: 4 })));
    d.extend(ext(false, 1, broker(B::renew { core: 2 })));
    d.extend(ext(
        false,
        2,
        broker(B::purchase {
            price_limit: 1_000 * DOLLARS,
        }),
    ));
    d.extend(ext(
        false,
        1,
        broker(B::claim_revenue {
            region_id: region(b + 1, 2, lo),
            max_timeslices: 5,
        }),
    ));
    d.extend(ext(
        false,
        2,
        broker(B::claim_revenue {
            region_id: region(b, 3, full),
            max_timeslices: 5,
        }),
    ));
    advance_blocks(&mut d, 10);
    d.extend(ext(
        false,
        1,
        broker(B::drop_region {
            region_id: region(b, 2, full),
        }),
    ));
    d.extend(ext(
        false,
        2,
        broker(B::drop_contribution {
            region_id: region(b, 3, full),
        }),
    ));
    d.extend(ext(false, 3, broker(B::drop_history { when: b })));
    d.extend(ext(
        false,
        3,
        broker(B::drop_renewal {
            core: 4,
            when: b + 3,
        }),
    ));
    advance_blocks(&mut d, 4);
    d
}

// ─── Whitelist deferred dispatch + TxPause ───────────────────────────────────
//
// Coverage: whitelist 15% (the deferred / relayer dispatch path never ran) and
// tx-pause 29% (pause/unpause never succeeded). Root defers two calls by
// dispatching them before they are whitelisted, whitelists them, and signed
// relayers then dispatch them. TxPause pauses a call, which is then filtered,
// and unpauses it.
fn whitelist_deferred_tx_pause() -> Vec<u8> {
    use pallet_whitelist::Call as W;
    let wl = |c: W<kitchensink_runtime::Runtime>| RuntimeCall::Whitelist(c);
    // pallet-tx-pause is not a direct dependency: build its calls from their
    // encoding (call 0 = pause, 1 = unpause; the name is two bounded byte vecs).
    let pause = |pallet: &[u8], call: &[u8]| {
        raw_call::<kitchensink_runtime::TxPause>(0, &(pallet.to_vec(), call.to_vec()))
    };
    let unpause = |pallet: &[u8], call: &[u8]| {
        raw_call::<kitchensink_runtime::TxPause>(1, &(pallet.to_vec(), call.to_vec()))
    };
    let witness = Weight::from_parts(1_000_000_000, 100_000);
    // Dispatched by hash (needs a preimage) and by value.
    let by_hash = RuntimeCall::System(frame_system::Call::remark_with_event {
        remark: b"whitelisted".to_vec(),
    });
    let by_value = RuntimeCall::Balances(pallet_balances::Call::force_transfer {
        source: lookup(1),
        dest: lookup(3),
        value: 5 * DOLLARS,
    });
    let never_whitelisted = RuntimeCall::System(frame_system::Call::remark {
        remark: b"not whitelisted".to_vec(),
    });
    let encoded = by_hash.encode();
    let len = u32::try_from(encoded.len()).expect("fits");
    let hash_of = |c: &RuntimeCall| BlakeTwo256::hash(&c.encode());
    let (h_hash, h_value, h_never) = (
        hash_of(&by_hash),
        hash_of(&by_value),
        hash_of(&never_whitelisted),
    );
    let dispatch = |hash| {
        wl(W::dispatch_whitelisted_call {
            call_hash: hash,
            call_encoded_len: len,
            call_weight_witness: witness,
        })
    };
    let with_preimage = |c: &RuntimeCall| {
        wl(W::dispatch_whitelisted_call_with_preimage {
            call: Box::new(c.clone()),
        })
    };
    let paused = || {
        RuntimeCall::Balances(pallet_balances::Call::transfer_allow_death {
            dest: lookup(4),
            value: DOLLARS,
        })
    };

    let mut d = Vec::new();
    d.extend(ext(
        false,
        1,
        RuntimeCall::Preimage(pallet_preimage::Call::note_preimage { bytes: encoded }),
    ));
    // A relayer before anything is deferred: DeferredDispatchNotFound.
    d.extend(ext(false, 2, dispatch(h_hash)));
    let unpause_all = RuntimeCall::Utility(pallet_utility::Call::force_batch {
        calls: vec![
            unpause(b"Balances", b"transfer_allow_death"),
            unpause(b"Balances", b"transfer_allow_death"),
            unpause(b"Identity", b"set_identity"),
        ],
    });
    let setup = RuntimeCall::Utility(pallet_utility::Call::force_batch {
        calls: vec![
            // Not whitelisted yet: both are deferred, the second deferral fails.
            dispatch(h_hash),
            with_preimage(&by_value),
            dispatch(h_hash),
            dispatch(h_never),
            wl(W::whitelist_call { call_hash: h_hash }),
            wl(W::whitelist_call { call_hash: h_value }),
            wl(W::whitelist_call { call_hash: h_value }),
            wl(W::remove_whitelisted_call { call_hash: h_never }),
            pause(b"Balances", b"transfer_allow_death"),
            pause(b"Balances", b"transfer_allow_death"),
            pause(b"Balances", b"transfer_keep_alive"),
            pause(b"Identity", b"set_identity"),
            pause(b"TxPause", b"pause"),
            // A second democracy referendum would need another index: schedule
            // the unpause instead (as Root, a few blocks after enactment).
            raw_call::<kitchensink_runtime::Scheduler>(
                4,
                &(6u32, None::<(u32, u32)>, 0u8, unpause_all),
            ),
        ],
    });
    enact_as_root(&mut d, 0, &setup);
    // Relayers dispatch the deferred, whitelisted calls.
    d.extend(ext(false, 2, dispatch(h_hash)));
    d.extend(ext(false, 3, with_preimage(&by_value)));
    // Already dispatched (whitelist and deferral cleaned up).
    d.extend(ext(false, 2, dispatch(h_hash)));
    d.extend(ext(false, 3, with_preimage(&by_value)));
    // Deferred but never whitelisted.
    d.extend(ext(false, 4, dispatch(h_never)));
    d.extend(ext(
        false,
        4,
        wl(W::remove_deferred_dispatch { call_hash: h_never }),
    ));
    d.extend(ext(
        false,
        4,
        wl(W::remove_deferred_dispatch { call_hash: h_hash }),
    ));
    // Paused call is filtered, also when batched.
    d.extend(ext(false, 1, paused()));
    d.extend(ext(
        false,
        1,
        RuntimeCall::Utility(pallet_utility::Call::batch {
            calls: vec![paused()],
        }),
    ));
    advance_blocks(&mut d, 6);
    d.extend(ext(false, 1, paused()));
    advance_blocks(&mut d, 1);
    d
}
