//! Balances (base units u64), chain tip and the stateless node check.

use std::os::raw::c_char;

use epic_wallet_libwallet::api_impl::owner;
use epic_wallet_libwallet::NodeClient;
use serde::Serialize;

use crate::config::{chain_type_from_u8, check_tip_height, NodeSettings};
use crate::error::{
    json_u64, read_opt_nonempty, read_str, to_json, EpicError, EpicErrorCode, EpicFfiResult,
};
use crate::handle::get_session;

#[derive(Serialize)]
struct BalanceOut {
    last_confirmed_height: u64,
    minimum_confirmations: u64,
    total: u64,
    amount_awaiting_finalization: u64,
    amount_awaiting_confirmation: u64,
    amount_immature: u64,
    amount_currently_spendable: u64,
    amount_locked: u64,
    refreshed_from_node: bool,
}

#[derive(Serialize)]
struct TipOut {
    height: u64,
    hash: String,
}

#[derive(Serialize)]
struct NodeTestOut {
    node_version: String,
    block_header_version: u16,
    height: u64,
    hash: String,
}

fn node_error(e: impl std::fmt::Display) -> EpicError {
    EpicError::new(EpicErrorCode::Node, e.to_string())
}

/// Returns `{"height": u64, "hash": String}` from the wallet's node.
#[no_mangle]
pub extern "C" fn epic_wallet_get_chain_height(handle: u64) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        session.require_network()?;
        let client = session.node_client()?;
        let (height, hash) = client.get_chain_tip().map_err(node_error)?;
        to_json(&TipOut { height, hash })
    }
}

/// Returns every `WalletInfo` amount in base units plus `refreshed_from_node`.
#[no_mangle]
pub extern "C" fn epic_wallet_get_balance(
    handle: u64,
    refresh_from_node: bool,
    min_confirms: u64,
) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        if refresh_from_node {
            session.require_network()?;
        }
        let mask = session.mask();
        let (refreshed, info) = owner::retrieve_summary_info(
            session.wallet.clone(),
            mask.as_ref(),
            &None,
            refresh_from_node,
            min_confirms,
        )?;
        to_json(&BalanceOut {
            last_confirmed_height: json_u64(info.last_confirmed_height),
            minimum_confirmations: json_u64(info.minimum_confirmations),
            total: json_u64(info.total),
            amount_awaiting_finalization: json_u64(info.amount_awaiting_finalization),
            amount_awaiting_confirmation: json_u64(info.amount_awaiting_confirmation),
            amount_immature: json_u64(info.amount_immature),
            amount_currently_spendable: json_u64(info.amount_currently_spendable),
            amount_locked: json_u64(info.amount_locked),
            refreshed_from_node: refreshed,
        })
    }
}

/// Returns the configured node's tip without opening a wallet or requesting
/// its version. Returns {"height": u64, "hash": String}.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_node_get_tip(
    node_url: *const c_char,
    api_secret: *const c_char,
    network: u8,
) -> EpicFfiResult {
    ffi_guard! {
        chain_type_from_u8(network)?;
        let url = read_str(&node_url, "node_url")?;
        let secret = read_opt_nonempty(&api_secret, "api_secret")?;
        let client = NodeSettings::new(url, secret, true)?.node_client()?;
        let (height, hash) = client.get_chain_tip().map_err(node_error)?;
        to_json(&TipOut { height, hash })
    }
}

/// Checks a node without a wallet: `get_version`, then `get_tip`. Returns
/// `{"node_version", "block_header_version", "height", "hash"}`. `network`
/// (0 mainnet, 1 floonet, 2 user testing, 3 automated testing) is checked
/// to be one of the four and otherwise unused: the two requests are the
/// same on every network.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_node_test_connection(
    node_url: *const c_char,
    api_secret: *const c_char,
    network: u8,
) -> EpicFfiResult {
    ffi_guard! {
        chain_type_from_u8(network)?;
        let url = read_str(&node_url, "node_url")?;
        let secret = read_opt_nonempty(&api_secret, "api_secret")?;
        let settings = NodeSettings::new(url, secret, true)?;
        let mut client = settings.http_client()?;
        let version = client.get_version_info().ok_or_else(|| {
            node_error("the node did not answer get_version (offline, wrong URL or wrong API secret)")
        })?;
        let (height, hash) = client.get_chain_tip().map_err(node_error)?;
        check_tip_height(height).map_err(node_error)?;
        to_json(&NodeTestOut {
            node_version: version.node_version,
            block_header_version: version.block_header_version,
            height,
            hash,
        })
    }
}
