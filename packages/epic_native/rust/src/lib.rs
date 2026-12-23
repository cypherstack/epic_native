//! C ABI over epic-wallet.
//!
//! Every entry point sets the calling thread's chain type from its
//! `network` argument, its config, or the session it looks up. The threads
//! epic-wallet starts on its own (the Epicbox listener's, and those of its
//! node and wallet HTTP clients) read a process-wide chain type instead,
//! which is the network of the wallet that was opened or whose listener
//! was started last: see `config::claim_chain_type`.

// The entry points that take raw pointers are `unsafe`. Their safety
// contracts are plain comments above each function, because cbindgen copies
// doc comments into include/epic_ffi.h and a `# Safety` doc section would
// change the header.
#![allow(clippy::missing_safety_doc)]

#[macro_use]
pub mod error;

pub mod address;
pub mod balance;
pub mod config;
pub mod handle;
pub mod lifecycle;
pub mod listener;
pub mod logging;
pub mod scan;
pub mod slatepack;
#[cfg(feature = "test-utils")]
pub mod test_support;
pub mod transaction;

pub use crate::address::{epic_address_validate, epic_wallet_get_address};
pub use crate::balance::{
    epic_node_test_connection, epic_wallet_get_balance, epic_wallet_get_chain_height,
};
pub use crate::error::{
    epic_ffi_result_free, epic_string_free, EpicError, EpicErrorCode, EpicFfiResult,
};
pub use crate::lifecycle::{
    epic_mnemonic_generate, epic_mnemonic_validate, epic_wallet_change_password, epic_wallet_close,
    epic_wallet_close_finalizer, epic_wallet_create, epic_wallet_delete, epic_wallet_get_mnemonic,
    epic_wallet_open, epic_wallet_update_network,
};
pub use crate::listener::{
    epic_listener_current, epic_listener_start, epic_listener_status, epic_listener_stop,
};
pub use crate::logging::epic_init_logs;
pub use crate::scan::epic_wallet_scan;
pub use crate::slatepack::{epic_slatepack_decode, epic_slatepack_encode};
#[cfg(feature = "test-utils")]
pub use crate::test_support::{epic_test_create_wallet, epic_test_mine_blocks, epic_test_panic};
pub use crate::transaction::{
    epic_tx_cancel, epic_tx_estimate_fee, epic_tx_finalize, epic_tx_init_send, epic_tx_receive,
    epic_tx_send, epic_txs_get,
};
