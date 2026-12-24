//! Funded transaction flows through the C ABI on the in-process test chain:
//! a send as slates, cancel, a refused broadcast, the synchronous HTTP
//! send, the send over Epicbox with both wallets' listeners, the listener's
//! life and argument errors. Every test has its own chain and wallets in a
//! fresh tempdir.
//!
//! Harness rules (src/test_support.rs): one node call at a time per test
//! wallet, and no mining while a broadcast is in flight on the same chain.
//! A broadcast on the test chain mines a block that pays the poster.

#![cfg(feature = "test-utils")]

use std::ffi::{CStr, CString};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::raw::c_char;
use std::path::Path;
use std::ptr;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use epic_ffi::test_support::refuse_next_post;
use epic_ffi::*;
use serde_json::{json, Value};
use tungstenite::Message;

const OK: i32 = 0;
const INVALID_ARGUMENT: i32 = EpicErrorCode::InvalidArgument as i32;
const JSON: i32 = EpicErrorCode::Json as i32;
const INVALID_HANDLE: i32 = EpicErrorCode::InvalidHandle as i32;
const INSUFFICIENT_FUNDS: i32 = EpicErrorCode::InsufficientFunds as i32;
const SLATE: i32 = EpicErrorCode::Slate as i32;
const TRANSACTION: i32 = EpicErrorCode::Transaction as i32;
const NOT_FOUND: i32 = EpicErrorCode::NotFound as i32;
const HTTP: i32 = EpicErrorCode::Http as i32;
const NODE: i32 = EpicErrorCode::Node as i32;
const INVALID_ADDRESS: i32 = EpicErrorCode::InvalidAddress as i32;
const WALLET_BUSY: i32 = EpicErrorCode::WalletBusy as i32;

const AUTOMATED: u8 = 3;
const PASSWORD: &str = "pw";
/// What a block pays its miner on the test chain, in base units (14.5792
/// EPIC; the rest of the 16 goes to the foundation).
const REWARD: u64 = 1_457_920_000;
const EPIC: u64 = 100_000_000;
/// Fee of a transaction with one input and two outputs, and with two inputs.
const FEE: u64 = 800_000;
const FEE_TWO_INPUTS: u64 = 700_000;

// The proxy limits simultaneous operations, but even idle chains keep
// files open. Twelve tests holding two wallets each exhausted macOS's
// default 256 descriptors. Limit live fixtures for the whole test, including
// waits for the HTTP and Epicbox peers.
static FREE_SLOTS: Mutex<usize> = Mutex::new(4);
static SLOT_RETURNED: Condvar = Condvar::new();

struct ChainSlot;

impl Drop for ChainSlot {
    fn drop(&mut self) {
        *FREE_SLOTS.lock().unwrap() += 1;
        SLOT_RETURNED.notify_one();
    }
}

fn test_directory() -> (tempfile::TempDir, ChainSlot) {
    let mut free = SLOT_RETURNED
        .wait_while(FREE_SLOTS.lock().unwrap(), |free| *free == 0)
        .unwrap();
    *free -= 1;
    drop(free);
    let slot = ChainSlot;
    (tempfile::tempdir().unwrap(), slot)
}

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

/// The public key of the wallet's Epicbox address.
fn key(handle: u64) -> String {
    s(&call!(epic_wallet_get_address(handle, 0)).unwrap()["public_key"]).to_owned()
}

/// A send as slates the wallets hand over themselves: init on Alice,
/// receive on Bob, finalize on Alice.
#[test]
fn send_as_slates() {
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let amount = EPIC;

    // Coinbase maturity is 3, so at height 5 the outputs of heights 1 and 2
    // are spendable.
    let b = balance(alice, true);
    assert_eq!(u(&b["amount_currently_spendable"]), 2 * REWARD, "{b}");
    assert_eq!(u(&b["total"]), 5 * REWARD, "{b}");

    // The estimate spends one output. Its total is the value of the
    // outputs it would spend, which is what libwallet reports.
    assert_eq!(
        estimate(alice, amount).unwrap(),
        json!({"fee": FEE, "amount": amount, "total": REWARD})
    );
    // Spending every output costs less: an input lowers the fee.
    assert_eq!(
        call!(epic_tx_estimate_fee(alice, amount, 1, true)).unwrap(),
        json!({"fee": FEE_TWO_INPUTS, "amount": amount, "total": 2 * REWARD})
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
    assert_eq!(u(&s1["fee"]), FEE);
    let change = s(&s1["commit_id"]).to_owned();
    assert_eq!(change.len(), 66);
    assert!(s1.get("posted").is_none(), "{s1}");

    // The slate JSON is libwallet's own, as flutter_libepiccash handed it
    // out.
    let j: Value = serde_json::from_str(s(&s1["slate_json"])).unwrap();
    assert_eq!(j["id"], id.as_str());
    assert_eq!(j["version_info"]["version"], 3);
    assert_eq!(j["num_participants"], 2);
    assert_eq!(j["amount"], amount.to_string());
    assert_eq!(j["fee"], FEE.to_string());
    assert_eq!(j["height"], "5");
    assert_eq!(j["tx"]["body"]["inputs"].as_array().unwrap().len(), 1);
    assert_eq!(j["tx"]["body"]["outputs"][0]["commit"], change.as_str());
    assert_eq!(j["participant_data"][0]["message"], "for bob");

    // The send is logged and its input locked on Alice's side.
    let a = entry(&txs(alice, false), &id);
    assert_eq!(a["type"], "TxSentCreated");
    assert!(a["address"].is_null(), "{a}");
    assert_eq!(a["confirmed"], false);
    assert_eq!(u(&a["amount_debited"]), REWARD);
    assert_eq!(u(&a["amount_credited"]), REWARD - amount - FEE);
    assert_eq!(u(&a["fee"]), FEE);
    assert_eq!(a["num_inputs"], 1);
    assert_eq!(a["num_outputs"], 1);
    assert_eq!(a["messages"][0]["message"], "for bob");
    assert_eq!(a["stored_tx"], format!("{id}.epictx"));
    assert_eq!(s(&a["kernel_excess"]).len(), 66);
    assert!(a["confirmation_ts"].is_null());
    assert!(a["confirmation_height"].is_null());
    assert!(s(&a["creation_ts"]).contains('T'));
    let b = balance(alice, false);
    assert_eq!(u(&b["amount_locked"]), REWARD, "{b}");
    assert_eq!(u(&b["amount_currently_spendable"]), REWARD, "{b}");
    assert_eq!(
        u(&b["amount_awaiting_finalization"]),
        REWARD - amount - FEE,
        "{b}"
    );

    let s2 = receive(bob, &slate_json(&s1)).unwrap();
    assert_eq!(s2["slate_id"], id.as_str());
    assert_eq!(u(&s2["amount"]), amount);
    assert_eq!(u(&s2["fee"]), FEE);
    // The slate now has the recipient's output too. Outputs are kept in
    // order of their commitments, and `commit_id` is the first of them,
    // which is what flutter_libepiccash reported: either side's.
    let j: Value = serde_json::from_str(s(&s2["slate_json"])).unwrap();
    let outputs: Vec<&str> = j["tx"]["body"]["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| s(&o["commit"]))
        .collect();
    assert_eq!(outputs.len(), 2);
    assert_eq!(s2["commit_id"], outputs[0]);
    assert!(outputs.contains(&change.as_str()));
    let received = outputs
        .into_iter()
        .find(|o| *o != change)
        .unwrap()
        .to_owned();
    let r = entry(&txs(bob, false), &id);
    assert_eq!(r["type"], "TxReceived");
    assert_eq!(r["confirmed"], false);
    assert_eq!(u(&r["amount_credited"]), amount);
    assert_eq!(u(&r["amount_debited"]), 0);
    assert!(r["fee"].is_null(), "{r}");
    assert_eq!(r["num_outputs"], 1);
    assert_eq!(r["messages"][0]["message"], "for bob");
    // libwallet counts an output of a transaction that is not on the chain
    // yet as awaiting finalization, on the recipient's side too.
    let b = balance(bob, false);
    assert_eq!(u(&b["amount_awaiting_finalization"]), amount, "{b}");
    assert_eq!(u(&b["total"]), 0, "{b}");
    // Receiving twice is refused by libwallet.
    let e = receive(bob, &slate_json(&s1)).unwrap_err();
    assert_eq!(e.0, TRANSACTION, "{}", e.1);

    let s3 = finalize(alice, &slate_json(&s2)).unwrap();
    assert_eq!(s3["slate_id"], id.as_str());
    assert_eq!(s3["posted"], true);
    assert!(s3.get("post_error").is_none(), "{s3}");
    assert_eq!(u(&s3["amount"]), amount);
    assert_eq!(u(&s3["fee"]), FEE);
    let j: Value = serde_json::from_str(s(&s3["slate_json"])).unwrap();
    let outputs: Vec<&str> = j["tx"]["body"]["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| s(&o["commit"]))
        .collect();
    assert_eq!(outputs.len(), 2);
    assert!(outputs.contains(&change.as_str()) && outputs.contains(&received.as_str()));
    // The transaction context is gone once finalized.
    let e = finalize(alice, &slate_json(&s2)).unwrap_err();
    assert_eq!(e.0, NOT_FOUND, "{}", e.1);

    // The broadcast mined height 6; one more block and both sides see the
    // transaction confirmed.
    assert_eq!(mine(alice, 1), 7);
    let a = entry(&txs(alice, true), &id);
    assert_eq!(a["type"], "TxSent");
    assert_eq!(a["confirmed"], true);
    assert!(a["confirmation_height"].is_u64(), "{a}");
    assert!(a["confirmation_ts"].is_string());
    let r = entry(&txs(bob, true), &id);
    assert_eq!(r["type"], "TxReceived");
    assert_eq!(r["confirmed"], true);
    assert_eq!(r["kernel_excess"], a["kernel_excess"]);
    let b = balance(bob, false);
    assert_eq!(u(&b["amount_currently_spendable"]), amount, "{b}");
    assert_eq!(u(&b["total"]), amount, "{b}");
    assert_eq!(u(&balance(alice, false)["amount_locked"]), 0);

    close(alice);
    close(bob);
}

/// An empty message is kept as one, as flutter_libepiccash kept the note it
/// was given, and no message stays none.
#[test]
fn an_empty_message_stays_a_message() {
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    balance(alice, true);
    let with = init_send(
        alice,
        json!({"amount": EPIC, "min_confirms": 1, "message": ""}),
    )
    .unwrap();
    let j: Value = serde_json::from_str(s(&with["slate_json"])).unwrap();
    assert_eq!(j["participant_data"][0]["message"], "");
    assert!(j["participant_data"][0]["message_sig"].is_string());
    let without = init_send(alice, json!({"amount": EPIC, "min_confirms": 1})).unwrap();
    let j: Value = serde_json::from_str(s(&without["slate_json"])).unwrap();
    assert!(j["participant_data"][0]["message"].is_null());
    close(alice);
    close(bob);
}

#[test]
fn cancel_by_slate_id_and_by_tx_id() {
    let (tmp, _slot) = test_directory();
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
    receive(bob, &slate_json(&s1)).unwrap();
    assert_eq!(
        u(&balance(bob, false)["amount_awaiting_finalization"]),
        EPIC
    );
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
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let spendable = u(&balance(alice, true)["amount_currently_spendable"]);
    let s1 = init_send(alice, json!({"amount": EPIC, "min_confirms": 1})).unwrap();
    let id = s(&s1["slate_id"]).to_owned();
    let s2 = receive(bob, &slate_json(&s1)).unwrap();

    assert!(refuse_next_post(alice));
    let s3 = finalize(alice, &slate_json(&s2)).unwrap();
    assert_eq!(s3["posted"], false);
    assert!(!s(&s3["post_error"]).is_empty(), "{s3}");
    assert_eq!(s3["slate_id"], id.as_str());
    // Nothing reached the chain.
    assert_eq!(
        call!(epic_wallet_get_chain_height(alice)).unwrap()["height"],
        5
    );
    let a = entry(&txs(alice, true), &id);
    assert_eq!(a["confirmed"], false);
    assert_eq!(u(&balance(alice, false)["amount_locked"]), REWARD);
    // The context is gone, so the same slate cannot be finalized again.
    assert_eq!(code_of(finalize(alice, &slate_json(&s2))), NOT_FOUND);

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
    /// Receives, and answers with a signature that does not verify.
    BadSignature,
    /// Answers every request with HTTP 500.
    Broken,
}

/// Changes the last digit of the partial signature a received slate holds.
fn spoil_signature(slate: &mut Value) {
    let mut spoiled = 0;
    for p in slate["participant_data"].as_array_mut().unwrap() {
        if let Some(sig) = p["part_sig"].as_str() {
            let (head, last) = sig.split_at(sig.len() - 1);
            let last = if last == "0" { "1" } else { "0" };
            p["part_sig"] = Value::String(format!("{head}{last}"));
            spoiled += 1;
        }
    }
    assert_eq!(spoiled, 1, "{slate}");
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
                    Ok(mut v) => {
                        if peer == Peer::BadSignature && method == "receive_tx" {
                            spoil_signature(&mut v);
                        }
                        json!({"Ok": v})
                    }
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
/// flutter_libepiccash told epic-wallet that its node was not synced, and
/// epic-wallet's HTTP sender sends nothing then.
#[test]
fn send_to_an_http_address() {
    let (tmp, _slot) = test_directory();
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
    assert_eq!(u(&sent["fee"]), FEE);
    assert_eq!(*asked.lock().unwrap(), ["check_version", "receive_tx"]);
    let j: Value = serde_json::from_str(s(&sent["slate_json"])).unwrap();
    assert_eq!(j["id"], id.as_str());
    assert_eq!(j["tx"]["body"]["outputs"].as_array().unwrap().len(), 2);

    // The send posted the transaction, which mined height 6.
    assert_eq!(mine(alice, 1), 7);
    let a = entry(&txs(alice, true), &id);
    assert_eq!(a["type"], "TxSent");
    assert_eq!(a["confirmed"], true);
    assert_eq!(u(&a["fee"]), FEE);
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
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let before = balance(alice, true);
    let logged = txs(alice, false)["txs"].as_array().unwrap().len();

    // epic-wallet's HTTP sender panics on an answer that is not JSON; the
    // panic is caught and reported as the Http error it stands for.
    for (peer, methods, text) in [
        (Peer::Broken, vec![], "could not be read"),
        (
            Peer::Refuses,
            vec!["check_version", "receive_tx"],
            "did not return a slate",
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

/// Once the other wallet has answered, epic-wallet locks the inputs, and a
/// send that fails from then on is in this wallet: an answer that does not
/// verify, or a node that does not take the transaction. The error names
/// the slate, so the caller can cancel the send.
#[test]
fn an_http_send_that_fails_after_the_answer_names_its_slate() {
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let spendable = u(&balance(alice, true)["amount_currently_spendable"]);

    for (peer, refuse_post, code, text) in [
        (Peer::BadSignature, false, None, ""),
        (Peer::Receives, true, Some(NODE), "not posted"),
    ] {
        let (url, asked) = wallet_peer(bob, peer);
        if refuse_post {
            assert!(refuse_next_post(alice));
        }
        let e = send(
            alice,
            json!({"amount": EPIC, "min_confirms": 1, "address": url}),
        )
        .unwrap_err();
        if let Some(code) = code {
            assert_eq!(e.0, code, "{}", e.1);
        }
        assert!(s(&e.1["message"]).contains(text), "{}", e.1);
        assert_eq!(*asked.lock().unwrap(), ["check_version", "receive_tx"]);
        let id = s(&e.1["details"]["slate_id"]).to_owned();

        // Nothing reached the chain, and the wallet holds the send.
        assert_eq!(
            call!(epic_wallet_get_chain_height(alice)).unwrap()["height"],
            5
        );
        let a = entry(&txs(alice, true), &id);
        assert_eq!(a["confirmed"], false);
        assert_eq!(u(&balance(alice, false)["amount_locked"]), REWARD);
        assert_eq!(entry(&txs(bob, false), &id)["type"], "TxReceived");

        // Cancelling gives the input back.
        cancel(alice, -1, Some(&id)).unwrap();
        let b = balance(alice, false);
        assert_eq!(u(&b["amount_locked"]), 0, "{b}");
        assert_eq!(u(&b["amount_currently_spendable"]), spendable, "{b}");
    }

    close(alice);
    close(bob);
}

/// What an Epicbox server knows in a test.
#[derive(Default)]
struct EpicboxState {
    next_id: u64,
    /// Posted slates that their recipient has not confirmed.
    pending: Vec<PostedSlate>,
    /// Every request, in the order it arrived: its type and whom it is
    /// about.
    requests: Vec<String>,
    /// Answer a posted slate with an error.
    refuse_posts: bool,
}

struct PostedSlate {
    id: u64,
    to_key: String,
    from: String,
    message: String,
    signature: String,
}

/// An Epicbox server for one test, on `ws://127.0.0.1:<port>`. As the real
/// one does, it opens every connection with a challenge, keeps a posted
/// slate for the key it is addressed to, hands it to a connection that
/// subscribed to that key, and forgets it when the wallet confirms it.
struct Epicbox {
    port: u16,
    state: Arc<Mutex<EpicboxState>>,
}

const CHALLENGE: &str = "7WUDtkSaKyGRUnQ22rE3QUXChV8DmA6NnunDYP4vheTpc";

impl Epicbox {
    fn start() -> Epicbox {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(EpicboxState::default()));
        let shared = state.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = shared.clone();
                thread::spawn(move || Epicbox::serve(stream, state));
            }
        });
        Epicbox { port, state }
    }

    fn serve(stream: TcpStream, state: Arc<Mutex<EpicboxState>>) {
        let Ok(mut socket) = tungstenite::accept(stream) else {
            return;
        };
        socket
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let say = |socket: &mut tungstenite::WebSocket<TcpStream>, v: Value| {
            socket.send(Message::Text(v.to_string())).is_ok()
        };
        if !say(&mut socket, json!({"type": "Challenge", "str": CHALLENGE})) {
            return;
        }
        let mut subscribed: Option<String> = None;
        let mut handed: Vec<u64> = Vec::new();
        loop {
            let request = match socket.read() {
                Ok(Message::Text(text)) => Some(serde_json::from_str::<Value>(&text).unwrap()),
                Ok(Message::Close(_)) => return,
                Ok(_) => None,
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    None
                }
                Err(_) => return,
            };
            if let Some(r) = request {
                let answer = {
                    let mut st = state.lock().unwrap();
                    match s(&r["type"]) {
                        "ClientDetails" => {
                            st.requests.push(format!(
                                "ClientDetails {} {} {}",
                                s(&r["wallet_version"]),
                                s(&r["wallet_mode"]),
                                s(&r["protocol_version"])
                            ));
                            Some(json!({"type": "Ok"}))
                        }
                        "Subscribe" => {
                            let key = s(&r["address"]).to_owned();
                            assert_eq!(r["ver"], "3.0.0");
                            assert!(!s(&r["signature"]).is_empty());
                            st.requests.push(format!("Subscribe {key}"));
                            subscribed = Some(key);
                            Some(json!({"type": "Ok"}))
                        }
                        "PostSlate" => {
                            let (from, to) = (s(&r["from"]), s(&r["to"]));
                            st.requests.push(format!("PostSlate {from} {to}"));
                            if st.refuse_posts {
                                Some(json!({
                                    "type": "Error",
                                    "kind": "InvalidRequest",
                                    "description": "not today",
                                }))
                            } else {
                                st.next_id += 1;
                                let id = st.next_id;
                                st.pending.push(PostedSlate {
                                    id,
                                    to_key: to.split('@').next().unwrap().to_owned(),
                                    from: from.to_owned(),
                                    message: s(&r["str"]).to_owned(),
                                    signature: s(&r["signature"]).to_owned(),
                                });
                                Some(json!({"type": "Ok"}))
                            }
                        }
                        "Made" => {
                            let id: u64 = s(&r["epicboxmsgid"]).parse().unwrap();
                            st.requests.push(format!("Made {} {id}", s(&r["address"])));
                            st.pending.retain(|p| p.id != id);
                            Some(json!({"type": "Ok"}))
                        }
                        other => panic!("unexpected Epicbox request {other}"),
                    }
                };
                if let Some(answer) = answer {
                    if !say(&mut socket, answer) {
                        return;
                    }
                }
            }
            let Some(key) = &subscribed else { continue };
            let due: Vec<(u64, Value)> = state
                .lock()
                .unwrap()
                .pending
                .iter()
                .filter(|p| &p.to_key == key && !handed.contains(&p.id))
                .map(|p| {
                    let slate = json!({
                        "type": "Slate",
                        "from": p.from,
                        "str": p.message,
                        "signature": p.signature,
                        "challenge": CHALLENGE,
                        "ver": "3.0.0",
                        "epicboxmsgid": p.id.to_string(),
                    });
                    (p.id, slate)
                })
                .collect();
            for (id, slate) in due {
                handed.push(id);
                if !say(&mut socket, slate) {
                    return;
                }
            }
        }
    }

    fn requests(&self) -> Vec<String> {
        self.state.lock().unwrap().requests.clone()
    }

    /// Waits up to `secs` seconds for `count` requests that start with
    /// `prefix`.
    fn wait_for(&self, prefix: &str, count: usize, secs: u64) -> bool {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < deadline {
            let seen = self
                .requests()
                .iter()
                .filter(|r| r.starts_with(prefix))
                .count();
            if seen >= count {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Starts `handle`'s listener on this server and waits until it is
    /// subscribed.
    fn listen(&self, handle: u64) -> Value {
        let started = call!(epic_listener_start(
            handle,
            cs("127.0.0.1").as_ptr(),
            self.port,
            true
        ))
        .unwrap();
        assert!(wait_for_status(u(&started["listener_id"]), "running", 20));
        started
    }

    /// `key`'s address on this server.
    fn address(&self, key: &str) -> String {
        format!("{key}@127.0.0.1:{}", self.port)
    }

    /// Send arguments that name this server and `to`'s address on it.
    fn send_args(&self, to: &str, amount: u64) -> Value {
        json!({
            "amount": amount,
            "min_confirms": 1,
            "message": "over epicbox",
            "address": self.address(to),
            "epicbox_domain": "127.0.0.1",
            "epicbox_port": self.port,
            "epicbox_protocol_unsecure": true,
        })
    }
}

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

fn stop(listener: &Value) -> Value {
    call!(epic_listener_stop(u(&listener["listener_id"]))).unwrap()
}

fn no_listener() -> Value {
    json!({"listener_id": null, "handle": null, "address": null})
}

/// A send to an Epicbox address: the slate goes to the server, the other
/// wallet's listener receives it and posts its answer, and this wallet's
/// listener finalizes the answer and posts the transaction.
#[test]
fn send_over_epicbox() {
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    balance(alice, true);
    let server = Epicbox::start();
    let (alice_key, bob_key) = (key(alice), key(bob));

    // Each wallet has a listener of its own.
    let alice_listener = server.listen(alice);
    assert!(server.wait_for("ClientDetails ", 1, 5));
    let bob_listener = server.listen(bob);
    assert_eq!(alice_listener["handle"], alice);
    assert_eq!(alice_listener["address"], server.address(&alice_key));
    assert_eq!(bob_listener["address"], server.address(&bob_key));
    assert_ne!(alice_listener["listener_id"], bob_listener["listener_id"]);
    assert_eq!(call!(epic_listener_current(alice)).unwrap(), alice_listener);
    assert_eq!(call!(epic_listener_current(bob)).unwrap(), bob_listener);
    // The relay replies Ok to both requests, so Subscribe must be first.
    assert!(server.wait_for("ClientDetails ", 2, 5));
    assert_eq!(
        server.requests(),
        [
            format!("Subscribe {alice_key}"),
            "ClientDetails 4.0.0 listener 3.0.0".to_owned(),
            format!("Subscribe {bob_key}"),
            "ClientDetails 4.0.0 listener 3.0.0".to_owned(),
        ]
    );

    let sent = send(alice, server.send_args(&bob_key, EPIC)).unwrap();
    let id = s(&sent["slate_id"]).to_owned();
    assert_eq!(u(&sent["amount"]), EPIC);
    assert_eq!(u(&sent["fee"]), FEE);
    assert_eq!(s(&sent["commit_id"]).len(), 66);
    assert!(sent.get("posted").is_none(), "{sent}");
    // What comes back is the slate as it was posted, with the sender's
    // part only.
    let j: Value = serde_json::from_str(s(&sent["slate_json"])).unwrap();
    assert_eq!(j["id"], id.as_str());
    assert_eq!(j["participant_data"].as_array().unwrap().len(), 1);

    // Bob's listener confirms the slate, then Alice's confirms his answer,
    // which it does after it has finalized and posted the transaction.
    assert!(server.wait_for("Made", 2, 120), "{:?}", server.requests());
    let requests = server.requests();
    let posts: Vec<&String> = requests
        .iter()
        .filter(|r| r.starts_with("PostSlate"))
        .collect();
    assert_eq!(
        posts,
        [
            &format!(
                "PostSlate {} {}",
                server.address(&alice_key),
                server.address(&bob_key)
            ),
            &format!(
                "PostSlate {} {}",
                server.address(&bob_key),
                server.address(&alice_key)
            ),
        ]
    );
    let made: Vec<&String> = requests.iter().filter(|r| r.starts_with("Made")).collect();
    assert_eq!(
        made,
        [&format!("Made {bob_key} 1"), &format!("Made {alice_key} 2")]
    );
    assert!(server.state.lock().unwrap().pending.is_empty());

    // The listeners are done with the node; stop them before this thread
    // asks it anything (one node call at a time per test wallet).
    for listener in [&alice_listener, &bob_listener] {
        assert_eq!(stop(listener), json!({"stopped": true, "error": null}));
    }
    assert_eq!(call!(epic_listener_current(alice)).unwrap(), no_listener());

    // Each side has the other's address, and Alice's entry says the
    // transaction was seen in the node's pool.
    let a = entry(&txs(alice, false), &id);
    assert_eq!(a["type"], "TxSentMempool", "{a}");
    assert_eq!(a["address"], server.address(&bob_key));
    assert_eq!(a["messages"][0]["message"], "over epicbox");
    let r = entry(&txs(bob, false), &id);
    assert_eq!(r["type"], "TxReceived");
    assert_eq!(r["address"], server.address(&alice_key));

    // The post mined height 6.
    assert_eq!(mine(alice, 1), 7);
    let a = entry(&txs(alice, true), &id);
    assert_eq!(a["type"], "TxSent");
    assert_eq!(a["confirmed"], true);
    let r = entry(&txs(bob, true), &id);
    assert_eq!(r["confirmed"], true);
    assert_eq!(r["kernel_excess"], a["kernel_excess"]);
    assert_eq!(u(&balance(bob, false)["amount_currently_spendable"]), EPIC);
    assert_eq!(u(&balance(alice, false)["amount_locked"]), 0);

    close(alice);
    close(bob);
}

/// A slate that waits on the server is handed over when its wallet starts
/// listening, and a send needs no listener of its own.
#[test]
fn a_slate_waits_for_its_listener() {
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    balance(alice, true);
    let server = Epicbox::start();
    let bob_key = key(bob);

    let sent = send(alice, server.send_args(&bob_key, EPIC)).unwrap();
    let id = s(&sent["slate_id"]).to_owned();
    assert_eq!(server.state.lock().unwrap().pending.len(), 1);
    // The inputs are locked for the address the slate went to.
    let a = entry(&txs(alice, false), &id);
    assert_eq!(a["type"], "TxSentCreated");
    assert_eq!(a["address"], server.address(&bob_key));
    assert_eq!(u(&balance(alice, false)["amount_locked"]), REWARD);
    assert_eq!(txs(bob, false)["txs"], json!([]));

    let bob_listener = server.listen(bob);
    assert!(server.wait_for("Made", 1, 60), "{:?}", server.requests());
    assert_eq!(stop(&bob_listener), json!({"stopped": true, "error": null}));
    assert_eq!(entry(&txs(bob, false), &id)["type"], "TxReceived");
    // Bob's answer now waits for Alice.
    let waiting = server.state.lock().unwrap().pending.len();
    assert_eq!(waiting, 1);

    // Until it is finalized the send can be cancelled.
    cancel(alice, -1, Some(&id)).unwrap();
    assert_eq!(u(&balance(alice, false)["amount_locked"]), 0);

    close(alice);
    close(bob);
}

/// A server that refuses the slate fails the send, and one that cannot be
/// reached does too. Neither locks anything.
#[test]
fn a_failed_epicbox_send_locks_nothing() {
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let before = balance(alice, true);
    let logged = txs(alice, false)["txs"].as_array().unwrap().len();
    let bob_key = key(bob);
    let unchanged = |what: &str| {
        assert_eq!(
            txs(alice, false)["txs"].as_array().unwrap().len(),
            logged,
            "{what}"
        );
        let b = balance(alice, false);
        assert_eq!(b["amount_locked"], 0, "{what}: {b}");
        assert_eq!(
            b["amount_currently_spendable"], before["amount_currently_spendable"],
            "{what}"
        );
    };

    let server = Epicbox::start();
    server.state.lock().unwrap().refuse_posts = true;
    let e = send(alice, server.send_args(&bob_key, EPIC)).unwrap_err();
    assert_eq!(e.0, HTTP, "{}", e.1);
    let message = s(&e.1["message"]);
    assert!(message.contains("refused the slate"), "{message}");
    assert!(message.contains("not today"), "{message}");
    unchanged("refused");

    // A port that takes connections and closes them at once.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in closed.incoming() {
            drop(stream);
        }
    });
    let mut args = server.send_args(&bob_key, EPIC);
    args["epicbox_port"] = json!(port);
    let e = send(alice, args).unwrap_err();
    assert_eq!(e.0, HTTP, "{}", e.1);
    let message = s(&e.1["message"]);
    assert!(
        message.contains(&format!("ws://127.0.0.1:{port}")),
        "{message}"
    );
    unchanged("unreachable");

    // The address has to be one, and the server a host name.
    let mut args = server.send_args(&bob_key, EPIC);
    args["address"] = json!(format!("{bob_key}@127.0.0.1:"));
    assert_eq!(code_of(send(alice, args)), INVALID_ADDRESS);
    let mut args = server.send_args(&bob_key, EPIC);
    args["epicbox_domain"] = json!("ws://127.0.0.1");
    assert_eq!(code_of(send(alice, args)), INVALID_ARGUMENT);
    unchanged("arguments");

    close(alice);
    close(bob);
}

/// A server that cannot be reached: the listener ends on its own, and stop
/// says why.
#[test]
fn listener_on_an_unreachable_server() {
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 0);
    assert_eq!(call!(epic_listener_current(alice)).unwrap(), no_listener());

    // A port that takes connections and closes them at once.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in closed.incoming() {
            drop(stream);
        }
    });
    let host = cs("127.0.0.1");
    let started = call!(epic_listener_start(alice, host.as_ptr(), port, true)).unwrap();
    let id = u(&started["listener_id"]);
    assert_eq!(started["handle"], alice);
    assert_eq!(
        started["address"],
        format!("{}@127.0.0.1:{port}", key(alice))
    );
    assert!(wait_for_status(id, "exited", 20));
    // An ended listener stays registered until it is stopped or replaced.
    assert_eq!(call!(epic_listener_current(alice)).unwrap(), started);
    assert_eq!(call!(epic_listener_current(bob)).unwrap(), no_listener());
    let again = call!(epic_listener_start(alice, host.as_ptr(), port, true)).unwrap();
    assert_ne!(again["listener_id"], started["listener_id"]);
    assert_eq!(call!(epic_listener_current(alice)).unwrap(), again);
    assert_eq!(listener_status(id), "exited");
    let id = u(&again["listener_id"]);
    assert!(wait_for_status(id, "exited", 20));
    // Stopping it reports how it ended.
    let stopped = stop(&again);
    assert_eq!(stopped["stopped"], true);
    let error = s(&stopped["error"]);
    assert!(error.contains(&format!("ws://127.0.0.1:{port}")), "{error}");
    assert_eq!(call!(epic_listener_current(alice)).unwrap(), no_listener());

    // An id that names no listener reads as exited and stops as stopped.
    for gone in [id, 0, u64::MAX] {
        assert_eq!(listener_status(gone), "exited");
        assert_eq!(
            call!(epic_listener_stop(gone)).unwrap(),
            json!({"stopped": true, "error": null})
        );
    }

    // The server: a host name, without a scheme.
    let e = call!(epic_listener_start(
        alice,
        cs("wss://box.example").as_ptr(),
        0,
        false
    ))
    .unwrap_err();
    assert_eq!(e.0, INVALID_ARGUMENT, "{}", e.1);

    close(alice);
    close(bob);
}

/// A listener is its wallet's only one. It ends when it is stopped, when
/// the server ends the connection and when its wallet is closed or
/// deleted.
#[test]
fn a_listener_ends_with_its_wallet() {
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 0);
    let server = Epicbox::start();
    let started = server.listen(alice);
    let id = u(&started["listener_id"]);

    // One listener per wallet: a second start names the first.
    let host = cs("127.0.0.1");
    let e = call!(epic_listener_start(alice, host.as_ptr(), server.port, true)).unwrap_err();
    assert_eq!(e.0, WALLET_BUSY, "{}", e.1);
    assert_eq!(e.1["details"], json!({"listener_id": id, "handle": alice}));
    // Another wallet's listener is its own affair.
    let bobs = server.listen(bob);
    assert_eq!(stop(&bobs), json!({"stopped": true, "error": null}));
    assert_eq!(call!(epic_listener_current(bob)).unwrap(), no_listener());
    assert_eq!(listener_status(id), "running");

    // Stopped and started again.
    assert_eq!(stop(&started), json!({"stopped": true, "error": null}));
    assert_eq!(listener_status(id), "exited");
    let started = server.listen(alice);
    let id = u(&started["listener_id"]);

    // Closing the wallet cancels the listener. The handle is gone at once,
    // the listener within its next look at the connection.
    close(alice);
    assert_eq!(
        code_of(call!(epic_wallet_get_address(alice, 0))),
        INVALID_HANDLE
    );
    assert!(wait_for_status(id, "exited", 20));
    assert_eq!(
        call!(epic_listener_stop(id)).unwrap(),
        json!({"stopped": true, "error": null})
    );

    // With the listener gone the wallet's directory is free again.
    let alice = test_wallet(
        &tmp.path().join("chain"),
        &tmp.path().join("alice"),
        "alice",
    );

    // Deleting an open wallet closes it, which stops its listener too.
    let started = server.listen(alice);
    let id = u(&started["listener_id"]);
    let dir = cs(tmp.path().join("alice").to_str().unwrap());
    call!(epic_wallet_delete(dir.as_ptr(), alice)).unwrap();
    assert!(!tmp.path().join("alice").join("wallet_data").exists());
    assert!(wait_for_status(id, "exited", 20));
    close(bob);
}

/// A listener whose server takes the connection and then says nothing is
/// still connecting, for as long as the handshake's timeout. It keeps
/// nothing of its wallet meanwhile: a stop does not wait for it, and the
/// wallet's directory is free as soon as the wallet is closed.
#[test]
fn a_listener_that_is_connecting_does_not_hold_its_wallet() {
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 0);
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    thread::spawn(move || {
        let mut held = Vec::new();
        for stream in silent.incoming() {
            held.push(stream);
        }
    });
    let host = cs("127.0.0.1");
    let listen = |wallet: u64| {
        let started = call!(epic_listener_start(wallet, host.as_ptr(), port, true)).unwrap();
        assert_eq!(listener_status(u(&started["listener_id"])), "starting");
        started
    };

    // Stopped while it waits for the server.
    let started = listen(alice);
    let asked = Instant::now();
    assert_eq!(stop(&started), json!({"stopped": true, "error": null}));
    assert!(
        asked.elapsed() < Duration::from_secs(8),
        "{:?}",
        asked.elapsed()
    );
    assert_eq!(call!(epic_listener_current(alice)).unwrap(), no_listener());

    // Closed while it waits: the wallet opens again at once.
    listen(alice);
    close(alice);
    let alice = test_wallet(
        &tmp.path().join("chain"),
        &tmp.path().join("alice"),
        "alice",
    );

    // Deleted while it waits.
    listen(alice);
    let dir = cs(tmp.path().join("alice").to_str().unwrap());
    call!(epic_wallet_delete(dir.as_ptr(), alice)).unwrap();
    assert!(!tmp.path().join("alice").join("wallet_data").exists());
    assert_eq!(
        code_of(call!(epic_wallet_get_address(alice, 0))),
        INVALID_HANDLE
    );
    close(bob);
}

#[test]
fn argument_errors() {
    let (tmp, _slot) = test_directory();
    let (alice, bob) = alice_and_bob(tmp.path(), 5);
    let spendable = u(&balance(alice, true)["amount_currently_spendable"]);
    let some = cs("x");
    let args = cs(&json!({"amount": EPIC, "min_confirms": 1}).to_string());

    // Handles that name no wallet.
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
        assert_eq!(
            code_of(call!(epic_listener_start(h, ptr::null(), 0, false))),
            INVALID_HANDLE
        );
        assert_eq!(call!(epic_listener_current(h)).unwrap(), no_listener());
    }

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
    assert_eq!(
        call!(epic_tx_estimate_fee(alice, 0, 1, true)).unwrap(),
        json!({"fee": FEE_TWO_INPUTS, "amount": 0, "total": 2 * REWARD})
    );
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
    let e = estimate(alice, 1000 * EPIC).unwrap_err();
    assert_eq!(e.0, INSUFFICIENT_FUNDS, "{}", e.1);
    assert_eq!(u(&e.1["details"]["available"]), spendable, "{}", e.1);
    assert!(u(&e.1["details"]["required"]) > 1000 * EPIC, "{}", e.1);
    let e = init_send(alice, json!({"amount": 1000 * EPIC, "min_confirms": 1})).unwrap_err();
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

    // Slates that are not.
    for bad in ["{}", "nope", ""] {
        assert_eq!(code_of(receive(bob, bad)), SLATE, "{bad}");
        assert_eq!(code_of(finalize(alice, bad)), SLATE, "{bad}");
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
