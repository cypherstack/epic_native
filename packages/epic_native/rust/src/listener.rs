//! The Epicbox listener: the connection to an Epicbox relay over which a
//! wallet receives the slates sent to its Epicbox address, and over which
//! `epic_tx_send` reaches another wallet's address.
//!
//! epic-wallet keeps one relay connection (it calls it the broker) per
//! process, so there is one listener per process, for one wallet. It is
//! known by an id, never by a pointer: a caller that did not start it (a
//! new Dart isolate after a hot restart, or a second Flutter engine in the
//! same process) can still find, stop and replace it, and a stale id
//! reaches nothing.
//!
//! A listener has two threads. The worker starts the broker and then waits
//! for the broker's thread to end, so a finished worker means the broker
//! has exited. The watcher sleeps until the listener is cancelled and then
//! stops and wakes the broker until the worker ends. Stopping waits for the
//! worker before it reports success, which keeps a stopped broker from
//! clearing a newer broker's registration.
//!
//! The listener holds its wallet's session. A wallet that is closed while
//! its listener runs is cancelled here, and its backend closes once the
//! worker has ended.

use std::os::raw::c_char;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use epic_wallet_config::EPICBOXConfig;
use epic_wallet_controller::controller;
use epic_wallet_impls::adapters::{get_epicbox_brocker, Subscriber};
use serde::Serialize;

use crate::config::claim_chain_type;
use crate::error::{read_opt_nonempty, to_json, EpicError, EpicErrorCode, EpicFfiResult};
use crate::handle::{get_session, WalletSession};

/// How long one stop call waits for the broker thread to exit. The relay
/// request that wakes the broker comes first and has its own 60 s timeout.
const STOP_WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(50);

/// How often a cancelled listener's broker is woken again. Stopping the
/// broker sends the wake request before it clears the broker's running
/// flag, so the broker can already be in a new long poll by then.
const WAKE_INTERVAL: Duration = Duration::from_secs(2);

/// The relay epic-wallet uses when none is given.
const DEFAULT_DOMAIN: &str = "epicbox.epic.mw";
const DEFAULT_PORT: u16 = 443;

struct Listener {
    id: u64,
    /// Handle of the wallet it listens for.
    wallet: u64,
    cancelled: Arc<AtomicBool>,
    worker_done: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<Result<(), String>>>>,
    watcher: Mutex<Option<JoinHandle<()>>>,
    watcher_thread: Thread,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Listener {
    fn finished(&self) -> bool {
        let thread_finished = |handle: &Mutex<Option<JoinHandle<_>>>| {
            locked(handle).as_ref().is_none_or(|h| h.is_finished())
        };
        self.worker_done.load(Ordering::SeqCst)
            && locked(&self.worker)
                .as_ref()
                .is_none_or(|h| h.is_finished())
            && thread_finished(&self.watcher)
    }

    /// Joins the threads of a finished listener. Returns why its worker
    /// ended, if it did not end because it was cancelled.
    fn join(&self) -> Option<String> {
        if let Some(watcher) = locked(&self.watcher).take() {
            let _ = watcher.join();
        }
        match locked(&self.worker).take().map(JoinHandle::join) {
            Some(Ok(Ok(()))) | None => None,
            Some(Ok(Err(error))) => Some(error),
            Some(Err(_)) => Some("Epicbox listener panicked".to_owned()),
        }
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.watcher_thread.unpark();
    }

    fn status(&self) -> &'static str {
        if self.worker_done.load(Ordering::SeqCst) {
            "exited"
        } else if self.cancelled.load(Ordering::SeqCst) {
            "stopping"
        } else if get_epicbox_brocker().is_some_and(|(_, subscriber)| subscriber.is_running()) {
            "running"
        } else {
            "starting"
        }
    }
}

/// The one listener of this process.
static LISTENER: Mutex<Option<Arc<Listener>>> = Mutex::new(None);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn registered(id: u64) -> Option<Arc<Listener>> {
    locked(&LISTENER).as_ref().filter(|l| l.id == id).cloned()
}

/// Cancels the listener of the wallet with this handle, if it has one,
/// without waiting for it. Called when the wallet is closed.
pub(crate) fn cancel_for_wallet(handle: u64) {
    if let Some(listener) = locked(&LISTENER).as_ref().filter(|l| l.wallet == handle) {
        listener.cancel();
    }
}

/// Sets the flag and wakes the watcher when the worker ends, including by
/// panic.
struct WorkerDone(Arc<AtomicBool>, Thread);

impl Drop for WorkerDone {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
        self.1.unpark();
    }
}

/// Clears whatever broker is registered with epic-wallet.
fn stop_registered_broker() {
    if let Some((_, mut stale)) = get_epicbox_brocker() {
        stale.stop();
    }
}

fn run(
    session: Arc<WalletSession>,
    config: EPICBOXConfig,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    // The broker's own thread, which this call starts, reads the
    // process-wide chain type.
    claim_chain_type(session.chain_type);
    let relay = format!("{}:{}", config.epicbox_domain, config.epicbox_port);
    if cancelled.load(Ordering::SeqCst) {
        return Err("Epicbox listener start was cancelled".to_owned());
    }
    // Only this process's one listener registers a broker, and the previous
    // one has finished, so anything registered is left over: a broker whose
    // thread ended before it was registered, or died without clearing its
    // flag. epic-wallet refuses to start while any broker is registered.
    stop_registered_broker();
    let mask = Arc::new(epic_util::Mutex::new(session.mask()));
    // Returns when the broker's thread has ended.
    let started =
        controller::init_start_epicbox_listener(session.wallet.clone(), config, mask, true);
    // The broker thread has ended, normally or by panic. A panic leaves the
    // broker flagged running and registered, and a broker that ended before
    // it was registered stays registered too, so clear it either way.
    stop_registered_broker();
    started.map_err(|e| format!("Error starting Epicbox listener: {e}"))?;
    if cancelled.load(Ordering::SeqCst) {
        Ok(())
    } else {
        Err(format!(
            "Epicbox listener for {relay} stopped on its own; the relay may be unreachable"
        ))
    }
}

/// Once the listener is cancelled, stops and wakes its broker until the
/// worker ends; until then it sleeps. The broker is kept after its
/// registration is cleared: its thread can still mark it running if it had
/// not reached its loop when it was stopped. While this worker runs no
/// other listener can be started, so clearing the registry again is safe.
fn watch(cancelled: &AtomicBool, worker_done: &AtomicBool) {
    let mut subscriber = None;
    let mut last_stop: Option<Instant> = None;
    while !worker_done.load(Ordering::SeqCst) {
        if !cancelled.load(Ordering::SeqCst) {
            thread::park();
            continue;
        }
        if let Some((_, registered)) = get_epicbox_brocker() {
            subscriber = Some(registered);
        }
        if let Some(subscriber) = subscriber.as_mut() {
            let wake_due = last_stop.is_none_or(|stopped| stopped.elapsed() >= WAKE_INTERVAL);
            // `stop` clears the local broker even when the relay request it
            // sends first fails, so its result is not checked.
            if subscriber.is_running() || wake_due {
                subscriber.stop();
                last_stop = Some(Instant::now());
            }
        }
        thread::park_timeout(POLL);
    }
}

fn spawn_failed(e: std::io::Error) -> EpicError {
    EpicError::internal(format!("could not start a listener thread: {e}"))
}

#[derive(Serialize)]
struct ListenerOut {
    listener_id: Option<u64>,
    /// Handle of the wallet the listener was started for.
    handle: Option<u64>,
}

/// Starts the Epicbox listener for a wallet and returns
/// `{"listener_id", "handle"}` at once; `epic_listener_status` tells when it
/// is running. `epicbox_domain` may be NULL or empty for epicbox.epic.mw and
/// `epicbox_port` 0 for 443. A listener that has ended is replaced. While one
/// is starting, running or stopping, a start is refused with WalletBusy,
/// whose details hold its `listener_id` and `handle`: stop that one first.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_listener_start(
    handle: u64,
    epicbox_domain: *const c_char,
    epicbox_port: u16,
) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        session.require_network()?;
        let config = EPICBOXConfig {
            epicbox_domain: read_opt_nonempty(&epicbox_domain, "epicbox_domain")?
                .unwrap_or(DEFAULT_DOMAIN)
                .to_owned(),
            epicbox_port: if epicbox_port == 0 { DEFAULT_PORT } else { epicbox_port },
        };

        let mut slot = locked(&LISTENER);
        if let Some(have) = slot.as_ref().filter(|l| !l.finished()) {
            return Err(EpicError::new(
                EpicErrorCode::WalletBusy,
                "an Epicbox listener is already registered; stop it first",
            )
            .with_details(serde_json::json!({
                "listener_id": have.id,
                "handle": have.wallet,
            })));
        }
        if let Some(ended) = slot.take() {
            match ended.join() {
                Some(error) => log::warn!("Epicbox listener {} had ended: {error}", ended.id),
                None => log::info!("Epicbox listener {} had ended", ended.id),
            }
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_done = Arc::new(AtomicBool::new(false));

        let watcher = {
            let (cancelled, worker_done) = (cancelled.clone(), worker_done.clone());
            thread::Builder::new()
                .name("epicbox-listener-stop".to_owned())
                .spawn(move || watch(&cancelled, &worker_done))
                .map_err(spawn_failed)?
        };
        let watcher_thread = watcher.thread().clone();

        let worker = {
            let cancelled = cancelled.clone();
            let done = WorkerDone(worker_done.clone(), watcher_thread.clone());
            thread::Builder::new()
                .name("epicbox-listener".to_owned())
                .spawn(move || {
                    let _done = done;
                    run(session, config, &cancelled)
                })
        };
        let worker = match worker {
            Ok(worker) => worker,
            Err(e) => {
                // The closure, and with it `done`, was dropped unrun, which
                // already ended the watcher.
                let _ = watcher.join();
                return Err(spawn_failed(e));
            }
        };

        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        *slot = Some(Arc::new(Listener {
            id,
            wallet: handle,
            cancelled,
            worker_done,
            worker: Mutex::new(Some(worker)),
            watcher: Mutex::new(Some(watcher)),
            watcher_thread,
        }));
        to_json(&ListenerOut {
            listener_id: Some(id),
            handle: Some(handle),
        })
    }
}

/// Returns `{"listener_id", "handle"}` of the registered listener, both
/// null when there is none.
#[no_mangle]
pub extern "C" fn epic_listener_current() -> EpicFfiResult {
    ffi_guard! {
        let slot = locked(&LISTENER);
        to_json(&ListenerOut {
            listener_id: slot.as_ref().map(|l| l.id),
            handle: slot.as_ref().map(|l| l.wallet),
        })
    }
}

/// Returns `{"status"}` of a listener: "starting", "running", "stopping"
/// or "exited". An id that is no longer registered reads as exited. Why an
/// exited listener ended is returned by `epic_listener_stop`.
#[no_mangle]
pub extern "C" fn epic_listener_status(listener_id: u64) -> EpicFfiResult {
    ffi_guard! {
        let status = registered(listener_id).map_or("exited", |l| l.status());
        to_json(&serde_json::json!({ "status": status }))
    }
}

/// Stops a listener and waits up to ten seconds for its broker thread to
/// exit. Returns `{"stopped", "error"}`. When `stopped` is true the
/// listener is gone, and `error` is why it ended if it ended on its own. An
/// id that is no longer registered reports stopped. When `stopped` is false
/// the listener is still stopping, stays registered, and the call can be
/// repeated.
#[no_mangle]
pub extern "C" fn epic_listener_stop(listener_id: u64) -> EpicFfiResult {
    ffi_guard! {
        let response = |stopped: bool, error: Option<String>| {
            to_json(&serde_json::json!({ "stopped": stopped, "error": error }))
        };
        let Some(listener) = registered(listener_id) else {
            return response(true, None);
        };
        listener.cancel();
        let deadline = Instant::now() + STOP_WAIT;
        while !listener.finished() {
            if Instant::now() >= deadline {
                return response(false, None);
            }
            thread::sleep(POLL);
        }
        {
            let mut slot = locked(&LISTENER);
            if slot.as_ref().is_some_and(|l| l.id == listener_id) {
                *slot = None;
            }
        }
        let error = listener.join();
        response(true, error)
    }
}
