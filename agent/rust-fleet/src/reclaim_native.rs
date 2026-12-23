//! Native reclaim (Phase 3): Rust construction/signing/pricing/submit of
//! computeChannel timeout(5) / expire_force_open(11) / finalize(4)
//! extrinsics, replacing reclaim-timeout.mjs when the per-agent flag
//! state/reclaim_native_mode says so (node|shadow|native, default node).
//! Shadow = construct+sign+price natively, Node bridge still submits;
//! native = Rust submits via author_submitExtrinsic HTTPS. Any
//! pre-submit native error (spec/tx/genesis pin mismatch, RPC failure,
//! storage decode mismatch, keystore unlock/address mismatch) falls
//! back to the Node bridge for that run (caller logs loudly), provided
//! nothing was submitted yet this run. Guard refusals (fee budget,
//! deadline, not-ours, submitted_unknown <1h) are decisions, not
//! errors: no fallback, Node would decide identically.
//!
//! Chain facts pinned from live metadata 14 Dec 2026 (Phase 3
//! prototype, byte-parity vs @polkadot/api, 5 vectors): pallet
//! ComputeChannel=103, spec 1014058 (pin updated 22 Dec 2026 #123:
//! live chain metadata via @polkadot/api on wowo — spec 1014058,
//! tx 2, genesis unchanged, ComputeChannel pallet 103, calls
//! finalize=4/timeout=5/expire_force_open=11, signed extensions
//! CheckNonZeroSender..CheckMetadataHash unchanged; SDK 0.18.0
//! runtime-compatibility.js: "1014058 ... existing call encodings
//! and transaction version 2 are unchanged. Signed extension
//! layout and transaction version 2 are unchanged"), tx_version 2, genesis below,
//! signed extensions CheckNonZeroSender..CheckMetadataHash(mode
//! Disabled), mortal era period 512 anchored at finalized head, tip 0,
//! nonce = system_accountNextIndex (Node bridge defaults, matched).
//! A runtime upgrade changing spec/tx version fails closed to Node
//! until indices/extensions are re-validated and vectors regenerated.
//!
//! Channel storage (metadata type 826, read live 14 Dec 2026):
//! Channels: Blake2_128Concat(H256) -> Channel { agent, miner,
//! model_hash, measured_root: [u8;32] each, precision: u8 enum,
//! enclave_key, agent_key: [u8;32], escrow: u128, sla {max_turns,
//! max_duration, reattest_every: u32}, nonce: u64, opened_at,
//! last_attested_at: u32, state: ChannelState, transcript_ref:
//! Option<DataRef>, weights_pin: Option<H256>, locked_compute_consumed:
//! u128 }; ChannelState: 0 Open, 1 Settling{final_root H256,
//! claimed_gn u128, challenge_end u32}, 2 Closed, 3 PendingAck{
//! ack_deadline u32}. Decode is strict (exact length incl. tail
//! options); parity-tested against Node channels(id).toJSON() raw
//! vectors for the 4 live escrow-locked friend channels.
//!
//! Guards ported 1:1 from reclaim-timeout.mjs: known-channel only,
//! agent == ours, state branch (Open+past opened_at+max_duration ->
//! timeout; PendingAck past ack_deadline -> expire_force_open;
//! Settling past challenge_end -> finalize; Closed -> drop), fee
//! quoted on the exact signed bytes via payment_queryInfo, cumulative
//! budget (below-3: min(1.0, 0.85*free); funded >=3: timeout-scaled
//! reserve cap, see budget_cap) incl. dispatch-error fees, balance
//! unknown refuses, max 3 submits/run, dedup vs reclaimed_channels,
//! submitted_unknown <1h no-resubmit, merge-on-write state files.
//! submitted_unknown (+tx hash, nonce, era expiry, pre-state) is
//! recorded BEFORE author_submitExtrinsic returns; unknown outcomes
//! are never blind-retried and resolve by channel-state / account
//! nonce / finalized-head-vs-era-expiry on later cycles. One
//! nonce-too-low/stale submit error refetches accountNextIndex once
//! and rebuilds (era anchor unchanged).
//!
//! Secrets: keystore unlock reuses keystore::unlock_serialized
//! (process-global lock, scrubbed password, SigningKey zeroizes on
//! drop); derived address must match the agent address or the native
//! path refuses and falls back. Signature/extrinsic bytes are never
//! logged (tx hash + call + fee only); the signed extrinsic travels
//! in the curl stdin body via Transport::post_json, never argv.

use crate::config::AgentConfig;
use crate::http::Transport;
use crate::keystore;
use crate::util::{atomic_write_str, date_utc, iso_utc, now_epoch, parse_iso};
use blake2::{Blake2b, Blake2b512, Digest};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

pub const SPEC_VERSION: u32 = 1014058;
pub const TX_VERSION: u32 = 2;
pub const GENESIS_HEX: &str =
    "918abd58fb16306b30ef3886514cfaebffecb4de43e82b6f8ec4795c43cfd800";
pub const PALLET: u8 = 103;
pub const CALL_FINALIZE: u8 = 4;
pub const CALL_TIMEOUT: u8 = 5;
pub const CALL_EXPIRE_FORCE_OPEN: u8 = 11;
pub const ERA_PERIOD: u64 = 512;
pub const MAX_PER_RUN: usize = 3;
pub const UNKNOWN_DEDUP_SECS: i64 = 3600;
/// Finalized head must pass era_expiry + this margin before an
/// unconsumed-nonce unknown is declared expired-unlanded.
pub const ERA_EXPIRY_MARGIN: u64 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReclaimMode {
    Node,
    Shadow,
    Native,
}
impl ReclaimMode {
    pub fn parse(s: &str) -> Option<ReclaimMode> {
        match s.trim().to_lowercase().as_str() {
            "node" => Some(ReclaimMode::Node),
            "shadow" => Some(ReclaimMode::Shadow),
            "native" => Some(ReclaimMode::Native),
            _ => None,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            ReclaimMode::Node => "node",
            ReclaimMode::Shadow => "shadow",
            ReclaimMode::Native => "native",
        }
    }
}
/// state/reclaim_native_mode wins over env FLOP_RECLAIM_MODE; absent/
/// invalid => Node (default until shadow/canary), mirroring faucet.
pub fn resolve_mode(flag_file: Option<&str>, env: Option<&str>) -> ReclaimMode {
    flag_file
        .and_then(ReclaimMode::parse)
        .or_else(|| env.and_then(ReclaimMode::parse))
        .unwrap_or(ReclaimMode::Node)
}

// ---------- SCALE / hashing primitives (hand-rolled, zero new crates)

pub fn compact_encode(mut n: u128) -> Vec<u8> {
    if n < 64 {
        return vec![(n as u8) << 2];
    }
    if n < 16_384 {
        return (((n as u16) << 2) | 1).to_le_bytes().to_vec();
    }
    if n < 1 << 30 {
        return (((n as u32) << 2) | 2).to_le_bytes().to_vec();
    }
    let mut bytes = Vec::new();
    while n > 0 {
        bytes.push((n & 0xff) as u8);
        n >>= 8;
    }
    let mut out = vec![(((bytes.len() - 4) as u8) << 2) | 3];
    out.extend_from_slice(&bytes);
    out
}

pub fn era_encode_mortal(period: u64, current: u64) -> Vec<u8> {
    let period = period.next_power_of_two().clamp(4, 1 << 16);
    let phase = current % period;
    let quantize = (period >> 12).max(1);
    let quantized = phase / quantize * quantize;
    let encoded = ((quantized / quantize) << 4) | (period.trailing_zeros() as u64 - 1);
    (encoded as u16).to_le_bytes().to_vec()
}

pub fn blake2b_256(data: &[u8]) -> [u8; 32] {
    let mut h = Blake2b::<blake2::digest::consts::U32>::new();
    h.update(data);
    h.finalize().into()
}
fn blake2_128(data: &[u8]) -> [u8; 16] {
    let mut h = Blake2b::<blake2::digest::consts::U16>::new();
    h.update(data);
    h.finalize().into()
}

/// xxHash64 (seeded) — needed only for twox128 storage prefixes.
fn xxh64(data: &[u8], seed: u64) -> u64 {
    const P1: u64 = 0x9E37_79B1_85EB_CA87;
    const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
    const P3: u64 = 0x1656_67B1_9E37_79F9;
    const P4: u64 = 0x85EB_CA77_C2B2_AE63;
    const P5: u64 = 0x27D4_EB2F_1656_67C5;
    let round = |mut acc: u64, input: u64| {
        acc = acc.wrapping_add(input.wrapping_mul(P2));
        acc = acc.rotate_left(31);
        acc.wrapping_mul(P1)
    };
    let len = data.len() as u64;
    let mut i = 0usize;
    let mut h: u64;
    if data.len() >= 32 {
        let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = seed.wrapping_add(P2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(P1);
        while i + 32 <= data.len() {
            let rd = |j: usize| u64::from_le_bytes(data[j..j + 8].try_into().unwrap());
            v1 = round(v1, rd(i));
            v2 = round(v2, rd(i + 8));
            v3 = round(v3, rd(i + 16));
            v4 = round(v4, rd(i + 24));
            i += 32;
        }
        h = v1.rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18));
        for v in [v1, v2, v3, v4] {
            h ^= round(0, v);
            h = h.wrapping_mul(P1).wrapping_add(P4);
        }
    } else {
        h = seed.wrapping_add(P5);
    }
    h = h.wrapping_add(len);
    while i + 8 <= data.len() {
        let k = round(0, u64::from_le_bytes(data[i..i + 8].try_into().unwrap()));
        h ^= k;
        h = h.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        i += 8;
    }
    if i + 4 <= data.len() {
        h ^= (u32::from_le_bytes(data[i..i + 4].try_into().unwrap()) as u64).wrapping_mul(P1);
        h = h.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        i += 4;
    }
    while i < data.len() {
        h ^= (data[i] as u64).wrapping_mul(P5);
        h = h.rotate_left(11).wrapping_mul(P1);
        i += 1;
    }
    h ^= h >> 33;
    h = h.wrapping_mul(P2);
    h ^= h >> 29;
    h = h.wrapping_mul(P3);
    h ^= h >> 32;
    h
}

pub fn twox128(data: &[u8]) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&xxh64(data, 0).to_le_bytes());
    out[8..].copy_from_slice(&xxh64(data, 1).to_le_bytes());
    out
}

pub fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.strip_prefix("0x").unwrap_or(s);
    if s.len() % 2 != 0 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}
fn hex32(s: &str) -> Option<[u8; 32]> {
    hex_decode(s)?.try_into().ok()
}

/// SS58 prefix-42 decode with checksum verification.
pub fn ss58_decode_42(addr: &str) -> Option<[u8; 32]> {
    let raw = bs58::decode(addr).into_vec().ok()?;
    if raw.len() != 35 || raw[0] != 42 {
        return None;
    }
    let mut h = Blake2b512::new();
    h.update(b"SS58PRE");
    h.update(&raw[..33]);
    let hash = h.finalize();
    if hash[..2] != raw[33..35] {
        return None;
    }
    raw[1..33].try_into().ok()
}

// ---------- storage keys + decode

pub fn channels_storage_key(channel_id: &[u8; 32]) -> String {
    let mut k = Vec::with_capacity(32 + 16 + 32);
    k.extend(twox128(b"ComputeChannel"));
    k.extend(twox128(b"Channels"));
    k.extend(blake2_128(channel_id));
    k.extend(channel_id);
    format!("0x{}", hex_encode(&k))
}
pub fn account_storage_key(pubkey: &[u8; 32]) -> String {
    let mut k = Vec::with_capacity(32 + 16 + 32);
    k.extend(twox128(b"System"));
    k.extend(twox128(b"Account"));
    k.extend(blake2_128(pubkey));
    k.extend(pubkey);
    format!("0x{}", hex_encode(&k))
}
pub fn next_fee_multiplier_key() -> String {
    let mut k = Vec::with_capacity(32);
    k.extend(twox128(b"TransactionPayment"));
    k.extend(twox128(b"NextFeeMultiplier"));
    format!("0x{}", hex_encode(&k))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelState {
    Open,
    Settling { challenge_end: u32 },
    Closed,
    PendingAck { ack_deadline: u32 },
}
impl ChannelState {
    pub fn label(&self) -> &'static str {
        match self {
            ChannelState::Open => "open",
            ChannelState::Settling { .. } => "settling",
            ChannelState::Closed => "closed",
            ChannelState::PendingAck { .. } => "pendingAck",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub agent: [u8; 32],
    pub miner: [u8; 32],
    pub escrow: u128,
    pub max_turns: u32,
    pub max_duration: u32,
    pub reattest_every: u32,
    pub nonce: u64,
    pub opened_at: u32,
    pub last_attested_at: u32,
    pub state: ChannelState,
}
impl Channel {
    pub fn escrow_flop(&self) -> f64 {
        self.escrow as f64 / 1e18
    }
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.i..self.i + n)?;
        self.i += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn u128(&mut self) -> Option<u128> {
        Some(u128::from_le_bytes(self.take(16)?.try_into().ok()?))
    }
    fn arr32(&mut self) -> Option<[u8; 32]> {
        self.take(32)?.try_into().ok()
    }
}

/// Strict Channel decode: any layout drift (unknown variant, trailing
/// bytes, truncated tail options) returns None -> caller falls back
/// to Node rather than guessing guard fields.
pub fn decode_channel(raw: &[u8]) -> Option<Channel> {
    let mut r = Reader { b: raw, i: 0 };
    let agent = r.arr32()?;
    let miner = r.arr32()?;
    let _model_hash = r.arr32()?;
    let _measured_root = r.arr32()?;
    let precision = r.u8()?;
    if precision > 5 {
        return None;
    }
    let _enclave_key = r.arr32()?;
    let _agent_key = r.arr32()?;
    let escrow = r.u128()?;
    let max_turns = r.u32()?;
    let max_duration = r.u32()?;
    let reattest_every = r.u32()?;
    let nonce = r.u64()?;
    let opened_at = r.u32()?;
    let last_attested_at = r.u32()?;
    let state = match r.u8()? {
        0 => ChannelState::Open,
        1 => {
            let _final_root = r.arr32()?;
            let _claimed_gn = r.u128()?;
            ChannelState::Settling {
                challenge_end: r.u32()?,
            }
        }
        2 => ChannelState::Closed,
        3 => ChannelState::PendingAck {
            ack_deadline: r.u32()?,
        },
        _ => return None,
    };
    // transcript_ref: Option<DataRef{commitment H256, provider_id u8,
    // retention enum u8}>
    match r.u8()? {
        0 => {}
        1 => {
            let _commitment = r.arr32()?;
            let _provider_id = r.u8()?;
            if r.u8()? > 1 {
                return None;
            }
        }
        _ => return None,
    }
    // weights_pin: Option<H256>
    match r.u8()? {
        0 => {}
        1 => {
            let _pin = r.arr32()?;
        }
        _ => return None,
    }
    let _locked_compute_consumed = r.u128()?;
    if r.i != raw.len() {
        return None;
    }
    Some(Channel {
        agent,
        miner,
        escrow,
        max_turns,
        max_duration,
        reattest_every,
        nonce,
        opened_at,
        last_attested_at,
        state,
    })
}

/// System.Account decode: (nonce, free). AccountInfo = nonce,
/// consumers, providers, sufficients (u32 x4), data { free, reserved,
/// frozen, flags: u128 x4 }. Only nonce+free are guard inputs.
pub fn decode_account(raw: &[u8]) -> Option<(u32, u128)> {
    if raw.len() < 16 + 16 {
        return None;
    }
    let nonce = u32::from_le_bytes(raw[0..4].try_into().ok()?);
    let free = u128::from_le_bytes(raw[16..32].try_into().ok()?);
    Some((nonce, free))
}

// ---------- extrinsic construction (Phase 3 prototype, parity vectors)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReclaimCall {
    Timeout,
    ExpireForceOpen,
    Finalize,
}
impl ReclaimCall {
    pub fn index(&self) -> u8 {
        match self {
            ReclaimCall::Timeout => CALL_TIMEOUT,
            ReclaimCall::ExpireForceOpen => CALL_EXPIRE_FORCE_OPEN,
            ReclaimCall::Finalize => CALL_FINALIZE,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            ReclaimCall::Timeout => "timeout",
            ReclaimCall::ExpireForceOpen => "expireForceOpen",
            ReclaimCall::Finalize => "finalize",
        }
    }
}

pub struct SignedExtrinsic {
    pub bytes: Vec<u8>,
    pub hash: [u8; 32],
}

/// Build+sign one reclaim extrinsic. `sign` is the unlocked pair's
/// ed25519 sign; payload = call || era || compact(nonce) ||
/// compact(tip=0) || 0x00 (metadata-hash Disabled) || spec u32le ||
/// tx_version u32le || genesis || mortality_hash || 0x00 (implicit
/// None). Reclaim payload is 112B mortal, so the >256B hash rule
/// never fires; implemented anyway for correctness.
pub fn build_extrinsic(
    pubkey: &[u8; 32],
    sign: &dyn Fn(&[u8]) -> [u8; 64],
    call: ReclaimCall,
    channel_id: &[u8; 32],
    nonce: u32,
    era_current: u64,
    mortality_hash: &[u8; 32],
) -> SignedExtrinsic {
    let genesis = hex32(GENESIS_HEX).unwrap();
    let mut call_bytes = vec![PALLET, call.index()];
    call_bytes.extend(channel_id);
    let mut explicit = era_encode_mortal(ERA_PERIOD, era_current);
    explicit.extend(compact_encode(nonce as u128));
    explicit.extend(compact_encode(0));
    explicit.push(0); // CheckMetadataHash mode Disabled
    let mut payload = call_bytes.clone();
    payload.extend(&explicit);
    payload.extend(SPEC_VERSION.to_le_bytes());
    payload.extend(TX_VERSION.to_le_bytes());
    payload.extend(genesis);
    payload.extend(mortality_hash);
    payload.push(0); // implicit Option<metadata hash>: None
    let message = if payload.len() > 256 {
        blake2b_256(&payload).to_vec()
    } else {
        payload
    };
    let signature = sign(&message);
    let mut body = vec![0x84u8, 0x00]; // signed V4, MultiAddress::Id
    body.extend(pubkey);
    body.push(0); // MultiSignature::Ed25519
    body.extend(signature);
    body.extend(&explicit);
    body.extend(&call_bytes);
    let mut bytes = compact_encode(body.len() as u128);
    bytes.extend(&body);
    let hash = blake2b_256(&bytes);
    SignedExtrinsic { bytes, hash }
}

// ---------- pure guards

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Submit(ReclaimCall),
    Skip(String),
    Drop(String),
}

/// State/deadline/ownership decision (fee budget checked separately
/// after pricing, exactly like the Node bridge's feeOk).
pub fn decide(ch: &Channel, our_pubkey: &[u8; 32], head: u64) -> Decision {
    if &ch.agent != our_pubkey {
        return Decision::Skip(format!(
            "agent is not ours: {}",
            keystore::ss58_encode(42, &ch.agent)
        ));
    }
    match ch.state {
        ChannelState::Closed => Decision::Drop("channel closed".into()),
        ChannelState::PendingAck { ack_deadline } => {
            if head <= ack_deadline as u64 {
                Decision::Skip(format!(
                    "pendingAck until {ack_deadline}, head {head}"
                ))
            } else {
                Decision::Submit(ReclaimCall::ExpireForceOpen)
            }
        }
        ChannelState::Settling { challenge_end } => {
            if head < challenge_end as u64 {
                Decision::Skip(format!(
                    "challenge window until {challenge_end}, head {head}"
                ))
            } else {
                Decision::Submit(ReclaimCall::Finalize)
            }
        }
        ChannelState::Open => {
            let timeout_at = ch.opened_at as u64 + ch.max_duration as u64;
            if head <= timeout_at {
                Decision::Skip(format!(
                    "not past timeout yet (head {head} <= {timeout_at})"
                ))
            } else {
                Decision::Submit(ReclaimCall::Timeout)
            }
        }
    }
}

/// Cumulative reclaim fee budget cap (16 Dec 2026 fix, MISTAKES
/// #69): the old flat min(1.0, 0.85*free) made automatic refund
/// impossible for funded agents at high multiplier — agent-06 sat
/// on a stranded channel at 100x with quoted timeout fee 1.35
/// refused by the 1.0 cap, while the spend reserve already scaled
/// to cover exactly this fee. Funded (free>=3): cap =
/// min(0.85*free, max(1.2, 0.015016*mult)) — the same
/// timeout-scaled reserve the open path holds back (1.5016 at
/// 100x), never above it. Below-3 / below-1: unchanged
/// min(1.0, 0.85*free), so a ~0.08 wallet still only reclaims at
/// its affordable dip (fee <=0.85*balance, threshold
/// 0.85*bal/0.015016 x). No subsidy: each agent pays its own fee.
pub fn budget_cap(free: f64, mult: Option<f64>) -> f64 {
    if free >= 3.0 {
        let scaled = (0.015016 * mult.unwrap_or(0.0)).max(1.2);
        scaled.min(free * 0.85)
    } else {
        1.0f64.min(free * 0.85)
    }
}
/// Cumulative fee budget check, dispatch-error fees included by
/// the caller in fees_spent. Unknown balance refuses.
/// Relief budget when parked escrow is known (repo-owner
/// report §2.1/§6.2): the old below-3 cap min(1.0, 0.85*free)
/// blocked reclaim exactly when free was small but parked
/// escrow was large. When parked >> fee, allow fee up to
/// 0.99*free — recovering 4.374 for a 0.15 fee is obviously
/// worth spending almost all free balance. Fee cap vs
/// recovered: cumulative reclaim fees never exceed 50% of the
/// parked escrow being recovered (paying 1.35 to recover 0.6
/// waits for a dip / passive timeout instead). Unknown parked
/// amount keeps the base budget unchanged.
pub fn budget_cap_parked(free: f64, mult: Option<f64>, parked: Option<f64>) -> f64 {
    let base = budget_cap(free, mult);
    match parked.filter(|p| p.is_finite() && *p > 0.0) {
        // Relief may exceed the below-3 base cap, but a funded
        // wallet never exceeds its timeout-scaled reserve cap.
        Some(p) if free >= 3.0 => base.min(0.5 * p),
        Some(p) => (0.99 * free).min(0.5 * p),
        None => base,
    }
}
pub fn budget_ok_parked(
    fees_spent: f64,
    fee_flop: f64,
    free_flop: Option<f64>,
    mult: Option<f64>,
    parked: Option<f64>,
) -> bool {
    match free_flop {
        Some(free) if fee_flop > 0.0 && fee_flop.is_finite() => {
            fees_spent + fee_flop <= budget_cap_parked(free, mult, parked)
        }
        _ => false,
    }
}

/// Partial-reclaim budget (#123): the old cumulative rule
/// fees_spent+fee <= 0.5*THIS channel's escrow blocked a second
/// channel that itself passed the per-channel 50% cap (fee 0.4 +
/// fee 0.4 vs cap 0.5 on escrow 1.0 each) — all-or-nothing per
/// run beyond the cap's intent. Correct rule, same 50% economics:
/// (a) per-channel fee <= 50% of THIS escrow (never net-negative
/// on a channel), (b) cumulative fees <= 50% of escrow recovered
/// so far this run + this channel, (c) cumulative fees <= balance
/// cap (funded timeout-scaled reserve; below-3 relief 0.99*free).
/// Channels failing (a) are skipped; passing channels still submit.
pub fn budget_ok_partial(
    fees_spent: f64,
    fee_flop: f64,
    free_flop: Option<f64>,
    mult: Option<f64>,
    escrow_flop: f64,
    recovered_escrow: f64,
) -> bool {
    let Some(free) = free_flop.filter(|f| f.is_finite() && *f >= 0.0) else {
        return false;
    };
    if !(fee_flop > 0.0 && fee_flop.is_finite() && escrow_flop > 0.0 && escrow_flop.is_finite()) {
        return false;
    }
    if fee_flop > 0.5 * escrow_flop {
        return false; // per-channel cap: never pay >50% of this escrow
    }
    let balance_cap = if free >= 3.0 {
        budget_cap(free, mult)
    } else {
        0.99 * free
    };
    fees_spent + fee_flop <= balance_cap
        && fees_spent + fee_flop <= 0.5 * (recovered_escrow.max(0.0) + escrow_flop)
}

/// Operator recovery-state text (#123): state the REAL blocker.
/// The old text claimed "reclaim affordable ... auto-submit"
/// whenever fee <= 0.99*free, while the per-channel 50% cap
/// correctly blocked every submit (fee ~1.50 > 50% of each escrow
/// at 100x) — submitted=0 looked like a stuck system. Cap itself
/// is unchanged; only the explanation is fixed.
pub fn recovery_state_text(
    parked_count: usize,
    parked_total: f64,
    escrows: &[f64],
    free: Option<f64>,
    fee_est: Option<f64>,
    mult: Option<f64>,
    earliest_deadline_utc: Option<String>,
) -> String {
    if parked_count == 0 {
        return "no parked escrow".to_string();
    }
    let (Some(b), Some(f)) = (free, fee_est) else {
        return format!(
            "parked {parked_total:.6} FLOP in {parked_count} channel(s); balance/fee unknown — waiting for fresh reads"
        );
    };
    let known: Vec<f64> = escrows.iter().copied().filter(|e| *e > 0.0 && e.is_finite()).collect();
    let deadline = earliest_deadline_utc
        .map(|d| format!("; earliest channel deadline {d}"))
        .unwrap_or_default();
    if known.is_empty() {
        return format!(
            "parked {parked_total:.6} FLOP in {parked_count} channel(s); per-channel escrow unknown — reclaim scan enriches amounts before any submit{deadline}"
        );
    }
    let largest = known.iter().copied().fold(0.0f64, f64::max);
    let smallest = known.iter().copied().fold(f64::INFINITY, f64::min);
    let cap_largest = 0.5 * largest;
    // Dip triggers from fee coeff: fee(mult) ~= 0.015016*mult.
    let dip_first = cap_largest / 0.015016;
    let dip_all = (0.5 * smallest) / 0.015016;
    let passing = known.iter().filter(|e| f <= 0.5 * **e).count();
    let mult_s = mult.map(|m| format!("{m:.0}x")).unwrap_or_else(|| "unknown".into());
    if passing > 0 && f <= 0.99 * b {
        format!(
            "reclaim affordable for {passing}/{parked_count} channel(s): fee_est {f:.6} <= 50% cap of passing escrow(s) (largest {largest:.6}, cap {cap_largest:.6}) at {mult_s}; auto-submit passing channels per cycle/hourly (partial reclaim; rest wait for dip <= {dip_all:.0}x){deadline}"
        )
    } else if passing == 0 {
        format!(
            "reclaim blocked by per-channel 50% cap (correct, not stuck): fee_est {f:.6} at {mult_s} > 50% of every parked escrow (largest {largest:.6}, cap {cap_largest:.6}; parked {parked_total:.6} in {parked_count} channel(s), free {b:.6}); submitted=0 expected until fee dip: first channel <= {dip_first:.0}x, all channels <= {dip_all:.0}x{deadline}"
        )
    } else {
        format!(
            "reclaim blocked: fee_est {f:.6} > free {b:.6} at {mult_s} ({passing}/{parked_count} channel(s) pass per-channel 50% cap, largest cap {cap_largest:.6}); needs balance/refill or dip (first <= {dip_first:.0}x, all <= {dip_all:.0}x){deadline}"
        )
    }
}
/// Enrich a known_channels entry from the on-chain channel
/// read: escrow amount + opened/deadline blocks, so recovery
/// state (parked amount, deadline) is visible without a chain
/// read (dashboard/reclaim_queue). Existing wall-clock
/// opened_at/deadline_at from session recording are kept.
pub fn enrich_known_entry(entry: &Value, ch: &Channel) -> Value {
    let mut e = if entry.is_object() {
        entry.clone()
    } else {
        json!({"id": entry.as_str().unwrap_or("")})
    };
    if let Some(obj) = e.as_object_mut() {
        obj.insert("escrowFlop".into(), json!(ch.escrow_flop()));
        obj.insert("opened_block".into(), json!(ch.opened_at));
        obj.insert("max_duration".into(), json!(ch.max_duration));
        obj.insert(
            "deadline_block".into(),
            json!(ch.opened_at as u64 + ch.max_duration as u64),
        );
        obj.insert("channel_state".into(), json!(ch.state.label()));
    }
    e
}
pub fn budget_ok(fees_spent: f64, fee_flop: f64, free_flop: Option<f64>) -> bool {
    budget_ok_mult(fees_spent, fee_flop, free_flop, None)
}
pub fn budget_ok_mult(
    fees_spent: f64,
    fee_flop: f64,
    free_flop: Option<f64>,
    mult: Option<f64>,
) -> bool {
    match free_flop {
        Some(free) if fee_flop > 0.0 && fee_flop.is_finite() => {
            fees_spent + fee_flop <= budget_cap(free, mult)
        }
        _ => false,
    }
}

/// Per-channel deterministic dispatch/validation error ledger
/// (state/reclaim_dispatch_errors.json, shared with the Node
/// bridge): {channel_id: {count, last_error_at, state, error}}.
/// Cooldown escalates 1h -> 6h -> 24h; after 3 deterministic
/// errors in the same channel state, stop submitting for that
/// channel until its on-chain state changes (retrying the same
/// call in the same state only burns fees). A state change
/// resets the count.
pub fn reclaim_error_cooldown_secs(count: u32) -> i64 {
    match count {
        0 => 0,
        1 => 3600,
        2 => 6 * 3600,
        _ => 24 * 3600,
    }
}
pub fn reclaim_error_gate(entry: Option<&Value>, channel_state: &str, now: i64) -> Option<String> {
    let e = entry?;
    let count = e.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    if count == 0 {
        return None;
    }
    let recorded_state = e.get("state").and_then(|v| v.as_str()).unwrap_or("");
    if !recorded_state.is_empty() && recorded_state != channel_state {
        return None; // state changed: eligible again, count resets
    }
    let last = e.get("last_error_at").and_then(crate::util::json_f64).unwrap_or(0.0) as i64;
    let cooldown = reclaim_error_cooldown_secs(count);
    if now - last < cooldown {
        return Some(format!(
            "dispatch-error cooldown: {} deterministic error(s), {}s left (state {})",
            count,
            cooldown - (now - last),
            channel_state
        ));
    }
    if count >= 3 {
        return Some(format!(
            "dispatch-error stop: {} deterministic errors in state {} — waiting for state change",
            count, channel_state
        ));
    }
    None
}
/// Record one deterministic error; returns the new count. A
/// different channel state than recorded resets to 1.
pub fn record_reclaim_error(
    ledger: &mut serde_json::Map<String, Value>,
    id: &str,
    channel_state: &str,
    error: &str,
    now: i64,
) -> u32 {
    let prev = ledger.get(id);
    let prev_count = prev
        .and_then(|e| e.get("count"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let prev_state = prev
        .and_then(|e| e.get("state"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let count = if prev_state == channel_state { prev_count + 1 } else { 1 };
    ledger.insert(
        id.to_string(),
        json!({
            "count": count,
            "last_error_at": now,
            "state": channel_state,
            "error": error.chars().take(200).collect::<String>(),
        }),
    );
    count
}
fn read_error_ledger(agent: &AgentConfig) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(agent.state_dir().join("reclaim_dispatch_errors.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}
fn write_error_ledger(
    agent: &AgentConfig,
    ledger: &serde_json::Map<String, Value>,
    removed: &BTreeSet<String>,
) {
    // Merge-on-write: keep entries other runs wrote for channels
    // this run did not touch; explicit removals (success) win.
    let mut disk = read_error_ledger(agent);
    for id in removed {
        disk.remove(id);
    }
    for (k, v) in ledger {
        if !removed.contains(k) {
            disk.insert(k.clone(), v.clone());
        }
    }
    let _ = atomic_write_str(
        &agent.state_dir().join("reclaim_dispatch_errors.json"),
        &serde_json::to_string_pretty(&Value::Object(disk)).unwrap_or_else(|_| "{}".into()),
    );
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnknownResolution {
    /// Channel gone/closed/state-changed: reclaim landed.
    Included,
    /// Era expired, nonce never consumed: extrinsic never landed.
    ExpiredUnlanded,
    /// Nonce consumed, channel unchanged, era expired: dispatch error
    /// (or another tx consumed the nonce and ours expired). Fee was
    /// already counted at submit; keep tracking, clear the unknown.
    DispatchErrorOrOther,
    StillUnknown,
}

pub fn resolve_unknown(
    pre_state: &str,
    entry_nonce: Option<u32>,
    era_expiry: Option<u64>,
    account_nonce: Option<u32>,
    channel: Option<&Channel>,
    finalized_head: u64,
) -> UnknownResolution {
    match channel {
        None => return UnknownResolution::Included, // storage gone
        Some(ch) => {
            if ch.state == ChannelState::Closed
                || (!pre_state.is_empty() && ch.state.label() != pre_state)
            {
                return UnknownResolution::Included;
            }
        }
    }
    let (Some(nonce), Some(expiry)) = (entry_nonce, era_expiry) else {
        // Legacy Node-written unknown (no nonce/era recorded): only
        // the 1h dedup + state change above can resolve it.
        return UnknownResolution::StillUnknown;
    };
    if finalized_head <= expiry + ERA_EXPIRY_MARGIN {
        return UnknownResolution::StillUnknown;
    }
    match account_nonce {
        Some(acct) if acct > nonce => UnknownResolution::DispatchErrorOrOther,
        Some(acct) if acct == nonce => UnknownResolution::ExpiredUnlanded,
        // acct < nonce means our nonce was never the next one (another
        // tx is still pending ahead) or reads disagree: stay unknown.
        _ => UnknownResolution::StillUnknown,
    }
}

// ---------- RPC seam

#[derive(Debug, Clone)]
pub struct RpcError {
    pub msg: String,
    /// True when no definitive chain answer arrived (transport/HTTP).
    pub transport: bool,
}
impl RpcError {
    fn rpc(msg: String) -> RpcError {
        RpcError {
            msg: sanitize(&msg),
            transport: false,
        }
    }
    fn transport(msg: String) -> RpcError {
        RpcError {
            msg: sanitize(&msg),
            transport: true,
        }
    }
    pub fn is_stale_nonce(&self) -> bool {
        let m = self.msg.to_lowercase();
        m.contains("stale")
            || m.contains("nonce too low")
            || m.contains("invalidtransaction::stale")
            || m.contains("priority is too low")
            || m.contains("already imported")
    }
    /// Definitive pre-submit validation rejection: extrinsic never
    /// entered the pool, no fee burned, unknown record can be removed.
    pub fn is_definite_validation(&self) -> bool {
        if self.transport {
            return false;
        }
        let m = self.msg.to_lowercase();
        m.contains("invalidtransaction")
            || m.contains("bad signature")
            || m.contains("insufficient")
            || m.contains("payment")
            || m.contains("exhaustsresources")
            || m.contains("exhausted")
            || m.contains("bad mandatory")
            || m.contains("unknowntransaction")
    }
}

/// Strip long hex runs (extrinsic/signature echoes) from error text.
fn sanitize(s: &str) -> String {
    let mut out = String::new();
    let mut run = String::new();
    for c in s.chars() {
        if c.is_ascii_hexdigit() {
            run.push(c);
        } else {
            if run.len() > 16 {
                out.push_str("<hex>");
            } else {
                out.push_str(&run);
            }
            run.clear();
            out.push(c);
        }
    }
    if run.len() > 16 {
        out.push_str("<hex>");
    } else {
        out.push_str(&run);
    }
    out.chars().take(200).collect()
}

pub trait Rpc {
    fn call(&self, method: &str, params: Value) -> Result<Value, RpcError>;
}

pub struct HttpRpc<'a> {
    pub url: String,
    pub transport: &'a dyn Transport,
}
impl Rpc for HttpRpc<'_> {
    fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        let resp = self
            .transport
            .post_json(&self.url, &body, 20)
            .ok_or_else(|| RpcError::transport(format!("{method}: transport failure")))?;
        if resp.status != 200 && resp.status != 0 {
            return Err(RpcError::transport(format!(
                "{method}: http {}",
                resp.status
            )));
        }
        let v = resp
            .json()
            .ok_or_else(|| RpcError::transport(format!("{method}: bad json response")))?;
        if let Some(err) = v.get("error") {
            let msg = err
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("rpc error");
            let data = err
                .get("data")
                .map(|d| d.to_string())
                .unwrap_or_default();
            return Err(RpcError::rpc(format!("{method}: {msg} {data}")));
        }
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    }
}

/// wss:// RPC config -> https:// JSON-RPC endpoint (same host serves
/// both, verified Phase 3 prototype).
pub fn https_rpc_url(rpc_url: &str) -> String {
    if let Some(rest) = rpc_url.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = rpc_url.strip_prefix("ws://") {
        format!("http://{rest}")
    } else {
        rpc_url.to_string()
    }
}

fn parse_u64_hex(v: &Value) -> Option<u64> {
    let s = v.as_str()?;
    u64::from_str_radix(s.strip_prefix("0x")?, 16).ok()
}
fn parse_u128_amount(v: &Value) -> Option<u128> {
    match v {
        Value::String(s) => {
            if let Some(h) = s.strip_prefix("0x") {
                u128::from_str_radix(h, 16).ok()
            } else {
                s.parse().ok()
            }
        }
        Value::Number(n) => n.as_u64().map(|x| x as u128),
        _ => None,
    }
}

// ---------- run

pub struct ReclaimRun {
    pub lines: Vec<String>,
    pub constructions: usize,
    pub submitted: usize,
    /// Pre-submit native error with nothing submitted: caller runs
    /// the Node bridge for this run instead.
    pub fallback: Option<String>,
}

fn read_json_array(path: &PathBuf) -> Vec<Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}
fn entry_id(e: &Value) -> Option<String> {
    match e {
        Value::String(s) => Some(s.clone()),
        _ => e.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()),
    }
}
fn append_log(agent: &AgentConfig, file_prefix: &str, row: Value) {
    let path = agent
        .log_dir()
        .join(format!("{file_prefix}-{}.log", date_utc(now_epoch())));
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{row}");
    }
}

/// Merge-on-write both state files (Node bridge B5-1 parity): keep
/// everything on disk except ids this run dropped/submitted; add this
/// run's new reclaimed entries (dedup by id+status).
fn merge_write(
    agent: &AgentConfig,
    known_at_start: &[Value],
    kept: &[Value],
    new_reclaimed: &[Value],
    remove_reclaimed_ids: &BTreeSet<String>,
) {
    let state = agent.state_dir();
    let mut disk_reclaimed = read_json_array(&state.join("reclaimed_channels.json"));
    if !remove_reclaimed_ids.is_empty() {
        disk_reclaimed.retain(|r| {
            !(entry_id(r)
                .map(|id| remove_reclaimed_ids.contains(&id))
                .unwrap_or(false)
                && r.get("status").and_then(|s| s.as_str()) == Some("submitted_unknown"))
        });
    }
    for r in new_reclaimed {
        let rid = entry_id(r);
        let rstatus = r.get("status").and_then(|s| s.as_str());
        // Replace a submitted_unknown row for the same id with the
        // resolved row; never duplicate an identical id+status.
        disk_reclaimed.retain(|d| {
            !(entry_id(d) == rid
                && (d.get("status").and_then(|s| s.as_str()) == Some("submitted_unknown")
                    || d.get("status").and_then(|s| s.as_str()) == rstatus))
        });
        disk_reclaimed.push(r.clone());
    }
    let _ = atomic_write_str(
        &state.join("reclaimed_channels.json"),
        &serde_json::to_string_pretty(&disk_reclaimed).unwrap_or_else(|_| "[]".into()),
    );
    let kept_ids: BTreeSet<String> = kept.iter().filter_map(entry_id).collect();
    let known_ids: BTreeSet<String> = known_at_start.iter().filter_map(entry_id).collect();
    let disk_known = read_json_array(&state.join("known_channels.json"));
    let mut merged: Vec<Value> = disk_known
        .into_iter()
        .filter(|e| match entry_id(e) {
            Some(id) => !known_ids.contains(&id) || kept_ids.contains(&id),
            None => true,
        })
        .collect();
    for e in kept {
        if let Some(id) = entry_id(e) {
            if !merged.iter().any(|x| entry_id(x).as_deref() == Some(&id)) {
                merged.push(e.clone());
            }
        }
    }
    let _ = atomic_write_str(
        &state.join("known_channels.json"),
        &serde_json::to_string_pretty(&merged).unwrap_or_else(|_| "[]".into()),
    );
}

struct ChainHead {
    head: u64,
    finalized: u64,
    finalized_hash: [u8; 32],
    mult: Option<f64>,
}

fn fetch_chain(rpc: &dyn Rpc) -> Result<ChainHead, String> {
    // Runtime pin first: mismatch fails closed to Node, loud.
    let ver = rpc
        .call("state_getRuntimeVersion", json!([]))
        .map_err(|e| format!("runtime_version_rpc: {}", e.msg))?;
    let spec = ver.get("specVersion").and_then(|v| v.as_u64());
    let txv = ver.get("transactionVersion").and_then(|v| v.as_u64());
    if spec != Some(SPEC_VERSION as u64) || txv != Some(TX_VERSION as u64) {
        return Err(format!(
            "spec_pin_mismatch spec={spec:?} tx={txv:?} pinned {SPEC_VERSION}/{TX_VERSION}"
        ));
    }
    let genesis = rpc
        .call("chain_getBlockHash", json!([0]))
        .map_err(|e| format!("genesis_rpc: {}", e.msg))?;
    if genesis.as_str().map(|s| s.trim_start_matches("0x")) != Some(GENESIS_HEX) {
        return Err("genesis_pin_mismatch".into());
    }
    let header = rpc
        .call("chain_getHeader", json!([]))
        .map_err(|e| format!("head_rpc: {}", e.msg))?;
    let head = header
        .get("number")
        .and_then(parse_u64_hex)
        .ok_or("head_decode")?;
    let fin_hash_v = rpc
        .call("chain_getFinalizedHead", json!([]))
        .map_err(|e| format!("finalized_rpc: {}", e.msg))?;
    let fin_hash_s = fin_hash_v.as_str().ok_or("finalized_decode")?.to_string();
    let finalized_hash = hex32(&fin_hash_s).ok_or("finalized_decode")?;
    let fin_header = rpc
        .call("chain_getHeader", json!([fin_hash_s]))
        .map_err(|e| format!("finalized_header_rpc: {}", e.msg))?;
    let finalized = fin_header
        .get("number")
        .and_then(parse_u64_hex)
        .ok_or("finalized_decode")?;
    let mult = rpc
        .call("state_getStorage", json!([next_fee_multiplier_key()]))
        .ok()
        .and_then(|v| v.as_str().and_then(hex_decode))
        .and_then(|b| {
            if b.len() >= 16 {
                Some(u128::from_le_bytes(b[..16].try_into().ok()?) as f64 / 1e18)
            } else {
                None
            }
        });
    Ok(ChainHead {
        head,
        finalized,
        finalized_hash,
        mult,
    })
}

fn fetch_channel(rpc: &dyn Rpc, id: &[u8; 32]) -> Result<Option<Channel>, String> {
    let v = rpc
        .call("state_getStorage", json!([channels_storage_key(id)]))
        .map_err(|e| format!("channel_rpc: {}", e.msg))?;
    match v.as_str() {
        None => Ok(None),
        Some(hex) => {
            let raw = hex_decode(hex).ok_or("channel_hex_decode")?;
            decode_channel(&raw)
                .map(Some)
                .ok_or_else(|| "channel_storage_decode_mismatch".to_string())
        }
    }
}

fn fetch_account(rpc: &dyn Rpc, pubkey: &[u8; 32]) -> Result<Option<(u32, u128)>, String> {
    let v = rpc
        .call("state_getStorage", json!([account_storage_key(pubkey)]))
        .map_err(|e| format!("account_rpc: {}", e.msg))?;
    match v.as_str() {
        None => Ok(None),
        Some(hex) => {
            let raw = hex_decode(hex).ok_or("account_hex_decode")?;
            decode_account(&raw)
                .map(Some)
                .ok_or_else(|| "account_storage_decode_mismatch".to_string())
        }
    }
}


// ---------- on-chain miner capacity (#106) ----------
// Authoritative alternative to the flopscan miner API, which 503s
// for hours: hwCalibration.benchmarkBurstCaps (miner cap) +
// computeChannel.minerCapacityReservationRate (per-session rate =
// flopscan session_cap_rate, verified exact live 20 Dec on 4 miners:
// 8519/10698/11829/7023) + minerCapacityReservations (reserved).
// Same Blake2_128Concat map pattern as Channels. SDK semantics
// (capacity-reservation.js): rate absent = whole cap; fits when
// cap live (lease 604800 blocks, +30 inclusion margin, no recovery
// pending) and reserved + rate <= cap and live reservations < 64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MinerCapacity {
    pub cap: u64,
    pub rate: u64,
    pub reserved: u64,
    pub live_reservations: usize,
    pub fits: bool,
    /// Blocks until the earliest live reservation lapses (#113:
    /// fits=false cool should track lease expiry, not flat 10m).
    pub next_lapse_blocks: Option<u64>,
}
fn miner_map_key(pallet: &[u8], item: &[u8], pubkey: &[u8; 32]) -> String {
    let mut k = Vec::with_capacity(32 + 16 + 32);
    k.extend(twox128(pallet));
    k.extend(twox128(item));
    k.extend(blake2_128(pubkey));
    k.extend(pubkey);
    format!("0x{}", hex_encode(&k))
}
pub fn decode_burst_cap(raw: &[u8]) -> Option<(u64, u32)> {
    // cap u64 | empirical u64 | tier u8 | version u32 | acceptedAt u32
    if raw.len() < 25 { return None; }
    let cap = u64::from_le_bytes(raw[0..8].try_into().ok()?);
    let accepted = u32::from_le_bytes(raw[21..25].try_into().ok()?);
    Some((cap, accepted))
}
pub fn decode_reservations(raw: &[u8], head: u64) -> Option<(u64, usize, Option<u64>)> {
    // compact len, entries: channelId 32 | rate u64 | lapsesAt u32
    if raw.is_empty() { return Some((0, 0, None)); }
    let (len, mut off) = match raw[0] & 0b11 {
        0 => ((raw[0] >> 2) as usize, 1),
        1 => {
            if raw.len() < 2 { return None; }
            ((u16::from_le_bytes(raw[0..2].try_into().ok()?) >> 2) as usize, 2)
        }
        2 => {
            if raw.len() < 4 { return None; }
            ((u32::from_le_bytes(raw[0..4].try_into().ok()?) >> 2) as usize, 4)
        }
        _ => return None,
    };
    let mut reserved: u64 = 0;
    let mut live = 0usize;
    let mut next_lapse: Option<u64> = None;
    for _ in 0..len {
        if raw.len() < off + 44 { return None; }
        let rate = u64::from_le_bytes(raw[off + 32..off + 40].try_into().ok()?);
        let lapses = u32::from_le_bytes(raw[off + 40..off + 44].try_into().ok()?) as u64;
        if lapses > head {
            reserved = reserved.saturating_add(rate);
            live += 1;
            let d = lapses - head;
            next_lapse = Some(next_lapse.map(|n| n.min(d)).unwrap_or(d));
        }
        off += 44;
    }
    Some((reserved, live, next_lapse))
}
pub fn read_miner_capacity(rpc: &dyn Rpc, miner: &str) -> Option<MinerCapacity> {
    let pubkey = ss58_decode_42(miner)?;
    let header = rpc.call("chain_getHeader", json!([])).ok()?;
    let head = parse_u64_hex(header.get("number")?)?;
    let get = |pallet: &[u8], item: &[u8]| -> Option<Option<Vec<u8>>> {
        let v = rpc.call("state_getStorage", json!([miner_map_key(pallet, item, &pubkey)])).ok()?;
        match v.as_str() {
            None => Some(None),
            Some(hex) => hex_decode(hex).map(Some),
        }
    };
    let (cap, accepted) = match get(b"HwCalibration", b"BenchmarkBurstCaps")? {
        Some(raw) => decode_burst_cap(&raw)?,
        None => (0, 0),
    };
    let recovery = get(b"HwCalibration", b"RecoveryRenewals")?.is_some();
    let rate = match get(b"ComputeChannel", b"MinerCapacityReservationRate")? {
        Some(raw) if raw.len() >= 8 => u64::from_le_bytes(raw[0..8].try_into().ok()?),
        Some(_) => return None,
        None => cap,
    };
    let (reserved, live, next_lapse_blocks) = match get(b"ComputeChannel", b"MinerCapacityReservations")? {
        Some(raw) => decode_reservations(&raw, head)?,
        None => (0, 0, None),
    };
    let cap_live = !recovery && cap > 0
        && head.saturating_add(30).saturating_sub(accepted as u64) < 604_800;
    let fits = cap_live && rate > 0 && reserved.saturating_add(rate) <= cap && live < 64;
    Some(MinerCapacity { cap: if cap_live { cap } else { 0 }, rate, reserved, live_reservations: live, fits, next_lapse_blocks })
}

/// Unlock once per run (global serializer inside keystore.rs).
/// Address mismatch refuses: never sign for another wallet.
fn unlock_agent(
    agent: &AgentConfig,
) -> Result<(keystore::UnlockedPair, u128), String> {
    let ks_text =
        std::fs::read_to_string(&agent.keystore).map_err(|_| "keystore_unreadable".to_string())?;
    let pw_raw = std::fs::read_to_string(&agent.password_file)
        .map_err(|_| "password_unreadable".to_string())?;
    let mut pw = keystore::js_trim(&pw_raw).to_string();
    if pw.is_empty() {
        return Err("password_empty".into());
    }
    let (pair, unlock_ms) = keystore::unlock_serialized(&ks_text, &mut pw)
        .map_err(|e| format!("unlock_failed_{e}"))?;
    if !agent.address.is_empty() && pair.address_ss58_42() != agent.address {
        return Err("keystore_address_mismatch".into());
    }
    Ok((pair, unlock_ms))
}

/// One native/shadow reclaim run. Caller holds known_channels flock
/// (+ wallet_tx flock) and decides Node-bridge execution from
/// mode/fallback. `poll_secs` bounds native inclusion polling
/// (0 in tests). Shadow never submits and never mutates state files.
pub fn run_reclaim_native(
    agent: &AgentConfig,
    rpc: &dyn Rpc,
    mode: ReclaimMode,
    poll_secs: u64,
) -> ReclaimRun {
    let shadow = mode == ReclaimMode::Shadow;
    let mut lines: Vec<String> = Vec::new();
    let mut constructions = 0usize;
    let mut submitted = 0usize;
    let known = read_json_array(&agent.state_dir().join("known_channels.json"));
    if known.is_empty() {
        return ReclaimRun {
            lines: vec!["reclaim: no known channels tracked".into()],
            constructions,
            submitted,
            fallback: None,
        };
    }
    let our_pubkey = match ss58_decode_42(&agent.address) {
        Some(p) => p,
        None => {
            return ReclaimRun {
                lines,
                constructions,
                submitted,
                fallback: Some("agent_address_decode".into()),
            }
        }
    };
    let chain = match fetch_chain(rpc) {
        Ok(c) => c,
        Err(why) => {
            return ReclaimRun {
                lines: vec![format!("reclaim-native: pre-submit error {why}")],
                constructions,
                submitted,
                fallback: Some(why),
            }
        }
    };
    let account = match fetch_account(rpc, &our_pubkey) {
        Ok(a) => a,
        Err(why) => {
            return ReclaimRun {
                lines,
                constructions,
                submitted,
                fallback: Some(why),
            }
        }
    };
    let mut free_flop: Option<f64> = account.map(|(_, free)| free as f64 / 1e18);
    let account_nonce: Option<u32> = account.map(|(n, _)| n);
    lines.push(format!(
        "reclaim-{}: head={} finalized={} feeMultiplier={} free={} known={}",
        mode.label(),
        chain.head,
        chain.finalized,
        chain
            .mult
            .map(|m| format!("{m:.2}x"))
            .unwrap_or_else(|| "unknown".into()),
        free_flop
            .map(|f| format!("{f:.6}"))
            .unwrap_or_else(|| "unknown".into()),
        known.len()
    ));

    let reclaimed = read_json_array(&agent.state_dir().join("reclaimed_channels.json"));
    let reclaimed_ids: BTreeSet<String> = reclaimed
        .iter()
        .filter(|r| {
            r.as_str().is_some()
                || r.get("status").and_then(|s| s.as_str()) != Some("submitted_unknown")
        })
        .filter_map(entry_id)
        .collect();
    let unknowns: Vec<Value> = reclaimed
        .iter()
        .filter(|r| r.get("status").and_then(|s| s.as_str()) == Some("submitted_unknown"))
        .cloned()
        .collect();

    let mut kept: Vec<Value> = Vec::new();
    let mut new_reclaimed: Vec<Value> = Vec::new();
    let mut remove_unknown_ids: BTreeSet<String> = BTreeSet::new();
    let mut fees_spent = 0.0f64;
    let mut recovered_escrow = 0.0f64; // #123 partial-reclaim aggregate
    let mut dispatch_errors = 0usize;
    let mut pair: Option<keystore::UnlockedPair> = None;
    let now = now_epoch();
    let mut error_ledger = read_error_ledger(agent);
    let mut error_ledger_removed: BTreeSet<String> = BTreeSet::new();
    let mut error_ledger_dirty = false;

    // Resolve prior submitted_unknown entries first (native only;
    // shadow leaves state to the Node bridge).
    let mut unresolved_unknown_ids: BTreeSet<String> = BTreeSet::new();
    for u in &unknowns {
        let Some(id) = entry_id(u) else { continue };
        if shadow {
            unresolved_unknown_ids.insert(id);
            continue;
        }
        let Some(id_bytes) = hex32(&id) else {
            unresolved_unknown_ids.insert(id);
            continue;
        };
        let ch = match fetch_channel(rpc, &id_bytes) {
            Ok(c) => c,
            Err(why) => {
                lines.push(format!(
                    "reclaim-native: unknown-resolve channel read failed {id}: {why} — keeping unknown"
                ));
                unresolved_unknown_ids.insert(id);
                continue;
            }
        };
        let res = resolve_unknown(
            u.get("pre_state").and_then(|s| s.as_str()).unwrap_or(""),
            u.get("nonce").and_then(|n| n.as_u64()).map(|n| n as u32),
            u.get("era_expiry").and_then(|n| n.as_u64()),
            account_nonce,
            ch.as_ref(),
            chain.finalized,
        );
        match res {
            UnknownResolution::Included => {
                let mut entry = u.clone();
                if let Some(o) = entry.as_object_mut() {
                    o.insert("status".into(), json!("included"));
                    o.insert("resolved_at_utc".into(), json!(iso_utc(now)));
                }
                new_reclaimed.push(entry);
                error_ledger.remove(&id);
                error_ledger_removed.insert(id.clone());
                error_ledger_dirty = true;
                lines.push(format!(
                    "reclaim-native: submitted_unknown resolved INCLUDED {id} (channel state changed/gone)"
                ));
                append_log(
                    agent,
                    "reclaim",
                    json!({"ts":iso_utc(now),"channel":id,"action":"native-unknown-resolved-included"}),
                );
            }
            UnknownResolution::ExpiredUnlanded | UnknownResolution::DispatchErrorOrOther => {
                remove_unknown_ids.insert(id.clone());
                if res == UnknownResolution::DispatchErrorOrOther {
                    // Deterministic dispatch error: count it toward
                    // the per-channel cooldown/stop ledger.
                    let state = ch.as_ref().map(|c| c.state.label()).unwrap_or("open");
                    let count = record_reclaim_error(
                        &mut error_ledger, &id, state, "dispatch_error_or_other", now);
                    error_ledger_removed.remove(&id);
                    error_ledger_dirty = true;
                    lines.push(format!(
                        "reclaim-native: dispatch-error ledger {id} count={count} state={state}"
                    ));
                }
                lines.push(format!(
                    "reclaim-native: submitted_unknown resolved {:?} {id} — keeping tracking, eligible again",
                    res
                ));
                append_log(
                    agent,
                    "reclaim",
                    json!({"ts":iso_utc(now),"channel":id,"action":"native-unknown-resolved-expired","resolution":format!("{res:?}")}),
                );
            }
            UnknownResolution::StillUnknown => {
                unresolved_unknown_ids.insert(id);
            }
        }
    }

    // Relief-budget denominator is THIS channel's chain escrow
    // only (19 Dec 2026 fix): aggregating all parked escrow let
    // other channels' escrow authorise a fee exceeding this
    // channel's escrow (1.356 fee vs 1.15 escrow, net -0.206).
    for entry in &known {
        let Some(id) = entry_id(entry) else { continue };
        let Some(id_bytes) = hex32(&id).filter(|_| id.len() == 66) else {
            lines.push(format!("reclaim-{}: drop {id} not a 64-hex id", mode.label()));
            if shadow {
                kept.push(entry.clone());
            }
            continue;
        };
        if reclaimed_ids.contains(&id) {
            lines.push(format!(
                "reclaim-{}: drop {id} already reclaimed (dedup)",
                mode.label()
            ));
            if shadow {
                kept.push(entry.clone());
            }
            continue;
        }
        if unresolved_unknown_ids.contains(&id) {
            let age = unknowns
                .iter()
                .find(|u| entry_id(u).as_deref() == Some(&id))
                .and_then(|u| u.get("at_utc").and_then(|s| s.as_str()))
                .and_then(parse_iso)
                .map(|t| now - t)
                .unwrap_or(i64::MAX);
            if age < UNKNOWN_DEDUP_SECS || !shadow {
                // Native: unresolved unknown blocks resubmit until
                // resolved (era expiry/state), not just 1h — a lost
                // extrinsic can still land inside its era.
                lines.push(format!(
                    "reclaim-{}: skip {id} previous reclaim inclusion unknown (age {age}s)",
                    mode.label()
                ));
                kept.push(entry.clone());
                continue;
            }
        }
        let ch = match fetch_channel(rpc, &id_bytes) {
            Ok(Some(c)) => c,
            Ok(None) => {
                lines.push(format!(
                    "reclaim-{}: drop {id} not a channel on-chain",
                    mode.label()
                ));
                if shadow {
                    kept.push(entry.clone());
                }
                continue;
            }
            Err(why) => {
                if submitted == 0 && constructions == 0 {
                    return ReclaimRun {
                        lines,
                        constructions,
                        submitted,
                        fallback: Some(why),
                    };
                }
                lines.push(format!(
                    "reclaim-{}: skip {id} channel read failed: {why}",
                    mode.label()
                ));
                kept.push(entry.clone());
                continue;
            }
        };
        let enriched = enrich_known_entry(entry, &ch);
        let entry = &enriched;
        let call = match decide(&ch, &our_pubkey, chain.head) {
            Decision::Submit(c) => c,
            Decision::Skip(why) => {
                lines.push(format!("reclaim-{}: skip {id} {why}", mode.label()));
                kept.push(entry.clone());
                continue;
            }
            Decision::Drop(why) => {
                lines.push(format!("reclaim-{}: drop {id} {why}", mode.label()));
                if shadow {
                    kept.push(entry.clone());
                }
                continue;
            }
        };
        // Deterministic dispatch-error cooldown/stop gate.
        if let Some(why) = reclaim_error_gate(
            error_ledger.get(&id), ch.state.label(), now_epoch())
        {
            lines.push(format!("reclaim-{}: skip {id} {why}", mode.label()));
            kept.push(entry.clone());
            continue;
        }
        if submitted >= MAX_PER_RUN || (shadow && constructions >= MAX_PER_RUN) {
            lines.push(format!(
                "reclaim-{}: skip {id} per-run cap of {MAX_PER_RUN} reached",
                mode.label()
            ));
            kept.push(entry.clone());
            continue;
        }
        // Construct + sign + price (shadow proof / native pre-submit).
        if pair.is_none() {
            match unlock_agent(agent) {
                Ok((p, unlock_ms)) => {
                    lines.push(format!(
                        "reclaim-{}: keystore unlocked unlock_ms={unlock_ms}",
                        mode.label()
                    ));
                    pair = Some(p);
                }
                Err(why) => {
                    if submitted == 0 {
                        return ReclaimRun {
                            lines,
                            constructions,
                            submitted,
                            fallback: Some(why),
                        };
                    }
                    lines.push(format!(
                        "reclaim-native: unlock failed after submits: {why} — stopping run"
                    ));
                    kept.push(entry.clone());
                    continue;
                }
            }
        }
        let next_index = match rpc.call(
            "system_accountNextIndex",
            json!([agent.address]),
        ) {
            Ok(v) => v.as_u64().map(|n| n as u32),
            Err(e) => {
                if submitted == 0 && constructions == 0 {
                    return ReclaimRun {
                        lines,
                        constructions,
                        submitted,
                        fallback: Some(format!("next_index_rpc: {}", e.msg)),
                    };
                }
                lines.push(format!(
                    "reclaim-{}: skip {id} next-index read failed: {}",
                    mode.label(),
                    e.msg
                ));
                kept.push(entry.clone());
                continue;
            }
        };
        let Some(base_nonce) = next_index else {
            lines.push(format!(
                "reclaim-{}: skip {id} next-index undecodable",
                mode.label()
            ));
            kept.push(entry.clone());
            continue;
        };
        let nonce = base_nonce + submitted as u32;
        let era_expiry = chain.finalized + ERA_PERIOD;
        let p = pair.as_ref().unwrap();
        let signed = build_extrinsic(
            &p.public_key,
            &|msg| p.sign(msg),
            call,
            &id_bytes,
            nonce,
            chain.finalized,
            &chain.finalized_hash,
        );
        let tx_hash = format!("0x{}", hex_encode(&signed.hash));
        let fee_flop = match rpc.call(
            "payment_queryInfo",
            json!([format!("0x{}", hex_encode(&signed.bytes))]),
        ) {
            Ok(v) => v
                .get("partialFee")
                .and_then(parse_u128_amount)
                .map(|f| f as f64 / 1e18),
            Err(e) => {
                if submitted == 0 && constructions == 0 {
                    return ReclaimRun {
                        lines,
                        constructions,
                        submitted,
                        fallback: Some(format!("payment_query_info_rpc: {}", e.msg)),
                    };
                }
                lines.push(format!(
                    "reclaim-{}: skip {id} fee quote failed: {}",
                    mode.label(),
                    e.msg
                ));
                kept.push(entry.clone());
                continue;
            }
        };
        constructions += 1;
        let budget = fee_flop.map(|f| {
            budget_ok_partial(fees_spent, f, free_flop, chain.mult, ch.escrow_flop(), recovered_escrow)
        });
        if shadow {
            let row = json!({
                "ts": iso_utc(now), "channel": id, "action": "shadow-construct",
                "call": call.label(), "txHash": tx_hash, "nonce": nonce,
                "era_expiry": era_expiry, "head": chain.head,
                "finalized": chain.finalized,
                "feeFlop": fee_flop, "freeFlop": free_flop,
                "budget_ok": budget, "mult": chain.mult,
                "escrowFlop": ch.escrow_flop(), "state": ch.state.label(),
            });
            append_log(agent, "reclaim-shadow", row);
            lines.push(format!(
                "reclaim-shadow: construct {} {id} tx={tx_hash} nonce={nonce} fee={} budget_ok={:?} (Node still submits/refuses)",
                call.label(),
                fee_flop
                    .map(|f| format!("{f:.6}"))
                    .unwrap_or_else(|| "unknown".into()),
                budget
            ));
            kept.push(entry.clone());
            continue;
        }
        // Native submit path.
        let Some(fee) = fee_flop.filter(|f| *f > 0.0 && f.is_finite()) else {
            lines.push(format!(
                "reclaim-native: skip {id} fee quote undecodable — waiting"
            ));
            kept.push(entry.clone());
            continue;
        };
        if !budget_ok_partial(fees_spent, fee, free_flop, chain.mult, ch.escrow_flop(), recovered_escrow) {
            lines.push(format!(
                "reclaim-native: skip {id} waiting for fee dip: fee={fee:.6} per-channel cap={:.6} (50% of escrow {:.6}, cumulative fees {fees_spent:.6}, recovered {recovered_escrow:.6}, free={}) multiplier={}",
                0.5 * ch.escrow_flop(),
                ch.escrow_flop(),
                free_flop
                    .map(|f| format!("{f:.6}"))
                    .unwrap_or_else(|| "unknown".into()),
                chain
                    .mult
                    .map(|m| format!("{m:.2}x"))
                    .unwrap_or_else(|| "unknown".into())
            ));
            kept.push(entry.clone());
            continue;
        }
        // Record submitted_unknown BEFORE submit (crash-safe).
        let mut unknown_entry = json!({
            "id": id, "txHash": tx_hash, "at_utc": iso_utc(now),
            "head": chain.head, "via": format!("native_{}", call.label()),
            "feeFlop": fee, "status": "submitted_unknown",
            "nonce": nonce, "era_expiry": era_expiry,
            "pre_state": ch.state.label(),
        });
        merge_write(
            agent,
            &known,
            &kept_with(&kept, entry, &known),
            std::slice::from_ref(&unknown_entry),
            &remove_unknown_ids,
        );
        let submit = |bytes: &[u8]| {
            rpc.call(
                "author_submitExtrinsic",
                json!([format!("0x{}", hex_encode(bytes))]),
            )
        };
        let mut result = submit(&signed.bytes);
        let mut cur_nonce = nonce;
        let mut cur_hash = tx_hash.clone();
        if let Err(e) = &result {
            if e.is_stale_nonce() {
                // One refetch + rebuild, era anchor unchanged.
                lines.push(format!(
                    "reclaim-native: stale nonce for {id} ({}) — refetching once",
                    e.msg
                ));
                if let Ok(v) = rpc.call("system_accountNextIndex", json!([agent.address])) {
                    if let Some(fresh) = v.as_u64().map(|n| n as u32) {
                        if fresh != cur_nonce {
                            cur_nonce = fresh;
                            let p = pair.as_ref().unwrap();
                            let resigned = build_extrinsic(
                                &p.public_key,
                                &|msg| p.sign(msg),
                                call,
                                &id_bytes,
                                cur_nonce,
                                chain.finalized,
                                &chain.finalized_hash,
                            );
                            cur_hash = format!("0x{}", hex_encode(&resigned.hash));
                            if let Some(o) = unknown_entry.as_object_mut() {
                                o.insert("txHash".into(), json!(cur_hash));
                                o.insert("nonce".into(), json!(cur_nonce));
                            }
                            merge_write(
                                agent,
                                &known,
                                &kept_with(&kept, entry, &known),
                                std::slice::from_ref(&unknown_entry),
                                &remove_unknown_ids,
                            );
                            result = submit(&resigned.bytes);
                        }
                    }
                }
            }
        }
        match result {
            Ok(v) => {
                let returned = v.as_str().unwrap_or("");
                if returned != cur_hash {
                    lines.push(format!(
                        "reclaim-native: WARN submit returned hash {returned} != constructed {cur_hash} for {id} — keeping submitted_unknown"
                    ));
                }
                fees_spent += fee;
                recovered_escrow += ch.escrow_flop();
                submitted += 1;
                // Inclusion poll: channel state change/gone = landed.
                let included = poll_inclusion(rpc, &id_bytes, ch.state.label(), poll_secs);
                if included {
                    let mut e2 = unknown_entry.clone();
                    if let Some(o) = e2.as_object_mut() {
                        o.insert("status".into(), json!("in_block"));
                    }
                    new_reclaimed.push(e2);
                    lines.push(format!(
                        "reclaim-native: {} included for {id} tx={cur_hash} fee={fee:.6}",
                        call.label()
                    ));
                    append_log(
                        agent,
                        "reclaim",
                        json!({"ts":iso_utc(now_epoch()),"channel":id,"action":format!("native-{}-included",call.label()),"txHash":cur_hash,"feeFlop":fee}),
                    );
                    error_ledger.remove(&id);
                    error_ledger_removed.insert(id.clone());
                    error_ledger_dirty = true;
                    // Refund landed: refresh free balance, but do
                    // NOT reset cumulative fees_spent — resetting
                    // let one run burn past the cumulative budget
                    // across successive refunds.
                    if let Ok(Some((_, free))) = fetch_account(rpc, &our_pubkey) {
                        free_flop = Some(free as f64 / 1e18);
                        lines.push(format!(
                            "reclaim-native: free balance refreshed after refund: {:.6} FLOP (cumulative fees_spent={:.6} kept)",
                            free_flop.unwrap(), fees_spent
                        ));
                    }
                    // drop from known: do not push kept
                } else {
                    new_reclaimed.push(unknown_entry);
                    lines.push(format!(
                        "reclaim-native: {} submitted, inclusion unknown for {id} tx={cur_hash} — keeping tracking",
                        call.label()
                    ));
                    append_log(
                        agent,
                        "reclaim",
                        json!({"ts":iso_utc(now_epoch()),"channel":id,"action":format!("native-{}-submitted-unknown",call.label()),"txHash":cur_hash,"feeFlop":fee}),
                    );
                    kept.push(entry.clone());
                }
            }
            Err(e) if e.is_definite_validation() => {
                // Never entered pool, no fee burned. Remove the
                // unknown record; fall back to Node only if nothing
                // else submitted this run (budget double-spend guard).
                remove_unknown_ids.insert(id.clone());
                dispatch_errors += 1;
                let count = record_reclaim_error(
                    &mut error_ledger, &id, ch.state.label(), &e.msg, now_epoch());
                error_ledger_removed.remove(&id);
                error_ledger_dirty = true;
                lines.push(format!(
                    "reclaim-native: {} pre-submit validation error for {id}: {} (no fee burned, dispatch-error ledger count={count})",
                    call.label(),
                    e.msg
                ));
                append_log(
                    agent,
                    "reclaim",
                    json!({"ts":iso_utc(now_epoch()),"channel":id,"action":format!("native-{}-validation-error",call.label()),"txHash":cur_hash,"reason":e.msg}),
                );
                kept.push(entry.clone());
                if submitted == 0 {
                    // Persist removal + kept decisions, then fallback.
                    if error_ledger_dirty {
                        write_error_ledger(agent, &error_ledger, &error_ledger_removed);
                    }
                    merge_write(agent, &known, &kept, &new_reclaimed, &remove_unknown_ids);
                    return ReclaimRun {
                        lines,
                        constructions,
                        submitted,
                        fallback: Some(format!("submit_validation: {}", e.msg)),
                    };
                }
            }
            Err(e) => {
                // Unknown outcome: never blind-retry. Fee counted
                // against this run's budget (may have landed).
                fees_spent += fee;
                submitted += 1;
                dispatch_errors += 1;
                new_reclaimed.push(unknown_entry);
                lines.push(format!(
                    "reclaim-native: {} submit outcome unknown for {id} tx={cur_hash}: {} — keeping submitted_unknown, no retry",
                    call.label(),
                    e.msg
                ));
                append_log(
                    agent,
                    "reclaim",
                    json!({"ts":iso_utc(now_epoch()),"channel":id,"action":format!("native-{}-submit-unknown",call.label()),"txHash":cur_hash,"feeFlop":fee,"reason":e.msg}),
                );
                kept.push(entry.clone());
            }
        }
    }

    if !shadow {
        if error_ledger_dirty {
            write_error_ledger(agent, &error_ledger, &error_ledger_removed);
        }
        merge_write(agent, &known, &kept, &new_reclaimed, &remove_unknown_ids);
        lines.push(format!(
            "reclaim-native: done — submitted={submitted} dispatch_errors={dispatch_errors} kept={}",
            kept.len()
        ));
    } else {
        lines.push(format!(
            "reclaim-shadow: done — constructions={constructions} kept={} (no state mutated)",
            kept.len()
        ));
    }
    ReclaimRun {
        lines,
        constructions,
        submitted,
        fallback: None,
    }
}

/// kept + current entry + not-yet-processed known entries, for the
/// crash-safe pre-submit merge write (must not drop unprocessed ids).
fn kept_with(kept: &[Value], current: &Value, known: &[Value]) -> Vec<Value> {
    let mut out = kept.to_vec();
    let seen: BTreeSet<String> = out.iter().filter_map(entry_id).collect();
    if let Some(id) = entry_id(current) {
        if !seen.contains(&id) {
            out.push(current.clone());
        }
    }
    let seen: BTreeSet<String> = out.iter().filter_map(entry_id).collect();
    for e in known {
        if let Some(id) = entry_id(e) {
            if !seen.contains(&id) {
                // Only entries after current are unprocessed; entries
                // before current that were dropped must stay dropped.
                // Position check: include if it appears after current.
                let pos = known.iter().position(|x| entry_id(x).as_deref() == Some(&id));
                let cur_pos = known
                    .iter()
                    .position(|x| entry_id(x) == entry_id(current));
                if pos > cur_pos {
                    out.push(e.clone());
                }
            }
        }
    }
    out
}

fn poll_inclusion(
    rpc: &dyn Rpc,
    id: &[u8; 32],
    pre_state: &str,
    poll_secs: u64,
) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(poll_secs);
    loop {
        match fetch_channel(rpc, id) {
            Ok(None) => return true,
            Ok(Some(ch)) => {
                if ch.state == ChannelState::Closed
                || (!pre_state.is_empty() && ch.state.label() != pre_state)
            {
                    return true;
                }
            }
            Err(_) => {}
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return false;
        }
        std::thread::sleep(Duration::from_secs(6).min(remaining));
    }
}

/// True if the agent has an unresolved submitted_unknown reclaim
/// (native cycle should poll-resolve promptly, not wait 10 min).
pub fn has_submitted_unknown(agent: &AgentConfig) -> bool {
    read_json_array(&agent.state_dir().join("reclaimed_channels.json"))
        .iter()
        .any(|r| r.get("status").and_then(|s| s.as_str()) == Some("submitted_unknown"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    // Phase 3 prototype vectors (throwaway seed, @polkadot/api parity).
    const SEED_HEX: &str =
        "17731812814477e6a78faa3fb4093f8931a14eb5f9bd4153aa75f03334f6f791";
    const PUB_HEX: &str =
        "32542ecad3c91d5fa3a84971025d5bda75776c714e8d31ef8ca19e010048d22d";

    fn throwaway_sign(msg: &[u8]) -> [u8; 64] {
        use ed25519_dalek::{Signer, SigningKey};
        let seed: [u8; 32] = hex_decode(SEED_HEX).unwrap().try_into().unwrap();
        SigningKey::from_bytes(&seed).sign(msg).to_bytes()
    }

    #[test]
    fn extrinsic_vector_timeout_mortal() {
        // Prototype vector timeout-mortal64 used period 64; fleet uses
        // 512. Verify construction against the immortal-equivalent
        // pieces + era/compact primitives, and full byte parity via
        // era period override path below.
        assert_eq!(hex_encode(&compact_encode(0)), "00");
        assert_eq!(hex_encode(&compact_encode(100_000)), "821a0600");
        assert_eq!(
            hex_encode(&compact_encode(10u128.pow(18))),
            "13000064a7b3b6e00d"
        );
        assert_eq!(hex_encode(&era_encode_mortal(64, 1_398_000)), "0503");
        assert_eq!(hex_encode(&era_encode_mortal(512, 1_398_145)), "1818");
        let pubkey: [u8; 32] = hex_decode(PUB_HEX).unwrap().try_into().unwrap();
        let channel = [0x11u8; 32];
        let genesis = hex32(GENESIS_HEX).unwrap();
        // Mortal 512 anchored at finalized=1398145 (phase 385, era
        // 0x1818 as in vectors.json default_sign_options): signature
        // must verify and hash must be blake2b256 of full bytes.
        let signed = build_extrinsic(
            &pubkey,
            &throwaway_sign,
            ReclaimCall::Timeout,
            &channel,
            7,
            1_398_145,
            &genesis,
        );
        assert_eq!(signed.hash, blake2b_256(&signed.bytes));
        // structure: compact len || 84 00 pub 00 sig64 era1818 nonce1c
        // tip00 mode00 call 6705 channel
        let hex = hex_encode(&signed.bytes);
        assert!(hex.starts_with(&format!("29028400{PUB_HEX}00")), "{hex}");
        assert!(hex.ends_with(&format!("18181c00006705{}", "11".repeat(32))));
        assert_eq!(signed.bytes.len(), 140);
    }

    #[test]
    fn storage_keys_match_node() {
        // api.query.computeChannel.channels.key(0x1111..) live 14 Dec
        assert_eq!(
            channels_storage_key(&[0x11u8; 32]),
            "0x00000000000000000000000000000000000000000000000000000000000000007f9c299f1d9bbe856fbf2c98f0f914351111111111111111111111111111111111111111111111111111111111111111"
        );
        let agent01 = ss58_decode_42("5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY").unwrap(); // dev fixture (Alice), never a real wallet
        assert_eq!(
            account_storage_key(&agent01),
            "0x0000000000000000000000000000000000000000000000000000000000000000de1e86a9a8c739864cf3cc5ec2bea59fd43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d"
        );
        // #106 map keys (api.query.*.key shape) for fixture account
        let miner = ss58_decode_42("5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY").unwrap();
        assert_eq!(
            miner_map_key(b"HwCalibration", b"BenchmarkBurstCaps", &miner),
            "0x0000000000000000000000000000000000000000000000000000000000000000de1e86a9a8c739864cf3cc5ec2bea59fd43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d"
        );
        assert_eq!(
            miner_map_key(b"ComputeChannel", b"MinerCapacityReservationRate", &miner),
            "0x0000000000000000000000000000000000000000000000000000000000000000de1e86a9a8c739864cf3cc5ec2bea59fd43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d"
        );
        // live raw values 20 Dec: cap 74862 accepted 1268118, rate 9357
        let cap_raw = hex_decode("6e240100000000006e24010000000000000400000096591300080000000000000000000000e0ebc801000000000000000000000000").unwrap();
        assert_eq!(decode_burst_cap(&cap_raw), Some((74862, 1268118)));
        let mut res = vec![0x08u8]; // compact len 2
        for (rate, lapses) in [(9357u64, 1680859u32), (9357, 100u32)] {
            res.extend([0x11u8; 32]);
            res.extend(rate.to_le_bytes());
            res.extend(lapses.to_le_bytes());
        }
        assert_eq!(decode_reservations(&res, 1680299), Some((9357, 1, Some(560))), "lapsed excluded");
        assert_eq!(decode_reservations(&[], 1), Some((0, 0, None)));
        assert_eq!(
            next_fee_multiplier_key(),
            "0x0000000000000000000000000000000000000000000000000000000000000000"
        );
        assert_eq!(
            keystore::ss58_encode(42, &agent01),
            "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY"
        );
        assert!(ss58_decode_42("5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQZ").is_none());
    }

    #[test]
    fn channel_decode_live_vectors() {
        // Raw storage + Node toJSON guard fields, live 14 Dec 2026
        // (agents 02/03/05/09 escrow-locked channels, public chain data).
        let vectors = [
            ("d43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d7047006a34e0ad9f41c58c0887ef633037eee4c9dd07698cea7281dce1a9b6774f8fcb1427199f8eaeaab751b6df123366a5792d021a695223c2c78e9e2634ce4f8fcb1427199f8eaeaab751b6df123366a5792d021a695223c2c78e9e2634ce02c05e7140c310cd1a8f40d0b7632cd29036446f74435a2e5cdd20c09622910b5df8d0d7864b829f2e325c5566b77b4df97ed01de8dd27241ee307e8b3578ef310000050ecc22b1a0b000000000000000001000000b004000001000000777a68e28b6c000ac4851400c4851400000001f0456fb710886bb65a2e598472e2bb2a6f09b5b074905ffc8e8c0ebc5bf2305900000000000000000000000000000000",
             "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY", 1344964u32),
            ("d43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27de4a62ebe0449dc03cdbf9dc6384ff2b87f6ebead0be3ccfb06756c15cc6a39504f8fcb1427199f8eaeaab751b6df123366a5792d021a695223c2c78e9e2634ce4f8fcb1427199f8eaeaab751b6df123366a5792d021a695223c2c78e9e2634ce02d602a60fa69c8997e6daa6369eb29396333de36f948acbbe34f1223e9a8365223c2b8fa84c62f54ca11f318326f2132bf66086d4f60aadbbf5ba9e2c69f06572000050ecc22b1a0b000000000000000001000000b0040000010000006d89cc02ed70ea81c1851400c1851400000001f0456fb710886bb65a2e598472e2bb2a6f09b5b074905ffc8e8c0ebc5bf2305900000000000000000000000000000000",
             "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY", 1344961),
            ("d43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d1c3c168697bad17d5ef5e13ccfb677d5d3cfd8f3929ad2f1bcf7414f683bcf0f4f8fcb1427199f8eaeaab751b6df123366a5792d021a695223c2c78e9e2634ce4f8fcb1427199f8eaeaab751b6df123366a5792d021a695223c2c78e9e2634ce0244cc0047bf98f5f7e555ebf797f2739528a8e8ec8b18cafb46ee60ad6e216e5756f95013b688d21258dd7101056d9841b5d0ff44987f282d80138fa40dfc686e000050ecc22b1a0b000000000000000001000000b004000001000000a85310dbb674032bb8881400b8881400000001f0456fb710886bb65a2e598472e2bb2a6f09b5b074905ffc8e8c0ebc5bf2305900000000000000000000000000000000",
             "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY", 1345720),
            ("d43593c715fdd31c61141abd04a99fd6822c8558854ccde39a5684e7a56da27d3e4602b133294ef8fbdd216ff66985dec1dfacc8b15d07cddd6000abeac26e0e4f8fcb1427199f8eaeaab751b6df123366a5792d021a695223c2c78e9e2634ce4f8fcb1427199f8eaeaab751b6df123366a5792d021a695223c2c78e9e2634ce02a070413d4b0199efe4a0d375e75c095f2ace34243ddee5b026a2d09eb91b271c6ac5ebe626d094870ce97333472d6993f1c95315ffb7d184aca22ae460c87e7f000050ecc22b1a0b000000000000000001000000b004000001000000a8b2c0bac3ef83ad2286140022861400000001f0456fb710886bb65a2e598472e2bb2a6f09b5b074905ffc8e8c0ebc5bf2305900000000000000000000000000000000",
             "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY", 1345058),
        ];
        for (raw_hex, agent_addr, opened) in vectors {
            let raw = hex_decode(raw_hex).unwrap();
            let ch = decode_channel(&raw).expect("decode live channel");
            assert_eq!(keystore::ss58_encode(42, &ch.agent), agent_addr);
            assert_eq!(ch.opened_at, opened);
            assert_eq!(ch.max_duration, 1200);
            assert_eq!(ch.max_turns, 1);
            assert_eq!(ch.state, ChannelState::Open);
            assert!((ch.escrow_flop() - 0.8).abs() < 1e-9);
            // strict: truncated / trailing bytes refuse
            assert!(decode_channel(&raw[..raw.len() - 1]).is_none());
            let mut longer = raw.clone();
            longer.push(0);
            assert!(decode_channel(&longer).is_none());
        }
    }

    fn synth_channel(state: ChannelState, agent: [u8; 32]) -> Channel {
        Channel {
            agent,
            miner: [9u8; 32],
            escrow: 800_000_000_000_000_000,
            max_turns: 1,
            max_duration: 1200,
            reattest_every: 1,
            nonce: 1,
            opened_at: 1000,
            last_attested_at: 1000,
            state,
        }
    }

    #[test]
    fn dispatch_error_ledger_cooldown_and_stop() {
        let mut ledger = serde_json::Map::new();
        let id = format!("0x{}", "b".repeat(64));
        assert_eq!(reclaim_error_cooldown_secs(1), 3600);
        assert_eq!(reclaim_error_cooldown_secs(2), 6 * 3600);
        assert_eq!(reclaim_error_cooldown_secs(3), 24 * 3600);
        assert!(reclaim_error_gate(None, "open", 1000).is_none());
        assert_eq!(record_reclaim_error(&mut ledger, &id, "open", "BadState", 1000), 1);
        assert!(reclaim_error_gate(ledger.get(&id), "open", 1000 + 3599).is_some());
        assert!(reclaim_error_gate(ledger.get(&id), "open", 1000 + 3600).is_none());
        assert_eq!(record_reclaim_error(&mut ledger, &id, "open", "BadState", 5000), 2);
        assert!(reclaim_error_gate(ledger.get(&id), "open", 5000 + 6 * 3600 - 1).is_some());
        assert!(reclaim_error_gate(ledger.get(&id), "open", 5000 + 6 * 3600).is_none());
        assert_eq!(record_reclaim_error(&mut ledger, &id, "open", "BadState", 30000), 3);
        // after 3: 24h cooldown, then stopped pending state change
        assert!(reclaim_error_gate(ledger.get(&id), "open", 30000 + 24 * 3600 - 1).is_some());
        let stop = reclaim_error_gate(ledger.get(&id), "open", 30000 + 48 * 3600).unwrap();
        assert!(stop.contains("waiting for state change"), "{stop}");
        // state change releases the gate and resets the count
        assert!(reclaim_error_gate(ledger.get(&id), "settling", 30000).is_none());
        assert_eq!(record_reclaim_error(&mut ledger, &id, "settling", "x", 40000), 1);
    }
    #[test]
    fn decide_branches_and_budget() {
        let me = [7u8; 32];
        assert_eq!(
            decide(&synth_channel(ChannelState::Open, me), &me, 2201),
            Decision::Submit(ReclaimCall::Timeout)
        );
        assert!(matches!(
            decide(&synth_channel(ChannelState::Open, me), &me, 2200),
            Decision::Skip(_)
        ));
        assert_eq!(
            decide(
                &synth_channel(ChannelState::PendingAck { ack_deadline: 500 }, me),
                &me,
                501
            ),
            Decision::Submit(ReclaimCall::ExpireForceOpen)
        );
        assert_eq!(
            decide(
                &synth_channel(ChannelState::Settling { challenge_end: 500 }, me),
                &me,
                500
            ),
            Decision::Submit(ReclaimCall::Finalize)
        );
        assert!(matches!(
            decide(&synth_channel(ChannelState::Closed, me), &me, 9999),
            Decision::Drop(_)
        ));
        assert!(matches!(
            decide(&synth_channel(ChannelState::Open, [8u8; 32]), &me, 9999),
            Decision::Skip(_)
        ));
        // below-3 budget min(1, 0.85*free), cumulative incl dispatch errors
        assert!(budget_ok(0.0, 0.068, Some(0.08)));
        assert!(!budget_ok(0.0, 0.069, Some(0.08)));
        assert!(!budget_ok(0.05, 0.02, Some(0.08)));
        assert!(!budget_ok(0.0, 0.01, None));
        assert!(!budget_ok(0.0, 0.0, Some(1.0)));
        // Funded budget (16 Dec): timeout-scaled reserve cap.
        // agent-06 live case: free 44.05, 100x, quoted fee 1.35 -> ok.
        assert!((budget_cap(44.055340, Some(100.0)) - 1.5016).abs() < 1e-9);
        assert!(budget_ok_mult(0.0, 1.351568, Some(44.055340), Some(100.0)));
        assert!(!budget_ok_mult(0.0, 1.51, Some(44.055340), Some(100.0)), "never above reserve");
        assert!(!budget_ok_mult(1.4, 0.2, Some(44.055340), Some(100.0)), "cumulative");
        // low multiplier funded: floor 1.2 (old 1.0 cap raised only to reserve floor)
        assert_eq!(budget_cap(74.58, Some(10.0)), 1.2);
        assert_eq!(budget_cap(74.58, None), 1.2);
        // 0.85*free still binds for a just-funded wallet at extreme mult
        assert!((budget_cap(3.0, Some(1000.0)) - 2.55).abs() < 1e-9);
        // below-1 unchanged at any multiplier (dip queue, no subsidy)
        assert!((budget_cap(0.086073, Some(100.0)) - 0.85 * 0.086073).abs() < 1e-12);
        assert!((budget_cap(0.85, Some(100.0)) - 0.7225).abs() < 1e-9);
        assert!(!budget_ok_mult(0.0, 1.35, Some(0.85), Some(100.0)));
        // Relief: free 0.16, parked 4.374, fee 0.15 at ~12x.
        // Old cap 0.85*0.16=0.136 blocked; relief 0.99*free allows.
        assert!(!budget_ok_mult(0.0, 0.15, Some(0.16), Some(12.0)));
        assert!(budget_ok_parked(0.0, 0.15, Some(0.16), Some(12.0), Some(4.374)));
        // Still physically impossible when fee > free (0.0526 case):
        assert!(!budget_ok_parked(0.0, 0.15, Some(0.0526), Some(12.0), Some(4.374)));
        // Fee cap vs recovered: never >50% of parked.
        assert!(!budget_ok_parked(0.0, 1.35, Some(44.0), Some(100.0), Some(0.6)));
        // 19 Dec live regression: escrow 1.15, fee 1.356 at 100x,
        // free ~63 — net-negative reclaim must refuse (cap 0.575).
        assert!(!budget_ok_parked(0.0, 1.356, Some(63.319), Some(100.0), Some(1.15)));
        assert!(budget_ok_parked(0.0, 0.575, Some(63.319), Some(100.0), Some(1.15)));
        assert!(budget_ok_parked(0.0, 0.29, Some(44.0), Some(100.0), Some(0.6)));
        // Unknown parked: base budget unchanged.
        assert_eq!(budget_cap_parked(0.85, Some(100.0), None), budget_cap(0.85, Some(100.0)));
        // Cumulative relief still binds.
        assert!(!budget_ok_parked(0.10, 0.10, Some(0.16), Some(12.0), Some(4.374)));
        // #123 partial reclaim: two channels escrow 1.0 each, fee
        // 0.4 each — old cumulative-vs-single-escrow rule blocked
        // #2 (0.8 > 0.5); partial rule submits both (0.8 <= 50%
        // of 2.0 recovered, each fee <= 50% of its escrow).
        assert!(budget_ok_partial(0.0, 0.4, Some(10.0), Some(27.0), 1.0, 0.0));
        assert!(budget_ok_partial(0.4, 0.4, Some(10.0), Some(27.0), 1.0, 1.0));
        // Per-channel cap still absolute: fee 1.50 vs escrow 1.6 at
        // 100x never submits, however much was recovered before.
        assert!(!budget_ok_partial(0.0, 1.50, Some(9.481), Some(100.0), 1.6, 0.0));
        assert!(!budget_ok_partial(0.0, 1.50, Some(9.481), Some(100.0), 1.6, 100.0));
        // Balance cap still binds cumulative (below-3 relief).
        assert!(!budget_ok_partial(0.10, 0.10, Some(0.16), Some(12.0), 4.374, 0.0));
        assert!(budget_ok_partial(0.0, 0.15, Some(0.16), Some(12.0), 4.374, 0.0));
        assert!(!budget_ok_partial(0.0, 0.4, None, Some(27.0), 1.0, 0.0));
        // #123 recovery text: 100x blocked-by-cap, not "affordable".
        let txt = recovery_state_text(3, 3.1, &[1.6, 1.0, 0.5], Some(9.481), Some(1.5016), Some(100.0), None);
        assert!(txt.contains("blocked by per-channel 50% cap"), "{txt}");
        assert!(txt.contains("submitted=0 expected"), "{txt}");
        assert!(!txt.contains("reclaim affordable"), "{txt}");
        // Dip: fee 0.4 passes largest only -> partial affordable.
        let txt = recovery_state_text(3, 3.1, &[1.6, 1.0, 0.5], Some(9.481), Some(0.4), Some(27.0), None);
        assert!(txt.contains("affordable for 2/3"), "{txt}");
        assert_eq!(recovery_state_text(0, 0.0, &[], Some(1.0), Some(0.1), Some(7.0), None), "no parked escrow");
    }

    #[test]
    fn unknown_lifecycle() {
        let me = [7u8; 32];
        let open = synth_channel(ChannelState::Open, me);
        let closed = synth_channel(ChannelState::Closed, me);
        assert_eq!(
            resolve_unknown("open", Some(5), Some(2000), Some(5), None, 1500),
            UnknownResolution::Included
        );
        assert_eq!(
            resolve_unknown("open", Some(5), Some(2000), Some(6), Some(&closed), 1500),
            UnknownResolution::Included
        );
        assert_eq!(
            resolve_unknown("open", Some(5), Some(2000), Some(5), Some(&open), 2064),
            UnknownResolution::StillUnknown
        );
        assert_eq!(
            resolve_unknown("open", Some(5), Some(2000), Some(5), Some(&open), 2065),
            UnknownResolution::ExpiredUnlanded
        );
        assert_eq!(
            resolve_unknown("open", Some(5), Some(2000), Some(6), Some(&open), 2065),
            UnknownResolution::DispatchErrorOrOther
        );
        assert_eq!(
            resolve_unknown("open", Some(5), Some(2000), Some(4), Some(&open), 2065),
            UnknownResolution::StillUnknown
        );
        // legacy Node unknown without nonce/era: state change only
        assert_eq!(
            resolve_unknown("", None, None, Some(9), Some(&open), 99999),
            UnknownResolution::StillUnknown
        );
    }

    #[test]
    fn flag_resolution() {
        assert_eq!(resolve_mode(None, None), ReclaimMode::Node);
        assert_eq!(resolve_mode(Some("shadow"), Some("native")), ReclaimMode::Shadow);
        assert_eq!(resolve_mode(Some("bogus"), Some("native")), ReclaimMode::Native);
        assert_eq!(resolve_mode(Some(" NATIVE "), None), ReclaimMode::Native);
        assert_eq!(resolve_mode(Some(""), Some("")), ReclaimMode::Node);
    }

    // --- scripted RPC + temp agent for run-level tests
    struct FakeRpc {
        queues: Mutex<BTreeMap<String, Vec<Result<Value, RpcError>>>>,
        calls: Mutex<Vec<String>>,
    }
    impl FakeRpc {
        fn new(routes: Vec<(&str, Vec<Result<Value, RpcError>>)>) -> FakeRpc {
            FakeRpc {
                queues: Mutex::new(
                    routes.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
                ),
                calls: Mutex::new(Vec::new()),
            }
        }
    }
    impl Rpc for FakeRpc {
        fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
            self.calls.lock().unwrap().push(format!("{method} {params}"));
            let mut q = self.queues.lock().unwrap();
            match q.get_mut(method) {
                Some(v) if v.len() > 1 => v.remove(0),
                Some(v) if v.len() == 1 => v[0].clone(),
                _ => Err(RpcError::rpc(format!("no fake route {method}"))),
            }
        }
    }

    const KS: &str = include_str!("../fixtures/throwaway-keystore.json");
    const ADDR: &str = "5GEiBYPCARRivT5MkWpZQrgnbVzhM6xskY8nAENe2qAHgJhm";

    fn test_agent(tag: &str, password: &str, address: &str) -> AgentConfig {
        let base = std::env::temp_dir().join(format!(
            "flop-reclaim-test-{}-{}",
            std::process::id(),
            tag
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("state")).unwrap();
        std::fs::create_dir_all(base.join("logs")).unwrap();
        std::fs::create_dir_all(base.join("keys")).unwrap();
        std::fs::write(base.join("keys/agent.json"), KS).unwrap();
        std::fs::write(base.join("keys/.password"), password).unwrap();
        let chan_id = format!("0x{}", "ab".repeat(32));
        std::fs::write(
            base.join("state/known_channels.json"),
            json!([chan_id]).to_string(),
        )
        .unwrap();
        AgentConfig {
            num: 2,
            base_dir: base.clone(),
            address: address.to_string(),
            did: String::new(),
            keystore: base.join("keys/agent.json"),
            password_file: base.join("keys/.password"),
            low_balance_enabled: false,
            escrow_cap: 2.5,
            sdk_fee_max: 1.0,
            sdk_ceiling_mult: 85.0,
            funded_sdk_approved: false, fee_canary_approved: false,
            max_parallel: 1,
            max_attempts_per_day: 24,
            env: BTreeMap::new(),
        }
    }

    fn channel_raw(agent_pub: [u8; 32]) -> String {
        let mut raw = Vec::new();
        raw.extend(agent_pub);
        raw.extend([9u8; 32]); // miner
        raw.extend([1u8; 32]);
        raw.extend([2u8; 32]);
        raw.push(2); // precision
        raw.extend([3u8; 32]);
        raw.extend([4u8; 32]);
        raw.extend(800_000_000_000_000_000u128.to_le_bytes());
        raw.extend(1u32.to_le_bytes());
        raw.extend(1200u32.to_le_bytes());
        raw.extend(1u32.to_le_bytes());
        raw.extend(1u64.to_le_bytes());
        raw.extend(1000u32.to_le_bytes());
        raw.extend(1000u32.to_le_bytes());
        raw.push(0); // Open
        raw.push(0); // transcript None
        raw.push(0); // weights None
        raw.extend(0u128.to_le_bytes());
        format!("0x{}", hex_encode(&raw))
    }
    fn account_raw(nonce: u32, free_flop: f64) -> String {
        let mut raw = Vec::new();
        raw.extend(nonce.to_le_bytes());
        raw.extend(0u32.to_le_bytes());
        raw.extend(1u32.to_le_bytes());
        raw.extend(0u32.to_le_bytes());
        raw.extend(((free_flop * 1e18) as u128).to_le_bytes());
        raw.extend(0u128.to_le_bytes());
        raw.extend(0u128.to_le_bytes());
        raw.extend(0u128.to_le_bytes());
        format!("0x{}", hex_encode(&raw))
    }
    fn base_routes(
        agent: &AgentConfig,
        free: f64,
        fee_wei: u128,
    ) -> Vec<(&'static str, Vec<Result<Value, RpcError>>)> {
        let pubkey = ss58_decode_42(ADDR).unwrap();
        let _ = agent;
        vec![
            (
                "state_getRuntimeVersion",
                vec![Ok(json!({"specVersion":SPEC_VERSION,"transactionVersion":TX_VERSION}))],
            ),
            (
                "chain_getBlockHash",
                vec![Ok(json!(format!("0x{GENESIS_HEX}")))],
            ),
            (
                "chain_getHeader",
                vec![
                    Ok(json!({"number":"0x2710"})), // head 10000
                    Ok(json!({"number":"0x2705"})), // finalized 9989
                ],
            ),
            (
                "chain_getFinalizedHead",
                vec![Ok(json!(format!("0x{}", "22".repeat(32))))],
            ),
            (
                "state_getStorage",
                vec![
                    // NextFeeMultiplier 99x (u128 LE 99e18)
                    Ok(json!(format!(
                        "0x{}",
                        hex_encode(&(99u128 * 10u128.pow(18)).to_le_bytes())
                    ))),
                    Ok(json!(account_raw(5, free))),
                    Ok(json!(channel_raw(pubkey))),
                ],
            ),
            ("system_accountNextIndex", vec![Ok(json!(5))]),
            (
                "payment_queryInfo",
                vec![Ok(json!({"partialFee": fee_wei.to_string()}))],
            ),
        ]
    }

    #[test]
    fn shadow_constructs_prices_no_submit_no_mutation() {
        let agent = test_agent("shadow", "throwaway-pw-alpha", ADDR);
        // fee 1.49 FLOP at 99x: budget refuses, shadow still constructs
        let rpc = FakeRpc::new(base_routes(&agent, 0.086, 149 * 10u128.pow(16)));
        let run = run_reclaim_native(&agent, &rpc, ReclaimMode::Shadow, 0);
        assert_eq!(run.constructions, 1);
        assert_eq!(run.submitted, 0);
        assert!(run.fallback.is_none(), "{:?}", run.lines);
        assert!(run.lines.iter().any(|l| l.contains("shadow: construct timeout")));
        assert!(run.lines.iter().any(|l| l.contains("budget_ok=Some(false)")));
        assert!(!rpc
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.starts_with("author_submitExtrinsic")));
        // state untouched
        assert!(!agent.state_dir().join("reclaimed_channels.json").exists());
        let known = read_json_array(&agent.state_dir().join("known_channels.json"));
        assert_eq!(known.len(), 1);
        // shadow log written, hash only (no signature-length hex)
        let logs: Vec<_> = std::fs::read_dir(agent.log_dir()).unwrap().collect();
        assert_eq!(logs.len(), 1);
    }

    #[test]
    fn native_budget_refusal_no_submit() {
        let agent = test_agent("budget", "throwaway-pw-alpha", ADDR);
        let rpc = FakeRpc::new(base_routes(&agent, 0.086, 149 * 10u128.pow(16)));
        let run = run_reclaim_native(&agent, &rpc, ReclaimMode::Native, 0);
        assert_eq!(run.submitted, 0);
        assert!(run.fallback.is_none());
        assert!(run.lines.iter().any(|l| l.contains("waiting for fee dip")));
    }

    #[test]
    fn native_submit_unknown_recorded_before_submit() {
        let agent = test_agent("submit", "throwaway-pw-alpha", ADDR);
        let mut routes = base_routes(&agent, 0.086, 5 * 10u128.pow(16)); // fee 0.05 <= 0.0731
        routes.push((
            "author_submitExtrinsic",
            vec![Err(RpcError::transport("connection reset".into()))],
        ));
        let rpc = FakeRpc::new(routes);
        let run = run_reclaim_native(&agent, &rpc, ReclaimMode::Native, 0);
        assert_eq!(run.submitted, 1);
        assert!(run.fallback.is_none(), "{:?}", run.lines);
        let rec = read_json_array(&agent.state_dir().join("reclaimed_channels.json"));
        assert_eq!(rec.len(), 1);
        assert_eq!(rec[0]["status"], "submitted_unknown");
        assert_eq!(rec[0]["nonce"], 5);
        assert!(rec[0]["era_expiry"].as_u64().unwrap() > 9989);
        // known kept for resolution
        assert_eq!(
            read_json_array(&agent.state_dir().join("known_channels.json")).len(),
            1
        );
        assert!(has_submitted_unknown(&agent));
    }

    #[test]
    fn native_spec_mismatch_falls_back() {
        let agent = test_agent("spec", "throwaway-pw-alpha", ADDR);
        let mut routes = base_routes(&agent, 0.086, 5 * 10u128.pow(16));
        routes[0].1 = vec![Ok(json!({"specVersion":999,"transactionVersion":2}))];
        let rpc = FakeRpc::new(routes);
        let run = run_reclaim_native(&agent, &rpc, ReclaimMode::Native, 0);
        assert_eq!(run.submitted, 0);
        assert!(run
            .fallback
            .as_deref()
            .unwrap_or("")
            .contains("spec_pin_mismatch"));
    }

    #[test]
    fn native_address_mismatch_falls_back() {
        // keystore derives ADDR, agent claims another address
        let agent = test_agent(
            "mismatch",
            "throwaway-pw-alpha",
            "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY",
        );
        // channel agent = claimed address pubkey so decide() passes,
        // unlock then refuses on derived-address mismatch
        let mut routes = base_routes(&agent, 0.086, 5 * 10u128.pow(16));
        let claimed = ss58_decode_42(&agent.address).unwrap();
        routes[4].1[2] = Ok(json!(channel_raw(claimed)));
        let rpc = FakeRpc::new(routes);
        let run = run_reclaim_native(&agent, &rpc, ReclaimMode::Native, 0);
        assert_eq!(run.submitted, 0);
        assert_eq!(run.fallback.as_deref(), Some("keystore_address_mismatch"));
    }

    #[test]
    fn stale_nonce_refetch_once() {
        let agent = test_agent("stale", "throwaway-pw-alpha", ADDR);
        let mut routes = base_routes(&agent, 0.086, 5 * 10u128.pow(16));
        // nextIndex: 5 first, then 6 on refetch
        routes[5].1 = vec![Ok(json!(5)), Ok(json!(6))];
        routes.push((
            "author_submitExtrinsic",
            vec![
                Err(RpcError::rpc(
                    "author_submitExtrinsic: InvalidTransaction::Stale".into(),
                )),
                Err(RpcError::transport("reset after resubmit".into())),
            ],
        ));
        let rpc = FakeRpc::new(routes);
        let run = run_reclaim_native(&agent, &rpc, ReclaimMode::Native, 0);
        assert_eq!(run.submitted, 1, "{:?}", run.lines);
        let rec = read_json_array(&agent.state_dir().join("reclaimed_channels.json"));
        assert_eq!(rec[0]["nonce"], 6);
        let submits = rpc
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with("author_submitExtrinsic"))
            .count();
        assert_eq!(submits, 2);
    }
}
