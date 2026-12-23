//! Funded transaction flows through the C ABI on the in-process test chain:
//! a send as slates and as slatepacks, cancel, a refused broadcast, the
//! synchronous HTTP send, the Epicbox listener and argument errors. Every
//! test has its own chain and wallets in a fresh tempdir.
//!
//! Harness rules (src/test_support.rs): one node call at a time per test
//! wallet, and no mining while a broadcast is in flight on the same chain.
//! A broadcast on the test chain mines a block that pays the poster.

#![cfg(feature = "test-utils")]

use std::ffi::{CStr, CString};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::raw::c_char;
use std::path::Path;
use std::ptr;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ed25519_dalek::{PublicKey as DalekPublicKey, SecretKey as DalekSecretKey};
use epic_core::global::{self, ChainTypes};
use epic_ffi::test_support::refuse_next_post;
use epic_ffi::*;
use epic_util::secp::{ContextFlag, Secp256k1};
use epic_wallet_libwallet::Slatepacker;
use serde_json::{json, Value};

const OK: i32 = 0;
const INVALID_ARGUMENT: i32 = EpicErrorCode::InvalidArgument as i32;
const JSON: i32 = EpicErrorCode::Json as i32;
const INVALID_HANDLE: i32 = EpicErrorCode::InvalidHandle as i32;
const INSUFFICIENT_FUNDS: i32 = EpicErrorCode::InsufficientFunds as i32;
const SLATE: i32 = EpicErrorCode::Slate as i32;
const TRANSACTION: i32 = EpicErrorCode::Transaction as i32;
const NOT_FOUND: i32 = EpicErrorCode::NotFound as i32;
const HTTP: i32 = EpicErrorCode::Http as i32;
const INVALID_ADDRESS: i32 = EpicErrorCode::InvalidAddress as i32;
const WALLET_BUSY: i32 = EpicErrorCode::WalletBusy as i32;

const AUTOMATED: u8 = 3;
const PASSWORD: &str = "pw";
/// Block reward in base units (about 2.38 EPIC).
const REWARD: u64 = 2_380_952_380;
const EPIC: u64 = 1_000_000_000;

fn read_result(res: EpicFfiResult) -> Result<Value, (i32, Value)> {
    let read = |p: *mut c_char| -> Option<String> {
        if p.is_null() {
            None
        } else {
            Some(unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_owned())
        }
    };
    let code = res.code;
    let data = read(res.data);
    let error = read(res.error);
    unsafe { epic_ffi_result_free(res) };
    if code == OK {
        assert!(error.is_none());
        Ok(data
            .map(|d| serde_json::from_str(&d).unwrap())
            .unwrap_or(Value::Null))
    } else {
        assert!(data.is_none());
        let e: Value = serde_json::from_str(&error.expect("error JSON")).unwrap();
        assert_eq!(e["code"], code);
        Err((code, e))
    }
}

/// Calls an entry point and reads its result with `read_result`. The
/// pointers these tests pass are NULL or come from a `CString` that lives
/// until the end of the statement, which is what the entry points require.
/// Entry points that take only integers are safe, hence the allow.
macro_rules! call {
    ($e:expr) => {{
        #[allow(unused_unsafe)]
        let res = unsafe { $e };
        read_result(res)
    }};
}

fn code_of<T>(r: Result<T, (i32, Value)>) -> i32 {
    match r {
        Ok(_) => OK,
        Err((c, _)) => c,
    }
}

fn cs(s: &str) -> CString {
    CString::new(s).unwrap()
}

fn test_wallet(chain: &Path, dir: &Path, client_id: &str) -> u64 {
    let v = call!(epic_test_create_wallet(
        cs(chain.to_str().unwrap()).as_ptr(),
        cs(dir.to_str().unwrap()).as_ptr(),
        cs(client_id).as_ptr(),
        AUTOMATED,
        ptr::null(),
        cs(PASSWORD).as_ptr(),
    ))
    .unwrap();
    v["handle"].as_u64().unwrap()
}

/// Alice and Bob on a fresh chain, with `blocks` mined to Alice.
fn alice_and_bob(tmp: &Path, blocks: u64) -> (u64, u64) {
    let chain = tmp.join("chain");
    let alice = test_wallet(&chain, &tmp.join("alice"), "alice");
    let bob = test_wallet(&chain, &tmp.join("bob"), "bob");
    if blocks > 0 {
        mine(alice, blocks);
    }
    (alice, bob)
}

fn mine(handle: u64, count: u64) -> u64 {
    call!(epic_test_mine_blocks(handle, count)).unwrap()["height"]
        .as_u64()
        .unwrap()
}

fn close(handle: u64) {
    call!(epic_wallet_close(handle)).unwrap();
}

fn balance(handle: u64, refresh: bool) -> Value {
    call!(epic_wallet_get_balance(handle, refresh, 1)).unwrap()
}

fn u(v: &Value) -> u64 {
    v.as_u64().unwrap_or_else(|| panic!("not a u64: {v}"))
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("not a string: {v}"))
}

fn estimate(handle: u64, amount: u64) -> Result<Value, (i32, Value)> {
    call!(epic_tx_estimate_fee(handle, amount, 1, false))
}

fn init_send(handle: u64, args: Value) -> Result<Value, (i32, Value)> {
    call!(epic_tx_init_send(handle, cs(&args.to_string()).as_ptr()))
}

fn send(handle: u64, args: Value) -> Result<Value, (i32, Value)> {
    call!(epic_tx_send(handle, cs(&args.to_string()).as_ptr()))
}

fn receive(handle: u64, slate_json: &str) -> Result<Value, (i32, Value)> {
    call!(epic_tx_receive(handle, cs(slate_json).as_ptr()))
}

fn finalize(handle: u64, slate_json: &str) -> Result<Value, (i32, Value)> {
    call!(epic_tx_finalize(handle, cs(slate_json).as_ptr()))
}

fn cancel(handle: u64, tx_id: i64, slate_id: Option<&str>) -> Result<Value, (i32, Value)> {
    let id = slate_id.map(cs);
    call!(epic_tx_cancel(
        handle,
        tx_id,
        id.as_ref().map_or(ptr::null(), |c| c.as_ptr()),
    ))
}

fn encode(handle: u64, slate_json: &str, recipient: Option<&str>) -> Result<Value, (i32, Value)> {
    let r = recipient.map(cs);
    call!(epic_slatepack_encode(
        handle,
        AUTOMATED,
        cs(slate_json).as_ptr(),
        r.as_ref().map_or(ptr::null(), |c| c.as_ptr()),
    ))
}

fn decode(handle: u64, armored: &str) -> Result<Value, (i32, Value)> {
    call!(epic_slatepack_decode(
        handle,
        AUTOMATED,
        cs(armored).as_ptr()
    ))
}

fn txs(handle: u64, refresh: bool) -> Value {
    call!(epic_txs_get(handle, refresh)).unwrap()
}

/// The single log entry for `slate_id`.
fn entry(txs: &Value, slate_id: &str) -> Value {
    let found: Vec<&Value> = txs["txs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["slate_id"] == slate_id)
        .collect();
    assert_eq!(found.len(), 1, "entries for {slate_id}: {txs}");
    found[0].clone()
}

fn slate_json(v: &Value) -> String {
    s(&v["slate_json"]).to_owned()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The key `handle`'s wallet signs its slatepacks with, as the 64 hex
/// characters `epic_slatepack_encode` takes as a recipient. The wallet
/// encrypts a slatepack to a key the test holds, and the test reads the
/// sender from it.
fn slatepack_key(handle: u64, slate_json: &str) -> String {
    let secret = DalekSecretKey::from_bytes(&[7u8; 32]).unwrap();
    let public = DalekPublicKey::from(&secret);
    let packed = encode(handle, slate_json, Some(&hex(public.as_bytes()))).unwrap();
    assert_eq!(packed["is_encrypted"], true);
    global::set_local_chain_type(ChainTypes::AutomatedTesting);
    let secp = Secp256k1::with_caps(ContextFlag::Commit);
    let opened =
        Slatepacker::decrypt_slatepack(s(&packed["slatepack"]).as_bytes(), &secret, 5, &secp)
            .unwrap();
    assert_eq!(opened.get_recipient().unwrap(), public);
    hex(opened.get_sender().unwrap().as_bytes())
}

/// A send whose slates travel as plain slatepacks, the way a wallet hands
/// them to a person: init on Alice, receive on Bob, finalize on Alice.
#[test]
fn send_as_slatepacks() {
    let tmp = tempfile::tempdir().unwrap();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let amount = EPIC;

    // Coinbase maturity is 3, so at height 5 the outputs of heights 1 and 2
    // are spendable.
    let b = balance(alice, true);
    assert_eq!(u(&b["amount_currently_spendable"]), 2 * REWARD, "{b}");

    // The estimate spends one output. Its total is the value of the
    // outputs it would spend, which is what libwallet reports.
    let est = estimate(alice, amount).unwrap();
    assert_eq!(
        est,
        json!({"fee": 8_000_000, "amount": amount, "total": REWARD})
    );
    let fee = u(&est["fee"]);
    // Spending every output costs less: an input lowers the fee.
    let all = call!(epic_tx_estimate_fee(alice, amount, 1, true)).unwrap();
    assert_eq!(
        all,
        json!({"fee": 7_000_000, "amount": amount, "total": 2 * REWARD})
    );

    let s1 = init_send(
        alice,
        json!({
            "amount": amount,
            "min_confirms": 1,
            "selection_strategy_is_all": false,
            "message": "for bob",
        }),
    )
    .unwrap();
    let id = s(&s1["slate_id"]).to_owned();
    assert_eq!(u(&s1["amount"]), amount);
    assert_eq!(u(&s1["fee"]), fee);
    let change = s(&s1["commit_id"]).to_owned();
    assert_eq!(change.len(), 66);
    assert!(s1.get("posted").is_none(), "{s1}");

    // The slate JSON has the three values flutter_libepic set for the other
    // EPIC wallets: a compact flag, block header version 1 and a cutoff
    // height a day past the tip when libwallet gave none.
    let j: Value = serde_json::from_str(s(&s1["slate_json"])).unwrap();
    assert_eq!(j["id"], id.as_str());
    assert_eq!(j["compact_slate"], true);
    assert_eq!(j["version_info"]["block_header_version"], 1);
    assert_eq!(j["ttl_cutoff_height"], 5 + 1440);
    assert_eq!(j["amount"], amount.to_string());
    assert_eq!(j["tx"]["body"]["outputs"][0]["commit"], change.as_str());
    assert_eq!(j["participant_data"][0]["message"], "for bob");

    // The send is logged and its input locked on Alice's side.
    let a = entry(&txs(alice, false), &id);
    assert_eq!(a["type"], "TxSent");
    assert_eq!(a["address"], "offline");
    assert_eq!(a["confirmed"], false);
    assert_eq!(u(&a["amount_debited"]), REWARD);
    assert_eq!(u(&a["amount_credited"]), REWARD - amount - fee);
    assert_eq!(u(&a["fee"]), fee);
    assert_eq!(a["num_inputs"], 1);
    assert_eq!(a["num_outputs"], 1);
    assert_eq!(a["messages"][0]["message"], "for bob");
    assert_eq!(a["stored_tx"], format!("{id}.epictx"));
    assert_eq!(s(&a["kernel_excess"]).len(), 66);
    assert!(a["confirmation_ts"].is_null());
    assert!(s(&a["creation_ts"]).contains('T'));
    let b = balance(alice, false);
    assert_eq!(u(&b["amount_locked"]), REWARD, "{b}");
    assert_eq!(u(&b["amount_currently_spendable"]), REWARD, "{b}");
    assert_eq!(
        u(&b["amount_awaiting_finalization"]),
        REWARD - amount - fee,
        "{b}"
    );

    // Anyone can read a plain slatepack, with or without a wallet.
    let p1 = encode(alice, &slate_json(&s1), None).unwrap();
    assert_eq!(p1["is_encrypted"], false);
    let armored = s(&p1["slatepack"]);
    assert!(armored.starts_with("BEGINSLATE_BIN. "), "{armored}");
    assert!(armored.ends_with(". ENDSLATE_BIN."), "{armored}");
    let d1 = decode(0, armored).unwrap();
    assert_eq!(d1, decode(bob, armored).unwrap());
    assert_eq!(d1["slate_id"], id.as_str());
    assert_eq!(d1["content"], "SendInitial");
    assert_eq!(u(&d1["amount"]), amount);
    assert_eq!(u(&d1["fee"]), fee);
    assert_eq!(d1["is_encrypted"], false);
    assert!(d1["sender"].is_null() && d1["recipient"].is_null(), "{d1}");
    // A slatepack carries no inputs or outputs: each side adds its own.
    let j: Value = serde_json::from_str(s(&d1["slate_json"])).unwrap();
    assert_eq!(j["tx"]["body"]["inputs"], json!([]));
    assert_eq!(j["tx"]["body"]["outputs"], json!([]));

    let s2 = receive(bob, &slate_json(&d1)).unwrap();
    assert_eq!(s2["slate_id"], id.as_str());
    assert_eq!(u(&s2["amount"]), amount);
    assert_eq!(u(&s2["fee"]), fee);
    let received = s(&s2["commit_id"]).to_owned();
    assert_eq!(received.len(), 66);
    assert_ne!(received, change);
    let r = entry(&txs(bob, false), &id);
    assert_eq!(r["type"], "TxReceived");
    assert_eq!(r["confirmed"], false);
    assert_eq!(u(&r["amount_credited"]), amount);
    assert_eq!(u(&r["amount_debited"]), 0);
    assert!(r["fee"].is_null(), "{r}");
    assert_eq!(r["num_outputs"], 1);
    // libwallet counts an output of a transaction that is not on the chain
    // yet as awaiting finalization, on the recipient's side too.
    let b = balance(bob, false);
    assert_eq!(u(&b["amount_awaiting_finalization"]), amount, "{b}");
    assert_eq!(u(&b["total"]), 0, "{b}");
    // Receiving twice is refused by libwallet.
    let e = receive(bob, &slate_json(&d1)).unwrap_err();
    assert_eq!(e.0, TRANSACTION, "{}", e.1);

    // The answer names the slate. Its amount and fee read as 0: a response
    // slatepack does not carry them.
    let p2 = encode(bob, &slate_json(&s2), None).unwrap();
    let d2 = decode(alice, s(&p2["slatepack"])).unwrap();
    assert_eq!(d2["slate_id"], id.as_str());
    assert_eq!(d2["content"], "SendResponse");
    assert_eq!(u(&d2["amount"]), 0);
    assert_eq!(u(&d2["fee"]), 0);

    let s3 = finalize(alice, &slate_json(&d2)).unwrap();
    assert_eq!(s3["slate_id"], id.as_str());
    assert_eq!(s3["posted"], true);
    assert_eq!(u(&s3["amount"]), amount);
    assert_eq!(u(&s3["fee"]), fee);
    let j: Value = serde_json::from_str(s(&s3["slate_json"])).unwrap();
    let outputs: Vec<&str> = j["tx"]["body"]["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| s(&o["commit"]))
        .collect();
    assert_eq!(outputs.len(), 2);
    assert!(outputs.contains(&change.as_str()) && outputs.contains(&received.as_str()));
    assert_eq!(
        decode(
            0,
            s(&encode(alice, &slate_json(&s3), None).unwrap()["slatepack"])
        )
        .unwrap()["content"],
        "FullSlate"
    );
    // The transaction context is gone once finalized.
    let e = finalize(alice, &slate_json(&d2)).unwrap_err();
    assert_eq!(e.0, NOT_FOUND, "{}", e.1);

    // The broadcast mined height 6; one more block and both sides see the
    // transaction confirmed.
    assert_eq!(mine(alice, 1), 7);
    let a = entry(&txs(alice, true), &id);
    assert_eq!(a["type"], "TxSent");
    assert_eq!(a["confirmed"], true);
    assert_eq!(a["output_height"], 6);
    assert!(a["confirmation_ts"].is_string());
    let r = entry(&txs(bob, true), &id);
    assert_eq!(r["confirmed"], true);
    assert_eq!(r["kernel_excess"], a["kernel_excess"]);
    let b = balance(bob, false);
    assert_eq!(u(&b["amount_currently_spendable"]), amount, "{b}");
    assert_eq!(u(&b["total"]), amount, "{b}");
    assert_eq!(u(&balance(alice, false)["amount_locked"]), 0);

    close(alice);
    close(bob);
}

/// The same send with slatepacks encrypted to the other side's key.
#[test]
fn send_as_encrypted_slatepacks() {
    let tmp = tempfile::tempdir().unwrap();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let carol = test_wallet(
        &tmp.path().join("chain"),
        &tmp.path().join("carol"),
        "carol",
    );
    let s1 = init_send(alice, json!({"amount": EPIC, "min_confirms": 1})).unwrap();
    let id = s(&s1["slate_id"]).to_owned();
    let alice_key = slatepack_key(alice, &slate_json(&s1));
    let bob_key = slatepack_key(bob, &slate_json(&s1));
    assert_ne!(alice_key, bob_key);
    // The same key every time.
    assert_eq!(slatepack_key(alice, &slate_json(&s1)), alice_key);

    // What follows an @ in the recipient is ignored.
    let sealed = encode(
        alice,
        &slate_json(&s1),
        Some(&format!("{bob_key}@epicbox.epic.mw")),
    )
    .unwrap();
    assert_eq!(sealed["is_encrypted"], true);
    let armored = s(&sealed["slatepack"]);
    assert!(armored.starts_with("BEGINSLATEPACK. "), "{armored}");
    assert!(armored.ends_with(". ENDSLATEPACK."), "{armored}");

    // Reading it takes a wallet, and one of the two it was made between.
    let e = decode(0, armored).unwrap_err();
    assert_eq!(e.0, SLATE);
    assert_eq!(
        e.1["message"],
        "an encrypted slatepack needs an open wallet"
    );
    assert_eq!(code_of(decode(carol, armored)), SLATE);
    let d1 = decode(bob, armored).unwrap();
    assert_eq!(d1, decode(alice, armored).unwrap());
    assert_eq!(d1["slate_id"], id.as_str());
    assert_eq!(d1["content"], "SendInitial");
    assert_eq!(d1["is_encrypted"], true);
    assert_eq!(d1["sender"], alice_key.as_str());
    assert_eq!(d1["recipient"], bob_key.as_str());
    assert_eq!(u(&d1["amount"]), EPIC);

    let s2 = receive(bob, &slate_json(&d1)).unwrap();
    let back = encode(bob, &slate_json(&s2), Some(s(&d1["sender"]))).unwrap();
    assert_eq!(back["is_encrypted"], true);
    assert_eq!(code_of(decode(carol, s(&back["slatepack"]))), SLATE);
    let d2 = decode(alice, s(&back["slatepack"])).unwrap();
    assert_eq!(d2["content"], "SendResponse");
    assert_eq!(d2["sender"], bob_key.as_str());
    assert_eq!(d2["recipient"], alice_key.as_str());
    let s3 = finalize(alice, &slate_json(&d2)).unwrap();
    assert_eq!(s3["posted"], true);
    mine(alice, 1);
    assert_eq!(entry(&txs(bob, true), &id)["confirmed"], true);
    assert_eq!(u(&balance(bob, false)["amount_currently_spendable"]), EPIC);

    // Encrypting takes a wallet and a whole key.
    let e = encode(0, &slate_json(&s1), Some(&bob_key)).unwrap_err();
    assert_eq!(e.0, INVALID_ARGUMENT, "{}", e.1);
    for bad in ["nope", &bob_key[2..], "@epicbox.epic.mw"] {
        assert_eq!(
            code_of(encode(alice, &slate_json(&s1), Some(bad))),
            INVALID_ADDRESS,
            "{bad}"
        );
    }

    close(alice);
    close(bob);
    close(carol);
}

#[test]
fn cancel_by_slate_id_and_by_tx_id() {
    let tmp = tempfile::tempdir().unwrap();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let spendable = u(&balance(alice, true)["amount_currently_spendable"]);

    // By slate id.
    let s1 = init_send(alice, json!({"amount": EPIC, "min_confirms": 1})).unwrap();
    let id = s(&s1["slate_id"]).to_owned();
    assert_eq!(u(&balance(alice, false)["amount_locked"]), REWARD);
    assert_eq!(
        cancel(alice, -1, Some(&id)).unwrap(),
        json!({"cancelled": true})
    );
    let a = entry(&txs(alice, false), &id);
    assert_eq!(a["type"], "TxSentCancelled");
    let b = balance(alice, false);
    assert_eq!(u(&b["amount_locked"]), 0, "{b}");
    assert_eq!(u(&b["amount_currently_spendable"]), spendable, "{b}");
    // A cancelled transaction cannot be cancelled again, and a coinbase
    // not at all.
    assert_eq!(code_of(cancel(alice, -1, Some(&id))), TRANSACTION);
    assert_eq!(code_of(cancel(alice, 0, None)), TRANSACTION);

    // By transaction id, and the recipient's side by slate id.
    let s1 = init_send(alice, json!({"amount": EPIC, "min_confirms": 1})).unwrap();
    let id = s(&s1["slate_id"]).to_owned();
    let p1 = encode(alice, &slate_json(&s1), None).unwrap();
    let d1 = decode(bob, s(&p1["slatepack"])).unwrap();
    receive(bob, &slate_json(&d1)).unwrap();
    assert_eq!(u(&balance(bob, false)["amount_awaiting_finalization"]), EPIC);
    let tx_id = entry(&txs(alice, false), &id)["id"].as_i64().unwrap();
    cancel(alice, tx_id, None).unwrap();
    assert_eq!(entry(&txs(alice, false), &id)["type"], "TxSentCancelled");
    assert_eq!(u(&balance(alice, false)["amount_locked"]), 0);
    cancel(bob, -1, Some(&id)).unwrap();
    assert_eq!(entry(&txs(bob, false), &id)["type"], "TxReceivedCancelled");
    assert_eq!(u(&balance(bob, false)["amount_awaiting_finalization"]), 0);

    // Unknown transactions.
    let e = cancel(alice, -1, Some("1194c530-cf6f-42db-a0f3-9e5fa0118756")).unwrap_err();
    assert_eq!(e.0, NOT_FOUND, "{}", e.1);
    assert_eq!(code_of(cancel(alice, 99, None)), NOT_FOUND);

    close(alice);
    close(bob);
}

/// A node that does not take the transaction does not fail the finalize:
/// the wallet has finalized it, and the caller learns it was not posted.
#[test]
fn a_refused_broadcast_is_reported_as_not_posted() {
    let tmp = tempfile::tempdir().unwrap();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let spendable = u(&balance(alice, true)["amount_currently_spendable"]);
    let s1 = init_send(alice, json!({"amount": EPIC, "min_confirms": 1})).unwrap();
    let id = s(&s1["slate_id"]).to_owned();
    let p1 = encode(alice, &slate_json(&s1), None).unwrap();
    let d1 = decode(bob, s(&p1["slatepack"])).unwrap();
    let s2 = receive(bob, &slate_json(&d1)).unwrap();
    let p2 = encode(bob, &slate_json(&s2), None).unwrap();
    let d2 = decode(alice, s(&p2["slatepack"])).unwrap();

    assert!(refuse_next_post(alice));
    let s3 = finalize(alice, &slate_json(&d2)).unwrap();
    assert_eq!(s3["posted"], false);
    assert_eq!(s3["slate_id"], id.as_str());
    // Nothing reached the chain.
    assert_eq!(
        call!(epic_wallet_get_chain_height(alice)).unwrap()["height"],
        5
    );
    let a = entry(&txs(alice, true), &id);
    assert_eq!(a["type"], "TxSent");
    assert_eq!(a["confirmed"], false);
    assert_eq!(u(&balance(alice, false)["amount_locked"]), REWARD);
    // The context is gone, so the same slate cannot be finalized again.
    assert_eq!(code_of(finalize(alice, &slate_json(&d2))), NOT_FOUND);

    // Cancelling gives the input back.
    cancel(alice, -1, Some(&id)).unwrap();
    let b = balance(alice, false);
    assert_eq!(u(&b["amount_locked"]), 0, "{b}");
    assert_eq!(u(&b["amount_currently_spendable"]), spendable, "{b}");

    close(alice);
    close(bob);
}

fn read_http_body(stream: &TcpStream) -> String {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut len = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 {
            return String::new();
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                len = value.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).unwrap();
    String::from_utf8(body).unwrap()
}

/// What a scripted wallet peer does with a `receive_tx` request.
#[derive(Clone, Copy, PartialEq)]
enum Peer {
    /// Receives on the wallet and answers as a listening epic-wallet does.
    Receives,
    /// Answers the request with an error result.
    Refuses,
    /// Answers every request with HTTP 500.
    Broken,
}

/// The foreign API of a listening wallet, played for `handle`'s wallet.
/// Returns its URL and the JSON-RPC methods it was asked for.
fn wallet_peer(handle: u64, peer: Peer) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let body = read_http_body(&stream);
            if body.is_empty() {
                continue;
            }
            if peer == Peer::Broken {
                let _ = write!(
                    stream,
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                continue;
            }
            let req: Value = serde_json::from_str(&body).unwrap();
            let method = req["method"].as_str().unwrap().to_owned();
            seen.lock().unwrap().push(method.clone());
            let result = if peer == Peer::Refuses && method == "receive_tx" {
                json!({"Err": {"GenericError": "not today"}})
            } else {
                match epic_ffi::test_support::foreign_api_call(handle, &method, &req["params"]) {
                    Ok(v) => json!({"Ok": v}),
                    Err(e) => json!({"Err": {"GenericError": e}}),
                }
            };
            let reply = json!({"jsonrpc": "2.0", "id": req["id"], "result": result}).to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                reply.len(),
                reply
            );
        }
    });
    (url, asked)
}

/// `epic_tx_send` to an http address: the slate goes to the other wallet's
/// foreign API, comes back, and is finalized and posted in the one call.
#[test]
fn send_to_an_http_address() {
    let tmp = tempfile::tempdir().unwrap();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    balance(alice, true);
    let (url, asked) = wallet_peer(bob, Peer::Receives);

    // With a trailing slash, as a person may paste it.
    let sent = send(
        alice,
        json!({
            "amount": EPIC,
            "min_confirms": 1,
            "address": format!("{url}/"),
            "message": "hi",
        }),
    )
    .unwrap();
    let id = s(&sent["slate_id"]).to_owned();
    assert_eq!(u(&sent["amount"]), EPIC);
    assert_eq!(u(&sent["fee"]), 8_000_000);
    assert_eq!(
        *asked.lock().unwrap(),
        ["check_version", "get_proof_address", "receive_tx"]
    );
    let j: Value = serde_json::from_str(s(&sent["slate_json"])).unwrap();
    assert_eq!(j["id"], id.as_str());
    assert_eq!(j["tx"]["body"]["outputs"].as_array().unwrap().len(), 2);

    // The send posted the transaction, which mined height 6.
    assert_eq!(mine(alice, 1), 7);
    let a = entry(&txs(alice, true), &id);
    assert_eq!(a["type"], "TxSent");
    assert_eq!(a["confirmed"], true);
    assert_eq!(u(&a["fee"]), 8_000_000);
    let r = entry(&txs(bob, true), &id);
    assert_eq!(r["type"], "TxReceived");
    assert_eq!(r["confirmed"], true);
    assert_eq!(r["messages"][0]["message"], "hi");
    assert_eq!(u(&balance(bob, false)["amount_currently_spendable"]), EPIC);
    assert_eq!(u(&balance(alice, false)["amount_locked"]), 0);

    close(alice);
    close(bob);
}

/// A send the other wallet does not answer, or refuses, is an Http error
/// that leaves nothing locked and nothing in the log.
#[test]
fn a_failed_http_send_locks_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let before = balance(alice, true);
    let logged = txs(alice, false)["txs"].as_array().unwrap().len();

    for (peer, methods, text) in [
        (Peer::Broken, vec![], "Unable to get other wallet info"),
        (
            Peer::Refuses,
            vec!["check_version", "get_proof_address", "receive_tx"],
            "not today",
        ),
    ] {
        let (url, asked) = wallet_peer(bob, peer);
        let e = send(
            alice,
            json!({"amount": EPIC, "min_confirms": 1, "address": url}),
        )
        .unwrap_err();
        assert_eq!(e.0, HTTP, "{}", e.1);
        assert!(s(&e.1["message"]).contains(text), "{}", e.1);
        assert_eq!(*asked.lock().unwrap(), methods);
        assert_eq!(txs(alice, false)["txs"].as_array().unwrap().len(), logged);
        let b = balance(alice, false);
        assert_eq!(b["amount_locked"], 0, "{b}");
        assert_eq!(
            b["amount_currently_spendable"],
            before["amount_currently_spendable"]
        );
    }
    assert_eq!(txs(bob, false)["txs"], json!([]));

    close(alice);
    close(bob);
}

/// There is one Epicbox listener per process, so the tests that start one
/// take turns.
static LISTENER_TESTS: Mutex<()> = Mutex::new(());

fn listener_status(id: u64) -> String {
    s(&call!(epic_listener_status(id)).unwrap()["status"]).to_owned()
}

/// Waits up to `secs` seconds for the listener to report `status`.
fn wait_for_status(id: u64, status: &str, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if listener_status(id) == status {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

const NO_LISTENER: fn() -> Value = || json!({"listener_id": null, "handle": null});

/// A relay that cannot be reached: the listener ends on its own, and stop
/// says why.
#[test]
fn listener_on_an_unreachable_relay() {
    let _turn = LISTENER_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    balance(alice, true);
    assert_eq!(call!(epic_listener_current()).unwrap(), NO_LISTENER());

    // A send to an Epicbox address goes through the listener's connection.
    let bob_address = s(&call!(epic_wallet_get_address(bob)).unwrap()["epicbox_address"]).to_owned();
    let e = send(
        alice,
        json!({"amount": EPIC, "min_confirms": 1, "address": bob_address}),
    )
    .unwrap_err();
    assert_eq!(e.0, HTTP, "{}", e.1);
    assert!(s(&e.1["message"]).contains("EPICBOX is not started"), "{}", e.1);
    assert_eq!(balance(alice, false)["amount_locked"], 0);

    // A port that takes connections and closes them at once.
    let relay = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = relay.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in relay.incoming() {
            drop(stream);
        }
    });
    let host = cs("127.0.0.1");
    let started = call!(epic_listener_start(alice, host.as_ptr(), port)).unwrap();
    let id = u(&started["listener_id"]);
    assert_eq!(started["handle"], alice);
    assert_eq!(call!(epic_listener_current()).unwrap(), started);

    assert!(wait_for_status(id, "exited", 20));
    // An ended listener stays registered until it is stopped or replaced.
    assert_eq!(call!(epic_listener_current()).unwrap(), started);
    let again = call!(epic_listener_start(bob, host.as_ptr(), port)).unwrap();
    assert_eq!(again["handle"], bob);
    assert_ne!(again["listener_id"], started["listener_id"]);
    assert_eq!(call!(epic_listener_current()).unwrap(), again);
    assert_eq!(listener_status(id), "exited");
    let id = u(&again["listener_id"]);
    assert!(wait_for_status(id, "exited", 20));
    // Stopping it reports how it ended.
    let stopped = call!(epic_listener_stop(id)).unwrap();
    assert_eq!(stopped["stopped"], true);
    let error = s(&stopped["error"]);
    assert!(error.contains(&format!("127.0.0.1:{port}")), "{error}");
    assert!(error.contains("stopped on its own"), "{error}");
    assert_eq!(call!(epic_listener_current()).unwrap(), NO_LISTENER());

    // An id that names no listener reads as exited and stops as stopped.
    for gone in [id, 0, u64::MAX] {
        assert_eq!(listener_status(gone), "exited");
        assert_eq!(
            call!(epic_listener_stop(gone)).unwrap(),
            json!({"stopped": true, "error": null})
        );
    }

    close(alice);
    close(bob);
}

/// A relay that takes the connection and says nothing: the listener runs,
/// holds its wallet, and is cancelled when the wallet is closed.
#[test]
fn closing_a_wallet_cancels_its_listener() {
    let _turn = LISTENER_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let (alice, bob) = alice_and_bob(tmp.path(), 0);
    let relay = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = relay.local_addr().unwrap().port();
    let held: Arc<Mutex<Option<Vec<TcpStream>>>> = Arc::new(Mutex::new(Some(Vec::new())));
    let keep = held.clone();
    thread::spawn(move || {
        for stream in relay.incoming().flatten() {
            // Kept open until the test lets go, dropped after that.
            if let Some(open) = keep.lock().unwrap().as_mut() {
                open.push(stream);
            }
        }
    });

    let host = cs("127.0.0.1");
    let started = call!(epic_listener_start(alice, host.as_ptr(), port)).unwrap();
    let id = u(&started["listener_id"]);
    assert!(wait_for_status(id, "running", 20));
    assert_eq!(call!(epic_listener_current()).unwrap(), started);

    // The one slot is taken, whichever wallet asks.
    for wallet in [alice, bob] {
        let e = call!(epic_listener_start(wallet, host.as_ptr(), port)).unwrap_err();
        assert_eq!(e.0, WALLET_BUSY, "{}", e.1);
        assert_eq!(e.1["details"], started);
    }

    // The listener holds the wallet: it cannot be deleted from under it.
    let dir = cs(tmp.path().join("alice").to_str().unwrap());
    let e = call!(epic_wallet_delete(dir.as_ptr(), alice)).unwrap_err();
    assert_eq!(e.0, WALLET_BUSY, "{}", e.1);
    assert_eq!(listener_status(id), "running");

    // Closing the wallet cancels the listener. The handle is gone at once;
    // the listener goes when its connection to the relay ends.
    close(alice);
    assert_eq!(
        code_of(call!(epic_wallet_get_address(alice))),
        INVALID_HANDLE
    );
    assert_eq!(listener_status(id), "stopping");
    let e = call!(epic_listener_start(bob, host.as_ptr(), port)).unwrap_err();
    assert_eq!(e.0, WALLET_BUSY, "{}", e.1);

    // The relay lets go: the listener ends, and stop reports that it ended
    // because it was cancelled.
    *held.lock().unwrap() = None;
    assert!(wait_for_status(id, "exited", 90));
    assert_eq!(
        call!(epic_listener_stop(id)).unwrap(),
        json!({"stopped": true, "error": null})
    );
    assert_eq!(call!(epic_listener_current()).unwrap(), NO_LISTENER());

    // With the listener gone the wallet's directory is free again.
    let alice = test_wallet(
        &tmp.path().join("chain"),
        &tmp.path().join("alice"),
        "alice",
    );
    close(alice);
    close(bob);
}

#[test]
fn argument_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let spendable = u(&balance(alice, true)["amount_currently_spendable"]);
    let some = cs("x");
    let args = cs(&json!({"amount": EPIC, "min_confirms": 1}).to_string());

    // Handles that name no wallet. 0 means "no wallet" to the slatepack
    // functions, which is not an error there.
    for h in [0u64, 12345] {
        assert_eq!(code_of(estimate(h, EPIC)), INVALID_HANDLE);
        assert_eq!(code_of(call!(epic_txs_get(h, false))), INVALID_HANDLE);
        assert_eq!(
            code_of(call!(epic_tx_init_send(h, args.as_ptr()))),
            INVALID_HANDLE
        );
        assert_eq!(
            code_of(call!(epic_tx_send(h, args.as_ptr()))),
            INVALID_HANDLE
        );
        assert_eq!(
            code_of(call!(epic_tx_receive(h, some.as_ptr()))),
            INVALID_HANDLE
        );
        assert_eq!(
            code_of(call!(epic_tx_finalize(h, some.as_ptr()))),
            INVALID_HANDLE
        );
        assert_eq!(code_of(cancel(h, 0, None)), INVALID_HANDLE);
    }
    assert_eq!(code_of(encode(12345, "{}", None)), INVALID_HANDLE);
    assert_eq!(code_of(decode(12345, "x")), INVALID_HANDLE);

    // NULL pointers.
    assert_eq!(
        code_of(call!(epic_tx_init_send(alice, ptr::null()))),
        INVALID_ARGUMENT
    );
    assert_eq!(
        code_of(call!(epic_tx_send(alice, ptr::null()))),
        INVALID_ARGUMENT
    );
    assert_eq!(
        code_of(call!(epic_tx_receive(alice, ptr::null()))),
        INVALID_ARGUMENT
    );
    assert_eq!(
        code_of(call!(epic_tx_finalize(alice, ptr::null()))),
        INVALID_ARGUMENT
    );
    assert_eq!(
        code_of(call!(epic_slatepack_encode(
            alice,
            AUTOMATED,
            ptr::null(),
            ptr::null()
        ))),
        INVALID_ARGUMENT
    );
    assert_eq!(
        code_of(call!(epic_slatepack_decode(alice, AUTOMATED, ptr::null()))),
        INVALID_ARGUMENT
    );

    // Send arguments.
    assert_eq!(
        code_of(call!(epic_tx_init_send(alice, cs("{not json").as_ptr()))),
        JSON
    );
    assert_eq!(code_of(init_send(alice, json!({"min_confirms": 1}))), JSON);
    for bad in [
        json!({"amount": 0, "min_confirms": 1}),
        json!({"amount": u64::MAX, "min_confirms": 1}),
        json!({"amount": EPIC, "min_confirms": 0}),
    ] {
        assert_eq!(
            code_of(init_send(alice, bad.clone())),
            INVALID_ARGUMENT,
            "{bad}"
        );
        let mut to = bad.clone();
        to["address"] = json!("http://127.0.0.1:1");
        assert_eq!(code_of(send(alice, to)), INVALID_ARGUMENT, "{bad}");
    }
    assert_eq!(code_of(estimate(alice, 0)), INVALID_ARGUMENT);
    assert_eq!(code_of(estimate(alice, u64::MAX)), INVALID_ARGUMENT);

    // Where a send goes.
    for missing in [json!(null), json!(""), json!("  ")] {
        let e = send(
            alice,
            json!({"amount": EPIC, "min_confirms": 1, "address": missing}),
        )
        .unwrap_err();
        assert_eq!(e.0, INVALID_ARGUMENT, "{}", e.1);
    }
    for bad in ["nope", "ftp://wallet.example", "epicbox://nope"] {
        let e = send(
            alice,
            json!({"amount": EPIC, "min_confirms": 1, "address": bad}),
        )
        .unwrap_err();
        assert_eq!(e.0, INVALID_ADDRESS, "{bad}: {}", e.1);
    }

    // Funds. The details carry libwallet's numbers.
    let e = estimate(alice, 100 * EPIC).unwrap_err();
    assert_eq!(e.0, INSUFFICIENT_FUNDS, "{}", e.1);
    assert_eq!(u(&e.1["details"]["available"]), spendable, "{}", e.1);
    assert!(u(&e.1["details"]["required"]) > 100 * EPIC, "{}", e.1);
    let e = init_send(alice, json!({"amount": 100 * EPIC, "min_confirms": 1})).unwrap_err();
    assert_eq!(e.0, INSUFFICIENT_FUNDS, "{}", e.1);
    assert_eq!(u(&e.1["details"]["available"]), spendable, "{}", e.1);
    // Without min_confirms an output needs 10 confirmations, and the chain
    // is 5 high.
    let e = init_send(alice, json!({"amount": EPIC})).unwrap_err();
    assert_eq!(e.0, INSUFFICIENT_FUNDS, "{}", e.1);
    assert_eq!(u(&e.1["details"]["available"]), 0, "{}", e.1);
    assert_eq!(
        code_of(call!(epic_tx_estimate_fee(alice, EPIC, 10, false))),
        INSUFFICIENT_FUNDS
    );

    // Slates and slatepacks that are not.
    for bad in ["{}", "nope", ""] {
        assert_eq!(code_of(receive(bob, bad)), SLATE, "{bad}");
        assert_eq!(code_of(finalize(alice, bad)), SLATE, "{bad}");
        assert_eq!(code_of(encode(alice, bad, None)), SLATE, "{bad}");
        assert_eq!(code_of(encode(0, bad, None)), SLATE, "{bad}");
    }
    for bad in [
        "hello",
        "",
        "BEGINSLATE_BIN. ENDSLATE_BIN.",
        // epic-wallet panics on this one, a frame with too little in it.
        "BEGINSLATE_BIN. nope. ENDSLATE_BIN.",
        "BEGINSLATEPACK. nope. ENDSLATEPACK.",
        "BEGINSLATE_BIN. 3sGbg7gpbbwihXc Yu1oNsYmCg12hEw. ENDSLATE_BIN.",
    ] {
        for h in [0, bob] {
            let e = decode(h, bad).unwrap_err();
            assert_eq!(e.0, SLATE, "{bad}: {}", e.1);
        }
    }
    for bad_network in [4u8, 9] {
        assert_eq!(
            code_of(call!(epic_slatepack_decode(
                0,
                bad_network,
                cs("hello").as_ptr()
            ))),
            INVALID_ARGUMENT
        );
        assert_eq!(
            code_of(call!(epic_slatepack_encode(
                0,
                bad_network,
                cs("{}").as_ptr(),
                ptr::null()
            ))),
            INVALID_ARGUMENT
        );
    }

    // Which transaction to cancel.
    assert_eq!(code_of(cancel(alice, -1, None)), INVALID_ARGUMENT);
    assert_eq!(code_of(cancel(alice, -1, Some(""))), INVALID_ARGUMENT);
    assert_eq!(
        code_of(cancel(alice, -1, Some("not-a-uuid"))),
        INVALID_ARGUMENT
    );
    assert_eq!(code_of(cancel(alice, i64::MAX, None)), INVALID_ARGUMENT);

    // None of it recorded or locked anything.
    let log = txs(alice, false);
    let log = log["txs"].as_array().unwrap();
    assert_eq!(log.len(), 5);
    assert!(log.iter().all(|t| t["type"] == "ConfirmedCoinbase"));
    assert_eq!(txs(bob, false)["txs"], json!([]));
    let b = balance(alice, false);
    assert_eq!(u(&b["amount_locked"]), 0, "{b}");
    assert_eq!(u(&b["amount_currently_spendable"]), spendable, "{b}");

    close(alice);
    close(bob);
}
