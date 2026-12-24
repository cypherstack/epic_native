//! Session registry, `Drop`-based close and the per-directory LMDB guard.
//!
//! `OPEN_DIRS` is keyed by directory identity (`DirKey`), not by path, so a
//! wallet database reached through a bind mount or through a directory
//! renamed while it was open still maps to the one entry.
//!
//! Lock rules: `SESSION_REGISTRY` and `OPEN_DIRS` are never held at the same
//! time, no LMDB work runs while either is held, and both are locked with
//! `unwrap_or_else(PoisonError::into_inner)` because `Drop` may run while a
//! thread unwinds.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use epic_wallet_config::EPIC_WALLET_DIR;
use epic_wallet_impls::DefaultLCProvider;
use epic_wallet_libwallet::WalletInst;
use epic_wallet_util::epic_core::global::ChainTypes;
use epic_wallet_util::epic_keychain::ExtKeychain;
use epic_wallet_util::epic_util::secp::key::SecretKey;
use zeroize::Zeroize;

use crate::config::{FfiNodeClient, NetworkLease, NodeSettings};
use crate::error::{EpicError, EpicErrorCode};

/// Lifecycle provider of every wallet in this crate.
pub type WalletLc = DefaultLCProvider<'static, FfiNodeClient, ExtKeychain>;

/// The one concrete wallet type. libwallet's owner functions take exactly
/// this shape (`Arc<epic_wallet_util::epic_util::Mutex<Box<dyn WalletInst>>>`).
pub type WalletInstance = Arc<
    epic_wallet_util::epic_util::Mutex<
        Box<dyn WalletInst<'static, WalletLc, FfiNodeClient, ExtKeychain>>,
    >,
>;

/// Bits of `ScanState::flags`.
const SCANNING: u8 = 1;
const CLOSED: u8 = 2;

/// Outcome of `ScanState::begin_scan`.
#[derive(Debug, PartialEq, Eq)]
pub enum ScanStart {
    Started,
    /// Another scan is running on this wallet.
    Busy,
    /// The handle was closed; the session only lives on in this call.
    Closed,
}

/// Whether a scan is running on the wallet, readable without the wallet
/// mutex.
///
/// The running and closed states share one atomic word, so starting a scan
/// and closing the wallet cannot interleave in a way that starts a scan on
/// a closed wallet.
#[derive(Debug, Default)]
pub struct ScanState {
    flags: AtomicU8,
}

impl ScanState {
    /// Marks a scan as running. A closed session never starts one.
    pub fn begin_scan(&self) -> ScanStart {
        let r = self
            .flags
            .try_update(Ordering::AcqRel, Ordering::Acquire, |f| {
                if f & (SCANNING | CLOSED) == 0 {
                    Some(SCANNING)
                } else {
                    None
                }
            });
        match r {
            Ok(_) => ScanStart::Started,
            Err(f) if f & CLOSED != 0 => ScanStart::Closed,
            Err(_) => ScanStart::Busy,
        }
    }

    /// Clears the running bit when a scan ends, however it ends.
    pub fn end_scan(&self) {
        self.flags.fetch_and(!SCANNING, Ordering::AcqRel);
    }

    /// Set when the handle is closed. Keeps an in-flight call from starting
    /// a new scan.
    pub fn mark_closed(&self) {
        self.flags.fetch_or(CLOSED, Ordering::AcqRel);
    }

    pub fn is_scanning(&self) -> bool {
        self.flags.load(Ordering::Acquire) & SCANNING != 0
    }
}

/// An open wallet. Dropping the last `Arc` closes the backend, zeroizes the
/// keychain mask and then releases the directory lease.
pub struct WalletSession {
    pub handle: u64,
    pub chain_type: ChainTypes,
    pub wallet: WalletInstance,
    /// XOR mask for the in-memory keychain. Zeroized in `Drop`.
    pub keychain_mask: Mutex<Option<SecretKey>>,
    pub scan_state: ScanState,
    /// Canonical `<wallet_dir>/wallet_data` as it was when the wallet was
    /// opened. The directory lease is keyed by `dir_key()`, not by this path.
    pub data_dir: PathBuf,
    pub node: Mutex<NodeSettings>,
    /// Held by a send over Epicbox from before its slate is posted until
    /// its inputs are locked, and by the listener while it finalizes an
    /// answer. An answer that comes back at once is then not finalized
    /// before the send it answers is recorded.
    pub(crate) epicbox_send: Mutex<()>,
    /// In-process chain of a wallet made by `epic_test_create_wallet`. The
    /// chain is released with the last wallet that holds it.
    #[cfg(feature = "test-utils")]
    pub(crate) test_chain: Option<crate::test_support::ChainUse>,
    /// Declared after everything that uses the wallet, so it is dropped
    /// after the backend has closed.
    _lease: DirLease,
    /// Keeps the process on this wallet's network.
    _network: NetworkLease,
}

impl WalletSession {
    pub(crate) fn new(
        handle: u64,
        chain_type: ChainTypes,
        wallet: WalletInstance,
        keychain_mask: Option<SecretKey>,
        node: NodeSettings,
        lease: DirLease,
        network: NetworkLease,
    ) -> Self {
        WalletSession {
            handle,
            chain_type,
            wallet,
            keychain_mask: Mutex::new(keychain_mask),
            scan_state: ScanState::default(),
            data_dir: lease.path().to_path_buf(),
            node: Mutex::new(node),
            epicbox_send: Mutex::new(()),
            #[cfg(feature = "test-utils")]
            test_chain: None,
            _lease: lease,
            _network: network,
        }
    }

    /// Identity of the data directory, as held in `OPEN_DIRS`.
    pub fn dir_key(&self) -> &DirKey {
        self._lease.key()
    }

    /// Copy of the keychain mask for one libwallet call.
    pub fn mask(&self) -> Option<SecretKey> {
        self.keychain_mask
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn node_settings(&self) -> MutexGuard<'_, NodeSettings> {
        self.node.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fails with a Node error, before anything is read or sent, when the
    /// wallet's network is turned off.
    pub fn require_network(&self) -> Result<(), EpicError> {
        self.node_settings().require_enabled()
    }

    /// Clones the wallet's node client so network calls run without the
    /// wallet mutex held.
    pub fn node_client(&self) -> Result<FfiNodeClient, EpicError> {
        let mut w = self.wallet.lock();
        let lc = w.lc_provider()?;
        let backend = lc.wallet_inst()?;
        Ok(backend.w2n_client().clone())
    }
}

impl std::fmt::Debug for WalletSession {
    // Leaves out the wallet and the keychain mask on purpose.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WalletSession")
            .field("handle", &self.handle)
            .field("chain_type", &self.chain_type)
            .field("data_dir", &self.data_dir)
            .finish_non_exhaustive()
    }
}

impl Drop for WalletSession {
    fn drop(&mut self) {
        self.scan_state.mark_closed();
        {
            let mut w = self.wallet.lock();
            match w.lc_provider() {
                Ok(lc) => {
                    if let Err(e) = lc.close_wallet(None) {
                        log::warn!("wallet {}: close_wallet failed: {e}", self.handle);
                    }
                }
                Err(e) => log::warn!("wallet {}: no lifecycle provider: {e}", self.handle),
            }
        }
        if let Some(mut mask) = self
            .keychain_mask
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            mask.zeroize();
        }
        log::debug!("wallet {} closed", self.handle);
        // `_lease` is the last field, so it is released after the backend.
    }
}

static SESSION_REGISTRY: LazyLock<Mutex<HashMap<u64, Arc<WalletSession>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

static OPEN_DIRS: LazyLock<Mutex<HashSet<DirKey>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

fn registry() -> MutexGuard<'static, HashMap<u64, Arc<WalletSession>>> {
    SESSION_REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn open_dirs() -> MutexGuard<'static, HashSet<DirKey>> {
    OPEN_DIRS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn invalid_handle(handle: u64) -> EpicError {
    EpicError::new(
        EpicErrorCode::InvalidHandle,
        format!("no open wallet with handle {handle}"),
    )
}

/// Allocates a handle, builds the session outside the registry lock and
/// registers it.
pub(crate) fn register_session<F>(build: F) -> u64
where
    F: FnOnce(u64) -> WalletSession,
{
    let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
    let session = Arc::new(build(handle));
    registry().insert(handle, session);
    handle
}

/// Clones the session out of the registry and releases the lock. The
/// process is on the wallet's network for as long as the session lives:
/// it holds a `NetworkLease`.
pub fn get_session(handle: u64) -> Result<Arc<WalletSession>, EpicError> {
    lookup_session(handle).ok_or_else(|| invalid_handle(handle))
}

/// Registry lookup.
pub(crate) fn lookup_session(handle: u64) -> Option<Arc<WalletSession>> {
    if handle == 0 {
        return None;
    }
    registry().get(&handle).cloned()
}

/// Removes the session from the registry and marks it closed, which keeps
/// an in-flight call from starting a scan. The caller drops the returned
/// `Arc` after the lock is gone; if it was the last one, the backend closes
/// right there.
pub(crate) fn remove_session(handle: u64) -> Option<Arc<WalletSession>> {
    if handle == 0 {
        return None;
    }
    let session = registry().remove(&handle);
    if let Some(s) = &session {
        s.scan_state.mark_closed();
    }
    session
}

/// Like `remove_session`, but only when no call still holds the session: if
/// another `Arc` exists outside the registry the session stays registered
/// and `WalletBusy` is returned, so a caller that is refused keeps its
/// handle. The check and the removal happen under the registry lock, so a
/// lookup cannot slip in between them.
pub(crate) fn remove_session_if_idle(handle: u64) -> Result<Option<Arc<WalletSession>>, EpicError> {
    if handle == 0 {
        return Ok(None);
    }
    let mut reg = registry();
    let Some(entry) = reg.get(&handle) else {
        return Ok(None);
    };
    if Arc::strong_count(entry) > 1 {
        return Err(EpicError::new(
            EpicErrorCode::WalletBusy,
            "the wallet still has a call running; it was not closed",
        )
        .with_details(serde_json::json!({
            "wallet_dir": entry.data_dir.to_string_lossy(),
        })));
    }
    let session = reg.remove(&handle);
    drop(reg);
    if let Some(s) = &session {
        s.scan_state.mark_closed();
    }
    Ok(session)
}

/// Identity of a directory, the key of `OPEN_DIRS`.
///
/// On unix this is the device and inode number of the directory, so two
/// paths to one directory (a bind mount, a renamed parent) give the same key,
/// and a directory removed and made again at the same path gives a new one.
/// On other platforms it is the canonical path: std has no stable way to get
/// the Windows file index yet.
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DirKey {
    dev: u64,
    ino: u64,
}

/// Identity of a directory, the key of `OPEN_DIRS`. Here it is the
/// canonical path; see the unix version for what it is there.
#[cfg(not(unix))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DirKey(PathBuf);

impl DirKey {
    /// Reads the identity of `dir`, which must exist. On platforms without
    /// inode numbers `dir` must be canonical.
    pub fn of(dir: &Path) -> io::Result<DirKey> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::metadata(dir)?;
            Ok(DirKey {
                dev: meta.dev(),
                ino: meta.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            std::fs::metadata(dir)?;
            Ok(DirKey(dir.to_path_buf()))
        }
    }
}

/// RAII membership of a wallet data directory in `OPEN_DIRS`. Holds the
/// directory's identity as the key and its canonical path for error details
/// and `WalletSession::data_dir`.
#[derive(Debug)]
pub struct DirLease {
    key: DirKey,
    path: PathBuf,
}

impl DirLease {
    /// Fails with `WalletBusy` if another lease holds the same directory,
    /// whatever path it was reached through. `dir` must exist (it has no
    /// identity otherwise) and should be canonical: it is what the error
    /// detail and `path()` report.
    pub fn acquire(dir: &Path) -> Result<DirLease, EpicError> {
        let key = DirKey::of(dir)?;
        if open_dirs().insert(key.clone()) {
            Ok(DirLease {
                key,
                path: dir.to_path_buf(),
            })
        } else {
            Err(EpicError::new(
                EpicErrorCode::WalletBusy,
                "the wallet directory is in use by an open or still closing wallet",
            )
            .with_details(serde_json::json!({ "wallet_dir": dir.to_string_lossy() })))
        }
    }

    pub fn key(&self) -> &DirKey {
        &self.key
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for DirLease {
    fn drop(&mut self) {
        open_dirs().remove(&self.key);
    }
}

/// `<wallet_dir>/wallet_data` as given (not canonical).
pub fn data_dir_path(wallet_dir: &str) -> PathBuf {
    Path::new(wallet_dir).join(EPIC_WALLET_DIR)
}

/// Refuses a `<wallet_dir>/wallet_data` that is itself a symbolic link.
/// Create, open and delete act on the directory the link points at, so a
/// link planted in one wallet directory would let a delete remove another
/// wallet's data (the name check alone passes when the target is also
/// called `wallet_data`). A missing path is fine: it is not a link.
pub fn refuse_symlinked_data_dir(wallet_dir: &str) -> Result<(), EpicError> {
    match std::fs::symlink_metadata(data_dir_path(wallet_dir)) {
        Ok(m) if m.file_type().is_symlink() => Err(EpicError::invalid_argument(format!(
            "{EPIC_WALLET_DIR} must be a directory, not a symbolic link"
        ))),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// For create: makes `<wallet_dir>/wallet_data` if needed and returns its
/// canonical path plus whether it existed before.
pub fn canonical_data_dir_create(wallet_dir: &str) -> Result<(PathBuf, bool), EpicError> {
    let dir = data_dir_path(wallet_dir);
    let existed = dir.exists();
    std::fs::create_dir_all(&dir)?;
    restrict_dir(&dir);
    Ok((plain_path(std::fs::canonicalize(&dir)?), existed))
}

/// On Windows `canonicalize` answers with a verbatim path (`\\?\C:\...`), in
/// which `/` is not a separator. The wallet library's store appends
/// `/<name>` to the directory it is given, so it gets the same path
/// without that prefix. Elsewhere the path is returned as it is.
pub(crate) fn plain_path(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(strip_verbatim) {
        Some(plain) => PathBuf::from(plain),
        None => path,
    }
}

/// `\\?\C:\dir` as `C:\dir` and `\\?\UNC\host\share` as `\\host\share`.
/// None for any other text, a device path among them.
fn strip_verbatim(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\")?;
    if let Some(unc) = rest.strip_prefix(r"UNC\") {
        return Some(format!(r"\\{unc}"));
    }
    let bytes = rest.as_bytes();
    let drive =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    drive.then(|| rest.to_owned())
}

/// Makes `dir` accessible only to its owner on Unix, so the seed, database
/// and transaction metadata inside it are not readable by other accounts
/// whatever the umask. Elsewhere the platform's defaults apply. A failure,
/// for example on a filesystem without Unix modes, is logged and ignored.
fn restrict_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let result = std::fs::metadata(dir).and_then(|m| {
            if m.permissions().mode() & 0o077 != 0 {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            } else {
                Ok(())
            }
        });
        if let Err(e) = result {
            log::warn!("could not restrict the wallet data directory: {e}");
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// For open and delete: the canonical data directory, or `None` if it does
/// not exist.
pub fn canonical_data_dir_existing(wallet_dir: &str) -> Result<Option<PathBuf>, EpicError> {
    match std::fs::canonicalize(data_dir_path(wallet_dir)) {
        Ok(p) => {
            // Wallets created before the directory was restricted.
            restrict_dir(&p);
            Ok(Some(plain_path(p)))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn symlinked_data_dir_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        std::fs::create_dir_all(real.join(EPIC_WALLET_DIR)).unwrap();
        assert!(refuse_symlinked_data_dir(real.to_str().unwrap()).is_ok());
        let missing = root.path().join("missing");
        assert!(refuse_symlinked_data_dir(missing.to_str().unwrap()).is_ok());
        let decoy = root.path().join("decoy");
        std::fs::create_dir(&decoy).unwrap();
        std::os::unix::fs::symlink(real.join(EPIC_WALLET_DIR), decoy.join(EPIC_WALLET_DIR))
            .unwrap();
        let e = refuse_symlinked_data_dir(decoy.to_str().unwrap()).unwrap_err();
        assert_eq!(e.code, EpicErrorCode::InvalidArgument);
        // A link higher up the path is not the data directory itself.
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(refuse_symlinked_data_dir(link.to_str().unwrap()).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn data_dir_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let root = tempfile::tempdir().unwrap();

        let wallet_dir = root.path().join("new");
        let (dir, existed) = canonical_data_dir_create(wallet_dir.to_str().unwrap()).unwrap();
        assert!(!existed);
        assert_eq!(mode(&dir), 0o700);

        // A directory left with open permissions by an older version.
        let wallet_dir = root.path().join("old");
        let old = data_dir_path(wallet_dir.to_str().unwrap());
        std::fs::create_dir_all(&old).unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
        let dir = canonical_data_dir_existing(wallet_dir.to_str().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(mode(&dir), 0o700);
    }

    #[test]
    fn lease_is_exclusive_and_released() {
        let root = tempfile::tempdir().unwrap();
        let root_canon = std::fs::canonicalize(root.path()).unwrap();
        let p = root_canon.join("wallet_data");
        std::fs::create_dir(&p).unwrap();

        // Other spellings of the same directory: `dir/./` and, where the
        // platform allows it without privileges, a symlink to the parent.
        // Callers canonicalize first; on unix the key does not need that.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut aliases = vec![p.join(".").join("")];
        #[cfg(unix)]
        {
            let link = root_canon.join("link");
            std::os::unix::fs::symlink(&root_canon, &link).unwrap();
            aliases.push(link.join("wallet_data"));
        }
        let key = DirKey::of(&p).unwrap();
        for alias in &aliases {
            let canon = std::fs::canonicalize(alias).unwrap();
            assert_eq!(DirKey::of(&canon).unwrap(), key, "{}", alias.display());
            #[cfg(unix)]
            assert_eq!(DirKey::of(alias).unwrap(), key, "{}", alias.display());
        }

        let a = DirLease::acquire(&p).unwrap();
        assert_eq!(*a.key(), key);
        assert_eq!(a.path(), p);
        let e = DirLease::acquire(&p).unwrap_err();
        assert_eq!(e.code, EpicErrorCode::WalletBusy);
        assert_eq!(
            e.details.unwrap()["wallet_dir"],
            p.to_string_lossy().as_ref()
        );
        for alias in &aliases {
            let canon = std::fs::canonicalize(alias).unwrap();
            let e = DirLease::acquire(&canon).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::WalletBusy);
            #[cfg(unix)]
            {
                let e = DirLease::acquire(alias).unwrap_err();
                assert_eq!(e.code, EpicErrorCode::WalletBusy);
            }
        }
        drop(a);
        let _b = DirLease::acquire(&p).unwrap();
    }

    #[test]
    fn verbatim_prefix_is_removed_from_drive_and_share_paths() {
        assert_eq!(
            strip_verbatim(r"\\?\C:\Users\a\wallet_data").as_deref(),
            Some(r"C:\Users\a\wallet_data")
        );
        assert_eq!(
            strip_verbatim(r"\\?\UNC\host\share\w").as_deref(),
            Some(r"\\host\share\w")
        );
        for other in [
            r"C:\Users\a",
            "/home/a/wallet_data",
            r"\\?\Volume{b75e2c83}\w",
            r"\\?\C:",
            r"\\.\pipe\x",
        ] {
            assert_eq!(strip_verbatim(other), None, "{other}");
        }
        let unix = PathBuf::from("/home/a/wallet_data");
        assert_eq!(plain_path(unix.clone()), unix);
    }

    #[test]
    fn lease_needs_an_existing_directory() {
        let root = tempfile::tempdir().unwrap();
        let e = DirLease::acquire(&root.path().join("missing")).unwrap_err();
        assert_eq!(e.code, EpicErrorCode::Io);
    }

    #[cfg(unix)]
    #[test]
    fn lease_follows_the_directory_not_the_path() {
        let root = tempfile::tempdir().unwrap();
        let root_canon = std::fs::canonicalize(root.path()).unwrap();
        let p = root_canon.join("wallet_data");
        std::fs::create_dir(&p).unwrap();

        // Renamed while held: the new path is still busy.
        let a = DirLease::acquire(&p).unwrap();
        let moved = root_canon.join("moved");
        std::fs::rename(&p, &moved).unwrap();
        let e = DirLease::acquire(&moved).unwrap_err();
        assert_eq!(e.code, EpicErrorCode::WalletBusy);
        let first = a.key().clone();
        drop(a);
        std::fs::rename(&moved, &p).unwrap();

        // Removed and made again at the same path: a different directory.
        // The open handle keeps the old inode allocated so the filesystem
        // cannot hand the same number to the new directory.
        let a = DirLease::acquire(&p).unwrap();
        let pin = std::fs::File::open(&p).unwrap();
        std::fs::remove_dir(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        let b = DirLease::acquire(&p).unwrap();
        assert_ne!(*b.key(), first);
        assert_eq!(a.path(), b.path());
        drop(a);
        drop(pin);
        // Dropping the old lease leaves the new directory's lease in place.
        let e = DirLease::acquire(&p).unwrap_err();
        assert_eq!(e.code, EpicErrorCode::WalletBusy);
        drop(b);
        let _c = DirLease::acquire(&p).unwrap();
    }

    #[test]
    fn scan_state_flags() {
        let s = ScanState::default();
        assert!(!s.is_scanning());
        assert_eq!(s.begin_scan(), ScanStart::Started);
        assert!(s.is_scanning());
        assert_eq!(s.begin_scan(), ScanStart::Busy);
        s.end_scan();
        assert!(!s.is_scanning());
        assert_eq!(s.begin_scan(), ScanStart::Started);
        s.end_scan();
        s.mark_closed();
        assert_eq!(s.begin_scan(), ScanStart::Closed);
        assert!(!s.is_scanning());
    }

    #[test]
    fn unknown_handles() {
        assert_eq!(
            get_session(0).unwrap_err().code,
            EpicErrorCode::InvalidHandle
        );
        assert_eq!(
            get_session(u64::MAX).unwrap_err().code,
            EpicErrorCode::InvalidHandle
        );
        assert!(remove_session(0).is_none());
    }
}
