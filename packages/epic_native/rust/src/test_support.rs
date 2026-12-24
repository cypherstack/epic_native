//! In-process chain and wallets for tests. Only
//! built with the `test-utils` feature; release artifacts must not export
//! any `epic_test_*` symbol.
//!
//! Each `chain_dir` gets one `WalletProxy` over a real
//! `epic_wallet_util::epic_chain::Chain` at `ChainTypes::AutomatedTesting`
//! (coinbase maturity 3, a foundation block every 5), running on its own
//! thread. Test wallets use `LocalWalletClient` through the same
//! `FfiNodeClient` enum, session registry and entry points as real wallets.
//!
//! A chain is open while a wallet on it is. When the last one closes, the
//! proxy thread ends and the chain's store and files are closed; the next
//! wallet on that `chain_dir` opens the chain again from what is on disk.
//! A chain keeps some fourteen files open, and a test process makes a
//! chain per test, so chains that stayed open ran a whole suite past the
//! 256 descriptors macOS allows a process by default.
//!
//! At most `CHAIN_WORK_PERMITS` chains work at once: see `chain_work`.
//!
//! Network: epic_core keeps one chain type per process and the chain
//! validates blocks under it, so a test wallet is always an
//! AutomatedTesting wallet and, like any wallet, holds the process on its
//! network while it is open. The foundation blocks come from the tables
//! epic_core carries with its `embedded-foundation` feature, which the
//! `test-utils` feature of this crate turns on.
//!
//! Harness limits: `LocalWalletClient` matches replies to requests only by
//! order, so do not run two node-touching calls on the same test wallet at
//! once; `WalletProxy` panics on an unknown client id, so every client is
//! registered before its wallet makes a node call; and `mine_lock` only
//! serializes `epic_test_mine_blocks`, while a `post_tx` handled on the proxy
//! thread also mines a block, so do not mine and broadcast on one chain at
//! the same moment.
//!
//! Breaking one of these rules used to hang the caller, because the proxy
//! drops a request it cannot answer. Every wait on the proxy thread is now
//! bounded by `PROXY_WAIT` and ends in an Internal error that names these
//! rules.

use std::cell::Cell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::ops::Deref;
use std::os::raw::c_char;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use epic_wallet_api::{Foreign, ForeignRpc};
use epic_wallet_impls::test_framework::{self, LocalWalletClient, WalletProxy};
use epic_wallet_libwallet::{
    Error as LibwalletError, NodeClient, NodeStatus, NodeVersionInfo, PoolEntry, VersionedSlate,
};
use epic_wallet_util::epic_chain::Chain;
use epic_wallet_util::epic_core::core::{Transaction, TxKernel};
use epic_wallet_util::epic_core::global::{self, ChainTypes};
use epic_wallet_util::epic_keychain::ExtKeychain;
use epic_wallet_util::epic_util::secp::key::SecretKey;
use epic_wallet_util::epic_util::secp::pedersen;
use serde::Serialize;

use crate::config::{chain_type_from_u8, FfiNodeClient, NetworkLease, NodeSettings};
use crate::error::{
    panic_message, read_opt_secret, read_secret, read_str, to_json, EpicError, EpicFfiResult,
};
use crate::handle::{
    canonical_data_dir_create, get_session, lookup_session, register_session, DirLease,
    WalletInstance, WalletLc, WalletSession,
};
use crate::lifecycle::{
    check_data_dir_name, open_backend, validate_mnemonic_words, OpenMode, SEED_FILE,
};

type Proxy = WalletProxy<'static, WalletLc, FfiNodeClient, ExtKeychain>;

/// Longest a caller waits for the proxy thread, for a reply to a node call
/// or for a wallet to be registered. Generous, because a proxy request can
/// mine a block, but finite, so a broken test fails instead of hanging.
const PROXY_WAIT: Duration = Duration::from_secs(120);

/// Longest the release of a chain waits for its proxy thread to end. A
/// thread that has not ended by then is left with its chain, as every
/// chain was before chains were released.
const RELEASE_WAIT: Duration = Duration::from_secs(10);

/// Longest one wake-up request waits while a chain is released.
const RELEASE_WAKE_WAIT: Duration = Duration::from_secs(2);

/// How many chains work at once in this process: see `chain_work`.
const CHAIN_WORK_PERMITS: usize = 4;

/// The harness rules (see the module comment) whose violation leaves a
/// request unanswered, named in the timeout errors.
const HARNESS_RULES: &str = "it probably broke a test harness rule: register every test \
    wallet before its first node call, run one node call at a time per test wallet, and do not \
    mine while a broadcast is in flight on the same chain (a transaction the chain rejects, such \
    as one that is already mined, has the same effect)";

/// Last error or panic of `WalletProxy::run`, shared with the clients so a
/// timeout can say what went wrong on the proxy thread.
type LastProxyFailure = Arc<Mutex<Option<String>>>;

fn proxy_timeout(what: &str, wait: Duration, last_failure: &LastProxyFailure) -> String {
    let last = last_failure
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let last = last.map_or_else(String::new, |e| format!(". Last proxy failure: {e}"));
    format!(
        "test proxy thread {what} within {} s; {HARNESS_RULES}{last}",
        wait.as_secs()
    )
}

/// `AddWallet` registration states. The proxy thread moves PENDING to
/// REGISTERED before it registers the wallet; a caller that times out moves
/// PENDING to ABANDONED, and the proxy then drops the command instead.
const PENDING: u8 = 0;
const REGISTERED: u8 = 1;
const ABANDONED: u8 = 2;

/// Client id of the wake-up requests that make `WalletProxy::run` look at
/// its stop flag. Not a wallet.
const WAKE_ID: &str = "\u{1}wake";

enum ProxyCommand {
    AddWallet {
        client: LocalWalletClient,
        wallet: WalletInstance,
        mask: Option<SecretKey>,
        state: Arc<AtomicU8>,
        ack: mpsc::Sender<()>,
    },
}

struct ChainWorkPermits {
    free: Mutex<usize>,
    freed: Condvar,
}

static CHAIN_WORK: ChainWorkPermits = ChainWorkPermits {
    free: Mutex::new(CHAIN_WORK_PERMITS),
    freed: Condvar::new(),
};

thread_local! {
    /// Set while this thread holds a permit, and for good on a proxy
    /// thread, whose work is counted by the caller it answers.
    static HOLDS_CHAIN_WORK: Cell<bool> = const { Cell::new(false) };
}

/// A permit for work on a chain, given back when dropped.
struct ChainWork {
    counted: bool,
    /// Given back on the thread that took it.
    _not_send: PhantomData<*const ()>,
}

/// Waits for a permit to work on a chain: to open one, mine on one or ask
/// one something. The node store of Epic keeps its locks in System V
/// semaphores on macOS, each taken with an undo entry, and macOS gives a
/// process ten of those entries (`kern.sysv.semume`). A chain at work
/// holds up to two, and the eleventh fails with EINVAL in whatever store
/// call needed it, so a dozen tests mining at once lost blocks there. The
/// limit holds on every platform, so that all of them run the same path.
/// A thread that already holds a permit is not counted twice.
fn chain_work() -> ChainWork {
    let counted = !HOLDS_CHAIN_WORK.get();
    if counted {
        let mut free = CHAIN_WORK
            .free
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while *free == 0 {
            free = CHAIN_WORK
                .freed
                .wait(free)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *free -= 1;
        HOLDS_CHAIN_WORK.set(true);
    }
    ChainWork {
        counted,
        _not_send: PhantomData,
    }
}

impl Drop for ChainWork {
    fn drop(&mut self) {
        if self.counted {
            *CHAIN_WORK
                .free
                .lock()
                .unwrap_or_else(PoisonError::into_inner) += 1;
            CHAIN_WORK.freed.notify_one();
            HOLDS_CHAIN_WORK.set(false);
        }
    }
}

/// Node client of a test wallet: `LocalWalletClient` with every reply wait
/// bounded by `PROXY_WAIT`. `LocalWalletClient` blocks in `recv()` with no
/// timeout, and the proxy never answers a request it failed on, so each
/// call that waits for the proxy runs on a short-lived helper thread. On a
/// timeout the helper is left blocked (it is a test, and the chain is
/// already broken) and the caller gets an Internal error.
#[derive(Clone)]
pub struct TestNodeClient {
    inner: LocalWalletClient,
    last_failure: LastProxyFailure,
    refuse_next_post: Arc<AtomicBool>,
    refuse_next_range: Arc<AtomicBool>,
}

impl TestNodeClient {
    fn bounded<T, F>(&self, method: &str, f: F) -> Result<T, LibwalletError>
    where
        T: Send + 'static,
        F: FnOnce(LocalWalletClient) -> Result<T, LibwalletError> + Send + 'static,
    {
        self.bounded_for(method, PROXY_WAIT, f)
    }

    /// `bounded` with a wait of the caller's choosing. The caller holds a
    /// permit for the chain's work while the proxy thread does it.
    fn bounded_for<T, F>(&self, method: &str, wait: Duration, f: F) -> Result<T, LibwalletError>
    where
        T: Send + 'static,
        F: FnOnce(LocalWalletClient) -> Result<T, LibwalletError> + Send + 'static,
    {
        let _work = chain_work();
        let inner = self.inner.clone();
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("epic-test-request".to_owned())
            .spawn(move || {
                let _ = tx.send(catch_unwind(AssertUnwindSafe(|| f(inner))));
            })
            .map_err(|e| LibwalletError::GenericError(format!("test client thread: {e}")))?;
        match rx.recv_timeout(wait) {
            Ok(Ok(res)) => res,
            // Panics in the client (it unwraps replies) reach the caller as
            // before, and ffi_guard turns them into InternalPanic.
            Ok(Err(payload)) => resume_unwind(payload),
            // GenericError maps to EpicErrorCode::Internal.
            Err(_) => Err(LibwalletError::GenericError(proxy_timeout(
                &format!("did not answer {method}"),
                wait,
                &self.last_failure,
            ))),
        }
    }
}

impl NodeClient for TestNodeClient {
    fn node_url(&self) -> &str {
        self.inner.node_url()
    }

    fn set_node_url(&mut self, node_url: &str) {
        self.inner.set_node_url(node_url)
    }

    fn node_api_secret(&self) -> Option<String> {
        self.inner.node_api_secret()
    }

    fn set_node_api_secret(&mut self, node_api_secret: Option<String>) {
        self.inner.set_node_api_secret(node_api_secret)
    }

    fn get_version_info(&mut self) -> Option<NodeVersionInfo> {
        self.inner.get_version_info()
    }

    // Answered by the client itself, without the proxy.
    fn get_onion_addresses(&self) -> Result<Vec<String>, LibwalletError> {
        self.inner.get_onion_addresses()
    }

    fn get_node_status(&self) -> Result<NodeStatus, LibwalletError> {
        self.bounded("get_node_status", |c| c.get_node_status())
    }

    fn post_tx(&self, tx: &Transaction, fluff: bool) -> Result<(), LibwalletError> {
        if self.refuse_next_post.swap(false, Ordering::SeqCst) {
            return Err(LibwalletError::ClientCallback(
                "the test node refused the transaction".to_owned(),
            ));
        }
        let tx = tx.clone();
        self.bounded("post_tx", move |c| c.post_tx(&tx, fluff))
    }

    fn post_tx_tor(&self, _tx: &Transaction, _tor_url: &str) -> Result<(), LibwalletError> {
        Err(LibwalletError::ClientCallback(
            "the test node is not reached over Tor".to_owned(),
        ))
    }

    fn get_mempool(&self) -> Result<Vec<PoolEntry>, LibwalletError> {
        self.bounded("get_mempool", |c| c.get_mempool())
    }

    fn get_chain_tip(&self) -> Result<(u64, String), LibwalletError> {
        self.bounded("get_chain_tip", |c| c.get_chain_tip())
    }

    fn get_kernel(
        &mut self,
        excess: &pedersen::Commitment,
        min_height: Option<u64>,
        max_height: Option<u64>,
    ) -> Result<Option<(TxKernel, u64, u64)>, LibwalletError> {
        let excess = *excess;
        self.bounded("get_kernel", move |mut c| {
            c.get_kernel(&excess, min_height, max_height)
        })
    }

    fn get_outputs_from_node(
        &self,
        wallet_outputs: Vec<pedersen::Commitment>,
    ) -> Result<HashMap<pedersen::Commitment, (String, u64, u64)>, LibwalletError> {
        self.bounded("get_outputs_from_node", move |c| {
            c.get_outputs_from_node(wallet_outputs)
        })
    }

    #[allow(clippy::type_complexity)]
    fn get_outputs_by_pmmr_index(
        &self,
        start_height: u64,
        end_height: Option<u64>,
        max_outputs: u64,
    ) -> Result<
        (
            u64,
            u64,
            Vec<(pedersen::Commitment, pedersen::RangeProof, bool, u64, u64)>,
        ),
        LibwalletError,
    > {
        self.bounded("get_outputs_by_pmmr_index", move |c| {
            c.get_outputs_by_pmmr_index(start_height, end_height, max_outputs)
        })
    }

    fn height_range_to_pmmr_indices(
        &self,
        start_height: u64,
        end_height: Option<u64>,
    ) -> Result<(u64, u64), LibwalletError> {
        if self.refuse_next_range.swap(false, Ordering::SeqCst) {
            return Err(LibwalletError::ClientCallback(
                "the test node refused the height range".to_owned(),
            ));
        }
        self.bounded("height_range_to_pmmr_indices", move |c| {
            c.height_range_to_pmmr_indices(start_height, end_height)
        })
    }
}

/// One in-process chain and the proxy thread serving it.
pub struct TestChain {
    pub chain_dir: PathBuf,
    pub chain: Arc<Chain>,
    make_client: Box<dyn Fn(&str) -> LocalWalletClient + Send + Sync>,
    /// Taken when the chain is released, which ends a proxy thread that is
    /// still waiting for its first wallet.
    commands: Mutex<Option<mpsc::Sender<ProxyCommand>>>,
    /// The proxy thread and the sign that it has ended. Taken when the
    /// chain is released.
    thread: Mutex<Option<(thread::JoinHandle<()>, mpsc::Receiver<()>)>>,
    /// Set by the proxy thread once it has a wallet and so serves requests.
    serving: Arc<AtomicBool>,
    /// Set when the chain is released; the proxy thread then ends instead
    /// of serving again.
    released: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    /// Sends the proxy a request of its own: see `add_wallet`.
    waker: LocalWalletClient,
    last_failure: LastProxyFailure,
    /// Makes the next broadcast on this chain fail without reaching it.
    refuse_next_post: Arc<AtomicBool>,
    /// Makes the next height range request on this chain fail.
    refuse_next_range: Arc<AtomicBool>,
    /// Serializes block production so two callers never build on the same tip.
    mine_lock: Mutex<()>,
}

impl TestChain {
    fn client(&self, client_id: &str) -> TestNodeClient {
        TestNodeClient {
            inner: (self.make_client)(client_id),
            last_failure: self.last_failure.clone(),
            refuse_next_post: self.refuse_next_post.clone(),
            refuse_next_range: self.refuse_next_range.clone(),
        }
    }

    /// `WalletProxy::run` owns the proxy while it loops, so new wallets are
    /// handed to the proxy thread, which stops the loop, registers them and
    /// starts it again. `run` waits for a request without a time limit and
    /// looks at its stop flag only after answering one, so the flag is
    /// followed by a request of our own, and both are sent again until the
    /// thread confirms, because `run` sets the flag back to true on entry.
    /// After `PROXY_WAIT` the command is abandoned, so the proxy never
    /// registers (and keeps open) a wallet whose caller has already given
    /// up on it.
    fn add_wallet(
        &self,
        client: &TestNodeClient,
        wallet: WalletInstance,
        mask: Option<SecretKey>,
    ) -> Result<(), EpicError> {
        let (ack, ack_rx) = mpsc::channel();
        let state = Arc::new(AtomicU8::new(PENDING));
        let command = ProxyCommand::AddWallet {
            client: client.inner.clone(),
            wallet,
            mask,
            state: state.clone(),
            ack,
        };
        let sent = self
            .commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|commands| commands.send(command).is_ok());
        if !sent {
            return Err(EpicError::internal("test proxy thread has stopped"));
        }
        let deadline = Instant::now() + PROXY_WAIT;
        let waker = self.waker();
        let stopped = loop {
            self.running.store(false, Ordering::SeqCst);
            // Unanswered when the proxy is broken; the wait below then
            // ends the registration.
            let _ = waker.get_chain_tip();
            match ack_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(()) => return Ok(()),
                Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => continue,
                Err(RecvTimeoutError::Timeout) => break false,
                Err(RecvTimeoutError::Disconnected) => break true,
            }
        };
        match state.compare_exchange(PENDING, ABANDONED, Ordering::AcqRel, Ordering::Acquire) {
            // Registered between the last wait and now. The proxy finishes
            // registering before it serves another request, so the wallet
            // can be used.
            Err(REGISTERED) => Ok(()),
            _ if stopped => Err(EpicError::internal("test proxy thread has stopped")),
            _ => Err(EpicError::internal(proxy_timeout(
                "did not register the wallet",
                PROXY_WAIT,
                &self.last_failure,
            ))),
        }
    }

    /// The client whose requests make `WalletProxy::run` look at its stop
    /// flag.
    fn waker(&self) -> TestNodeClient {
        TestNodeClient {
            inner: self.waker.clone(),
            last_failure: self.last_failure.clone(),
            refuse_next_post: Arc::new(AtomicBool::new(false)),
            refuse_next_range: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Ends the proxy thread and waits until it has, so that the proxy has
    /// let go of the chain when this returns. A thread without a wallet
    /// waits for a command and ends when the commands do. One that serves
    /// is stopped as `add_wallet` stops it, with the stop flag and a
    /// request of our own, sent again until the thread has ended.
    fn stop_proxy(&self) {
        let Some((thread, ended)) = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        self.released.store(true, Ordering::SeqCst);
        drop(
            self.commands
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
        let deadline = Instant::now() + RELEASE_WAIT;
        let waker = self.waker();
        loop {
            if self.serving.load(Ordering::SeqCst) {
                self.running.store(false, Ordering::SeqCst);
                // Unanswered when the proxy is broken; the deadline then
                // ends the wait.
                let _ =
                    waker.bounded_for("get_chain_tip", RELEASE_WAKE_WAIT, |c| c.get_chain_tip());
            }
            match ended.recv_timeout(Duration::from_millis(100)) {
                Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                Err(RecvTimeoutError::Timeout) => {
                    log::warn!(
                        "test chain {}: its proxy thread did not end, so the chain stays open",
                        self.chain_dir.display()
                    );
                    return;
                }
            }
        }
        if thread.join().is_err() {
            log::warn!(
                "test chain {}: its proxy thread panicked",
                self.chain_dir.display()
            );
        }
    }
}

/// A chain in the registry and how many wallets, open or being opened,
/// hold it.
struct RegisteredChain {
    chain: Arc<TestChain>,
    users: usize,
}

/// A wallet's hold on its chain. Dropping the last one of a chain releases
/// the chain: it leaves the registry, its proxy thread ends, and its store
/// and files close. All of that happens under the registry's lock, so a
/// wallet that asks for the same directory meanwhile waits and then opens
/// the chain again; two stores are never open on one directory.
pub struct ChainUse(Option<Arc<TestChain>>);

impl Deref for ChainUse {
    type Target = TestChain;

    fn deref(&self) -> &TestChain {
        self.0.as_deref().expect("held until the use is dropped")
    }
}

impl Drop for ChainUse {
    fn drop(&mut self) {
        let Some(chain) = self.0.take() else {
            return;
        };
        let mut chains = TEST_CHAINS.lock().unwrap_or_else(PoisonError::into_inner);
        let last = match chains.get_mut(&chain.chain_dir) {
            Some(entry) if Arc::ptr_eq(&entry.chain, &chain) => {
                entry.users -= 1;
                entry.users == 0
            }
            _ => false,
        };
        if last {
            let entry = chains.remove(&chain.chain_dir);
            chain.stop_proxy();
            // The registry's reference and ours are the last two; the
            // chain closes here, before the lock is given up.
            drop(entry);
            drop(chain);
        }
    }
}

/// Closes the backend of a wallet the proxy did not register. A queued
/// command may still hold a clone of the instance, so dropping our `Arc`
/// would not close it; this runs while the caller still holds the lease.
fn close_unregistered(wallet: &WalletInstance) {
    let mut w = wallet.lock();
    match w.lc_provider() {
        Ok(lc) => {
            if let Err(e) = lc.close_wallet(None) {
                log::warn!("test wallet: close_wallet failed: {e}");
            }
        }
        Err(e) => log::warn!("test wallet: no lifecycle provider: {e}"),
    }
}

static TEST_CHAINS: LazyLock<Mutex<HashMap<PathBuf, RegisteredChain>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn proxy_thread(
    mut proxy: Proxy,
    commands: mpsc::Receiver<ProxyCommand>,
    waker: LocalWalletClient,
    last_failure: LastProxyFailure,
    serving: Arc<AtomicBool>,
    released: Arc<AtomicBool>,
) {
    // What this thread does for a request is counted by the caller that
    // waits for the answer.
    HOLDS_CHAIN_WORK.set(true);
    // `run` answers a request through the entry of the wallet that sent
    // it, and an entry needs a wallet. So the waker is entered with the
    // first wallet, and `run` is not started before there is one.
    let mut waker = Some(waker);
    loop {
        if released.load(Ordering::SeqCst) {
            return;
        }
        loop {
            let command = if waker.is_some() {
                match commands.recv() {
                    Ok(c) => c,
                    Err(_) => return,
                }
            } else {
                match commands.try_recv() {
                    Ok(c) => c,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            };
            let ProxyCommand::AddWallet {
                client,
                wallet,
                mask,
                state,
                ack,
            } = command;
            let claimed = state
                .compare_exchange(PENDING, REGISTERED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok();
            // An abandoned command is dropped here with its clone of the
            // wallet; the caller has closed the backend.
            if claimed {
                if let Some(waker) = waker.take() {
                    proxy.add_wallet(WAKE_ID, waker.get_send_instance(), wallet.clone(), None);
                    serving.store(true, Ordering::SeqCst);
                }
                let id = client.id.clone();
                proxy.add_wallet(&id, client.get_send_instance(), wallet, mask);
                let _ = ack.send(());
            }
        }
        // A failed or panicked `run` leaves its current request unanswered;
        // the waiting client times out and reports this message.
        let failure = match catch_unwind(AssertUnwindSafe(|| proxy.run())) {
            Ok(Ok(())) => None,
            Ok(Err(e)) => {
                log::warn!("test proxy: {e}");
                Some(e.to_string())
            }
            Err(p) => {
                let message = panic_message(p.as_ref());
                log::error!("test proxy panicked: {message}");
                Some(format!("panic: {message}"))
            }
        };
        if failure.is_some() {
            *last_failure.lock().unwrap_or_else(PoisonError::into_inner) = failure;
        }
    }
}

/// Returns a hold on the chain for `chain_dir`, opening the chain and
/// starting its proxy thread when no wallet holds it. The caller holds the
/// network lease for AutomatedTesting.
fn chain_for(chain_dir: &str) -> Result<ChainUse, EpicError> {
    std::fs::create_dir_all(chain_dir)?;
    let key = crate::handle::plain_path(std::fs::canonicalize(chain_dir)?);
    let mut chains = TEST_CHAINS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = chains.get_mut(&key) {
        entry.users += 1;
        return Ok(ChainUse(Some(entry.chain.clone())));
    }
    let dir = key
        .to_str()
        .ok_or_else(|| EpicError::invalid_argument("chain_dir is not a valid UTF-8 path"))?;
    let _work = chain_work();
    // No file is kept there: epic_core then mines foundation blocks from
    // the tables it embeds.
    global::set_foundation_path(format!("{dir}/foundation_floonet.json"));
    // Mines genesis, or finds the chain that is there.
    let proxy: Proxy = WalletProxy::new(dir);
    let chain = proxy.chain.clone();
    let proxy_tx = proxy.tx.clone();
    let running = proxy.running.clone();
    let last_failure = LastProxyFailure::default();
    let thread_failure = last_failure.clone();
    let (commands, commands_rx) = mpsc::channel();
    let waker = LocalWalletClient::new(WAKE_ID, proxy_tx.clone());
    let thread_waker = waker.clone();
    let serving = Arc::new(AtomicBool::new(false));
    let released = Arc::new(AtomicBool::new(false));
    let (thread_serving, thread_released) = (serving.clone(), released.clone());
    let (ended, ended_rx) = mpsc::channel();
    let thread = thread::Builder::new()
        .name("epic-test-proxy".to_owned())
        .spawn(move || {
            proxy_thread(
                proxy,
                commands_rx,
                thread_waker,
                thread_failure,
                thread_serving,
                thread_released,
            );
            // The proxy, and with it its hold on the chain, is gone.
            drop(ended);
        })?;
    let test_chain = Arc::new(TestChain {
        chain_dir: key.clone(),
        chain,
        make_client: Box::new(move |id| LocalWalletClient::new(id, proxy_tx.clone())),
        commands: Mutex::new(Some(commands)),
        thread: Mutex::new(Some((thread, ended_rx))),
        serving,
        released,
        running,
        waker,
        last_failure,
        refuse_next_post: Arc::new(AtomicBool::new(false)),
        refuse_next_range: Arc::new(AtomicBool::new(false)),
        mine_lock: Mutex::new(()),
    });
    chains.insert(
        key,
        RegisteredChain {
            chain: test_chain.clone(),
            users: 1,
        },
    );
    Ok(ChainUse(Some(test_chain)))
}

#[derive(Serialize)]
struct HandleOut {
    handle: u64,
}

#[derive(Serialize)]
struct HeightOut {
    height: u64,
}

/// Creates (or opens, if `wallet.seed` exists) a wallet in
/// `<wallet_dir>/wallet_data` connected to the in-process chain in
/// `chain_dir` as `client_id`. `network` must be 3 (automated testing), the
/// network of the chain. Returns `{"handle": u64}`.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_test_create_wallet(
    chain_dir: *const c_char,
    wallet_dir: *const c_char,
    client_id: *const c_char,
    network: u8,
    mnemonic: *const c_char,
    password: *const c_char,
) -> EpicFfiResult {
    ffi_guard! {
        let chain_type = chain_type_from_u8(network)?;
        if chain_type != ChainTypes::AutomatedTesting {
            return Err(EpicError::invalid_argument(
                "a test wallet is on the automated testing network (3)",
            ));
        }
        let chain_dir = read_str(&chain_dir, "chain_dir")?;
        let wallet_dir = read_str(&wallet_dir, "wallet_dir")?;
        let client_id = read_str(&client_id, "client_id")?;
        if client_id.is_empty() || client_id == "node" || client_id == WAKE_ID {
            return Err(EpicError::invalid_argument(
                "client_id must be non-empty and not \"node\"",
            ));
        }
        let mnemonic = read_opt_secret(mnemonic, "mnemonic")?;
        let password = read_secret(password, "password")?;
        if let Some(m) = &mnemonic {
            validate_mnemonic_words(m)?;
        }

        let network = NetworkLease::claim(chain_type.clone())?;
        let test_chain = chain_for(chain_dir)?;

        let (data_dir, existed) = canonical_data_dir_create(wallet_dir)?;
        check_data_dir_name(&data_dir)?;
        let lease = DirLease::acquire(&data_dir)?;
        let mode = if data_dir.join(SEED_FILE).exists() {
            OpenMode::Open
        } else {
            OpenMode::Create { mnemonic }
        };
        let client = test_chain.client(client_id);
        let opened = open_backend(FfiNodeClient::Local(client.clone()), &data_dir, password, mode)
            .and_then(|(wallet, mask)| {
                if let Err(e) = test_chain.add_wallet(&client, wallet.clone(), mask.clone()) {
                    // Closed here, before `lease` is released on return.
                    close_unregistered(&wallet);
                    return Err(e);
                }
                Ok((wallet, mask))
            });
        let (wallet, mask) = match opened {
            Ok(v) => v,
            Err(e) => {
                if !existed {
                    let _ = std::fs::remove_dir_all(&data_dir);
                }
                return Err(e);
            }
        };

        let node = NodeSettings {
            url: format!("local:{client_id}"),
            api_secret: None,
            enabled: true,
        };
        let handle = register_session(|h| {
            let mut s = WalletSession::new(h, chain_type, wallet, mask, node, lease, network);
            s.test_chain = Some(test_chain);
            s
        });
        to_json(&HandleOut { handle })
    }
}

/// Mines `count` blocks whose coinbase goes to `handle`'s wallet. Returns
/// `{"height": u64}`, the chain height afterwards.
#[no_mangle]
pub extern "C" fn epic_test_mine_blocks(handle: u64, count: u64) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        let test_chain = session
            .test_chain
            .as_ref()
            .ok_or_else(|| EpicError::invalid_argument("handle is not a test wallet"))?;
        let count = usize::try_from(count)
            .map_err(|_| EpicError::invalid_argument("count is too large"))?;
        let mask = session.mask();
        let height = {
            let _work = chain_work();
            let _mining = test_chain
                .mine_lock
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            test_framework::award_blocks_to_wallet(
                &test_chain.chain,
                session.wallet.clone(),
                mask.as_ref(),
                count,
                false,
            )?;
            test_chain
                .chain
                .head()
                .map_err(|e| EpicError::internal(format!("chain head: {e}")))?
                .height
        };
        to_json(&HeightOut { height })
    }
}

/// Panics inside the guard so callers can check InternalPanic handling.
#[no_mangle]
pub extern "C" fn epic_test_panic() -> EpicFfiResult {
    ffi_guard! {
        panic!("epic_test_panic")
    }
}

/// Makes the next broadcast on `handle`'s test chain fail with a node
/// error, as an unreachable or unwilling node would. The transaction never
/// reaches the chain. Returns false when `handle` is not a test wallet.
/// Plain Rust, not exported.
pub fn refuse_next_post(handle: u64) -> bool {
    let Some(session) = lookup_session(handle) else {
        return false;
    };
    let Some(chain) = session.test_chain.as_ref() else {
        return false;
    };
    chain.refuse_next_post.store(true, Ordering::SeqCst);
    true
}

/// Makes the next height range request on `handle`'s test chain fail with a
/// node error, which fails the next scan. Returns false when `handle` is not
/// a test wallet. Plain Rust, not exported.
pub fn refuse_next_range(handle: u64) -> bool {
    let Some(session) = lookup_session(handle) else {
        return false;
    };
    let Some(chain) = session.test_chain.as_ref() else {
        return false;
    };
    chain.refuse_next_range.store(true, Ordering::SeqCst);
    true
}

/// Answers one call of the foreign API as a listening epic-wallet would
/// for `handle`'s wallet, through epic-wallet's own foreign API. `method` is
/// `check_version` or `receive_tx`, and `params` the JSON-RPC parameters.
/// For a test peer that stands in for the wallet at the other end of
/// `epic_tx_send`. Plain Rust, not exported.
pub fn foreign_api_call(
    handle: u64,
    method: &str,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let session = lookup_session(handle).ok_or("no such wallet")?;
    let api = Foreign::new(session.wallet.clone(), session.mask(), None);
    let json = |v: Result<serde_json::Value, serde_json::Error>| v.map_err(|e| e.to_string());
    match method {
        "check_version" => {
            let v = ForeignRpc::check_version(&api).map_err(|e| e.to_string())?;
            json(serde_json::to_value(v))
        }
        "receive_tx" => {
            let slate: VersionedSlate = json(Ok(params[0].clone()))
                .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))?;
            let v =
                ForeignRpc::receive_tx(&api, slate, None, None, None).map_err(|e| e.to_string())?;
            json(serde_json::to_value(v))
        }
        other => Err(format!("unexpected foreign API method {other}")),
    }
}

/// Whether the chain in `chain_dir` is open, which it is while a wallet on
/// it is. Plain Rust, not exported.
pub fn chain_is_open(chain_dir: &std::path::Path) -> bool {
    let Ok(dir) = std::fs::canonicalize(chain_dir) else {
        return false;
    };
    TEST_CHAINS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&crate::handle::plain_path(dir))
}

/// Clones a registered session's `Arc`, standing in for an in-flight call
/// that outlives `epic_wallet_close`. Plain Rust, not exported.
pub fn retain_session(handle: u64) -> Option<Arc<WalletSession>> {
    lookup_session(handle)
}
