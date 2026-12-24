//! The Epicbox listener of a wallet: a thread that keeps a connection to an
//! Epicbox server, subscribed to the wallet's address, and handles the
//! slates that arrive there (`epicbox::handle_slate`).
//!
//! A wallet has at most one listener. It is known by an id, never by a
//! pointer: a caller that did not start it (a new Dart isolate after a hot
//! restart, or a second Flutter engine in the same process) can still find
//! and stop it, and a stale id reaches nothing.
//!
//! A listener ends when it is stopped, when its wallet is closed, when the
//! connection ends or fails, and, as epic-wallet's does, when a message
//! arrives that it cannot read. It does not reconnect: the caller starts a
//! new one.
//!
//! The listener holds its wallet's session only while it works on a slate:
//! the backend of a wallet that is closed in the middle of one stays open
//! until the slate is done, which `epic_listener_stop` waits for. A
//! listener that is connecting, or waiting on its connection, keeps nothing
//! of the wallet open, and once it is told to stop it takes on no slate.

use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use epic_wallet_impls::epicbox::protocol::ProtocolResponseV2;
use serde::Serialize;

use crate::epicbox::{handle_slate, Connection, EpicboxServer, Identity, Incoming};
use crate::error::{
    caught_panic, read_opt_nonempty, to_json, EpicError, EpicErrorCode, EpicFfiResult,
};
use crate::handle::{get_session, lookup_session, WalletSession};

/// How long `epic_listener_stop` waits for a listener that is working on a
/// slate.
const STOP_WAIT: Duration = Duration::from_secs(10);
/// How long it waits for the thread of one that is not: enough for a
/// listener that waits on its connection to see that it was stopped. One
/// that is still connecting then is left to end by itself.
const IDLE_WAIT: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Connecting, or connected and not yet subscribed.
    Starting,
    /// Subscribed to the wallet's address.
    Running,
    /// The thread is past its last step.
    Exited,
}

struct State {
    phase: Phase,
    /// Why the listener ended, when it was not asked to.
    error: Option<String>,
}

struct Listener {
    id: u64,
    /// Handle of the wallet it listens for.
    wallet: u64,
    /// The wallet's Epicbox address on the listener's server.
    address: String,
    cancelled: Arc<AtomicBool>,
    /// Set while the thread works on a slate.
    working: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Listener {
    fn finished(&self) -> bool {
        locked(&self.state).phase == Phase::Exited
    }

    fn status(&self) -> &'static str {
        match locked(&self.state).phase {
            Phase::Exited => "exited",
            _ if self.cancelled.load(Ordering::SeqCst) => "stopping",
            Phase::Starting => "starting",
            Phase::Running => "running",
        }
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Joins the finished thread and returns why the listener ended, if it
    /// ended on its own.
    fn join(&self) -> Option<String> {
        if let Some(worker) = locked(&self.worker).take() {
            let _ = worker.join();
        }
        locked(&self.state).error.clone()
    }
}

static LISTENERS: Mutex<Vec<Arc<Listener>>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn registered(id: u64) -> Option<Arc<Listener>> {
    locked(&LISTENERS).iter().find(|l| l.id == id).cloned()
}

/// Tells the listener of a wallet that is being closed to stop.
pub(crate) fn cancel_for_wallet(handle: u64) {
    for listener in locked(&LISTENERS).iter().filter(|l| l.wallet == handle) {
        listener.cancel();
    }
}

/// Marks the listener as working on a slate until it is dropped.
struct Working<'a>(&'a AtomicBool);

impl<'a> Working<'a> {
    fn start(working: &'a AtomicBool) -> Working<'a> {
        working.store(true, Ordering::SeqCst);
        Working(working)
    }
}

impl Drop for Working<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Marks the listener as exited when the thread ends, however it ends.
struct Exit(Arc<Mutex<State>>);

impl Drop for Exit {
    fn drop(&mut self) {
        locked(&self.0).phase = Phase::Exited;
    }
}

fn ended(message: impl Into<String>) -> EpicError {
    EpicError::new(EpicErrorCode::Http, message)
}

/// The listener's loop, epic-wallet's subscription loop: answer every
/// challenge with a subscription, handle every slate and confirm it.
fn run(
    wallet: &Weak<WalletSession>,
    server: &EpicboxServer,
    identity: &Identity,
    cancelled: &AtomicBool,
    working: &AtomicBool,
    state: &Mutex<State>,
) -> Result<(), EpicError> {
    let mut connection = Connection::open(server)?;
    let mut challenge: Option<String> = None;
    let mut details_sent = false;
    let result = loop {
        if cancelled.load(Ordering::SeqCst) {
            break Ok(());
        }
        let response = match connection.read() {
            Ok(Incoming::Nothing) => continue,
            Ok(Incoming::Response(response)) => response,
            Ok(Incoming::Closed) => break Err(ended("the Epicbox server closed the connection")),
            Ok(Incoming::Unreadable) => {
                break Err(ended(
                    "the Epicbox server sent a message that is not of its protocol",
                ))
            }
            Err(e) => break Err(e),
        };
        // The classic protocol has no request ids. Epicmail answers both
        // Subscribe and ClientDetails with Ok. Until we get mail or the
        // subscription's Ok, keep Subscribe the only outstanding request.
        if !details_sent
            && challenge.is_some()
            && matches!(
                response,
                ProtocolResponseV2::Ok | ProtocolResponseV2::Slate { .. }
            )
        {
            if let Err(e) = connection.client_details() {
                break Err(e);
            }
            details_sent = true;
        }
        match response {
            ProtocolResponseV2::Challenge { str } => {
                if let Err(e) = connection.subscribe(identity, &str) {
                    break Err(e);
                }
                // A successful write alone does not tell us whether the
                // relay accepted the subscription. Wait for Ok or mail.
                challenge = Some(str);
            }
            ProtocolResponseV2::Slate {
                from,
                str,
                signature,
                epicboxmsgid,
                ..
            } => {
                // From here to the confirmation the listener works on a
                // slate, and a stop waits for it. One that was told to stop
                // before takes none on: the server keeps the slate for the
                // wallet's next listener. The flag is set before the look
                // at the stop, which is set before its look at the flag,
                // so one of the two sees the other.
                let _working = Working::start(working);
                if cancelled.load(Ordering::SeqCst) {
                    break Ok(());
                }
                // Gone when the wallet was closed.
                let Some(session) = wallet.upgrade() else {
                    break Ok(());
                };
                let (slate, from) = match identity.open(from, str, signature) {
                    Ok(opened) => opened,
                    Err(e) => {
                        break Err(ended(format!(
                            "a slate that arrived could not be read: {}",
                            e.message
                        )))
                    }
                };
                // As in epic-wallet, a slate the wallet cannot use is
                // confirmed like any other, so the server does not send it
                // again.
                locked(state).phase = Phase::Running;
                if let Err(e) = handle_slate(
                    &session,
                    &mut connection,
                    identity,
                    &from,
                    &slate,
                    cancelled,
                ) {
                    log::error!(
                        "Epicbox: slate from {from} was not processed: {}",
                        e.message
                    );
                }
                // The wallet's backend, if the wallet was closed meanwhile,
                // closes here.
                drop(session);
                let confirmed = match &challenge {
                    Some(challenge) => connection
                        .subscribe(identity, challenge)
                        .and_then(|()| connection.made(identity, epicboxmsgid)),
                    None => connection.made(identity, epicboxmsgid),
                };
                if let Err(e) = confirmed {
                    log::error!("Epicbox: could not confirm a slate: {}", e.message);
                }
            }
            ProtocolResponseV2::Error { kind, description } => {
                break Err(ended(format!(
                    "the Epicbox server answered {kind} {description}"
                )));
            }
            ProtocolResponseV2::Ok if challenge.is_some() => {
                locked(state).phase = Phase::Running;
            }
            ProtocolResponseV2::GetVersion { .. } | ProtocolResponseV2::Ok => {}
        }
    };
    connection.close();
    result
}

#[derive(Serialize)]
struct ListenerOut {
    listener_id: Option<u64>,
    /// Handle of the wallet the listener was started for.
    handle: Option<u64>,
    /// The address the listener is subscribed to, `<key>@<domain>[:port]`.
    address: Option<String>,
}

impl ListenerOut {
    fn of(listener: Option<&Listener>) -> ListenerOut {
        ListenerOut {
            listener_id: listener.map(|l| l.id),
            handle: listener.map(|l| l.wallet),
            address: listener.map(|l| l.address.clone()),
        }
    }
}

/// Starts the wallet's Epicbox listener and returns
/// `{"listener_id", "handle", "address"}` at once; `epic_listener_status`
/// tells when it is running. `epicbox_domain` may be NULL or empty for
/// epicbox.epiccash.com, and `epicbox_port` 0 for the default port, which
/// is 443, or 80 when `epicbox_protocol_unsecure` picks `ws://` over
/// `wss://`. The listener subscribes to the wallet's address at index 0.
/// A listener of the wallet that has ended is replaced. While one is
/// starting, running or stopping, a start is refused with WalletBusy, whose
/// details hold its `listener_id` and `handle`: stop that one first.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_listener_start(
    handle: u64,
    epicbox_domain: *const c_char,
    epicbox_port: u16,
    epicbox_protocol_unsecure: bool,
) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        session.require_network()?;
        let server = EpicboxServer::new(
            read_opt_nonempty(&epicbox_domain, "epicbox_domain")?,
            epicbox_port,
            epicbox_protocol_unsecure,
        )?;
        let identity = Identity::of(&session, &server)?;

        let mut listeners = locked(&LISTENERS);
        if let Some(have) = listeners.iter().find(|l| l.wallet == handle && !l.finished()) {
            return Err(EpicError::new(
                EpicErrorCode::WalletBusy,
                "the wallet already has an Epicbox listener; stop it first",
            )
            .with_details(serde_json::json!({
                "listener_id": have.id,
                "handle": have.wallet,
            })));
        }
        // Listeners that have ended and that nothing will ask about again:
        // this wallet's, and those of wallets that were closed.
        listeners.retain(|l| {
            let keep = !l.finished() || (l.wallet != handle && lookup_session(l.wallet).is_some());
            if !keep {
                match l.join() {
                    Some(error) => log::warn!("Epicbox listener {} had ended: {error}", l.id),
                    None => log::info!("Epicbox listener {} had ended", l.id),
                }
            }
            keep
        });

        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        let address = identity.address.to_string();
        let cancelled = Arc::new(AtomicBool::new(false));
        let working = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(State { phase: Phase::Starting, error: None }));
        let worker = {
            let (cancelled, working, state) = (cancelled.clone(), working.clone(), state.clone());
            let wallet = Arc::downgrade(&session);
            thread::Builder::new()
                .name("epicbox-listener".to_owned())
                .spawn(move || {
                    let _exit = Exit(state.clone());
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        run(&wallet, &server, &identity, &cancelled, &working, &state)
                    }))
                    .unwrap_or_else(|payload| Err(caught_panic(payload)));
                    match result {
                        Ok(()) => log::info!("Epicbox listener {id} stopped"),
                        Err(e) => {
                            log::warn!("Epicbox listener {id} ended: {}", e.message);
                            locked(&state).error = Some(e.message);
                        }
                    }
                })
                .map_err(|e| {
                    EpicError::internal(format!("could not start a listener thread: {e}"))
                })?
        };
        let listener = Arc::new(Listener {
            id,
            wallet: handle,
            address,
            cancelled,
            working,
            state,
            worker: Mutex::new(Some(worker)),
        });
        let out = ListenerOut::of(Some(&listener));
        listeners.push(listener);
        to_json(&out)
    }
}

/// Returns `{"listener_id", "handle", "address"}` of the listener
/// registered for a wallet, all null when there is none. A listener that
/// has ended stays registered until it is stopped or replaced.
#[no_mangle]
pub extern "C" fn epic_listener_current(handle: u64) -> EpicFfiResult {
    ffi_guard! {
        let listeners = locked(&LISTENERS);
        let listener = listeners.iter().rev().find(|l| l.wallet == handle);
        to_json(&ListenerOut::of(listener.map(Arc::as_ref)))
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

/// Stops a listener. Returns `{"stopped", "error"}`. When `stopped` is true
/// the listener is gone: it works on no slate and takes none on, and
/// `error` is why it ended if it ended on its own. An id that is no longer
/// registered reports stopped. A listener in the middle of a slate is
/// waited for, up to ten seconds: when `stopped` is false it is still at
/// it, stays registered, and the call can be repeated.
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
        let asked = Instant::now();
        while !listener.finished() {
            let waited = asked.elapsed();
            if listener.working.load(Ordering::SeqCst) {
                if waited >= STOP_WAIT {
                    return response(false, None);
                }
            } else if waited >= IDLE_WAIT {
                // It is connecting, or its connection does not answer. It
                // holds nothing of the wallet and takes on no slate, and
                // its thread ends by itself.
                log::info!("Epicbox listener {listener_id} is left to end by itself");
                break;
            }
            thread::sleep(POLL);
        }
        locked(&LISTENERS).retain(|l| l.id != listener_id);
        let error = if listener.finished() {
            listener.join()
        } else {
            None
        };
        response(true, error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listener(phase: Phase, cancelled: bool) -> Listener {
        Listener {
            id: 1,
            wallet: 2,
            address: "key@box.example".to_owned(),
            cancelled: Arc::new(AtomicBool::new(cancelled)),
            working: Arc::new(AtomicBool::new(false)),
            state: Arc::new(Mutex::new(State { phase, error: None })),
            worker: Mutex::new(None),
        }
    }

    #[test]
    fn status_names() {
        assert_eq!(listener(Phase::Starting, false).status(), "starting");
        assert_eq!(listener(Phase::Running, false).status(), "running");
        assert_eq!(listener(Phase::Starting, true).status(), "stopping");
        assert_eq!(listener(Phase::Running, true).status(), "stopping");
        assert_eq!(listener(Phase::Exited, true).status(), "exited");
        assert_eq!(listener(Phase::Exited, false).status(), "exited");
    }

    #[test]
    fn exit_marks_the_listener_and_join_reports_its_error() {
        let l = listener(Phase::Running, false);
        assert!(!l.finished());
        locked(&l.state).error = Some("the connection failed".to_owned());
        drop(Exit(l.state.clone()));
        assert!(l.finished());
        assert_eq!(l.join().as_deref(), Some("the connection failed"));
    }

    #[test]
    fn working_lasts_as_long_as_its_guard() {
        let l = listener(Phase::Running, false);
        {
            let _working = Working::start(&l.working);
            assert!(l.working.load(Ordering::SeqCst));
        }
        assert!(!l.working.load(Ordering::SeqCst));
    }

    #[test]
    fn an_unknown_id_reads_as_exited_and_stopped() {
        assert!(registered(u64::MAX).is_none());
        let out = ListenerOut::of(None);
        assert!(out.listener_id.is_none() && out.handle.is_none() && out.address.is_none());
    }
}
