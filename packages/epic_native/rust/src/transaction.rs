//! Transaction entry points: fee estimate, history, the slate flow in three
//! steps (init, receive, finalize), the synchronous send over Epicbox or
//! HTTP, and cancel.
//!
//! Each entry point makes the libwallet calls flutter_libepic made for the
//! same step, in the same order, so a wallet behaves the same on either
//! plugin. The sends go through epic-wallet's Owner API, whose
//! `init_send_tx` does the whole exchange: build the slate, hand it to the
//! other wallet, check what comes back, lock the outputs, finalize and
//! post.
//!
//! Locking: libwallet's `&mut WalletBackend` functions run with the wallet
//! mutex held (`with_backend`). Functions that take the wallet `Arc`
//! (`retrieve_txs`, `cancel_tx`, the Owner API) lock it themselves, and
//! posting a transaction runs with it released: the test chain mines a
//! posted transaction at once and locks the posting wallet to pay it the
//! coinbase.

use std::os::raw::c_char;
use std::sync::mpsc;

use epic_keychain::ExtKeychain;
use epic_util::secp::key::SecretKey;
use epic_util::ToHex;
use epic_wallet_api::Owner;
use epic_wallet_libwallet::api_impl::{foreign, owner};
use epic_wallet_libwallet::{
    Error as LibwalletError, InitTxArgs, InitTxSendArgs, NodeClient, Slate, TxLogEntry,
    TxLogEntryType, WalletBackend,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::address::parse_address;
use crate::config::FfiNodeClient;
use crate::error::{
    json_u64, read_opt_nonempty, read_str, to_json, EpicError, EpicErrorCode, EpicFfiResult,
};
use crate::handle::{get_session, WalletLc, WalletSession};

type Backend = dyn WalletBackend<'static, FfiNodeClient, ExtKeychain>;

type OwnerApi = Owner<WalletLc, FfiNodeClient, ExtKeychain>;

/// libwallet's default when the caller gives no `min_confirms`.
const DEFAULT_MIN_CONFIRMS: u64 = 10;

/// Most outputs one transaction selects, and the number of change outputs
/// it makes. The values flutter_libepic sent with.
const MAX_OUTPUTS: u32 = 500;
const NUM_CHANGE_OUTPUTS: u32 = 1;

/// Number of outputs the recipient makes.
const RECIPIENT_OUTPUTS: usize = 1;

/// The account flutter_libepic spent from. A wallet without an account of
/// this name spends from its active account.
const SOURCE_ACCOUNT: &str = "default";

/// The address tag libwallet stores on the log entry of a send that leaves
/// the wallet as a slate.
const OFFLINE_ADDRESS_TAG: &str = "offline";

/// Blocks added to the chain height for the `ttl_cutoff_height` written
/// into the JSON of a slate that has none, about one day.
const DEFAULT_TTL_BLOCKS: u64 = 1440;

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

/// epic-wallet's Owner API over the session's wallet. It is given a status
/// channel so that it does not start a logging thread of its own; nothing
/// reads the channel, and libwallet ignores a status message it cannot
/// send.
fn owner_api(session: &WalletSession) -> OwnerApi {
    let (status, _) = mpsc::channel();
    Owner::new(session.wallet.clone(), Some(status), None)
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

/// Maps an error of the Owner API's send. It reports a failure to reach
/// the other wallet as text in a GenericError or a ClientCallback, which
/// would read as an internal or a node error: those become Http.
fn send_error(e: LibwalletError) -> EpicError {
    let other_wallet = match &e {
        LibwalletError::GenericError(m) => {
            m.starts_with("Unable to create a sender")
                || m.starts_with("Unable to get other wallet info")
        }
        LibwalletError::ClientCallback(m) => {
            m.starts_with("Unable to send slate") || m == "unsupported payment method"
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

/// The chain height from the wallet's node, if it answers.
fn chain_height(session: &WalletSession) -> Option<u64> {
    let client = session.node_client().ok()?;
    client.get_chain_tip().ok().map(|tip| tip.0)
}

/// A slate as the JSON this package hands out, which is the JSON
/// flutter_libepic handed out: libwallet's own serialization with three
/// values set for the wallets that read it (epic713 and EPIC-Qt).
/// `version_info.block_header_version` is 1, `compact_slate` is true, and a
/// slate without a `ttl_cutoff_height` gets one of `DEFAULT_TTL_BLOCKS`
/// past `tip`, or past the slate's own height when there is no tip.
pub(crate) fn slate_json_out(slate: &Slate, tip: Option<u64>) -> Result<String, EpicError> {
    let mut json = serde_json::to_value(slate)?;
    if let Some(info) = json.get_mut("version_info").and_then(Value::as_object_mut) {
        info.insert("block_header_version".to_owned(), Value::from(1));
    }
    if json.get("ttl_cutoff_height").is_none_or(Value::is_null) {
        let base = tip
            .or_else(|| json.get("height").and_then(Value::as_u64))
            .unwrap_or(0);
        json["ttl_cutoff_height"] = Value::from(base.saturating_add(DEFAULT_TTL_BLOCKS));
    }
    json["compact_slate"] = Value::Bool(true);
    Ok(serde_json::to_string(&json)?)
}

/// Parses slate JSON of any version libwallet reads.
pub(crate) fn parse_slate(slate_json: &str) -> Result<Slate, EpicError> {
    Ok(Slate::deserialize_upgrade_plain(slate_json)?)
}

/// What the slate functions return.
#[derive(Serialize)]
struct SlateOut {
    slate_id: String,
    amount: u64,
    fee: u64,
    /// Commitment of the first output of the slate's transaction, the value
    /// flutter_libepic returned as the commit id.
    commit_id: Option<String>,
    slate_json: String,
    /// Only `epic_tx_finalize` sets it.
    #[serde(skip_serializing_if = "Option::is_none")]
    posted: Option<bool>,
}

fn first_output_commit(slate: &Slate) -> Option<String> {
    let tx = slate.tx.as_ref()?;
    tx.body.outputs.first().map(|o| o.commitment().0.to_hex())
}

fn slate_out(session: &WalletSession, slate: &Slate) -> Result<SlateOut, EpicError> {
    Ok(SlateOut {
        slate_id: slate.id.to_string(),
        amount: json_u64(slate.amount),
        fee: json_u64(slate.fee),
        commit_id: first_output_commit(slate),
        slate_json: slate_json_out(slate, chain_height(session))?,
        posted: None,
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
        check_amount(amount)?;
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
            Ok(owner::init_send_tx(w, mask, &args, false, RECIPIENT_OUTPUTS)?)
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
    /// The other party as libwallet recorded it: an Epicbox address, a URL
    /// or a tag such as "offline".
    address: Option<String>,
    creation_ts: String,
    confirmation_ts: Option<String>,
    confirmed: bool,
    /// Height of the transaction's confirmed output; 0 until libwallet has
    /// seen one.
    output_height: u64,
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
    reverted_after_secs: Option<u64>,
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
        TxLogEntryType::TxReverted => "TxReverted",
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
    Ok(TxOut {
        id: t.id,
        parent_key_id: t.parent_key_id.to_hex(),
        slate_id: t.tx_slate_id.map(|u| u.to_string()),
        tx_type: tx_type_name(&t.tx_type),
        address: t.address,
        creation_ts: t.creation_ts.to_rfc3339(),
        confirmation_ts: t.confirmation_ts.map(|ts| ts.to_rfc3339()),
        confirmed: t.confirmed,
        output_height: json_u64(t.output_height),
        num_inputs: t.num_inputs,
        num_outputs: t.num_outputs,
        amount_credited: json_u64(t.amount_credited),
        amount_debited: json_u64(t.amount_debited),
        fee: t.fee.map(json_u64),
        ttl_cutoff_height: t.ttl_cutoff_height.map(json_u64),
        messages,
        stored_tx: t.stored_tx,
        kernel_excess: t.kernel_excess.map(|c| c.0.to_hex()),
        kernel_lookup_min_height: t.kernel_lookup_min_height.map(json_u64),
        reverted_after_secs: t.reverted_after.map(|d| d.as_secs()),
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
        let (refreshed, txs) = owner::retrieve_txs(
            session.wallet.clone(),
            mask.as_ref(),
            &None,
            refresh_from_node,
            None,
            None,
            None,
        )?;
        let txs = txs.into_iter().map(tx_out).collect::<Result<Vec<_>, _>>()?;
        to_json(&TxsOut {
            refreshed_from_node: refreshed,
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
}

impl SendArgs {
    fn min_confirms(&self) -> u64 {
        self.min_confirms.unwrap_or(DEFAULT_MIN_CONFIRMS)
    }

    /// Checks the amount and the confirmations. Callers run it before
    /// anything is built or locked.
    fn check(&self) -> Result<(), EpicError> {
        check_amount(self.amount)?;
        // The Owner API refuses 0 as well, after it has refreshed the
        // wallet from the node.
        if self.min_confirms() == 0 {
            return Err(EpicError::invalid_argument(
                "min_confirms must be at least 1",
            ));
        }
        Ok(())
    }

    fn init_tx_args(&self, send_args: Option<InitTxSendArgs>) -> InitTxArgs {
        InitTxArgs {
            src_acct_name: Some(SOURCE_ACCOUNT.to_owned()),
            amount: self.amount,
            minimum_confirmations: self.min_confirms(),
            max_outputs: MAX_OUTPUTS,
            num_change_outputs: NUM_CHANGE_OUTPUTS,
            selection_strategy_is_use_all: self.selection_strategy_is_all.unwrap_or(false),
            message: self.message.clone().filter(|m| !m.is_empty()),
            send_args,
            ..Default::default()
        }
    }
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
        let mask = session.mask();
        let slate = owner_api(&session).init_send_tx(
            mask.as_ref(),
            &args.init_tx_args(None),
            RECIPIENT_OUTPUTS,
        )?;
        with_backend(&session, |w, mask| {
            Ok(owner::tx_lock_outputs(
                w,
                mask,
                &slate,
                Some(OFFLINE_ADDRESS_TAG.to_owned()),
                0,
                false,
            )?)
        })
        .map_err(|e| with_slate_id(e, &slate.id))?;
        to_json(&slate_out(&session, &slate).map_err(|e| with_slate_id(e, &slate.id))?)
    }
}

/// Sends to an Epicbox address or an http(s) URL and waits for the other
/// wallet: the slate goes out, its answer is checked, finalized and posted
/// in this one call. `args_json` is `epic_tx_init_send`'s plus the required
/// `"address"`. A send to an Epicbox address needs the wallet's listener
/// running. Returns `{"slate_id", "amount", "fee", "commit_id",
/// "slate_json"}` of the finalized slate.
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
        let send_args = InitTxSendArgs {
            method: parse_address(address)?.kind.to_owned(),
            dest: address.to_owned(),
            apisecret: None,
            finalize: true,
            post_tx: true,
            fluff: true,
        };
        let mask = session.mask();
        let slate = owner_api(&session)
            .init_send_tx(
                mask.as_ref(),
                &args.init_tx_args(Some(send_args)),
                RECIPIENT_OUTPUTS,
            )
            .map_err(send_error)?;
        to_json(&slate_out(&session, &slate).map_err(|e| with_slate_id(e, &slate.id))?)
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
        session.require_network()?;
        let slate = parse_slate(read_str(&slate_json, "slate_json")?)?;
        let received = with_backend(&session, |w, mask| {
            let (slate, _context) = foreign::receive_tx(
                w, mask, &slate, None, None, None, &None, None, false, true,
            )?;
            Ok(slate)
        })?;
        to_json(&slate_out(&session, &received).map_err(|e| with_slate_id(e, &received.id))?)
    }
}

/// Finalizes a send with the recipient's slate and posts the transaction.
/// Returns `{"slate_id", "amount", "fee", "commit_id", "slate_json",
/// "posted"}`. A transaction the node did not take is still finalized in
/// the wallet: the call succeeds with `posted` false.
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
            let (slate, _context) = owner::finalize_tx(w, mask, &slate, true, false)?;
            Ok(slate)
        })?;
        let posted = match finalized.tx.as_ref() {
            Some(tx) => match session.node_client().and_then(|c| Ok(c.post_tx(tx, true)?)) {
                Ok(()) => true,
                Err(e) => {
                    log::warn!("slate {}: posting failed: {}", finalized.id, e.message);
                    false
                }
            },
            None => {
                log::warn!("slate {}: nothing to post", finalized.id);
                false
            }
        };
        let mut out =
            slate_out(&session, &finalized).map_err(|e| with_slate_id(e, &finalized.id))?;
        out.posted = Some(posted);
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
        let tx = args.init_tx_args(None);
        assert_eq!(tx.amount, 5);
        assert_eq!(tx.minimum_confirmations, DEFAULT_MIN_CONFIRMS);
        assert_eq!(tx.max_outputs, 500);
        assert_eq!(tx.num_change_outputs, 1);
        assert!(!tx.selection_strategy_is_use_all);
        assert_eq!(tx.src_acct_name.as_deref(), Some("default"));
        assert!(tx.message.is_none() && tx.send_args.is_none());

        // null means the default, and an empty message is no message.
        let args: SendArgs = serde_json::from_str(
            r#"{"amount": 5, "min_confirms": null, "selection_strategy_is_all": null,
                "message": "", "address": null, "unknown": 1}"#,
        )
        .unwrap();
        assert!(args.check().is_ok());
        assert!(args.init_tx_args(None).message.is_none());

        let args: SendArgs =
            serde_json::from_str(r#"{"amount": 5, "min_confirms": 0, "message": "hi"}"#).unwrap();
        assert_eq!(
            args.check().unwrap_err().code,
            EpicErrorCode::InvalidArgument
        );
        assert_eq!(args.init_tx_args(None).message.as_deref(), Some("hi"));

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
            LibwalletError::GenericError("Unable to create a sender, x".into()),
            LibwalletError::GenericError("Unable to get other wallet info, x".into()),
            LibwalletError::ClientCallback("Unable to send slate 1 with epicbox, x".into()),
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
