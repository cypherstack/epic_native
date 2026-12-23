//! Error codes, the result struct every entry point returns, the panic guard
//! and helpers for reading C string arguments.

use std::any::Any;
use std::ffi::{CStr, CString};
use std::fmt;
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};

use epic_wallet_libwallet::Error as LibwalletError;
use epic_wallet_util::epic_util::ZeroingString;
use serde::Serialize;
use serde_json::Value;
use zeroize::Zeroize;

/// Result of every fallible entry point.
///
/// On success `code` is 0, `error` is NULL and `data` is a JSON document (or
/// NULL when the function returns nothing). On failure `data` is NULL and
/// `error` is a JSON object `{"code", "message", "details"}`. Free it with
/// `epic_ffi_result_free` exactly once.
#[repr(C)]
pub struct EpicFfiResult {
    pub code: i32,
    pub data: *mut c_char,
    pub error: *mut c_char,
}

/// Error codes. Dart maps these by value, so variants are append-only.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EpicErrorCode {
    Ok = 0,
    InvalidArgument = 1,
    InvalidUtf8 = 2,
    Json = 3,
    WalletNotFound = 4,
    InvalidPassword = 5,
    WalletExists = 6,
    InvalidHandle = 7,
    Lifecycle = 8,
    Node = 9,
    InsufficientFunds = 10,
    Slate = 11,
    Transaction = 12,
    NotFound = 13,
    Cancelled = 14,
    Io = 15,
    InternalPanic = 16,
    Internal = 17,
    WalletBusy = 18,
    Http = 19,
    NotSupported = 20,
    InvalidAddress = 21,
    InvalidMnemonic = 22,
}

/// Error carried through the crate and serialized into `EpicFfiResult.error`.
#[derive(Clone, Debug)]
pub struct EpicError {
    pub code: EpicErrorCode,
    pub message: String,
    pub details: Option<Value>,
}

impl EpicError {
    pub fn new(code: EpicErrorCode, message: impl Into<String>) -> Self {
        EpicError {
            code,
            message: message.into(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new(EpicErrorCode::InvalidArgument, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(EpicErrorCode::Internal, message)
    }

    pub fn not_supported() -> Self {
        Self::new(EpicErrorCode::NotSupported, "not implemented yet")
    }

    /// JSON text placed in `EpicFfiResult.error`.
    pub fn to_json(&self) -> String {
        #[derive(Serialize)]
        struct Out<'a> {
            code: i32,
            message: &'a str,
            details: &'a Option<Value>,
        }
        let out = Out {
            code: self.code as i32,
            message: &self.message,
            details: &self.details,
        };
        serde_json::to_string(&out).unwrap_or_else(|_| {
            format!(
                "{{\"code\":{},\"message\":\"error could not be serialized\",\"details\":null}}",
                self.code as i32
            )
        })
    }
}

impl fmt::Display for EpicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for EpicError {}

impl From<LibwalletError> for EpicError {
    fn from(e: LibwalletError) -> Self {
        use EpicErrorCode as C;
        // The node client of a wallet with the network off.
        if matches!(&e, LibwalletError::ClientCallback(m) if m == crate::config::NETWORK_DISABLED) {
            return crate::config::network_disabled();
        }
        let message = e.to_string();
        let code = match &e {
            LibwalletError::NotEnoughFunds {
                available, needed, ..
            } => {
                return EpicError::new(C::InsufficientFunds, message).with_details(
                    serde_json::json!({
                        "required": json_u64(*needed),
                        "available": json_u64(*available),
                    }),
                );
            }
            LibwalletError::Fee(_) => C::Transaction,
            LibwalletError::WalletSeedExists(_) => C::WalletExists,
            LibwalletError::WalletSeedDoesntExist => C::WalletNotFound,
            LibwalletError::WalletSeedDecryption => C::InvalidPassword,
            // DefaultLCProvider reports a seed that fails to decrypt as a
            // plain Lifecycle error. The entry points that can meet one
            // (open, get_mnemonic, change_password) recognise its exact
            // message and check the seed file themselves, see
            // lifecycle::seed_open_error.
            LibwalletError::Lifecycle(_)
            | LibwalletError::KeychainDoesntExist
            | LibwalletError::InvalidKeychainMask => C::Lifecycle,
            // What HTTPNodeClient answers with. owner::cancel_tx refuses to
            // cancel when it cannot reach the node.
            LibwalletError::Node
            | LibwalletError::NodeStatus(_)
            | LibwalletError::ClientCallback(_)
            | LibwalletError::Unauthorized
            | LibwalletError::NotFound
            | LibwalletError::BadRequest(_)
            | LibwalletError::InternalServerError(_)
            | LibwalletError::TransactionCancellationError(_) => C::Node,
            LibwalletError::Hyper
            | LibwalletError::Uri
            | LibwalletError::WalletComms(_)
            | LibwalletError::RequestError(_)
            | LibwalletError::HttpError(..)
            | LibwalletError::ClosedListener(_)
            | LibwalletError::EpicboxReconnectLimit => C::Http,
            LibwalletError::StdIO(_) | LibwalletError::IOError(_) => C::Io,
            LibwalletError::Format(_) => C::Json,
            LibwalletError::SlateVersionParse
            | LibwalletError::SlateSer
            | LibwalletError::SlateDeser
            | LibwalletError::SlateVersion(_)
            | LibwalletError::Compatibility(_) => C::Slate,
            // NotFoundErr is the store's, e.g. no transaction context for a
            // slate that is unknown or already finalized.
            LibwalletError::TransactionDoesntExist(_) | LibwalletError::NotFoundErr(_) => {
                C::NotFound
            }
            LibwalletError::DuplicateTransactionId
            | LibwalletError::TransactionNotCancellable(_)
            | LibwalletError::TransactionDumpError(_)
            | LibwalletError::TransactionAlreadyConfirmed
            | LibwalletError::TransactionAlreadyReceived(_)
            | LibwalletError::TransactionBuildingNotCompleted(_)
            | LibwalletError::TransactionExpired
            | LibwalletError::Transaction(_)
            | LibwalletError::LibTX(_) => C::Transaction,
            LibwalletError::AddressDecoding(_)
            | LibwalletError::ED25519Key(_)
            | LibwalletError::EpicboxAddressParsingError(_)
            | LibwalletError::InvalidBase58Character(..)
            | LibwalletError::InvalidBase58Length
            | LibwalletError::InvalidBase58Checksum
            | LibwalletError::InvalidBase58Version
            | LibwalletError::InvalidBase58Key => C::InvalidAddress,
            LibwalletError::UnknownAccountLabel(_) | LibwalletError::ArgumentError(_) => {
                C::InvalidArgument
            }
            _ => C::Internal,
        };
        EpicError::new(code, message)
    }
}

impl From<epic_wallet_impls::Error> for EpicError {
    fn from(e: epic_wallet_impls::Error) -> Self {
        use epic_wallet_impls::Error as E;
        use EpicErrorCode as C;
        let e = match e {
            E::LibWallet(inner) => return inner.into(),
            other => other,
        };
        let message = e.to_string();
        let code = match e {
            E::WalletSeedExists(_) => C::WalletExists,
            E::WalletSeedDoesntExist | E::WalletDoesntExist(..) => C::WalletNotFound,
            E::Encryption => C::InvalidPassword,
            E::Mnemonic => C::InvalidMnemonic,
            E::ArgumentError(_) => C::InvalidArgument,
            E::ED25519Key(_) | E::NotOnion(_) => C::InvalidAddress,
            E::IO(_) => C::Io,
            E::Format(_) => C::Json,
            E::EpicboxTungstenite(_)
            | E::NoListener(_)
            | E::EpicboxWebsocketAbnormalTermination
            | E::EpicboxReceiveTx(_) => C::Http,
            _ => C::Internal,
        };
        EpicError::new(code, message)
    }
}

impl From<serde_json::Error> for EpicError {
    fn from(e: serde_json::Error) -> Self {
        EpicError::new(EpicErrorCode::Json, e.to_string())
    }
}

impl From<std::io::Error> for EpicError {
    fn from(e: std::io::Error) -> Self {
        EpicError::new(EpicErrorCode::Io, e.to_string())
    }
}

/// What every guarded body returns: a JSON payload, nothing, or an error.
pub type FfiOutcome = Result<Option<String>, EpicError>;

/// Runs an entry point body inside `catch_unwind`. Use through the macro so
/// the closure gets the right return type annotation.
macro_rules! ffi_guard {
    ($($body:tt)*) => {
        $crate::error::guard(move || -> $crate::error::FfiOutcome { $($body)* })
    };
}

pub fn guard<F>(f: F) -> EpicFfiResult
where
    F: FnOnce() -> FfiOutcome,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(data)) => EpicFfiResult::ok(data),
        Ok(Err(e)) => EpicFfiResult::err(&e),
        Err(payload) => EpicFfiResult::err(&caught_panic(payload)),
    }
}

/// Drops a panic payload without letting a panicking `Drop` unwind into an
/// `extern "C"` frame (which aborts the process). A payload whose drop
/// panics again is leaked instead.
fn drop_payload(payload: Box<dyn Any + Send>) {
    if let Err(again) = catch_unwind(AssertUnwindSafe(move || drop(payload))) {
        std::mem::forget(again);
    }
}

/// For the places outside `ffi_guard!` that catch a panic and cannot report
/// it to the caller (the void entry points): logs the message and drops the
/// payload safely.
pub(crate) fn log_caught_panic(context: &str, payload: Box<dyn Any + Send>) {
    log::error!("{context} panicked: {}", panic_message(payload.as_ref()));
    drop_payload(payload);
}

/// The InternalPanic error for a panic caught inside an entry point that
/// still has cleaning up to do. Drops the payload safely.
pub(crate) fn caught_panic(payload: Box<dyn Any + Send>) -> EpicError {
    let message = panic_message(payload.as_ref());
    drop_payload(payload);
    EpicError::new(EpicErrorCode::InternalPanic, message)
}

pub(crate) fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic with a non-string payload".to_owned()
    }
}

impl EpicFfiResult {
    fn ok(data: Option<String>) -> Self {
        let data_ptr = match data {
            None => std::ptr::null_mut(),
            Some(s) => match CString::new(s) {
                Ok(c) => c.into_raw(),
                Err(e) => {
                    let mut bytes = e.into_vec();
                    bytes.zeroize();
                    return Self::err(&EpicError::internal(
                        "result contained an interior NUL byte",
                    ));
                }
            },
        };
        EpicFfiResult {
            code: EpicErrorCode::Ok as i32,
            data: data_ptr,
            error: std::ptr::null_mut(),
        }
    }

    fn err(e: &EpicError) -> Self {
        let code = if e.code == EpicErrorCode::Ok {
            EpicErrorCode::Internal
        } else {
            e.code
        };
        let json = if code == e.code {
            e.to_json()
        } else {
            EpicError::new(code, e.message.clone()).to_json()
        };
        // serde_json escapes control characters, so this only fails if the
        // fallback below is somehow wrong.
        let error = CString::new(json)
            .or_else(|_| {
                CString::new(format!(
                    "{{\"code\":{},\"message\":\"error text contained NUL\",\"details\":null}}",
                    EpicErrorCode::Internal as i32
                ))
            })
            .map(CString::into_raw)
            .unwrap_or(std::ptr::null_mut());
        EpicFfiResult {
            code: code as i32,
            data: std::ptr::null_mut(),
            error,
        }
    }
}

/// Largest integer this API puts in JSON: 2^63 - 1. JSON readers that keep
/// integers in a signed 64-bit word (Dart among them) read anything larger
/// as a float and lose its low bits.
pub(crate) const JSON_INT_MAX: u64 = i64::MAX as u64;

/// Largest block height accepted from a counterparty or a node.
pub(crate) const MAX_HEIGHT: u64 = JSON_INT_MAX;

/// A u64 for JSON output, held at `JSON_INT_MAX`. Amounts and heights this
/// wallet creates or accepts are checked against that limit on the way in;
/// this covers what is computed or already stored.
pub(crate) fn json_u64(v: u64) -> u64 {
    v.min(JSON_INT_MAX)
}

/// Serializes a value into the JSON payload of a successful result.
pub(crate) fn to_json<T: Serialize>(value: &T) -> FfiOutcome {
    Ok(Some(serde_json::to_string(value)?))
}

/// `io::Write` sink that only counts bytes.
struct ByteCounter(usize);

impl std::io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Serializes a value that holds secret text (a mnemonic) so the secret is
/// never left in freed memory. A first pass counts the bytes; the real
/// buffer then gets a capacity of exactly that length plus one, the room
/// `EpicFfiResult::ok` needs for the NUL. With that capacity
/// `CString::new` appends the NUL in place and its `into_boxed_slice` has
/// nothing to shrink, so the buffer is never reallocated (a shrinking
/// realloc can move the block and free the old one unzeroed). There is no
/// intermediate copy; the buffer is zeroed on every error path, and
/// `epic_ffi_result_free` zeroes the final string before freeing it.
pub(crate) fn to_secret_json<T: Serialize>(value: &T) -> FfiOutcome {
    let mut counter = ByteCounter(0);
    serde_json::to_writer(&mut counter, value)?;
    let len = counter.0;
    let mut buf: Vec<u8> = Vec::with_capacity(len + 1);
    if let Err(e) = serde_json::to_writer(&mut buf, value) {
        buf.zeroize();
        return Err(e.into());
    }
    if buf.len() != len {
        // Serialization is deterministic; a different length would mean the
        // buffer grew, so give up rather than return it.
        buf.zeroize();
        return Err(EpicError::internal(
            "secret JSON changed length between passes",
        ));
    }
    match String::from_utf8(buf) {
        Ok(s) => Ok(Some(s)),
        Err(e) => {
            let mut bytes = e.into_bytes();
            bytes.zeroize();
            Err(EpicError::internal("serialized JSON was not UTF-8"))
        }
    }
}

/// Frees a C string allocated by this library, zeroing it first.
///
/// # Safety
/// `ptr` must be NULL or a pointer returned by this library that has not been
/// freed yet.
unsafe fn free_c_string(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    let mut bytes = CString::from_raw(ptr).into_bytes_with_nul();
    bytes.zeroize();
}

/// Frees `res.data` and `res.error`. NULL members are ignored.
// # Safety
// `res` must be a result returned by this library whose strings have not
// been freed yet. Each one may be freed only once.
#[no_mangle]
pub unsafe extern "C" fn epic_ffi_result_free(res: EpicFfiResult) {
    // Free errors cannot be reported through a void function, so a panic
    // here is logged rather than allowed to cross the C boundary.
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| unsafe {
        free_c_string(res.data);
        free_c_string(res.error);
    })) {
        log_caught_panic("epic_ffi_result_free", payload);
    }
}

/// Frees one string allocated by this library. NULL is ignored.
// # Safety
// `ptr` must be NULL or a string returned by this library that has not
// been freed yet.
#[no_mangle]
pub unsafe extern "C" fn epic_string_free(ptr: *mut c_char) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| unsafe { free_c_string(ptr) })) {
        log_caught_panic("epic_string_free", payload);
    }
}

/// Reads a required string argument. The C caller guarantees `ptr` is NULL or
/// a valid NUL-terminated string that stays alive for the call. The result
/// borrows the pointer variable, so it cannot outlive the FFI call that
/// received it.
pub(crate) fn read_str<'a>(ptr: &'a *const c_char, name: &str) -> Result<&'a str, EpicError> {
    read_opt_str(ptr, name)?
        .ok_or_else(|| EpicError::invalid_argument(format!("{name} must not be NULL")))
}

/// Reads an optional string argument; NULL becomes `None`.
pub(crate) fn read_opt_str<'a>(
    ptr: &'a *const c_char,
    name: &str,
) -> Result<Option<&'a str>, EpicError> {
    if ptr.is_null() {
        return Ok(None);
    }
    // SAFETY: non-NULL pointers must be valid NUL-terminated strings, which is
    // the documented contract of every entry point taking `const char *`.
    let c = unsafe { CStr::from_ptr(*ptr) };
    c.to_str().map(Some).map_err(|_| {
        EpicError::new(
            EpicErrorCode::InvalidUtf8,
            format!("{name} is not valid UTF-8"),
        )
    })
}

/// Reads an optional string argument and treats an empty string like NULL.
pub(crate) fn read_opt_nonempty<'a>(
    ptr: &'a *const c_char,
    name: &str,
) -> Result<Option<&'a str>, EpicError> {
    Ok(read_opt_str(ptr, name)?
        .map(str::trim)
        .filter(|s| !s.is_empty()))
}

/// Reads a required secret (password) straight into a `ZeroingString`.
pub(crate) fn read_secret(ptr: *const c_char, name: &str) -> Result<ZeroingString, EpicError> {
    read_opt_secret(ptr, name)?
        .ok_or_else(|| EpicError::invalid_argument(format!("{name} must not be NULL")))
}

/// Reads an optional secret (mnemonic) straight into a `ZeroingString`.
pub(crate) fn read_opt_secret(
    ptr: *const c_char,
    name: &str,
) -> Result<Option<ZeroingString>, EpicError> {
    if ptr.is_null() {
        return Ok(None);
    }
    // SAFETY: see read_opt_str.
    let c = unsafe { CStr::from_ptr(ptr) };
    match c.to_str() {
        Ok(s) => Ok(Some(ZeroingString::from(s))),
        Err(_) => Err(EpicError::new(
            EpicErrorCode::InvalidUtf8,
            format!("{name} is not valid UTF-8"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(res: EpicFfiResult) -> (i32, Option<String>, Option<String>) {
        let read = |p: *mut c_char| {
            if p.is_null() {
                None
            } else {
                Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
            }
        };
        let out = (res.code, read(res.data), read(res.error));
        unsafe { epic_ffi_result_free(res) };
        out
    }

    #[test]
    fn ok_and_error_shapes() {
        let (code, data, err) = take(guard(|| Ok(Some("{\"a\":1}".into()))));
        assert_eq!(code, 0);
        assert_eq!(data.as_deref(), Some("{\"a\":1}"));
        assert!(err.is_none());

        let (code, data, err) = take(guard(|| Ok(None)));
        assert_eq!(code, 0);
        assert!(data.is_none() && err.is_none());

        let (code, data, err) = take(guard(|| {
            Err(EpicError::new(EpicErrorCode::Node, "down")
                .with_details(serde_json::json!({"x": 1})))
        }));
        assert_eq!(code, EpicErrorCode::Node as i32);
        assert!(data.is_none());
        let v: Value = serde_json::from_str(&err.unwrap()).unwrap();
        assert_eq!(v["code"], 9);
        assert_eq!(v["message"], "down");
        assert_eq!(v["details"]["x"], 1);
    }

    #[test]
    fn panic_becomes_internal_panic() {
        let (code, _, err) = take(guard(|| panic!("boom {}", 7)));
        assert_eq!(code, EpicErrorCode::InternalPanic as i32);
        let v: Value = serde_json::from_str(&err.unwrap()).unwrap();
        assert_eq!(v["message"], "boom 7");
        assert!(v["details"].is_null());
    }

    #[test]
    fn interior_nul_becomes_internal() {
        let (code, data, _) = take(guard(|| Ok(Some("a\0b".into()))));
        assert_eq!(code, EpicErrorCode::Internal as i32);
        assert!(data.is_none());
    }

    #[test]
    fn not_enough_funds_details() {
        let e: EpicError = LibwalletError::NotEnoughFunds {
            available: 5,
            available_disp: "5".into(),
            needed: 9,
            needed_disp: "9".into(),
        }
        .into();
        assert_eq!(e.code, EpicErrorCode::InsufficientFunds);
        let d = e.details.unwrap();
        assert_eq!(d["required"], 9);
        assert_eq!(d["available"], 5);
    }

    #[test]
    fn not_enough_funds_details_stay_within_a_signed_word() {
        let e: EpicError = LibwalletError::NotEnoughFunds {
            available: u64::MAX,
            available_disp: String::new(),
            needed: JSON_INT_MAX + 1,
            needed_disp: String::new(),
        }
        .into();
        let d = e.details.unwrap();
        assert_eq!(d["required"], i64::MAX);
        assert_eq!(d["available"], i64::MAX);
    }

    #[test]
    fn transaction_error_mapping() {
        let e: EpicError = LibwalletError::TransactionCancellationError("no node").into();
        assert_eq!(e.code, EpicErrorCode::Node);
        let e: EpicError = LibwalletError::SlateDeser.into();
        assert_eq!(e.code, EpicErrorCode::Slate);
        let e: EpicError = LibwalletError::SlateVersion(9).into();
        assert_eq!(e.code, EpicErrorCode::Slate);
        let e: EpicError = LibwalletError::TransactionExpired.into();
        assert_eq!(e.code, EpicErrorCode::Transaction);
        // No transaction context for a slate that is unknown or already
        // finalized.
        let e: EpicError = LibwalletError::NotFoundErr("Slate id: [1]".into()).into();
        assert_eq!(e.code, EpicErrorCode::NotFound);
        let e: EpicError = LibwalletError::Backend("x".into()).into();
        assert_eq!(e.code, EpicErrorCode::Internal);
        let e: EpicError = LibwalletError::EpicboxAddressParsingError("x".into()).into();
        assert_eq!(e.code, EpicErrorCode::InvalidAddress);
        let e: EpicError = epic_wallet_impls::Error::LibWallet(LibwalletError::Node).into();
        assert_eq!(e.code, EpicErrorCode::Node);
        let e: EpicError = epic_wallet_impls::Error::Mnemonic.into();
        assert_eq!(e.code, EpicErrorCode::InvalidMnemonic);
    }

    #[test]
    fn lifecycle_errors_are_not_mapped_by_text() {
        // Only a typed decryption error is a wrong password here; Lifecycle
        // text is never inspected, so a data directory with "password" in
        // its path stays a Lifecycle error.
        let e: EpicError = LibwalletError::WalletSeedDecryption.into();
        assert_eq!(e.code, EpicErrorCode::InvalidPassword);
        let e: EpicError = LibwalletError::Lifecycle(
            "Error opening wallet: LMDB error, Data Dir: /home/u/password-store/wallet_data".into(),
        )
        .into();
        assert_eq!(e.code, EpicErrorCode::Lifecycle);
        let e: EpicError = LibwalletError::Lifecycle(
            "New and Old wallet seeds are not equal on password change, not removing backups."
                .into(),
        )
        .into();
        assert_eq!(e.code, EpicErrorCode::Lifecycle);
    }

    #[test]
    fn secret_json_is_never_reallocated() {
        #[derive(Serialize)]
        struct M<'a> {
            mnemonic: &'a str,
        }
        let words = "abandon \"quoted\" word\twith escapes ".repeat(8);
        let s = to_secret_json(&M { mnemonic: &words }).unwrap().unwrap();
        let expected = serde_json::to_string(&M { mnemonic: &words }).unwrap();
        assert_eq!(s, expected);
        // Exactly the room CString::new needs for its NUL, so neither its
        // reserve nor its into_boxed_slice touches the allocation.
        assert_eq!(s.capacity(), s.len() + 1);
        let before = s.as_ptr();
        let c = CString::new(s).unwrap();
        assert_eq!(c.as_ptr().cast::<u8>(), before);
        let res = EpicFfiResult::ok(Some(c.into_string().unwrap()));
        let (code, data, _) = take(res);
        assert_eq!(code, 0);
        assert_eq!(data.as_deref(), Some(expected.as_str()));
    }

    #[test]
    fn caught_panic_payloads_are_dropped_safely() {
        struct PanicsOnDrop;
        impl Drop for PanicsOnDrop {
            fn drop(&mut self) {
                panic!("drop of the payload panicked");
            }
        }
        // A payload whose own Drop panics must not escape.
        log_caught_panic("test", Box::new(PanicsOnDrop));
        let (code, _, err) = take(guard(|| std::panic::panic_any(PanicsOnDrop)));
        assert_eq!(code, EpicErrorCode::InternalPanic as i32);
        let v: Value = serde_json::from_str(&err.unwrap()).unwrap();
        assert_eq!(v["message"], "panic with a non-string payload");
    }

    #[test]
    fn read_helpers() {
        assert_eq!(
            read_str(&std::ptr::null(), "x").unwrap_err().code,
            EpicErrorCode::InvalidArgument
        );
        assert!(read_opt_str(&std::ptr::null(), "x").unwrap().is_none());
        let bad = CString::new(vec![0xffu8, 0xfe]).unwrap();
        assert_eq!(
            read_str(&bad.as_ptr(), "x").unwrap_err().code,
            EpicErrorCode::InvalidUtf8
        );
        let good = CString::new("hi").unwrap();
        assert_eq!(read_str(&good.as_ptr(), "x").unwrap(), "hi");
        let empty = CString::new("  ").unwrap();
        assert!(read_opt_nonempty(&empty.as_ptr(), "x").unwrap().is_none());
    }
}
