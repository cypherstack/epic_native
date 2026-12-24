//! The Epicbox protocol as epic-wallet speaks it (version 3.0.0): the
//! websocket connection to an Epicbox server, the requests a wallet sends
//! over it, and what a wallet does with a slate that arrives.
//!
//! epic-wallet has all of this in `impls::adapters::epicbox`, but only
//! behind a listener that cannot be stopped and a sender that panics when
//! the server cannot be reached and leaves a thread and a connection behind
//! for every send. This module does the same steps in the same order with
//! the pieces epic-wallet exports: its protocol types, its message
//! encryption and its libwallet calls. The connection has timeouts, and
//! nothing here runs longer than a caller lets it.

use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::PoisonError;
use std::thread;
use std::time::Duration;

use epic_wallet_impls::epicbox::protocol::{
    ProtocolRequest, ProtocolRequestV2, ProtocolResponseV2,
};
use epic_wallet_libwallet::api_impl::{foreign, owner};
use epic_wallet_libwallet::crypto::{sign_challenge, Hex};
use epic_wallet_libwallet::message::EncryptedMessage;
use epic_wallet_libwallet::{
    address, Address, EpicboxAddress, NodeClient, Slate, TxProof, VersionedSlate,
    DEFAULT_EPICBOX_PORT_443, DEFAULT_EPICBOX_PORT_80,
};
use epic_wallet_util::epic_keychain::Keychain;
use epic_wallet_util::epic_util::secp::key::{PublicKey, SecretKey};
use serde::Serialize;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::error::{EpicError, EpicErrorCode};
use crate::handle::WalletSession;

/// The protocol version a wallet names in its requests.
const PROTOCOL_VERSION: &str = "3.0.0";

/// The wallet version a listener reports to the server: the version of
/// epic-wallet this crate is built on, which is what epic-wallet reports.
const WALLET_VERSION: &str = "4.0.0";

/// The server epic-wallet uses when none is named.
pub(crate) const DEFAULT_DOMAIN: &str = "epicbox.epiccash.com";

/// The derivation index of the address a wallet listens on and sends from.
/// epic-wallet's listener and sender use no other.
pub(crate) const ADDRESS_INDEX: u32 = 0;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// For the TLS and websocket handshakes, and for every write.
const IO_TIMEOUT: Duration = Duration::from_secs(15);
/// How long one read waits. A listener checks whether it was told to stop
/// between reads.
const READ_POLL: Duration = Duration::from_millis(500);

/// How long a finalized transaction is looked for in the node's mempool,
/// one look a second: epic-wallet's 240 attempts.
const MEMPOOL_ATTEMPTS: u32 = 240;
const MEMPOOL_POLL: Duration = Duration::from_secs(1);

fn http(message: impl Into<String>) -> EpicError {
    EpicError::new(EpicErrorCode::Http, message)
}

/// The Epicbox server a wallet connects to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EpicboxServer {
    pub domain: String,
    pub port: u16,
    /// `wss://` when true, `ws://` when false.
    pub secure: bool,
}

impl EpicboxServer {
    /// `domain` None or empty is epic-wallet's default server, `port` 0 the
    /// default port of the scheme (443 or 80).
    pub(crate) fn new(
        domain: Option<&str>,
        port: u16,
        protocol_unsecure: bool,
    ) -> Result<EpicboxServer, EpicError> {
        let domain = domain
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .unwrap_or(DEFAULT_DOMAIN);
        let name_ok = domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        if !name_ok {
            return Err(EpicError::invalid_argument(
                "epicbox_domain must be a host name, without a scheme, port or path",
            ));
        }
        let port = match (port, protocol_unsecure) {
            (0, true) => DEFAULT_EPICBOX_PORT_80,
            (0, false) => DEFAULT_EPICBOX_PORT_443,
            (port, _) => port,
        };
        Ok(EpicboxServer {
            domain: domain.to_owned(),
            port,
            secure: !protocol_unsecure,
        })
    }

    pub(crate) fn url(&self) -> String {
        let scheme = if self.secure { "wss" } else { "ws" };
        format!("{scheme}://{}:{}", self.domain, self.port)
    }
}

/// A wallet's Epicbox address on a server and the key that signs for it.
pub(crate) struct Identity {
    pub address: EpicboxAddress,
    secret_key: SecretKey,
}

impl Identity {
    /// Derives the address at `ADDRESS_INDEX` of the wallet's active
    /// account, as epic-wallet's listener and sender do.
    pub(crate) fn of(
        session: &WalletSession,
        server: &EpicboxServer,
    ) -> Result<Identity, EpicError> {
        let mask = session.mask();
        let mut w = session.wallet.lock();
        let backend = w.lc_provider()?.wallet_inst()?;
        let keychain = backend.keychain(mask.as_ref())?;
        let parent_key_id = backend.parent_key_id();
        let secret_key =
            address::address_from_derivation_path(&keychain, &parent_key_id, ADDRESS_INDEX)?;
        let public_key = PublicKey::from_secret_key(keychain.secp(), &secret_key)
            .map_err(|e| EpicError::internal(format!("no public key for the address: {e}")))?;
        Ok(Identity {
            address: EpicboxAddress::new(
                public_key,
                Some(server.domain.clone()),
                Some(server.port),
            ),
            secret_key,
        })
    }

    /// Decrypts and checks a slate message that arrived for this address.
    /// Returns the slate and the address that sent it.
    pub(crate) fn open(
        &self,
        from: String,
        message: String,
        signature: String,
    ) -> Result<(VersionedSlate, EpicboxAddress), EpicError> {
        let (slate, proof) = TxProof::from_response(
            from,
            message,
            signature,
            &self.secret_key,
            Some(&self.address),
        )
        .map_err(|e| EpicError::new(EpicErrorCode::Slate, e.to_string()))?;
        Ok((slate, proof.address))
    }

    fn sign(&self, text: &str) -> Result<String, EpicError> {
        Ok(sign_challenge(text, &self.secret_key)?.to_hex())
    }
}

/// What one read of a connection gave.
pub(crate) enum Incoming {
    /// Nothing arrived within `READ_POLL`.
    Nothing,
    Response(ProtocolResponseV2),
    /// Something that is not a response of the protocol.
    Unreadable,
    /// The server closed the connection.
    Closed,
}

/// A websocket connection to an Epicbox server.
pub(crate) struct Connection {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
}

impl Connection {
    /// Connects, with a timeout on the TCP connect and on both handshakes.
    pub(crate) fn open(server: &EpicboxServer) -> Result<Connection, EpicError> {
        let url = server.url();
        let unreachable = |why: String| {
            http(format!(
                "no connection to the Epicbox server at {url}: {why}"
            ))
        };
        let addrs = (server.domain.as_str(), server.port)
            .to_socket_addrs()
            .map_err(|e| unreachable(format!("the name does not resolve ({e})")))?;
        let mut stream = None;
        let mut last_error = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(e) => last_error = Some(e),
            }
        }
        let stream = stream.ok_or_else(|| {
            unreachable(last_error.map_or_else(
                || "the name resolves to no address".to_owned(),
                |e| e.to_string(),
            ))
        })?;
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        // Requests are small and each one should leave at once.
        let _ = stream.set_nodelay(true);
        let (socket, _response) = tungstenite::client_tls(url.as_str(), stream)
            .map_err(|e| unreachable(format!("the handshake failed ({e})")))?;
        let connection = Connection { socket };
        connection.tcp().set_read_timeout(Some(READ_POLL))?;
        Ok(connection)
    }

    fn tcp(&self) -> &TcpStream {
        match self.socket.get_ref() {
            MaybeTlsStream::NativeTls(tls) => tls.get_ref(),
            MaybeTlsStream::Plain(tcp) => tcp,
            // The enum is non-exhaustive; these two are all that
            // `client_tls` makes with the native-tls feature.
            _ => unreachable!("an Epicbox connection is plain or native-tls"),
        }
    }

    /// Waits up to `READ_POLL` for a message.
    pub(crate) fn read(&mut self) -> Result<Incoming, EpicError> {
        let text = match self.socket.read() {
            Ok(Message::Text(text)) => text,
            Ok(Message::Binary(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
            Ok(Message::Close(_)) => return Ok(Incoming::Closed),
            Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {
                // The answer to a ping is queued; send it now.
                self.flush();
                return Ok(Incoming::Nothing);
            }
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                return Ok(Incoming::Nothing)
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                return Ok(Incoming::Closed)
            }
            Err(e) => return Err(http(format!("the Epicbox connection failed: {e}"))),
        };
        Ok(match serde_json::from_str::<ProtocolResponseV2>(&text) {
            Ok(response) => Incoming::Response(response),
            Err(_) => Incoming::Unreadable,
        })
    }

    fn flush(&mut self) {
        if let Err(e) = self.socket.flush() {
            log::debug!("Epicbox: flush failed: {e}");
        }
    }

    fn send<T: Serialize>(&mut self, request: &T) -> Result<(), EpicError> {
        let text = serde_json::to_string(request)?;
        self.socket
            .send(Message::Text(text))
            .map_err(|e| http(format!("could not write to the Epicbox server: {e}")))
    }

    /// Tells the server which wallet software is listening. The listener
    /// sends this once, after the server accepts the first subscription.
    pub(crate) fn client_details(&mut self) -> Result<(), EpicError> {
        self.send(&ProtocolRequestV2::ClientDetails {
            wallet_version: WALLET_VERSION.to_owned(),
            wallet_mode: "listener".to_owned(),
            protocol_version: PROTOCOL_VERSION.to_owned(),
        })
    }

    /// Subscribes to the slates for `identity`'s address, proving the key
    /// with a signature of the server's challenge.
    pub(crate) fn subscribe(
        &mut self,
        identity: &Identity,
        challenge: &str,
    ) -> Result<(), EpicError> {
        self.send(&ProtocolRequestV2::Subscribe {
            address: identity.address.public_key.clone(),
            ver: PROTOCOL_VERSION.to_owned(),
            signature: identity.sign(challenge)?,
        })
    }

    /// Confirms a received slate, after which the server forgets it.
    pub(crate) fn made(
        &mut self,
        identity: &Identity,
        epicboxmsgid: String,
    ) -> Result<(), EpicError> {
        self.send(&ProtocolRequestV2::Made {
            address: identity.address.public_key.clone(),
            signature: identity.sign(&epicboxmsgid)?,
            epicboxmsgid,
            ver: PROTOCOL_VERSION.to_owned(),
        })
    }

    /// Posts `slate` to `to`, encrypted for its key and signed by
    /// `identity`.
    pub(crate) fn post_slate(
        &mut self,
        identity: &Identity,
        slate: &VersionedSlate,
        to: &EpicboxAddress,
    ) -> Result<(), EpicError> {
        let receiver = to.public_key()?;
        let message = EncryptedMessage::new(
            serde_json::to_string(slate)?,
            to,
            &receiver,
            &identity.secret_key,
        )?;
        let message = serde_json::to_string(&message)?;
        let signature = identity.sign(&message)?;
        self.send(&ProtocolRequest::PostSlate {
            from: identity.address.stripped(),
            to: to.stripped(),
            str: message,
            signature,
        })
    }

    pub(crate) fn close(&mut self) {
        let _ = self.socket.close(None);
        self.flush();
    }
}

/// Posts `slate` to `to` over a connection of its own and waits a moment
/// for the server to refuse it. epic-wallet does not wait at all, so only a
/// refusal the server states fails the send: silence, or a connection that
/// ends after the slate was written, counts as sent.
pub(crate) fn send_slate(
    session: &WalletSession,
    server: &EpicboxServer,
    slate: &VersionedSlate,
    to: &EpicboxAddress,
) -> Result<(), EpicError> {
    /// Reads of `READ_POLL` each: about five seconds.
    const ANSWER_READS: u32 = 10;

    let identity = Identity::of(session, server)?;
    let mut connection = Connection::open(server)?;
    connection.post_slate(&identity, slate, to)?;
    let mut refusal = None;
    for _ in 0..ANSWER_READS {
        match connection.read() {
            Ok(Incoming::Response(ProtocolResponseV2::Ok)) => break,
            Ok(Incoming::Response(ProtocolResponseV2::Error { kind, description })) => {
                refusal = Some(format!("{kind} {description}").trim().to_owned());
                break;
            }
            // The challenge every connection starts with, or nothing yet.
            Ok(Incoming::Response(_) | Incoming::Nothing | Incoming::Unreadable) => {}
            Ok(Incoming::Closed) | Err(_) => break,
        }
    }
    connection.close();
    match refusal {
        Some(why) => Err(http(format!("the Epicbox server refused the slate: {why}"))),
        None => Ok(()),
    }
}

/// What a wallet does with a slate that arrives over Epicbox, the steps of
/// epic-wallet's listener.
///
/// A slate that still lacks this wallet's part is a payment to it: the
/// wallet receives it and posts its answer back to the sender. A slate
/// that has every part is the answer to a send of this wallet: it is
/// finalized and posted to the node, and the wallet then looks for it in
/// the node's mempool to mark the transaction as seen there. `cancelled`
/// ends that wait early.
///
/// One step differs from epic-wallet: its listener hands a finalized
/// transaction to a SOCKS proxy on 127.0.0.1:9050 when the node reports an
/// onion address, and takes the hand-over as posted whatever came of it.
/// This always posts to the wallet's node.
pub(crate) fn handle_slate(
    session: &WalletSession,
    connection: &mut Connection,
    identity: &Identity,
    from: &EpicboxAddress,
    received: &VersionedSlate,
    cancelled: &AtomicBool,
) -> Result<(), EpicError> {
    let version = received.version();
    let slate: Slate = received.into();
    let mask = session.mask();

    if slate.num_participants > slate.participant_data.len() {
        // epic-wallet sends a slate without inputs back as it came.
        let answer = if slate.tx.inputs().is_empty() {
            slate
        } else {
            log::info!("Epicbox: receiving slate {} from {from}", slate.id);
            let mut w = session.wallet.lock();
            let backend = w.lc_provider()?.wallet_inst()?;
            foreign::receive_tx(
                &mut **backend,
                mask.as_ref(),
                &slate,
                None,
                None,
                Some(from.to_string()),
                false,
            )?
        };
        let answer = VersionedSlate::into_version(answer, version);
        return connection.post_slate(identity, &answer, from);
    }

    log::info!("Epicbox: finalizing slate {} from {from}", slate.id);
    let (finalized, node) = {
        // A send of this wallet that is under way has posted its slate and
        // not yet locked its inputs: wait for it.
        let _sent = session
            .epicbox_send
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut w = session.wallet.lock();
        let backend = w.lc_provider()?.wallet_inst()?;
        let finalized = owner::finalize_tx(&mut **backend, mask.as_ref(), &slate)?;
        (finalized, backend.w2n_client().clone())
    };
    // With the wallet unlocked: the test chain mines a posted transaction
    // at once and locks the posting wallet to pay it the coinbase.
    node.post_tx(&finalized.tx, false)?;

    let mut in_mempool = false;
    for _ in 0..MEMPOOL_ATTEMPTS {
        if cancelled.load(Ordering::SeqCst) {
            break;
        }
        // One look, without the library's own sleep.
        match owner::wait_for_tx_in_mempool(
            session.wallet.clone(),
            mask.as_ref(),
            &finalized.id,
            0,
            1,
        ) {
            Ok(true) => {
                in_mempool = true;
                break;
            }
            Ok(false) => thread::sleep(MEMPOOL_POLL),
            Err(e) => {
                log::warn!("Epicbox: could not read the node's mempool: {e}");
                break;
            }
        }
    }
    if in_mempool {
        let mut w = session.wallet.lock();
        let backend = w.lc_provider()?.wallet_inst()?;
        owner::update_mempool_status(&mut **backend, mask.as_ref(), &finalized)?;
    } else {
        log::warn!(
            "Epicbox: slate {} was not seen in the node's mempool",
            finalized.id
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_defaults_and_checks() {
        let s = EpicboxServer::new(None, 0, false).unwrap();
        assert_eq!(
            (s.domain.as_str(), s.port, s.secure),
            (DEFAULT_DOMAIN, 443, true)
        );
        assert_eq!(s.url(), "wss://epicbox.epiccash.com:443");

        let s = EpicboxServer::new(Some("  "), 0, true).unwrap();
        assert_eq!(
            (s.domain.as_str(), s.port, s.secure),
            (DEFAULT_DOMAIN, 80, false)
        );

        let s = EpicboxServer::new(Some(" box.example-1.org "), 13420, true).unwrap();
        assert_eq!(s.url(), "ws://box.example-1.org:13420");

        for bad in [
            "wss://box.example",
            "box.example:443",
            "box.example/x",
            "a b",
            "a@b",
        ] {
            let e = EpicboxServer::new(Some(bad), 0, false).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::InvalidArgument, "{bad}");
        }
    }
}
