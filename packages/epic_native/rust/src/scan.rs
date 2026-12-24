//! Output scan over a range of block heights.
//!
//! `epic_wallet_scan` scans `block_count` heights from `start_height` and
//! stops at the chain tip. The caller walks the chain in ranges and keeps
//! its own position, the way flutter_libepiccash's scan call worked; the steps
//! are the same as that call's:
//!
//! 1. read the chain tip from the node,
//! 2. run libwallet's `scan` from the start height to
//!    `min(start_height + block_count, tip)` with a full refresh of the
//!    wallet's outputs,
//! 3. store that last height as the account's last confirmed height.
//!
//! One scan runs per wallet at a time: a second call while one is running
//! is WalletBusy, and a call that is still in flight when the handle is
//! closed does not start one.

use epic_wallet_libwallet::{scan, NodeClient};
use serde::Serialize;

use crate::error::{json_u64, to_json, EpicError, EpicErrorCode, EpicFfiResult, MAX_HEIGHT};
use crate::handle::{get_session, ScanStart, ScanState};

#[derive(Serialize)]
struct ScanOut {
    scanned_height: u64,
    tip_height: u64,
}

/// Clears the scanning flag however the scan ends, a panic included.
struct ScanGuard<'a>(&'a ScanState);

impl Drop for ScanGuard<'_> {
    fn drop(&mut self) {
        self.0.end_scan();
    }
}

/// Scans `block_count` heights from `start_height`, up to the chain tip,
/// and stores the last height scanned as the wallet's last confirmed
/// height. Returns `{"scanned_height", "tip_height"}`; the next range
/// starts at `scanned_height`.
#[no_mangle]
pub extern "C" fn epic_wallet_scan(
    handle: u64,
    start_height: u64,
    block_count: u64,
) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        if start_height > MAX_HEIGHT {
            return Err(EpicError::invalid_argument(format!(
                "start_height must be at most {MAX_HEIGHT}, got {start_height}"
            )));
        }
        session.require_network()?;
        match session.scan_state.begin_scan() {
            ScanStart::Started => {}
            ScanStart::Busy => {
                return Err(EpicError::new(
                    EpicErrorCode::WalletBusy,
                    "a scan is already running on this wallet",
                )
                .with_details(serde_json::json!({
                    "wallet_dir": session.data_dir.to_string_lossy(),
                    "reason": "scan_in_progress",
                })));
            }
            ScanStart::Closed => {
                return Err(EpicError::new(
                    EpicErrorCode::InvalidHandle,
                    format!("wallet {handle} was closed"),
                ))
            }
        }
        let _guard = ScanGuard(&session.scan_state);
        let mask = session.mask();

        // The legacy scan distinguished failure to establish a range from
        // failure while scanning that range. Keep the underlying node error.
        let (tip, _) = session.node_client()?.get_chain_tip().map_err(|e| {
            EpicError::from(e).with_details(serde_json::json!({"reason": "scan_tip_unavailable"}))
        })?;
        if tip == 0 {
            return Err(EpicError::new(
                EpicErrorCode::Node,
                "unable to scan: the node reported no chain height",
            ).with_details(serde_json::json!({"reason": "scan_tip_unavailable"})));
        }
        let end = start_height.saturating_add(block_count).min(tip);
        // The height the scan reached is what flutter_libepiccash stored
        // and returned.
        let scanned = scan(
            session.wallet.clone(),
            mask.as_ref(),
            false,
            start_height,
            end,
            &None,
        )?
        .height;
        {
            let mut w = session.wallet.lock();
            let backend = w.lc_provider()?.wallet_inst()?;
            let parent_key_id = backend.parent_key_id();
            let mut batch = backend.batch(mask.as_ref())?;
            batch.save_last_confirmed_height(&parent_key_id, scanned)?;
            batch.commit()?;
        }
        to_json(&ScanOut {
            scanned_height: json_u64(scanned),
            tip_height: json_u64(tip),
        })
    }
}
