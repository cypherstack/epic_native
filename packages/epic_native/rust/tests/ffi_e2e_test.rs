//! End-to-end tests that drive the C ABI the way a C or Dart caller would:
//! CString arguments in, JSON out, every result freed.

#![cfg(feature = "test-utils")]

use std::ffi::{c_void, CStr, CString};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use epic_ffi::test_support::{chain_is_open, refuse_next_range, retain_session};
use epic_ffi::*;
use serde_json::{json, Value};

const OK: i32 = 0;
const INVALID_ARGUMENT: i32 = EpicErrorCode::InvalidArgument as i32;
const INVALID_UTF8: i32 = EpicErrorCode::InvalidUtf8 as i32;
const JSON: i32 = EpicErrorCode::Json as i32;
const WALLET_NOT_FOUND: i32 = EpicErrorCode::WalletNotFound as i32;
const INVALID_PASSWORD: i32 = EpicErrorCode::InvalidPassword as i32;
const WALLET_EXISTS: i32 = EpicErrorCode::WalletExists as i32;
const INVALID_HANDLE: i32 = EpicErrorCode::InvalidHandle as i32;
const LIFECYCLE: i32 = EpicErrorCode::Lifecycle as i32;
const NODE: i32 = EpicErrorCode::Node as i32;
const INTERNAL_PANIC: i32 = EpicErrorCode::InternalPanic as i32;
const WALLET_BUSY: i32 = EpicErrorCode::WalletBusy as i32;
const INVALID_ADDRESS: i32 = EpicErrorCode::InvalidAddress as i32;
const INVALID_MNEMONIC: i32 = EpicErrorCode::InvalidMnemonic as i32;
const NOT_SUPPORTED: i32 = EpicErrorCode::NotSupported as i32;
const SLATE: i32 = EpicErrorCode::Slate as i32;

const MAINNET: u8 = 0;
const FLOONET: u8 = 1;
const AUTOMATED: u8 = 3;

const PASSWORD: &str = "correct horse";
/// BIP39 test vector (valid checksum).
const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const UNREACHABLE_NODE: &str = "http://127.0.0.1:1";

/// Reads and frees a result. Ok carries the data JSON (Null when the
/// function returns nothing); Err carries the code and the error JSON.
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
        assert!(error.is_none(), "success must not carry an error");
        Ok(data
            .map(|d| serde_json::from_str(&d).unwrap())
            .unwrap_or(Value::Null))
    } else {
        assert!(data.is_none(), "failure must not carry data");
        let e: Value = serde_json::from_str(&error.expect("error JSON")).unwrap();
        assert_eq!(
            e["code"], code,
            "error JSON code must match the result code"
        );
        assert!(e["message"].is_string());
        assert!(e.get("details").is_some());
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

fn path_str(p: &Path) -> String {
    p.to_str().unwrap().to_owned()
}

fn config(dir: &str, network: u8) -> CString {
    cs(&json!({
        "wallet_dir": dir,
        "network": network,
        "node_url": UNREACHABLE_NODE,
        "node_api_secret": null,
    })
    .to_string())
}

fn create(dir: &str, network: u8, mnemonic: Option<&str>) -> Result<u64, (i32, Value)> {
    let m = mnemonic.map(cs);
    let v = call!(epic_wallet_create(
        config(dir, network).as_ptr(),
        m.as_ref().map_or(ptr::null(), |m| m.as_ptr()),
        cs(PASSWORD).as_ptr(),
    ))?;
    Ok(v["handle"].as_u64().unwrap())
}

fn open_with(dir: &str, network: u8, password: &str) -> Result<u64, (i32, Value)> {
    let v = call!(epic_wallet_open(
        config(dir, network).as_ptr(),
        cs(password).as_ptr(),
    ))?;
    Ok(v["handle"].as_u64().unwrap())
}

fn open(dir: &str, network: u8) -> Result<u64, (i32, Value)> {
    open_with(dir, network, PASSWORD)
}

fn close(handle: u64) {
    call!(epic_wallet_close(handle)).unwrap();
}

/// The public key of the wallet's Epicbox address at index 0.
fn address(handle: u64) -> String {
    let v = call!(epic_wallet_get_address(handle, 0)).unwrap();
    let key = v["public_key"].as_str().unwrap();
    assert_eq!(key.len(), 52, "{v}");
    assert_eq!(v["index"], 0);
    key.to_owned()
}

fn delete(dir: &str, handle: u64) -> Result<Value, (i32, Value)> {
    call!(epic_wallet_delete(cs(dir).as_ptr(), handle))
}

fn test_wallet(chain: &Path, dir: &Path, client_id: &str) -> u64 {
    let v = call!(epic_test_create_wallet(
        cs(&path_str(chain)).as_ptr(),
        cs(&path_str(dir)).as_ptr(),
        cs(client_id).as_ptr(),
        AUTOMATED,
        ptr::null(),
        cs(PASSWORD).as_ptr(),
    ))
    .unwrap();
    v["handle"].as_u64().unwrap()
}

#[test]
fn mnemonic_generate_and_validate() {
    for words in [12u32, 15, 18, 21, 24] {
        let v = call!(epic_mnemonic_generate(words)).unwrap();
        let m = v["mnemonic"].as_str().unwrap().to_owned();
        assert_eq!(m.split_whitespace().count() as u32, words);
        let v = call!(epic_mnemonic_validate(cs(&m).as_ptr())).unwrap();
        assert_eq!(v, json!({"valid": true, "word_count": words}));
    }
    assert_eq!(code_of(call!(epic_mnemonic_generate(13))), INVALID_ARGUMENT);
    assert_eq!(code_of(call!(epic_mnemonic_generate(0))), INVALID_ARGUMENT);

    // Right length, wrong checksum.
    let bad = "abandon ".repeat(12);
    let v = call!(epic_mnemonic_validate(cs(&bad).as_ptr())).unwrap();
    assert_eq!(v, json!({"valid": false, "word_count": 12}));
    let v = call!(epic_mnemonic_validate(cs("not a mnemonic").as_ptr())).unwrap();
    assert_eq!(v, json!({"valid": false, "word_count": 3}));
    let v = call!(epic_mnemonic_validate(cs(MNEMONIC).as_ptr())).unwrap();
    assert_eq!(v["valid"], true);
    assert_eq!(
        code_of(call!(epic_mnemonic_validate(ptr::null()))),
        INVALID_ARGUMENT
    );
}

#[test]
fn create_open_address_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = path_str(&tmp.path().join("auto"));

    let h = create(&dir, AUTOMATED, None).unwrap();
    let key = address(h);
    // Each index has its own address.
    let v = call!(epic_wallet_get_address(h, 1)).unwrap();
    assert_eq!(v["index"], 1);
    assert_ne!(v["public_key"], key.as_str());

    let v = call!(epic_wallet_get_mnemonic(h, cs(PASSWORD).as_ptr())).unwrap();
    assert_eq!(
        v["mnemonic"].as_str().unwrap().split_whitespace().count(),
        24
    );
    assert_eq!(
        code_of(call!(epic_wallet_get_mnemonic(h, cs("nope").as_ptr()))),
        INVALID_PASSWORD
    );
    close(h);
    assert_eq!(code_of(call!(epic_wallet_close(h))), INVALID_HANDLE);

    let h = open(&dir, AUTOMATED).unwrap();
    assert_eq!(address(h), key);

    // The key validates alone, with the scheme and with a server. Without
    // a server the address names epic-wallet's default one.
    for form in [key.clone(), format!("epicbox://{key}")] {
        let v = call!(epic_address_validate(cs(&form).as_ptr(), AUTOMATED)).unwrap();
        let expected = json!({
            "kind": "epicbox",
            "address": format!("{key}@epicbox.epiccash.com"),
            "public_key": key,
            "domain": "epicbox.epiccash.com",
            "port": null,
        });
        assert_eq!(v, expected, "{form}");
    }
    let with_server = format!("{key}@box.example:8443");
    let v = call!(epic_address_validate(cs(&with_server).as_ptr(), AUTOMATED)).unwrap();
    assert_eq!(v["address"], with_server.as_str());
    assert_eq!(v["public_key"], key.as_str());
    assert_eq!(v["domain"], "box.example");
    assert_eq!(v["port"], 8443);
    assert_eq!(
        code_of(call!(epic_address_validate(
            cs("nonsense").as_ptr(),
            AUTOMATED
        ))),
        INVALID_ADDRESS
    );
    assert_eq!(
        code_of(call!(epic_address_validate(cs(&key).as_ptr(), 7))),
        INVALID_ARGUMENT
    );
    // The process is on this wallet's network while it is open.
    assert_eq!(
        code_of(call!(epic_address_validate(cs(&key).as_ptr(), MAINNET))),
        NOT_SUPPORTED
    );

    // Password change takes effect for the next open.
    call!(epic_wallet_change_password(
        h,
        cs(PASSWORD).as_ptr(),
        cs("new password").as_ptr(),
    ))
    .unwrap();
    assert_eq!(
        code_of(call!(epic_wallet_change_password(
            h,
            cs("wrong").as_ptr(),
            cs("x").as_ptr()
        ))),
        INVALID_PASSWORD
    );
    close(h);
    assert_eq!(code_of(open(&dir, AUTOMATED)), INVALID_PASSWORD);
    let h = open_with(&dir, AUTOMATED, "new password").unwrap();
    assert_eq!(address(h), key);
    // The seed backup of the password change is gone.
    let left: Vec<_> = std::fs::read_dir(tmp.path().join("auto").join("wallet_data"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("wallet.seed"))
        .collect();
    assert_eq!(left, ["wallet.seed"]);
    close(h);

    // A fixed mnemonic gives the same wallet on every open and in every
    // directory.
    let fixed_dir = path_str(&tmp.path().join("fixed"));
    let h = create(&fixed_dir, AUTOMATED, Some(MNEMONIC)).unwrap();
    let fixed = address(h);
    let v = call!(epic_wallet_get_mnemonic(h, cs(PASSWORD).as_ptr())).unwrap();
    assert_eq!(v["mnemonic"], MNEMONIC);
    close(h);
    let h = open(&fixed_dir, AUTOMATED).unwrap();
    assert_eq!(address(h), fixed);
    close(h);
    let again_dir = path_str(&tmp.path().join("fixed2"));
    let h = create(&again_dir, AUTOMATED, Some(MNEMONIC)).unwrap();
    assert_eq!(address(h), fixed);
    close(h);

    // A bad mnemonic is rejected before anything is written.
    let bad_dir = tmp.path().join("bad");
    let e = create(&path_str(&bad_dir), AUTOMATED, Some(&"abandon ".repeat(12))).unwrap_err();
    assert_eq!(e.0, INVALID_MNEMONIC);
    assert!(!bad_dir.join("wallet_data").exists());

    // Missing wallets.
    let none = path_str(&tmp.path().join("none"));
    assert_eq!(code_of(open(&none, AUTOMATED)), WALLET_NOT_FOUND);
    std::fs::create_dir_all(tmp.path().join("none").join("wallet_data")).unwrap();
    assert_eq!(code_of(open(&none, AUTOMATED)), WALLET_NOT_FOUND);
}

#[test]
fn funded_wallet_on_test_chain() {
    let tmp = tempfile::tempdir().unwrap();
    let chain = tmp.path().join("chain");
    let alice = test_wallet(&chain, &tmp.path().join("alice"), "alice");
    let bob = test_wallet(&chain, &tmp.path().join("bob"), "bob");
    assert_ne!(address(alice), address(bob));

    let v = call!(epic_test_mine_blocks(alice, 5)).unwrap();
    assert_eq!(v["height"], 5);
    let v = call!(epic_wallet_get_chain_height(alice)).unwrap();
    assert_eq!(v["height"], 5);
    assert!(v["hash"].as_str().unwrap().len() == 64);

    let b = call!(epic_wallet_get_balance(alice, true, 1)).unwrap();
    assert_eq!(b["refreshed_from_node"], true);
    assert_eq!(b["last_confirmed_height"], 5);
    let spendable = b["amount_currently_spendable"].as_u64().unwrap();
    let immature = b["amount_immature"].as_u64().unwrap();
    assert!(spendable > 0, "{b}");
    assert!(immature > 0, "{b}");
    assert_eq!(b["total"].as_u64().unwrap(), spendable + immature);

    let b = call!(epic_wallet_get_balance(bob, true, 1)).unwrap();
    assert_eq!(b["total"], 0);

    // History holds only the coinbase outputs so far.
    let txs = call!(epic_txs_get(alice, false)).unwrap();
    let txs = txs["txs"].as_array().unwrap();
    assert_eq!(txs.len(), 5);
    assert!(txs.iter().all(|t| t["type"] == "ConfirmedCoinbase"));
    assert!(txs.iter().all(|t| t["messages"].is_null()));
    let est = call!(epic_tx_estimate_fee(alice, 1_000_000_000, 1, false)).unwrap();
    assert!(est["fee"].as_u64().unwrap() > 0, "{est}");
    assert_eq!(est["amount"], 1_000_000_000u64);
    assert!(est["total"].as_u64().unwrap() >= 1_000_000_000 + est["fee"].as_u64().unwrap());

    close(alice);
    close(bob);

    // Reopening a test wallet on the same chain keeps its funds.
    let alice = test_wallet(&chain, &tmp.path().join("alice"), "alice");
    let b = call!(epic_wallet_get_balance(alice, true, 1)).unwrap();
    assert_eq!(b["amount_currently_spendable"], spendable);
    close(alice);
}

/// A chain is open while a wallet on it is, and closes with the last one:
/// its files are then free, and the next wallet opens the chain again as it
/// is on disk.
#[test]
fn a_chain_closes_with_its_last_wallet() {
    let tmp = tempfile::tempdir().unwrap();
    let chain = tmp.path().join("chain");
    assert!(!chain_is_open(&chain));
    let alice = test_wallet(&chain, &tmp.path().join("alice"), "alice");
    let bob = test_wallet(&chain, &tmp.path().join("bob"), "bob");
    assert!(chain_is_open(&chain));
    assert_eq!(call!(epic_test_mine_blocks(alice, 4)).unwrap()["height"], 4);

    close(alice);
    assert!(chain_is_open(&chain));
    assert_eq!(
        call!(epic_wallet_get_chain_height(bob)).unwrap()["height"],
        4
    );
    close(bob);
    assert!(!chain_is_open(&chain));

    // A wallet that was never registered with the chain releases it too.
    let e = call!(epic_test_create_wallet(
        cs(&path_str(&chain)).as_ptr(),
        cs(&path_str(&tmp.path().join("carol"))).as_ptr(),
        cs("carol").as_ptr(),
        AUTOMATED,
        cs("abandon abandon").as_ptr(),
        cs(PASSWORD).as_ptr(),
    ))
    .unwrap_err();
    assert_eq!(e.0, INVALID_MNEMONIC);
    assert!(!chain_is_open(&chain));

    // The chain comes back as it was, more than once.
    for height in [5, 6] {
        let alice = test_wallet(&chain, &tmp.path().join("alice"), "alice");
        assert!(chain_is_open(&chain));
        assert_eq!(
            call!(epic_test_mine_blocks(alice, 1)).unwrap()["height"],
            height
        );
        close(alice);
        assert!(!chain_is_open(&chain));
    }
}

/// A wallet restored from its mnemonic finds its outputs by scanning the
/// chain in ranges, the way a caller walks it: each call scans a number of
/// blocks from a start height, stops at the tip and says where it stopped.
#[test]
fn scan_walks_the_chain_in_ranges() {
    let tmp = tempfile::tempdir().unwrap();
    let chain = tmp.path().join("chain");
    let first = test_wallet(&chain, &tmp.path().join("first"), "first");
    let mnemonic = call!(epic_wallet_get_mnemonic(first, cs(PASSWORD).as_ptr())).unwrap()
        ["mnemonic"]
        .as_str()
        .unwrap()
        .to_owned();
    call!(epic_test_mine_blocks(first, 10)).unwrap();
    let want = call!(epic_wallet_get_balance(first, true, 1)).unwrap();
    assert!(want["total"].as_u64().unwrap() > 0);

    let v = call!(epic_test_create_wallet(
        cs(&path_str(&chain)).as_ptr(),
        cs(&path_str(&tmp.path().join("second"))).as_ptr(),
        cs("second").as_ptr(),
        AUTOMATED,
        cs(&mnemonic).as_ptr(),
        cs(PASSWORD).as_ptr(),
    ))
    .unwrap();
    let second = v["handle"].as_u64().unwrap();
    let b = call!(epic_wallet_get_balance(second, false, 1)).unwrap();
    assert_eq!(b["total"], 0);

    let mut next = 1;
    let mut calls = 0;
    loop {
        let v = call!(epic_wallet_scan(second, next, 4)).unwrap();
        assert_eq!(v["tip_height"], 10);
        let reached = v["scanned_height"].as_u64().unwrap();
        assert_eq!(reached, (next + 4).min(10));
        // The height reached is saved as the wallet's last confirmed one.
        let b = call!(epic_wallet_get_balance(second, false, 1)).unwrap();
        assert_eq!(b["last_confirmed_height"], reached);
        calls += 1;
        if reached == 10 {
            break;
        }
        next = reached;
    }
    assert_eq!(calls, 3);
    let got = call!(epic_wallet_get_balance(second, false, 1)).unwrap();
    for key in ["total", "amount_currently_spendable", "amount_immature"] {
        assert_eq!(got[key], want[key], "{key}");
    }

    // A node that fails the scan leaves an error and a wallet that can scan
    // again.
    assert!(refuse_next_range(second));
    let e = call!(epic_wallet_scan(second, 1, 100)).unwrap_err();
    assert_ne!(e.1["details"]["reason"], "scan_tip_unavailable");
    assert_eq!(e.0, NODE, "{}", e.1);
    let v = call!(epic_wallet_scan(second, 1, 100)).unwrap();
    assert_eq!(v, json!({"scanned_height": 10, "tip_height": 10}));

    assert_eq!(
        code_of(call!(epic_wallet_scan(second, u64::MAX, 1))),
        INVALID_ARGUMENT
    );
    close(first);
    close(second);
}

/// A symlink to `target` (made before `target` exists), or None where
/// symlinks need privileges.
#[cfg(unix)]
fn dir_link(tmp: &Path, target: &Path) -> Option<String> {
    let link = tmp.join("link");
    std::os::unix::fs::symlink(target, &link).unwrap();
    Some(path_str(&link))
}

#[cfg(not(unix))]
fn dir_link(_tmp: &Path, _target: &Path) -> Option<String> {
    None
}

/// A canonical path as the library reports it: without the `\\?\` prefix
/// Windows puts on one.
fn reported_path(canonical: &Path) -> String {
    let path = canonical.to_string_lossy();
    path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
}

fn wallet_busy_case(use_finalizer: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let real = tmp.path().join("w");
    let dir = path_str(&real);
    let link = dir_link(tmp.path(), &real);
    let dotted = format!("{dir}/./");
    assert!(!real.exists(), "directory must not exist yet");
    let mut aliases = vec![dir.clone(), dotted.clone()];
    aliases.extend(link.clone());

    let h = create(&dir, AUTOMATED, None).unwrap();
    let addr = address(h);
    let canonical = std::fs::canonicalize(real.join("wallet_data")).unwrap();

    // Stand-in for an in-flight call that still holds the session.
    let retained = retain_session(h).expect("session is registered");
    if use_finalizer {
        unsafe { epic_wallet_close_finalizer(h as usize as *mut c_void) };
    } else {
        close(h);
    }
    assert_eq!(
        code_of(call!(epic_wallet_get_address(h, 0))),
        INVALID_HANDLE
    );

    for d in &aliases {
        let e = open(d, AUTOMATED).unwrap_err();
        assert_eq!(e.0, WALLET_BUSY, "open {d}");
        assert_eq!(e.1["details"]["wallet_dir"], reported_path(&canonical));
        assert_eq!(
            code_of(create(d, AUTOMATED, None)),
            WALLET_BUSY,
            "create {d}"
        );
        assert_eq!(code_of(delete(d, 0)), WALLET_BUSY, "delete {d}");
    }
    assert!(canonical.join("wallet.seed").is_file());

    // The last Arc closes the backend and releases the directory.
    drop(retained);
    let h = open(&dir, AUTOMATED).unwrap();
    assert_eq!(address(h), addr);
    for d in &aliases {
        assert_eq!(code_of(open(d, AUTOMATED)), WALLET_BUSY, "open {d}");
    }
    close(h);

    // Failures after the lease is taken release it again.
    assert_eq!(
        code_of(open_with(&dir, AUTOMATED, "wrong")),
        INVALID_PASSWORD
    );
    assert_eq!(code_of(create(&dir, AUTOMATED, None)), WALLET_EXISTS);
    let h = open(&dotted, AUTOMATED).unwrap();
    assert_eq!(address(h), addr);

    // A handle for another directory is rejected; this one is closed and
    // the data removed.
    let other = path_str(&tmp.path().join("other"));
    let other_h = create(&other, AUTOMATED, None).unwrap();
    assert_eq!(code_of(delete(&dir, other_h)), INVALID_ARGUMENT);
    close(other_h);
    delete(aliases.last().unwrap(), h).unwrap();
    assert_eq!(
        code_of(call!(epic_wallet_get_address(h, 0))),
        INVALID_HANDLE
    );
    assert!(!canonical.exists());
    assert!(real.exists(), "only wallet_data is removed");
    delete(&dir, 0).unwrap();
    assert_eq!(code_of(open(&dir, AUTOMATED)), WALLET_NOT_FOUND);

    // An unknown handle is ignored by the finalizer.
    unsafe { epic_wallet_close_finalizer(987_654_321usize as *mut c_void) };
    unsafe { epic_wallet_close_finalizer(ptr::null_mut()) };
}

#[test]
fn wallet_busy_after_close() {
    wallet_busy_case(false);
}

#[test]
fn wallet_busy_after_close_finalizer() {
    wallet_busy_case(true);
}

/// Two wallets used from several threads at once keep their own keys.
/// (Wallets of two networks cannot be open together: see
/// tests/ffi_network_test.rs.)
#[test]
fn two_wallets_on_many_threads() {
    let tmp = tempfile::tempdir().unwrap();
    let one = create(&path_str(&tmp.path().join("one")), AUTOMATED, None).unwrap();
    let two = create(&path_str(&tmp.path().join("two")), AUTOMATED, None).unwrap();
    let one_key = Arc::new(address(one));
    let two_key = Arc::new(address(two));
    assert_ne!(one_key, two_key);

    let workers: Vec<_> = (0..4)
        .map(|worker| {
            let one_key = one_key.clone();
            let two_key = two_key.clone();
            thread::spawn(move || {
                for i in 0..200 {
                    // Alternate the order so threads interleave both wallets.
                    let (first, second) = if (i + worker) % 2 == 0 {
                        (one, two)
                    } else {
                        (two, one)
                    };
                    for h in [first, second] {
                        let key = address(h);
                        if h == one {
                            assert_eq!(&key, one_key.as_str());
                        } else {
                            assert_eq!(&key, two_key.as_str());
                        }
                    }
                    let probe = if i % 2 == 0 { &one_key } else { &two_key };
                    call!(epic_address_validate(cs(probe).as_ptr(), AUTOMATED)).unwrap();
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    close(one);
    close(two);
}

#[test]
fn scan_identifies_an_unavailable_tip() {
    let tmp = tempfile::tempdir().unwrap();
    let h = create(&path_str(&tmp.path().join("w")), AUTOMATED, None).unwrap();
    // Both an unreachable node and a node with height zero fail before a range.
    for url in ["http://127.0.0.1:1".to_string(), scripted_node(0)] {
        call!(epic_wallet_update_network(
            h,
            cs(&url).as_ptr(),
            ptr::null(),
            true
        ))
        .unwrap();
        let (code, e) = call!(epic_wallet_scan(h, 1, 10)).unwrap_err();
        assert_eq!(code, NODE);
        assert_eq!(e["details"]["reason"], "scan_tip_unavailable");
    }
    close(h);
}

#[test]
fn network_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = path_str(&tmp.path().join("w"));
    let h = create(&dir, AUTOMATED, None).unwrap();

    assert_eq!(code_of(call!(epic_wallet_get_chain_height(h))), NODE);
    call!(epic_wallet_update_network(
        h,
        cs("http://127.0.0.1:2").as_ptr(),
        cs("secret").as_ptr(),
        true,
    ))
    .unwrap();
    assert_eq!(
        code_of(call!(epic_wallet_update_network(
            h,
            cs("ftp://x").as_ptr(),
            ptr::null(),
            true,
        ))),
        INVALID_ARGUMENT
    );
    // Credentials in the URL would reach error text and logs; the secret
    // goes in its own argument.
    let with_password = "http://epic:hunter2@127.0.0.1:2";
    let e = call!(epic_wallet_update_network(
        h,
        cs(with_password).as_ptr(),
        ptr::null(),
        true,
    ))
    .unwrap_err();
    assert_eq!(e.0, INVALID_ARGUMENT, "{}", e.1);
    assert!(!e.1.to_string().contains("hunter2"), "{}", e.1);
    call!(epic_wallet_update_network(
        h,
        cs(UNREACHABLE_NODE).as_ptr(),
        cs("").as_ptr(),
        true,
    ))
    .unwrap();
    assert_eq!(code_of(call!(epic_wallet_get_chain_height(h))), NODE);
    // An unreachable node is not an error for balances, only not a refresh.
    let b = call!(epic_wallet_get_balance(h, true, 10)).unwrap();
    assert_eq!(b["refreshed_from_node"], false);
    assert_eq!(b["minimum_confirmations"], 10);
    assert_eq!(b["total"], 0);
    close(h);

    assert_eq!(
        code_of(call!(epic_node_test_connection(
            cs(UNREACHABLE_NODE).as_ptr(),
            ptr::null(),
            MAINNET,
        ))),
        NODE
    );
    assert_eq!(
        code_of(call!(epic_node_test_connection(
            ptr::null(),
            ptr::null(),
            MAINNET,
        ))),
        INVALID_ARGUMENT
    );
    let e = call!(epic_node_test_connection(
        cs(with_password).as_ptr(),
        ptr::null(),
        MAINNET,
    ))
    .unwrap_err();
    assert_eq!(e.0, INVALID_ARGUMENT, "{}", e.1);
    assert!(!e.1.to_string().contains("hunter2"), "{}", e.1);
    let config = json!({"wallet_dir": dir, "network": AUTOMATED, "node_url": with_password});
    let e = call!(epic_wallet_open(
        cs(&config.to_string()).as_ptr(),
        cs(PASSWORD).as_ptr(),
    ))
    .unwrap_err();
    assert_eq!(e.0, INVALID_ARGUMENT, "{}", e.1);
    assert!(!e.1.to_string().contains("hunter2"), "{}", e.1);
}

#[test]
fn password_errors_are_precise() {
    let tmp = tempfile::tempdir().unwrap();
    // A path that mentions a password must not turn other errors into
    // InvalidPassword.
    let wallet = tmp.path().join("password-store");
    let dir = path_str(&wallet);
    let data = wallet.join("wallet_data");
    let seed = data.join("wallet.seed");
    let h = create(&dir, AUTOMATED, None).unwrap();
    let original = std::fs::read(&seed).unwrap();
    let mnemonic = |h: u64, pw: &str| call!(epic_wallet_get_mnemonic(h, cs(pw).as_ptr()));
    let change = |h: u64, old: &str, new: &str| {
        call!(epic_wallet_change_password(
            h,
            cs(old).as_ptr(),
            cs(new).as_ptr(),
        ))
    };

    assert_eq!(code_of(mnemonic(h, "nope")), INVALID_PASSWORD);
    assert_eq!(code_of(change(h, "nope", "x")), INVALID_PASSWORD);
    assert_eq!(std::fs::read(&seed).unwrap(), original);

    // A damaged or missing seed file is not a wrong password.
    std::fs::write(&seed, b"garbage").unwrap();
    let e = mnemonic(h, PASSWORD).unwrap_err();
    assert_eq!(e.0, LIFECYCLE, "{}", e.1);
    assert!(
        e.1["message"].as_str().unwrap().contains("damaged"),
        "{}",
        e.1
    );
    assert_eq!(code_of(change(h, PASSWORD, "x")), LIFECYCLE);
    // Shape-valid but corrupt: three strings that are not hex, and valid hex
    // with a nonce too short for the provider, which would otherwise index
    // past it and panic.
    for bad in [
        r#"{"encrypted_seed":"zz","salt":"zz","nonce":"zz"}"#,
        r#"{"encrypted_seed":"00112233445566778899aabbccddeeff0011223344556677","salt":"0011223344556677","nonce":"00"}"#,
    ] {
        std::fs::write(&seed, bad).unwrap();
        let e = mnemonic(h, PASSWORD).unwrap_err();
        assert_eq!(e.0, LIFECYCLE, "{}", e.1);
        assert!(
            e.1["message"].as_str().unwrap().contains("damaged"),
            "{}",
            e.1
        );
        assert_eq!(code_of(change(h, PASSWORD, "x")), LIFECYCLE);
    }
    std::fs::remove_file(&seed).unwrap();
    assert_eq!(code_of(mnemonic(h, PASSWORD)), WALLET_NOT_FOUND);
    assert_eq!(code_of(change(h, PASSWORD, "x")), WALLET_NOT_FOUND);
    std::fs::write(&seed, &original).unwrap();

    // With the old password verified, a later failure is Lifecycle with the
    // provider's own message. A read-only wallet_data makes its first step,
    // moving the seed file to a backup, fail, and the seed stays as it was.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let set_mode =
            |m: u32| std::fs::set_permissions(&data, std::fs::Permissions::from_mode(m)).unwrap();
        set_mode(0o555);
        let probe = data.join("probe");
        if std::fs::write(&probe, b"").is_ok() {
            // Running as root: permissions do not stop the rename.
            std::fs::remove_file(&probe).unwrap();
        } else {
            let e = change(h, PASSWORD, "new password");
            set_mode(0o755);
            let e = e.unwrap_err();
            assert_eq!(e.0, LIFECYCLE, "{}", e.1);
            let message = e.1["message"].as_str().unwrap();
            assert!(message.contains("password change failed"), "{message}");
            assert!(message.contains("backing up existing seed"), "{message}");
            assert_eq!(e.1["details"]["seed_present"], true);
            assert_eq!(std::fs::read(&seed).unwrap(), original);
        }
        set_mode(0o755);
    }
    assert_eq!(
        mnemonic(h, PASSWORD).unwrap()["mnemonic"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .count(),
        24
    );
    close(h);

    assert_eq!(
        code_of(open_with(&dir, AUTOMATED, "wrong")),
        INVALID_PASSWORD
    );
    std::fs::write(&seed, b"garbage").unwrap();
    assert_eq!(code_of(open(&dir, AUTOMATED)), LIFECYCLE);
    std::fs::write(
        &seed,
        r#"{"encrypted_seed":"00112233445566778899aabbccddeeff0011223344556677","salt":"0011223344556677","nonce":"00"}"#,
    )
    .unwrap();
    assert_eq!(code_of(open(&dir, AUTOMATED)), LIFECYCLE);
    std::fs::write(&seed, &original).unwrap();
    close(open(&dir, AUTOMATED).unwrap());
}

#[test]
fn create_refuses_leftover_wallet_data() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = path_str(&tmp.path().join("w"));
    let data = tmp.path().join("w").join("wallet_data");
    close(create(&dir, AUTOMATED, None).unwrap());
    // A delete that stopped half way, or a seed removed by hand.
    std::fs::remove_file(data.join("wallet.seed")).unwrap();

    let e = create(&dir, AUTOMATED, Some(MNEMONIC)).unwrap_err();
    assert_eq!(e.0, WALLET_EXISTS, "{}", e.1);
    assert!(
        e.1["message"]
            .as_str()
            .unwrap()
            .contains("leftover wallet data"),
        "{}",
        e.1
    );
    assert_eq!(e.1["details"]["reason"], "leftover_wallet_data");
    assert_eq!(e.1["details"]["path"], "db");
    assert!(data.join("db").is_dir(), "nothing is removed");
    assert!(!data.join("wallet.seed").exists());
    assert_eq!(code_of(open(&dir, AUTOMATED)), WALLET_NOT_FOUND);

    delete(&dir, 0).unwrap();
    close(create(&dir, AUTOMATED, Some(MNEMONIC)).unwrap());
}

/// A create that fails after it wrote the seed takes the seed and the
/// database away again, also in a directory that existed before. The next
/// create then fails for the same reason, not with WalletExists, and
/// succeeds once the cause is gone.
#[test]
fn failed_create_leaves_no_wallet_behind() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = path_str(&tmp.path().join("w"));
    let data = tmp.path().join("w").join("wallet_data");
    std::fs::create_dir_all(&data).unwrap();
    // The backend makes this directory after the seed file is written.
    let blocker = data.join("saved_txs");
    std::fs::write(&blocker, b"in the way").unwrap();
    let note = data.join("note.txt");
    std::fs::write(&note, b"not the wallet's").unwrap();

    for _ in 0..2 {
        let e = create(&dir, AUTOMATED, Some(MNEMONIC)).unwrap_err();
        assert_ne!(e.0, WALLET_EXISTS, "{}", e.1);
        assert!(!data.join("wallet.seed").exists());
        assert!(!data.join("db").exists());
        assert!(blocker.is_file() && note.is_file(), "other files stay");
        assert_eq!(code_of(open(&dir, AUTOMATED)), WALLET_NOT_FOUND);
    }

    std::fs::remove_file(&blocker).unwrap();
    let h = create(&dir, AUTOMATED, Some(MNEMONIC)).unwrap();
    assert!(data.join("wallet.seed").is_file());
    assert!(note.is_file());
    close(h);
}

/// Removing files LMDB has open only works on unix.
#[cfg(unix)]
#[test]
fn delete_closes_a_handle_whose_data_is_gone() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = path_str(&tmp.path().join("w"));
    let h = create(&dir, AUTOMATED, None).unwrap();
    std::fs::remove_dir_all(tmp.path().join("w").join("wallet_data")).unwrap();
    delete(&dir, h).unwrap();
    assert_eq!(
        code_of(call!(epic_wallet_get_address(h, 0))),
        INVALID_HANDLE
    );
    close(create(&dir, AUTOMATED, None).unwrap());

    // A handle whose data still exists is not closed by deleting some other,
    // missing directory.
    let other = create(&path_str(&tmp.path().join("other")), AUTOMATED, None).unwrap();
    let missing = path_str(&tmp.path().join("missing"));
    assert_eq!(code_of(delete(&missing, other)), INVALID_ARGUMENT);
    address(other);
    close(other);
}

/// A `wallet_data` that links to a directory with another name is refused
/// by create and open before they read or write through it.
#[cfg(unix)]
#[test]
fn wallet_data_link_to_another_name_is_refused() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let link_to = |top: &str, target: &Path| {
        let top = tmp.path().join(top);
        std::fs::create_dir(&top).unwrap();
        symlink(target, top.join("wallet_data")).unwrap();
        path_str(&top)
    };

    // A real wallet's data, moved to a directory named "moved". The link is
    // refused as a link before its target's name is looked at.
    let real = tmp.path().join("real");
    close(create(&path_str(&real), AUTOMATED, None).unwrap());
    let moved = tmp.path().join("moved");
    std::fs::rename(real.join("wallet_data"), &moved).unwrap();
    let dir = link_to("w", &moved);
    for e in [
        open(&dir, AUTOMATED).unwrap_err(),
        create(&dir, AUTOMATED, Some(MNEMONIC)).unwrap_err(),
    ] {
        assert_eq!(e.0, INVALID_ARGUMENT, "{}", e.1);
        assert!(
            e.1["message"].as_str().unwrap().contains("symbolic link"),
            "{}",
            e.1
        );
    }
    assert!(moved.join("wallet.seed").is_file());
    // The name rule itself still holds for a real directory reached through
    // a link higher up: canonical names other than wallet_data are refused.
    assert_eq!(
        code_of(call!(epic_wallet_open(
            config(&path_str(tmp.path()), AUTOMATED).as_ptr(),
            cs(PASSWORD).as_ptr(),
        ))),
        WALLET_NOT_FOUND
    );

    // An empty target: create would otherwise make a wallet in it.
    let empty = tmp.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let dir = link_to("w2", &empty);
    assert_eq!(code_of(create(&dir, AUTOMATED, None)), INVALID_ARGUMENT);
    assert_eq!(code_of(open(&dir, AUTOMATED)), INVALID_ARGUMENT);
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);

    // A link to a directory that is itself named wallet_data is refused as
    // well: through such a link a delete would remove another wallet.
    let named = tmp.path().join("elsewhere").join("wallet_data");
    std::fs::create_dir(tmp.path().join("elsewhere")).unwrap();
    std::fs::rename(&moved, &named).unwrap();
    let dir = link_to("w3", &named);
    for e in [
        open(&dir, AUTOMATED).unwrap_err(),
        create(&dir, AUTOMATED, None).unwrap_err(),
        delete(&dir, 0).unwrap_err(),
    ] {
        assert_eq!(e.0, INVALID_ARGUMENT, "{}", e.1);
        assert!(
            e.1["message"].as_str().unwrap().contains("symbolic link"),
            "{}",
            e.1
        );
    }
    assert!(named.join("wallet.seed").is_file());
    // The directory it points at is still a wallet, through its own path.
    close(open(&path_str(&tmp.path().join("elsewhere")), AUTOMATED).unwrap());
    // A link higher up the path is not the data directory itself.
    let via_parent = tmp.path().join("via_parent");
    symlink(tmp.path().join("elsewhere"), &via_parent).unwrap();
    close(open(&path_str(&via_parent), AUTOMATED).unwrap());
}

#[test]
fn delete_with_a_held_handle_keeps_the_handle() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = path_str(&tmp.path().join("w"));
    let h = create(&dir, AUTOMATED, None).unwrap();
    let addr = address(h);

    // Another call still holds the session: nothing is deleted and the
    // handle stays usable.
    let retained = retain_session(h).expect("session is registered");
    let e = delete(&dir, h).unwrap_err();
    assert_eq!(e.0, WALLET_BUSY, "{}", e.1);
    assert_eq!(address(h), addr);
    assert!(tmp
        .path()
        .join("w")
        .join("wallet_data")
        .join("wallet.seed")
        .is_file());

    // Once the call has returned, the same delete closes the handle and
    // removes the data.
    drop(retained);
    delete(&dir, h).unwrap();
    assert_eq!(
        code_of(call!(epic_wallet_get_address(h, 0))),
        INVALID_HANDLE
    );
    assert!(!tmp.path().join("w").join("wallet_data").exists());
}

#[test]
fn error_paths() {
    call!(epic_init_logs(cs("error").as_ptr())).unwrap();
    call!(epic_init_logs(ptr::null())).unwrap();
    call!(epic_init_logs(cs("error").as_ptr())).unwrap();
    assert_eq!(
        code_of(call!(epic_init_logs(cs("chatty").as_ptr()))),
        INVALID_ARGUMENT
    );

    let e = call!(epic_test_panic()).unwrap_err();
    assert_eq!(e.0, INTERNAL_PANIC);
    assert_eq!(e.1["message"], "epic_test_panic");

    for h in [0u64, 12345] {
        assert_eq!(
            code_of(call!(epic_wallet_get_address(h, 0))),
            INVALID_HANDLE
        );
        assert_eq!(code_of(call!(epic_wallet_scan(h, 1, 1))), INVALID_HANDLE);
        assert_eq!(
            code_of(call!(epic_listener_start(h, ptr::null(), 0, false))),
            INVALID_HANDLE
        );
        assert_eq!(
            code_of(call!(epic_wallet_get_balance(h, false, 1))),
            INVALID_HANDLE
        );
        assert_eq!(code_of(call!(epic_wallet_close(h))), INVALID_HANDLE);
        assert_eq!(code_of(call!(epic_test_mine_blocks(h, 1))), INVALID_HANDLE);
    }

    let tmp = tempfile::tempdir().unwrap();
    let dir = path_str(&tmp.path().join("w"));
    let pw = cs(PASSWORD);

    // NULL pointers.
    assert_eq!(
        code_of(call!(epic_wallet_create(
            ptr::null(),
            ptr::null(),
            pw.as_ptr()
        ))),
        INVALID_ARGUMENT
    );
    assert_eq!(
        code_of(call!(epic_wallet_create(
            config(&dir, AUTOMATED).as_ptr(),
            ptr::null(),
            ptr::null()
        ))),
        INVALID_ARGUMENT
    );
    assert_eq!(
        code_of(call!(epic_wallet_open(
            config(&dir, AUTOMATED).as_ptr(),
            ptr::null()
        ))),
        INVALID_ARGUMENT
    );
    assert_eq!(
        code_of(call!(epic_wallet_delete(ptr::null(), 0))),
        INVALID_ARGUMENT
    );
    assert_eq!(
        code_of(call!(epic_address_validate(ptr::null(), MAINNET))),
        INVALID_ARGUMENT
    );

    // Invalid UTF-8.
    let bad = CString::new(vec![b'{', 0xff, 0xfe, b'}']).unwrap();
    assert_eq!(
        code_of(call!(epic_wallet_open(bad.as_ptr(), pw.as_ptr()))),
        INVALID_UTF8
    );
    assert_eq!(
        code_of(call!(epic_mnemonic_validate(bad.as_ptr()))),
        INVALID_UTF8
    );
    assert_eq!(
        code_of(call!(epic_wallet_create(
            config(&dir, AUTOMATED).as_ptr(),
            ptr::null(),
            bad.as_ptr()
        ))),
        INVALID_UTF8
    );

    // Malformed or invalid config.
    assert_eq!(
        code_of(call!(epic_wallet_open(
            cs("{not json").as_ptr(),
            pw.as_ptr()
        ))),
        JSON
    );
    assert_eq!(
        code_of(call!(epic_wallet_open(
            cs("{\"network\": 0}").as_ptr(),
            pw.as_ptr()
        ))),
        JSON
    );
    let bad_net = json!({"wallet_dir": dir, "network": 9, "node_url": UNREACHABLE_NODE});
    assert_eq!(
        code_of(call!(epic_wallet_create(
            cs(&bad_net.to_string()).as_ptr(),
            ptr::null(),
            pw.as_ptr(),
        ))),
        INVALID_ARGUMENT
    );
    // The EPIC node client has no proxy support, so a proxy is refused
    // instead of being ignored.
    let bad_proxy = json!({
        "wallet_dir": dir, "network": 0, "node_url": UNREACHABLE_NODE,
        "socks_proxy": "tor.example:9050",
    });
    assert_eq!(
        code_of(call!(epic_wallet_create(
            cs(&bad_proxy.to_string()).as_ptr(),
            ptr::null(),
            pw.as_ptr(),
        ))),
        NOT_SUPPORTED
    );
    assert!(
        !PathBuf::from(&dir).exists(),
        "config errors create nothing"
    );

    // Address forms.
    let v = call!(epic_address_validate(
        cs("https://wallet.example.com/v2/foreign").as_ptr(),
        MAINNET,
    ))
    .unwrap();
    assert_eq!(
        v,
        json!({
            "kind": "http",
            "address": "https://wallet.example.com",
            "public_key": null,
            "domain": null,
            "port": null,
        })
    );
    assert_eq!(
        code_of(call!(epic_address_validate(
            cs("epicbox://nope").as_ptr(),
            AUTOMATED
        ))),
        INVALID_ADDRESS
    );
}

#[test]
fn lone_seed_backup_is_reported_not_treated_as_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = path_str(&tmp.path().join("w"));
    let h = create(&dir, AUTOMATED, None).unwrap();
    let addr = address(h);
    close(h);

    // The state an interrupted password change or recovery can leave.
    let data_dir = tmp.path().join("w").join("wallet_data");
    std::fs::rename(
        data_dir.join("wallet.seed"),
        data_dir.join("wallet.seed.bak"),
    )
    .unwrap();

    for (what, r) in [
        ("open", open(&dir, AUTOMATED)),
        ("create", create(&dir, AUTOMATED, None)),
    ] {
        let (code, e) = r.unwrap_err();
        assert_eq!(code, LIFECYCLE, "{what}: {e}");
        assert_eq!(e["details"]["reason"], "seed_backup_only", "{what}: {e}");
        assert_eq!(
            e["details"]["backup_files"],
            json!(["wallet.seed.bak"]),
            "{what}: {e}"
        );
    }
    // Neither call removed or replaced anything.
    assert!(data_dir.join("wallet.seed.bak").is_file());
    assert!(!data_dir.join("wallet.seed").exists());

    std::fs::rename(
        data_dir.join("wallet.seed.bak"),
        data_dir.join("wallet.seed"),
    )
    .unwrap();
    let h = open(&dir, AUTOMATED).unwrap();
    assert_eq!(address(h), addr);
    close(h);
}

/// A TCP listener on a free local port that counts the connections it
/// accepts and closes each one at once. Returns its `http://` URL.
fn counting_listener() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            seen.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    (url, count)
}

/// Waits up to five seconds for `count` to pass `above`.
fn wait_above(count: &AtomicUsize, above: usize) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if count.load(Ordering::SeqCst) > above {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

fn network_off(r: Result<Value, (i32, Value)>, what: &str) {
    let (code, e) = r.expect_err(what);
    assert_eq!(code, NODE, "{what}: {e}");
    assert_eq!(e["details"]["reason"], "network_disabled", "{what}: {e}");
}

#[test]
fn network_disabled_opens_no_connection() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = path_str(&tmp.path().join("w"));
    let (node, node_hits) = counting_listener();
    let (peer, peer_hits) = counting_listener();
    let off = |enabled: Option<bool>| {
        cs(&json!({
            "wallet_dir": dir,
            "network": AUTOMATED,
            "node_url": node,
            "network_enabled": enabled,
        })
        .to_string())
    };

    let v = call!(epic_wallet_create(
        off(Some(false)).as_ptr(),
        ptr::null(),
        cs(PASSWORD).as_ptr(),
    ))
    .unwrap();
    let h = v["handle"].as_u64().unwrap();
    let some = cs("x");
    let send = cs(&json!({"amount": 1_000_000_000u64, "min_confirms": 1}).to_string());
    let send_to = cs(&json!({"amount": 1_000_000_000u64, "address": peer}).to_string());

    network_off(call!(epic_wallet_get_chain_height(h)), "chain height");
    network_off(call!(epic_wallet_get_balance(h, true, 1)), "balance");
    network_off(call!(epic_txs_get(h, true)), "txs");
    network_off(call!(epic_wallet_scan(h, 1, 10)), "scan");
    network_off(
        call!(epic_tx_estimate_fee(h, 1_000_000_000, 1, false)),
        "estimate",
    );
    network_off(call!(epic_tx_init_send(h, send.as_ptr())), "init send");
    network_off(call!(epic_tx_send(h, send_to.as_ptr())), "send");
    // A receive asks the node nothing, so it is not refused for the network
    // setting: this one fails on its slate.
    assert_eq!(code_of(call!(epic_tx_receive(h, some.as_ptr()))), SLATE);
    network_off(call!(epic_tx_finalize(h, some.as_ptr())), "finalize");
    network_off(call!(epic_tx_cancel(h, 0, ptr::null())), "cancel");
    network_off(
        call!(epic_listener_start(h, ptr::null(), 0, false)),
        "listener",
    );

    // What needs no node still works.
    let b = call!(epic_wallet_get_balance(h, false, 1)).unwrap();
    assert_eq!(b["refreshed_from_node"], false);
    assert_eq!(call!(epic_txs_get(h, false)).unwrap()["txs"], json!([]));
    assert_eq!(address(h).len(), 52);
    assert_eq!(
        call!(epic_listener_current(h)).unwrap(),
        json!({"listener_id": null, "handle": null, "address": null})
    );
    // The URL is still checked while the network is off.
    assert_eq!(
        code_of(call!(epic_wallet_update_network(
            h,
            cs("ftp://x").as_ptr(),
            ptr::null(),
            false,
        ))),
        INVALID_ARGUMENT
    );

    thread::sleep(Duration::from_millis(200));
    assert_eq!(node_hits.load(Ordering::SeqCst), 0);
    assert_eq!(peer_hits.load(Ordering::SeqCst), 0);

    // The stateless check ignores the wallet setting, and shows that the
    // listener counts.
    assert_eq!(
        code_of(call!(epic_node_test_connection(
            cs(&node).as_ptr(),
            ptr::null(),
            MAINNET,
        ))),
        NODE
    );
    assert!(wait_above(&node_hits, 0));

    // Turned on, the wallet reaches the node; turned off again, it does not.
    call!(epic_wallet_update_network(
        h,
        cs(&node).as_ptr(),
        ptr::null(),
        true,
    ))
    .unwrap();
    let before = node_hits.load(Ordering::SeqCst);
    let e = call!(epic_wallet_get_chain_height(h)).unwrap_err();
    assert_eq!(e.0, NODE, "{}", e.1);
    assert!(e.1["details"].is_null(), "{}", e.1);
    assert!(wait_above(&node_hits, before));
    call!(epic_wallet_update_network(
        h,
        cs(&node).as_ptr(),
        ptr::null(),
        false,
    ))
    .unwrap();
    close(h);

    // The setting comes from the config on open as well; null means on.
    let h = open_cfg(&off(Some(false)));
    thread::sleep(Duration::from_millis(200));
    let before = node_hits.load(Ordering::SeqCst);
    network_off(call!(epic_wallet_get_balance(h, true, 1)), "balance");
    network_off(call!(epic_wallet_get_chain_height(h)), "chain height");
    thread::sleep(Duration::from_millis(200));
    assert_eq!(node_hits.load(Ordering::SeqCst), before);
    close(h);
    let h = open_cfg(&off(None));
    assert_eq!(code_of(call!(epic_wallet_get_chain_height(h))), NODE);
    assert!(wait_above(&node_hits, before));
    close(h);
    assert_eq!(peer_hits.load(Ordering::SeqCst), 0);
}

fn open_cfg(config: &CString) -> u64 {
    call!(epic_wallet_open(config.as_ptr(), cs(PASSWORD).as_ptr())).unwrap()["handle"]
        .as_u64()
        .unwrap()
}

/// A scripted node API that answers `get_version` and `get_tip`. Returns
/// its URL.
fn scripted_node(height: u64) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let body = read_http_body(&stream);
            let req: Value = serde_json::from_str(&body).unwrap();
            let result = match req["method"].as_str().unwrap() {
                "get_version" => {
                    json!({"Ok": {"node_version": "5.3.3", "block_header_version": 2}})
                }
                "get_tip" => json!({"Ok": {
                    "height": height,
                    "last_block_pushed": "00",
                    "prev_block_to_last": "00",
                    "total_difficulty": 1,
                }}),
                other => panic!("unexpected method {other}"),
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
    url
}

fn read_http_body(stream: &std::net::TcpStream) -> String {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut len = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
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

#[test]
fn node_test_connection_reads_version_and_tip() {
    let url = scripted_node(100);
    for network in [MAINNET, FLOONET] {
        let v = call!(epic_node_test_connection(
            cs(&url).as_ptr(),
            cs("secret").as_ptr(),
            network,
        ))
        .unwrap();
        assert_eq!(
            v,
            json!({
                "node_version": "5.3.3",
                "block_header_version": 2,
                "height": 100,
                "hash": "00",
            })
        );
    }
    assert_eq!(
        code_of(call!(epic_node_test_connection(
            cs(&url).as_ptr(),
            ptr::null(),
            9,
        ))),
        INVALID_ARGUMENT
    );

    // A wallet on that node reads the same tip.
    let tmp = tempfile::tempdir().unwrap();
    let config = json!({
        "wallet_dir": path_str(&tmp.path().join("w")),
        "network": AUTOMATED,
        "node_url": url,
    });
    let v = call!(epic_wallet_create(
        cs(&config.to_string()).as_ptr(),
        ptr::null(),
        cs(PASSWORD).as_ptr(),
    ))
    .unwrap();
    let h = v["handle"].as_u64().unwrap();
    let v = call!(epic_wallet_get_chain_height(h)).unwrap();
    assert_eq!(v, json!({"height": 100, "hash": "00"}));
    close(h);
}
