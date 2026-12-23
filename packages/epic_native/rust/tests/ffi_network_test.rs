//! epic-wallet keeps one network per process. These tests open wallets of
//! different networks, so they have a test binary, and with it a process,
//! of their own, and run one at a time.

#![cfg(feature = "test-utils")]

use std::ffi::{CStr, CString};
use std::path::Path;
use std::ptr;
use std::sync::Mutex;

use epic_ffi::*;
use serde_json::{json, Value};

const INVALID_ADDRESS: i32 = EpicErrorCode::InvalidAddress as i32;
const NOT_SUPPORTED: i32 = EpicErrorCode::NotSupported as i32;

const MAINNET: u8 = 0;
const FLOONET: u8 = 1;
const USER_TESTING: u8 = 2;
const AUTOMATED: u8 = 3;

const PASSWORD: &str = "correct horse";
/// BIP39 test vector (valid checksum).
const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn read_result(res: EpicFfiResult) -> Result<Value, (i32, Value)> {
    let text = |p: *mut std::os::raw::c_char| {
        (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_owned())
    };
    let (code, data, error) = (res.code, text(res.data), text(res.error));
    unsafe { epic_ffi_result_free(res) };
    if code == 0 {
        Ok(data.map_or(Value::Null, |d| serde_json::from_str(&d).unwrap()))
    } else {
        Err((code, serde_json::from_str(&error.unwrap()).unwrap()))
    }
}

macro_rules! call {
    ($e:expr) => {{
        #[allow(unused_unsafe)]
        let res = unsafe { $e };
        read_result(res)
    }};
}

fn cs(s: &str) -> CString {
    CString::new(s).unwrap()
}

fn create(dir: &Path, network: u8) -> Result<u64, (i32, Value)> {
    let config = cs(&json!({
        "wallet_dir": dir.to_str().unwrap(),
        "network": network,
        "node_url": "http://127.0.0.1:1",
    })
    .to_string());
    let v = call!(epic_wallet_create(
        config.as_ptr(),
        cs(MNEMONIC).as_ptr(),
        cs(PASSWORD).as_ptr(),
    ))?;
    Ok(v["handle"].as_u64().unwrap())
}

fn key(handle: u64) -> String {
    let v = call!(epic_wallet_get_address(handle, 0)).unwrap();
    v["public_key"].as_str().unwrap().to_owned()
}

fn validate(address: &str, network: u8) -> Result<Value, (i32, Value)> {
    call!(epic_address_validate(cs(address).as_ptr(), network))
}

/// One seed has one address key on mainnet and on the two test chains, and
/// another on floonet, whose keychain and address version differ.
#[test]
fn a_seed_on_each_network() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let mut keys = Vec::new();
    for network in [MAINNET, FLOONET, USER_TESTING, AUTOMATED] {
        let h = create(&tmp.path().join(network.to_string()), network).unwrap();
        let k = key(h);
        assert_eq!(k.len(), 52);
        validate(&k, network).unwrap();
        call!(epic_wallet_close(h)).unwrap();
        // With no wallet open the address is checked on any network.
        validate(&k, network).unwrap();
        keys.push(k);
    }
    let (mainnet, floonet) = (&keys[0], &keys[1]);
    assert_eq!(&keys[2], mainnet);
    assert_eq!(&keys[3], mainnet);
    assert_ne!(floonet, mainnet);
    assert_eq!(validate(floonet, MAINNET).unwrap_err().0, INVALID_ADDRESS);
    assert_eq!(validate(mainnet, FLOONET).unwrap_err().0, INVALID_ADDRESS);
}

/// An open wallet holds the process on its network: a wallet of another
/// network is refused until the first is closed, and so is a check of an
/// address for another network.
#[test]
fn one_network_at_a_time() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let main = create(&tmp.path().join("main"), MAINNET).unwrap();
    let main_key = key(main);

    let floo_dir = tmp.path().join("floo");
    let e = create(&floo_dir, FLOONET).unwrap_err();
    assert_eq!(e.0, NOT_SUPPORTED, "{}", e.1);
    assert!(!floo_dir.join("wallet_data").exists());
    assert_eq!(validate(&main_key, FLOONET).unwrap_err().0, NOT_SUPPORTED);
    let chain = cs(tmp.path().join("chain").to_str().unwrap());
    let e = call!(epic_test_create_wallet(
        chain.as_ptr(),
        cs(tmp.path().join("auto").to_str().unwrap()).as_ptr(),
        cs("auto").as_ptr(),
        AUTOMATED,
        ptr::null(),
        cs(PASSWORD).as_ptr(),
    ))
    .unwrap_err();
    assert_eq!(e.0, NOT_SUPPORTED, "{}", e.1);

    // A second wallet of the same network is fine, and the network stays
    // held until the last of them is closed.
    let second = create(&tmp.path().join("main2"), MAINNET).unwrap();
    call!(epic_wallet_close(main)).unwrap();
    assert_eq!(create(&floo_dir, FLOONET).unwrap_err().0, NOT_SUPPORTED);
    assert_eq!(key(second), main_key);
    call!(epic_wallet_close(second)).unwrap();

    let floo = create(&floo_dir, FLOONET).unwrap();
    assert_ne!(key(floo), main_key);
    assert_eq!(validate(&main_key, MAINNET).unwrap_err().0, NOT_SUPPORTED);
    call!(epic_wallet_close(floo)).unwrap();
    validate(&main_key, MAINNET).unwrap();
}

/// A test wallet is on the automated testing network and no other.
#[test]
fn a_test_wallet_is_on_the_automated_testing_network() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let chain = cs(tmp.path().join("chain").to_str().unwrap());
    for network in [MAINNET, FLOONET, USER_TESTING] {
        let e = call!(epic_test_create_wallet(
            chain.as_ptr(),
            cs(tmp.path().join("w").to_str().unwrap()).as_ptr(),
            cs("w").as_ptr(),
            network,
            ptr::null(),
            cs(PASSWORD).as_ptr(),
        ))
        .unwrap_err();
        assert_eq!(e.0, EpicErrorCode::InvalidArgument as i32, "{}", e.1);
    }
}
