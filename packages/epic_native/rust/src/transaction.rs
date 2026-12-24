//! Transaction entry points: fee estimate, history, the slate flow in three
//! steps (init, receive, finalize), the send to an Epicbox address or over
//! HTTP, and cancel.
//!
//! Each entry point makes the libwallet calls flutter_libepiccash made for
//! the same step, in the same order, so a wallet behaves the same on either
//! plugin. Two things differ. The send over HTTP makes the calls of
//! epic-wallet's Owner API, through which the plugin sent, but tells
//! epic-wallet's sender that the node is synced: the plugin passed false, on
//! which epic-wallet refuses every HTTP send with "Node not synchronized".
//! It makes them one at a time (`send_http`), so that a failure after the
//! wallet recorded the transaction names the slate. The send to an Epicbox
//! address posts the slate over this crate's own connection
//! (`epicbox::send_slate`) in place of epic-wallet's sender, which leaves a
//! thread and a connection behind for each send.
//!
//! Locking: libwallet's `&mut WalletBackend` functions run with the wallet
//! mutex held (`with_backend`). Functions that take the wallet `Arc`
//! (`retrieve_txs`, `cancel_tx`) lock it themselves, and
//! posting a transaction runs with it released: the test chain mines a
//! posted transaction at once and locks the posting wallet to pay it the
//! coinbase.

use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, PoisonError};

use epic_wallet_impls::create_sender;
use epic_wallet_libwallet::api_impl::{foreign, owner};
use epic_wallet_libwallet::{
    Address, EpicboxAddress, Error as LibwalletError, InitTxArgs, NodeClient, Slate, SlateVersion,
    TxLogEntry, TxLogEntryType, VersionedSlate, WalletBackend,
};
use epic_wallet_util::epic_keychain::ExtKeychain;
use epic_wallet_util::epic_util::secp::key::SecretKey;
use epic_wallet_util::epic_util::to_hex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::address::parse_address;
use crate::config::FfiNodeClient;
use crate::epicbox::{send_slate, EpicboxServer};
use crate::error::{
    caught_panic, json_u64, read_opt_nonempty, read_str, to_json, EpicError, EpicErrorCode,
    EpicFfiResult,
};
use crate::handle::{get_session, WalletSession};

type Backend = dyn WalletBackend<'static, FfiNodeClient, ExtKeychain> + 'static;

/// libwallet's default when the caller gives no `min_confirms`.
const DEFAULT_MIN_CONFIRMS: u64 = 10;

/// Most outputs one transaction selects, and the number of change outputs
/// it makes. The values flutter_libepiccash sent with.
const MAX_OUTPUTS: u32 = 500;
const NUM_CHANGE_OUTPUTS: u32 = 1;

/// The account flutter_libepiccash spent from and received to. A wallet
/// without an account of this name uses its active account.
const ACCOUNT: &str = "default";

/// Largest amount accepted, in base units (2^63 - 1, the same limit the Dart
/// package applies). libwallet adds the fee to the amount without an
/// overflow check, and any real amount is far below it.
const MAX_AMOUNT: u64 = u64::MAX / 2;

/// Refuses an amount of 0 or above `MAX_AMOUNT`.
fn check_amount(amount: u64) -> Result<(), EpicError> {
    if amount == 0 {
        return Err(EpicError::invalid_argument(
            "amount must be greater than zero",
        ));
    }
    check_estimate_amount(amount)
}

// A quote can be requested before the amount is known.
fn check_estimate_amount(amount: u64) -> Result<(), EpicError> {
    if amount > MAX_AMOUNT {
        return Err(EpicError::invalid_argument(format!(
            "amount must be at most {MAX_AMOUNT} base units, got {amount}"
        )));
    }
    Ok(())
}

/// Runs `f` with the wallet mutex held and the keychain mask at hand.
fn with_backend<T>(
    session: &WalletSession,
    f: impl FnOnce(&mut Backend, Option<&SecretKey>) -> Result<T, EpicError>,
) -> Result<T, EpicError> {
    let mask = session.mask();
    let mut w = session.wallet.lock();
    let backend = w.lc_provider()?.wallet_inst()?;
    f(&mut **backend, mask.as_ref())
}

fn parse_args<T: DeserializeOwned>(ptr: *const c_char, name: &str) -> Result<T, EpicError> {
    Ok(serde_json::from_str(read_str(&ptr, name)?)?)
}

/// Adds `{"slate_id"}` to an error raised after the wallet recorded the
/// transaction, so the caller can still cancel it.
fn with_slate_id(mut e: EpicError, slate_id: &Uuid) -> EpicError {
    let id = Value::String(slate_id.to_string());
    match e.details.as_mut() {
        Some(Value::Object(have)) => {
            have.entry("slate_id").or_insert(id);
        }
        Some(_) => {}
        None => e.details = Some(serde_json::json!({ "slate_id": id })),
    }
    e
}

/// Maps an error of the send over HTTP. epic-wallet reports a failure to
/// reach or to understand the other wallet as text in a ClientCallback or a
/// GenericError, which would read as a node or an internal error: those
/// become Http. So does SlateDeser, which here is its sender finding no
/// slate in the other wallet's answer; the answer's own error is not kept.
fn send_error(e: LibwalletError) -> EpicError {
    const OTHER_WALLET: [&str; 7] = [
        "Performing version check",
        "Posting transaction slate",
        "Posting transaction: Error",
        "Other wallet",
        "Unable to negotiate slate format",
        "Payment proof requested",
        "Invalid wallet comm type",
    ];
    let other_wallet = match &e {
        LibwalletError::ClientCallback(m) | LibwalletError::GenericError(m) => {
            OTHER_WALLET.iter().any(|start| m.contains(start))
        }
        LibwalletError::WalletComms(_) => true,
        LibwalletError::SlateDeser => {
            return EpicError::new(
                EpicErrorCode::Http,
                "the other wallet did not return a slate: it refused the transaction",
            )
        }
        _ => false,
    };
    let mut mapped = EpicError::from(e);
    if other_wallet {
        mapped.code = EpicErrorCode::Http;
    }
    mapped
}

/// Reads the `tx_id` and `slate_id` arguments that select a transaction: a
/// negative `tx_id` and a NULL or empty `slate_id` each mean "not given",
/// and at least one has to be given.
pub(crate) fn tx_selector(
    tx_id: i64,
    slate_id: *const c_char,
) -> Result<(Option<u32>, Option<Uuid>), EpicError> {
    let id = if tx_id < 0 {
        None
    } else {
        Some(
            u32::try_from(tx_id)
                .map_err(|_| EpicError::invalid_argument("tx_id is larger than a u32"))?,
        )
    };
    let slate = read_opt_nonempty(&slate_id, "slate_id")?
        .map(|s| {
            Uuid::parse_str(s)
                .map_err(|_| EpicError::invalid_argument("slate_id is not a valid UUID"))
        })
        .transpose()?;
    if id.is_none() && slate.is_none() {
        return Err(EpicError::invalid_argument(
            "give a tx_id of 0 or more, or a slate_id",
        ));
    }
    Ok((id, slate))
}

/// A slate as the JSON this package hands out: libwallet's own
/// serialization, which is what flutter_libepiccash handed out.
pub(crate) fn slate_json_out(slate: &Slate) -> Result<String, EpicError> {
    Ok(serde_json::to_string(slate)?)
}

/// Parses slate JSON of any version libwallet reads.
pub(crate) fn parse_slate(slate_json: &str) -> Result<Slate, EpicError> {
    Ok(Slate::deserialize_upgrade(slate_json)?)
}

/// What the slate functions return.
#[derive(Serialize)]
struct SlateOut {
    slate_id: String,
    amount: u64,
    fee: u64,
    /// Commitment of the first output of the slate's transaction, the value
    /// flutter_libepiccash returned as the commit id.
    commit_id: Option<String>,
    slate_json: String,
    /// Only `epic_tx_finalize` sets it.
    #[serde(skip_serializing_if = "Option::is_none")]
    posted: Option<bool>,
    /// What the node answered when `epic_tx_finalize` could not post.
    #[serde(skip_serializing_if = "Option::is_none")]
    post_error: Option<String>,
}

fn first_output_commit(slate: &Slate) -> Option<String> {
    let output = slate.tx.outputs().first()?;
    Some(to_hex(output.commitment().0.to_vec()))
}

fn slate_out(slate: &Slate) -> Result<SlateOut, EpicError> {
    Ok(SlateOut {
        slate_id: slate.id.to_string(),
        amount: json_u64(slate.amount),
        fee: json_u64(slate.fee),
        commit_id: first_output_commit(slate),
        slate_json: slate_json_out(slate)?,
        posted: None,
        post_error: None,
    })
}

#[derive(Serialize)]
struct EstimateOut {
    fee: u64,
    /// The amount asked for.
    amount: u64,
    /// Value of the outputs the wallet would spend, the total libwallet
    /// reports for an estimate.
    total: u64,
}

/// Returns `{"fee", "amount", "total"}` or InsufficientFunds, whose details
/// hold `required` and `available` in base units.
#[no_mangle]
pub extern "C" fn epic_tx_estimate_fee(
    handle: u64,
    amount: u64,
    min_confirms: u64,
    selection_strategy_is_all: bool,
) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        session.require_network()?;
        check_estimate_amount(amount)?;
        let args = InitTxArgs {
            src_acct_name: None,
            amount,
            minimum_confirmations: min_confirms,
            max_outputs: MAX_OUTPUTS,
            num_change_outputs: NUM_CHANGE_OUTPUTS,
            selection_strategy_is_use_all: selection_strategy_is_all,
            estimate_only: Some(true),
            message: None,
            ..Default::default()
        };
        // With estimate_only libwallet adds no inputs to the slate and
        // reports the value of the selected inputs as its amount.
        let slate = with_backend(&session, |w, mask| {
            Ok(owner::init_send_tx(w, mask, args, false)?)
        })?;
        to_json(&EstimateOut {
            fee: json_u64(slate.fee),
            amount: json_u64(amount),
            total: json_u64(slate.amount),
        })
    }
}

#[derive(Serialize)]
struct TxOut {
    id: u32,
    parent_key_id: String,
    slate_id: Option<String>,
    #[serde(rename = "type")]
    tx_type: &'static str,
    /// The other party as libwallet recorded it: the Epicbox address a send
    /// went to or a slate came from. Null for a transaction that was
    /// exchanged as slates or over HTTP.
    address: Option<String>,
    creation_ts: Value,
    confirmation_ts: Value,
    confirmed: bool,
    /// Height of the block that confirmed the transaction.
    confirmation_height: Option<u64>,
    num_inputs: usize,
    num_outputs: usize,
    amount_credited: u64,
    amount_debited: u64,
    fee: Option<u64>,
    ttl_cutoff_height: Option<u64>,
    /// The participants' messages, each
    /// `{"id", "public_key", "message", "message_sig"}` as libwallet writes
    /// them, or null for an entry without any (a coinbase).
    messages: Option<Vec<Value>>,
    stored_tx: Option<String>,
    kernel_excess: Option<String>,
    kernel_lookup_min_height: Option<u64>,
    /// libwallet's stored payment proof data, if the transaction has any.
    payment_proof: Option<Value>,
}

#[derive(Serialize)]
struct TxsOut {
    refreshed_from_node: bool,
    txs: Vec<TxOut>,
}

fn tx_type_name(t: &TxLogEntryType) -> &'static str {
    match t {
        TxLogEntryType::ConfirmedCoinbase => "ConfirmedCoinbase",
        TxLogEntryType::TxReceived => "TxReceived",
        TxLogEntryType::TxSent => "TxSent",
        TxLogEntryType::TxReceivedCancelled => "TxReceivedCancelled",
        TxLogEntryType::TxSentCancelled => "TxSentCancelled",
        TxLogEntryType::TxSentMempool => "TxSentMempool",
        TxLogEntryType::TxReceivedMempool => "TxReceivedMempool",
        TxLogEntryType::TxSentCreated => "TxSentCreated",
    }
}

fn tx_out(t: TxLogEntry) -> Result<TxOut, EpicError> {
    let messages = match &t.messages {
        Some(m) => Some(
            m.messages
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        None => None,
    };
    let payment_proof = t
        .payment_proof
        .as_ref()
        .map(serde_json::to_value)
        .transpose()?;
    Ok(TxOut {
        id: t.id,
        parent_key_id: t.parent_key_id.to_hex(),
        slate_id: t.tx_slate_id.map(|u| u.to_string()),
        tx_type: tx_type_name(&t.tx_type),
        address: t.public_addr,
        // Use the same UTC spelling and precision as a serialized TxLogEntry.
        creation_ts: serde_json::to_value(t.creation_ts)?,
        confirmation_ts: serde_json::to_value(t.confirmation_ts)?,
        confirmed: t.confirmed,
        confirmation_height: t.confirmation_height.map(json_u64),
        num_inputs: t.num_inputs,
        num_outputs: t.num_outputs,
        amount_credited: json_u64(t.amount_credited),
        amount_debited: json_u64(t.amount_debited),
        fee: t.fee.map(json_u64),
        ttl_cutoff_height: t.ttl_cutoff_height.map(json_u64),
        messages,
        stored_tx: t.stored_tx,
        kernel_excess: t.kernel_excess.map(|c| to_hex(c.0.to_vec())),
        kernel_lookup_min_height: t.kernel_lookup_min_height.map(json_u64),
        payment_proof,
    })
}

/// Lists the wallet's transactions: `{"refreshed_from_node", "txs"}`.
#[no_mangle]
pub extern "C" fn epic_txs_get(handle: u64, refresh_from_node: bool) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        if refresh_from_node {
            session.require_network()?;
        }
        let mask = session.mask();
        let found = owner::retrieve_txs(
            session.wallet.clone(),
            mask.as_ref(),
            &None,
            refresh_from_node,
            None,
            None,
            None,
            None,
            None,
        )?;
        let txs = found.txs.into_iter().map(tx_out).collect::<Result<Vec<_>, _>>()?;
        to_json(&TxsOut {
            refreshed_from_node: found.refresh_from_node,
            txs,
        })
    }
}

/// `args_json` of `epic_tx_init_send` and `epic_tx_send`. Unknown keys are
/// ignored.
#[derive(Deserialize)]
struct SendArgs {
    amount: u64,
    // Every optional key is an Option so that null means the default
    // (serde's default only covers a missing key).
    #[serde(default)]
    min_confirms: Option<u64>,
    #[serde(default)]
    selection_strategy_is_all: Option<bool>,
    /// Note for the other party, stored with the transaction.
    #[serde(default)]
    message: Option<String>,
    /// Where `epic_tx_send` sends: an Epicbox address or an http(s) URL.
    #[serde(default)]
    address: Option<String>,
    /// The Epicbox server this wallet posts a slate through, as for
    /// `epic_listener_start`. Only a send to an Epicbox address reads them.
    #[serde(default)]
    epicbox_domain: Option<String>,
    #[serde(default)]
    epicbox_port: Option<u16>,
    #[serde(default)]
    epicbox_protocol_unsecure: Option<bool>,
}

impl SendArgs {
    fn min_confirms(&self) -> u64 {
        self.min_confirms.unwrap_or(DEFAULT_MIN_CONFIRMS)
    }

    /// Checks the amount and the confirmations. Callers run it before
    /// anything is built or locked.
    fn check(&self) -> Result<(), EpicError> {
        check_amount(self.amount)?;
        if self.min_confirms() == 0 {
            return Err(EpicError::invalid_argument(
                "min_confirms must be at least 1",
            ));
        }
        Ok(())
    }

    fn epicbox_server(&self) -> Result<EpicboxServer, EpicError> {
        EpicboxServer::new(
            self.epicbox_domain.as_deref(),
            self.epicbox_port.unwrap_or(0),
            self.epicbox_protocol_unsecure.unwrap_or(false),
        )
    }

    /// flutter_libepiccash stored the note it was given even when it was
    /// empty, so an empty message stays one.
    fn init_tx_args(&self) -> InitTxArgs {
        InitTxArgs {
            src_acct_name: Some(ACCOUNT.to_owned()),
            amount: self.amount,
            minimum_confirmations: self.min_confirms(),
            max_outputs: MAX_OUTPUTS,
            num_change_outputs: NUM_CHANGE_OUTPUTS,
            selection_strategy_is_use_all: self.selection_strategy_is_all.unwrap_or(false),
            message: self.message.clone(),
            ..Default::default()
        }
    }
}

/// The send over HTTP, in the order of epic-wallet's `Owner::init_send_tx`
/// with send arguments: the slate goes to the other wallet, and its answer
/// locks the inputs, is finalized and is posted. Returns the finalized
/// slate.
///
/// Nothing is locked or logged until the other wallet has answered. From
/// the lock on the wallet holds the transaction, and an error names its
/// slate; that includes a node that does not take the transaction.
fn send_http(session: &WalletSession, args: &SendArgs, address: &str) -> Result<Slate, EpicError> {
    let slate = with_backend(session, |w, mask| {
        Ok(owner::init_send_tx(w, mask, args.init_tx_args(), false)?)
    })?;
    // The flag says the node is synced, without which epic-wallet's sender
    // refuses to send.
    let sender =
        create_sender("http", address, Arc::new(AtomicBool::new(true))).map_err(send_error)?;
    let answer = match catch_unwind(AssertUnwindSafe(|| sender.send_tx(&slate))) {
        Ok(result) => result.map_err(send_error)?,
        // epic-wallet's HTTP sender unwraps what it reads from the other
        // wallet, so an answer that is not the JSON-RPC it expects ends
        // here.
        Err(payload) => {
            return Err(EpicError::new(
                EpicErrorCode::Http,
                format!(
                    "the other wallet's answer could not be read ({})",
                    caught_panic(payload).message
                ),
            ))
        }
    };
    let finalized = with_backend(session, |w, mask| {
        owner::tx_lock_outputs(w, mask, &answer, 0, Some(address.to_owned()))?;
        Ok(owner::finalize_tx(w, mask, &answer)?)
    })
    .map_err(|e| with_slate_id(e, &slate.id))?;
    session
        .node_client()
        .and_then(|c| Ok(c.post_tx(&finalized.tx, true)?))
        .map_err(|mut e| {
            log::warn!("slate {}: posting failed: {}", finalized.id, e.message);
            e.message = format!(
                "the transaction was finalized but not posted: {}",
                e.message
            );
            with_slate_id(e, &finalized.id)
        })?;
    Ok(finalized)
}

/// Builds the first slate of a send and locks its inputs. `args_json` is
/// `{"amount", "min_confirms", "selection_strategy_is_all", "message"}`;
/// only `amount` is required. Returns
/// `{"slate_id", "amount", "fee", "commit_id", "slate_json"}`.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_tx_init_send(handle: u64, args_json: *const c_char) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        session.require_network()?;
        let args: SendArgs = parse_args(args_json, "args_json")?;
        args.check()?;
        let slate = with_backend(&session, |w, mask| {
            let slate = owner::init_send_tx(w, mask, args.init_tx_args(), false)?;
            owner::tx_lock_outputs(w, mask, &slate, 0, None)
                .map_err(|e| with_slate_id(e.into(), &slate.id))?;
            Ok(slate)
        })?;
        to_json(&slate_out(&slate).map_err(|e| with_slate_id(e, &slate.id))?)
    }
}

/// Sends to an Epicbox address or to an http(s) URL. `args_json` is
/// `epic_tx_init_send`'s plus the required `"address"` and, for an Epicbox
/// address, the server this wallet posts through: `"epicbox_domain"`,
/// `"epicbox_port"` and `"epicbox_protocol_unsecure"`, read as
/// `epic_listener_start` reads them. Returns
/// `{"slate_id", "amount", "fee", "commit_id", "slate_json"}`.
///
/// Over HTTP the call waits for the other wallet: the slate goes out, its
/// answer is checked, finalized and posted, and the slate returned is the
/// finalized one. Once the other wallet has answered, the wallet holds the
/// transaction and its inputs are locked: an error from then on carries
/// `{"slate_id"}` in its details, and a node that did not take the
/// transaction is a Node error of that kind. Cancel the transaction to
/// release its inputs.
///
/// To an Epicbox address the call posts the slate, locks its inputs and
/// returns the slate as it was posted; the other wallet's answer arrives at
/// this wallet's listener, which finalizes and posts it.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_tx_send(handle: u64, args_json: *const c_char) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        session.require_network()?;
        let args: SendArgs = parse_args(args_json, "args_json")?;
        args.check()?;
        let address = args
            .address
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .ok_or_else(|| EpicError::invalid_argument("address is required"))?;

        let parsed = parse_address(address)?;
        if parsed.kind == "http" {
            // The wallet sender appends /v2/foreign to the base URL.
            let slate = send_http(&session, &args, &parsed.address)?;
            return to_json(&slate_out(&slate).map_err(|e| with_slate_id(e, &slate.id))?);
        }

        let to = EpicboxAddress::from_str(address)?;
        let server = args.epicbox_server()?;
        let slate = with_backend(&session, |w, mask| {
            Ok(owner::init_send_tx(w, mask, args.init_tx_args(), false)?)
        })?;
        // epic-wallet posts the slate as version 2 and goes on with what
        // that version holds.
        let posted = VersionedSlate::into_version(slate, SlateVersion::V2);
        // The listener waits for this before it finalizes an answer.
        let sending = session
            .epicbox_send
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        send_slate(&session, &server, &posted, &to)?;
        let slate: Slate = posted.into();
        with_backend(&session, |w, mask| {
            Ok(owner::tx_lock_outputs(w, mask, &slate, 0, Some(address.to_owned()))?)
        })
        .map_err(|e| with_slate_id(e, &slate.id))?;
        drop(sending);
        to_json(&slate_out(&slate).map_err(|e| with_slate_id(e, &slate.id))?)
    }
}

/// Receives a sender's slate: adds this wallet's output and signature and
/// records the incoming transaction. Returns `{"slate_id", "amount",
/// "fee", "commit_id", "slate_json"}` of the slate to hand back.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_tx_receive(handle: u64, slate_json: *const c_char) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        let slate = parse_slate(read_str(&slate_json, "slate_json")?)?;
        let received = with_backend(&session, |w, mask| {
            Ok(foreign::receive_tx(w, mask, &slate, Some(ACCOUNT), None, None, false)?)
        })?;
        to_json(&slate_out(&received).map_err(|e| with_slate_id(e, &received.id))?)
    }
}

/// Finalizes a send with the recipient's slate and posts the transaction.
/// Returns `{"slate_id", "amount", "fee", "commit_id", "slate_json",
/// "posted"}`. A transaction the node did not take is still finalized in
/// the wallet: the call succeeds with `posted` false and the reason in
/// `"post_error"`.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_tx_finalize(handle: u64, slate_json: *const c_char) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        session.require_network()?;
        let slate = parse_slate(read_str(&slate_json, "slate_json")?)?;
        let finalized = with_backend(&session, |w, mask| {
            Ok(owner::finalize_tx(w, mask, &slate)?)
        })?;
        let post_error = match session
            .node_client()
            .and_then(|c| Ok(c.post_tx(&finalized.tx, true)?))
        {
            Ok(()) => None,
            Err(e) => {
                log::warn!("slate {}: posting failed: {}", finalized.id, e.message);
                Some(e.message)
            }
        };
        let mut out = slate_out(&finalized).map_err(|e| with_slate_id(e, &finalized.id))?;
        out.posted = Some(post_error.is_none());
        out.post_error = post_error;
        to_json(&out)
    }
}

/// Cancels a transaction by id or slate id and unlocks its inputs.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_tx_cancel(
    handle: u64,
    tx_id: i64,
    slate_id: *const c_char,
) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        session.require_network()?;
        let (tx_id, slate_id) = tx_selector(tx_id, slate_id)?;
        let mask = session.mask();
        owner::cancel_tx(session.wallet.clone(), mask.as_ref(), &None, tx_id, slate_id)?;
        to_json(&serde_json::json!({ "cancelled": true }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn amounts() {
        assert!(check_amount(1).is_ok());
        assert!(check_amount(MAX_AMOUNT).is_ok());
        for bad in [0, MAX_AMOUNT + 1, u64::MAX] {
            let e = check_amount(bad).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::InvalidArgument, "{bad}");
        }
    }

    #[test]
    fn send_args_defaults_and_checks() {
        let args: SendArgs = serde_json::from_str(r#"{"amount": 5}"#).unwrap();
        assert!(args.check().is_ok());
        let tx = args.init_tx_args();
        assert_eq!(tx.amount, 5);
        assert_eq!(tx.minimum_confirmations, DEFAULT_MIN_CONFIRMS);
        assert_eq!(tx.max_outputs, 500);
        assert_eq!(tx.num_change_outputs, 1);
        assert!(!tx.selection_strategy_is_use_all);
        assert_eq!(tx.src_acct_name.as_deref(), Some("default"));
        assert!(tx.message.is_none() && tx.send_args.is_none());
        let server = args.epicbox_server().unwrap();
        assert_eq!(server.url(), "wss://epicbox.epiccash.com:443");

        // null means the default, and an empty message stays a message.
        let args: SendArgs = serde_json::from_str(
            r#"{"amount": 5, "min_confirms": null, "selection_strategy_is_all": null,
                "message": "", "address": null, "epicbox_domain": null,
                "epicbox_port": null, "epicbox_protocol_unsecure": null, "unknown": 1}"#,
        )
        .unwrap();
        assert!(args.check().is_ok());
        assert_eq!(args.init_tx_args().message.as_deref(), Some(""));
        assert_eq!(args.epicbox_server().unwrap(), server);

        let args: SendArgs = serde_json::from_str(
            r#"{"amount": 5, "min_confirms": 0, "message": "hi",
                "epicbox_domain": "box.example", "epicbox_port": 13420,
                "epicbox_protocol_unsecure": true}"#,
        )
        .unwrap();
        assert_eq!(
            args.check().unwrap_err().code,
            EpicErrorCode::InvalidArgument
        );
        assert_eq!(args.init_tx_args().message.as_deref(), Some("hi"));
        assert_eq!(
            args.epicbox_server().unwrap().url(),
            "ws://box.example:13420"
        );

        let args: SendArgs = serde_json::from_str(r#"{"amount": 0}"#).unwrap();
        assert_eq!(
            args.check().unwrap_err().code,
            EpicErrorCode::InvalidArgument
        );
        assert!(serde_json::from_str::<SendArgs>(r#"{"min_confirms": 1}"#).is_err());
    }

    #[test]
    fn selectors() {
        let id = CString::new("0436430c-2b02-624c-2032-570501212b00").unwrap();
        let empty = CString::new("").unwrap();
        let bad = CString::new("not-a-uuid").unwrap();
        assert_eq!(tx_selector(3, std::ptr::null()).unwrap(), (Some(3), None));
        assert_eq!(tx_selector(3, empty.as_ptr()).unwrap(), (Some(3), None));
        let (tx_id, slate) = tx_selector(-1, id.as_ptr()).unwrap();
        assert!(tx_id.is_none());
        assert_eq!(
            slate.unwrap().to_string(),
            "0436430c-2b02-624c-2032-570501212b00"
        );
        for (tx_id, slate_id) in [
            (-1, std::ptr::null()),
            (-1, empty.as_ptr()),
            (0, bad.as_ptr()),
            (i64::from(u32::MAX) + 1, std::ptr::null()),
        ] {
            let e = tx_selector(tx_id, slate_id).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::InvalidArgument);
        }
    }

    #[test]
    fn a_failed_exchange_is_an_http_error() {
        for e in [
            LibwalletError::ClientCallback(
                "Performing version check (is recipient listening?): x".into(),
            ),
            LibwalletError::ClientCallback(
                "Posting transaction slate (is recipient listening?): x".into(),
            ),
            LibwalletError::ClientCallback("Other wallet reports unrecognized API format.".into()),
            LibwalletError::GenericError("Invalid wallet comm type and destination. x".into()),
            LibwalletError::WalletComms("x".into()),
        ] {
            assert_eq!(send_error(e).code, EpicErrorCode::Http);
        }
        let e = LibwalletError::ClientCallback("node said no".into());
        assert_eq!(send_error(e).code, EpicErrorCode::Node);
        let e = LibwalletError::GenericError("something else".into());
        assert_eq!(send_error(e).code, EpicErrorCode::Internal);
    }

    #[test]
    fn slate_id_is_added_to_an_error() {
        let id = Uuid::parse_str("0436430c-2b02-624c-2032-570501212b00").unwrap();
        let e = with_slate_id(EpicError::internal("x"), &id);
        assert_eq!(e.details.unwrap()["slate_id"], id.to_string());
        let had = EpicError::internal("x").with_details(serde_json::json!({ "required": 1 }));
        let e = with_slate_id(had, &id).details.unwrap();
        assert_eq!(e["required"], 1);
        assert_eq!(e["slate_id"], id.to_string());
    }
}
