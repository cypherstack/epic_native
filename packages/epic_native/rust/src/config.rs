//! Wallet and node configuration, plus the node client type every wallet in
//! this crate is built with.

use std::collections::HashMap;
use std::fmt;

use epic_core::core::{Transaction, TxKernel};
use epic_core::global::{self, ChainTypes};
use epic_util::secp::pedersen;
use epic_wallet_impls::HTTPNodeClient;
use epic_wallet_libwallet::{Error as LibwalletError, HeaderInfo, NodeClient, NodeVersionInfo};
use epic_wallet_util::epic_api::{BlockPrintable, Libp2pMessages, Libp2pPeers};
use epic_wallet_util::epic_p2p::types::PeerInfoDisplayLegacy;
use serde::Deserialize;

use crate::error::{EpicError, EpicErrorCode, MAX_HEIGHT};

/// Maps the FFI `network: u8` to a chain type. The numbering is our own and
/// does not follow the order of `ChainTypes`.
pub fn chain_type_from_u8(network: u8) -> Result<ChainTypes, EpicError> {
    match network {
        0 => Ok(ChainTypes::Mainnet),
        1 => Ok(ChainTypes::Floonet),
        2 => Ok(ChainTypes::UserTesting),
        3 => Ok(ChainTypes::AutomatedTesting),
        n => Err(EpicError::invalid_argument(format!(
            "network must be 0 (mainnet), 1 (floonet), 2 (user testing) or 3 (automated testing), got {n}"
        ))),
    }
}

/// Sets the calling thread's chain type, and the process-wide one if none
/// has been set yet. For entry points that work without a wallet.
///
/// epic_core reads the chain type per thread and falls back to a
/// process-wide value, panicking when neither is set. The threads
/// epic-wallet starts on its own only ever see the process-wide value.
pub(crate) fn enter_chain_type(chain_type: ChainTypes) {
    global::set_local_chain_type(chain_type);
    if !global::GLOBAL_CHAIN_TYPE.is_init() {
        global::set_global_chain_type(chain_type);
    }
}

/// Sets the calling thread's chain type and the process-wide one. Called
/// when a wallet is created or opened and when a listener starts, so the
/// threads epic-wallet starts on its own work on that wallet's network. A
/// process that holds wallets of two networks at once shares the one
/// process-wide value between them.
pub(crate) fn claim_chain_type(chain_type: ChainTypes) {
    global::set_local_chain_type(chain_type);
    global::set_global_chain_type(chain_type);
}

/// `config_json` accepted by `epic_wallet_create` and `epic_wallet_open`.
/// Unknown keys are ignored so newer callers can add fields.
#[derive(Deserialize)]
pub struct WalletConfigJson {
    pub wallet_dir: String,
    pub network: u8,
    pub node_url: String,
    #[serde(default)]
    pub node_api_secret: Option<String>,
    /// Refused when set: epic-wallet's node client has no proxy support, and
    /// ignoring the field would send a caller's traffic in the clear.
    #[serde(default)]
    pub socks_proxy: Option<String>,
    /// False keeps the wallet off the network: no node call and no HTTP
    /// send is made. Missing or null means true.
    #[serde(default)]
    pub network_enabled: Option<bool>,
}

/// Shown in place of the node API secret by the `Debug` impls.
const REDACTED: &str = "<redacted>";

impl fmt::Debug for WalletConfigJson {
    // Written by hand so the node API secret never reaches a log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WalletConfigJson")
            .field("wallet_dir", &self.wallet_dir)
            .field("network", &self.network)
            .field("node_url", &self.node_url)
            .field(
                "node_api_secret",
                &self.node_api_secret.as_ref().map(|_| REDACTED),
            )
            .field("socks_proxy", &self.socks_proxy)
            .field("network_enabled", &self.network_enabled)
            .finish()
    }
}

/// Validated form of `WalletConfigJson`.
#[derive(Debug)]
pub struct WalletConfig {
    pub wallet_dir: String,
    pub chain_type: ChainTypes,
    pub node: NodeSettings,
}

impl WalletConfig {
    pub fn parse(json: &str) -> Result<Self, EpicError> {
        let raw: WalletConfigJson = serde_json::from_str(json)?;
        let chain_type = chain_type_from_u8(raw.network)?;
        if raw.wallet_dir.trim().is_empty() {
            return Err(EpicError::invalid_argument("wallet_dir must not be empty"));
        }
        if raw
            .socks_proxy
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty())
        {
            return Err(EpicError::new(
                EpicErrorCode::NotSupported,
                "socks_proxy is not supported: the EPIC node client cannot use a proxy",
            ));
        }
        let node = NodeSettings::new(
            &raw.node_url,
            raw.node_api_secret.as_deref(),
            raw.network_enabled.unwrap_or(true),
        )?;
        Ok(WalletConfig {
            wallet_dir: raw.wallet_dir,
            chain_type,
            node,
        })
    }
}

/// Node connection settings kept per session.
#[derive(Clone)]
pub struct NodeSettings {
    pub url: String,
    pub api_secret: Option<String>,
    /// False when the wallet must not contact the node or send over HTTP.
    pub enabled: bool,
}

impl fmt::Debug for NodeSettings {
    // Written by hand so the node API secret never reaches a log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeSettings")
            .field("url", &self.url)
            .field("api_secret", &self.api_secret.as_ref().map(|_| REDACTED))
            .field("enabled", &self.enabled)
            .finish()
    }
}

impl NodeSettings {
    /// Validates the URL. An empty string counts as absent for the secret.
    /// The URL is checked even when `enabled` is false.
    pub fn new(url: &str, api_secret: Option<&str>, enabled: bool) -> Result<Self, EpicError> {
        let url = validate_node_url(url)?;
        let api_secret = api_secret.filter(|s| !s.is_empty()).map(str::to_owned);
        Ok(NodeSettings {
            url,
            api_secret,
            enabled,
        })
    }

    /// Whether `other` reaches the same node the same way.
    pub fn same_endpoint(&self, other: &NodeSettings) -> bool {
        self.url == other.url
            && self.api_secret == other.api_secret
            && self.enabled == other.enabled
    }

    /// The node client for a wallet with these settings: HTTP, or one that
    /// refuses every call when the network is turned off.
    pub fn node_client(&self) -> Result<FfiNodeClient, EpicError> {
        if self.enabled {
            Ok(FfiNodeClient::Http(self.http_client()?))
        } else {
            Ok(FfiNodeClient::Disabled(DisabledNodeClient {
                url: self.url.clone(),
                api_secret: self.api_secret.clone(),
            }))
        }
    }

    /// Fails with a Node error when the network is turned off.
    pub fn require_enabled(&self) -> Result<(), EpicError> {
        if self.enabled {
            Ok(())
        } else {
            Err(network_disabled())
        }
    }

    /// Builds an HTTP node client for the one node of these settings.
    pub fn http_client(&self) -> Result<HTTPNodeClient, EpicError> {
        HTTPNodeClient::new(vec![self.url.clone()], self.api_secret.clone()).map_err(|e| {
            EpicError::new(
                EpicErrorCode::Node,
                format!("could not build the node HTTP client: {e}"),
            )
        })
    }
}

fn validate_node_url(url: &str) -> Result<String, EpicError> {
    let url = url.trim();
    let parsed = url::Url::parse(url)
        .map_err(|e| EpicError::invalid_argument(format!("node_url is not a valid URL: {e}")))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(EpicError::invalid_argument(
            "node_url must start with http:// or https://",
        ));
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(EpicError::invalid_argument("node_url has no host"));
    }
    // reqwest puts the whole URL in its error text and HTTPNodeClient logs
    // it, so a user:pass@ part would end up in Node errors and on stderr.
    // The message does not repeat the URL.
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(EpicError::invalid_argument(
            "node_url must not contain credentials (user:pass@); pass the node API secret in node_api_secret",
        ));
    }
    // HTTPNodeClient appends "/v2/foreign" itself.
    Ok(url.trim_end_matches('/').to_owned())
}

/// Message of the Node error returned while the network is turned off.
pub const NETWORK_DISABLED: &str = "network access is turned off for this wallet";

/// The Node error for a call that needs the network while it is turned off.
/// `details.reason` lets a caller tell it from an unreachable node.
pub fn network_disabled() -> EpicError {
    EpicError::new(EpicErrorCode::Node, NETWORK_DISABLED)
        .with_details(serde_json::json!({ "reason": "network_disabled" }))
}

/// Node client of a wallet whose network is turned off. It keeps the URL
/// and secret so `NodeClient` can report them, and fails every request
/// without opening a connection.
#[derive(Clone)]
pub struct DisabledNodeClient {
    url: String,
    api_secret: Option<String>,
}

impl DisabledNodeClient {
    fn refused<T>() -> Result<T, LibwalletError> {
        Err(LibwalletError::ClientCallback(NETWORK_DISABLED.to_owned()))
    }
}

impl NodeClient for DisabledNodeClient {
    fn increase_index(&self) {}

    fn node_url(&self) -> Result<String, LibwalletError> {
        Ok(self.url.clone())
    }

    fn set_node_url(&mut self, node_url: Vec<String>) {
        if let Some(url) = node_url.into_iter().next() {
            self.url = url;
        }
    }

    fn set_node_index(&mut self, _index: u8) {}

    fn get_node_index(&self) -> u8 {
        0
    }

    fn node_api_secret(&self) -> &Option<String> {
        &self.api_secret
    }

    fn set_node_api_secret(&mut self, node_api_secret: Option<String>) {
        self.api_secret = node_api_secret;
    }

    fn reset_cache(&self) {}

    fn post_tx(&self, _tx: &Transaction, _fluff: bool) -> Result<(), LibwalletError> {
        Self::refused()
    }

    fn get_version_info(&mut self) -> Option<NodeVersionInfo> {
        None
    }

    fn get_chain_tip(&self) -> Result<(u64, String, u64), LibwalletError> {
        Self::refused()
    }

    fn get_header_info(&self, _height: u64) -> Result<HeaderInfo, LibwalletError> {
        Self::refused()
    }

    fn get_connected_peer_info(&self) -> Result<Vec<PeerInfoDisplayLegacy>, LibwalletError> {
        Self::refused()
    }

    fn get_kernel(
        &self,
        _excess: &pedersen::Commitment,
        _min_height: Option<u64>,
        _max_height: Option<u64>,
    ) -> Result<Option<(TxKernel, u64, u64)>, LibwalletError> {
        Self::refused()
    }

    fn get_outputs_from_node(
        &self,
        _wallet_outputs: &Vec<pedersen::Commitment>,
    ) -> Result<HashMap<pedersen::Commitment, (String, u64, u64)>, LibwalletError> {
        Self::refused()
    }

    #[allow(clippy::type_complexity)]
    fn get_outputs_by_pmmr_index(
        &self,
        _start_height: u64,
        _end_height: Option<u64>,
        _max_outputs: u64,
    ) -> Result<
        (
            u64,
            u64,
            Vec<(pedersen::Commitment, pedersen::RangeProof, bool, u64, u64)>,
        ),
        LibwalletError,
    > {
        Self::refused()
    }

    fn height_range_to_pmmr_indices(
        &self,
        _start_height: u64,
        _end_height: Option<u64>,
    ) -> Result<(u64, u64), LibwalletError> {
        Self::refused()
    }

    fn get_blocks_by_height(
        &self,
        _start_height: u64,
        _end_height: u64,
        _threads_number: usize,
    ) -> Result<Vec<BlockPrintable>, LibwalletError> {
        Self::refused()
    }

    fn get_libp2p_peers(&self) -> Result<Libp2pPeers, LibwalletError> {
        Self::refused()
    }

    fn get_libp2p_messages(&self) -> Result<Libp2pMessages, LibwalletError> {
        Self::refused()
    }
}

/// The node client inside every wallet. Production wallets talk HTTP; with
/// the `test-utils` feature, test wallets talk to the in-process chain. One
/// enum keeps a single concrete wallet type, so test wallets run through the
/// same session registry and entry points as real ones.
#[derive(Clone)]
pub enum FfiNodeClient {
    Http(HTTPNodeClient),
    Disabled(DisabledNodeClient),
    #[cfg(feature = "test-utils")]
    Local(crate::test_support::TestNodeClient),
}

/// Refuses a chain height no real chain can have. libwallet adds to the tip
/// height unchecked (TTL cutoffs, scan ranges), and the height is reported
/// as a JSON integer.
pub(crate) fn check_tip_height(height: u64) -> Result<(), LibwalletError> {
    if height > MAX_HEIGHT {
        return Err(LibwalletError::ClientCallback(format!(
            "the node reported an impossible chain height ({height})"
        )));
    }
    Ok(())
}

macro_rules! delegate {
    ($self:ident, $c:ident => $e:expr) => {
        match $self {
            FfiNodeClient::Http($c) => $e,
            FfiNodeClient::Disabled($c) => $e,
            #[cfg(feature = "test-utils")]
            FfiNodeClient::Local($c) => $e,
        }
    };
}

impl NodeClient for FfiNodeClient {
    fn increase_index(&self) {
        delegate!(self, c => c.increase_index())
    }

    fn node_url(&self) -> Result<String, LibwalletError> {
        delegate!(self, c => c.node_url())
    }

    fn set_node_url(&mut self, node_url: Vec<String>) {
        delegate!(self, c => c.set_node_url(node_url))
    }

    fn set_node_index(&mut self, index: u8) {
        delegate!(self, c => c.set_node_index(index))
    }

    fn get_node_index(&self) -> u8 {
        delegate!(self, c => c.get_node_index())
    }

    fn node_api_secret(&self) -> &Option<String> {
        delegate!(self, c => c.node_api_secret())
    }

    fn set_node_api_secret(&mut self, node_api_secret: Option<String>) {
        delegate!(self, c => c.set_node_api_secret(node_api_secret))
    }

    fn reset_cache(&self) {
        delegate!(self, c => c.reset_cache())
    }

    fn post_tx(&self, tx: &Transaction, fluff: bool) -> Result<(), LibwalletError> {
        delegate!(self, c => c.post_tx(tx, fluff))
    }

    fn get_version_info(&mut self) -> Option<NodeVersionInfo> {
        delegate!(self, c => c.get_version_info())
    }

    fn get_chain_tip(&self) -> Result<(u64, String, u64), LibwalletError> {
        let (height, hash, difficulty) = delegate!(self, c => c.get_chain_tip())?;
        check_tip_height(height)?;
        Ok((height, hash, difficulty))
    }

    fn get_header_info(&self, height: u64) -> Result<HeaderInfo, LibwalletError> {
        delegate!(self, c => c.get_header_info(height))
    }

    fn get_connected_peer_info(&self) -> Result<Vec<PeerInfoDisplayLegacy>, LibwalletError> {
        delegate!(self, c => c.get_connected_peer_info())
    }

    fn get_kernel(
        &self,
        excess: &pedersen::Commitment,
        min_height: Option<u64>,
        max_height: Option<u64>,
    ) -> Result<Option<(TxKernel, u64, u64)>, LibwalletError> {
        delegate!(self, c => c.get_kernel(excess, min_height, max_height))
    }

    fn get_outputs_from_node(
        &self,
        wallet_outputs: &Vec<pedersen::Commitment>,
    ) -> Result<HashMap<pedersen::Commitment, (String, u64, u64)>, LibwalletError> {
        delegate!(self, c => c.get_outputs_from_node(wallet_outputs))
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
        delegate!(self, c => c.get_outputs_by_pmmr_index(start_height, end_height, max_outputs))
    }

    fn height_range_to_pmmr_indices(
        &self,
        start_height: u64,
        end_height: Option<u64>,
    ) -> Result<(u64, u64), LibwalletError> {
        delegate!(self, c => c.height_range_to_pmmr_indices(start_height, end_height))
    }

    fn get_blocks_by_height(
        &self,
        start_height: u64,
        end_height: u64,
        threads_number: usize,
    ) -> Result<Vec<BlockPrintable>, LibwalletError> {
        delegate!(self, c => c.get_blocks_by_height(start_height, end_height, threads_number))
    }

    fn get_libp2p_peers(&self) -> Result<Libp2pPeers, LibwalletError> {
        delegate!(self, c => c.get_libp2p_peers())
    }

    fn get_libp2p_messages(&self) -> Result<Libp2pMessages, LibwalletError> {
        delegate!(self, c => c.get_libp2p_messages())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tip_height_has_to_fit_a_signed_word() {
        assert!(check_tip_height(0).is_ok());
        assert!(check_tip_height(MAX_HEIGHT).is_ok());
        for height in [MAX_HEIGHT + 1, u64::MAX] {
            let e = EpicError::from(check_tip_height(height).unwrap_err());
            assert_eq!(e.code, EpicErrorCode::Node);
            assert!(
                e.message.contains("impossible chain height"),
                "{}",
                e.message
            );
        }
    }

    #[test]
    fn network_mapping() {
        assert_eq!(chain_type_from_u8(0).unwrap(), ChainTypes::Mainnet);
        assert_eq!(chain_type_from_u8(1).unwrap(), ChainTypes::Floonet);
        assert_eq!(chain_type_from_u8(2).unwrap(), ChainTypes::UserTesting);
        assert_eq!(chain_type_from_u8(3).unwrap(), ChainTypes::AutomatedTesting);
        assert_eq!(
            chain_type_from_u8(4).unwrap_err().code,
            EpicErrorCode::InvalidArgument
        );
    }

    #[test]
    fn config_parsing() {
        let c = WalletConfig::parse(
            r#"{"wallet_dir":"/tmp/w","network":1,"node_url":"https://n.example/","socks_proxy":""}"#,
        )
        .unwrap();
        assert_eq!(c.chain_type, ChainTypes::Floonet);
        assert_eq!(c.node.url, "https://n.example");
        assert!(c.node.enabled);
        assert!(matches!(
            c.node.node_client().unwrap(),
            FfiNodeClient::Http(_)
        ));

        for (value, enabled) in [("true", true), ("null", true), ("false", false)] {
            let c = WalletConfig::parse(&format!(
                r#"{{"wallet_dir":"/w","network":0,"node_url":"http://a","network_enabled":{value}}}"#
            ))
            .unwrap();
            assert_eq!(c.node.enabled, enabled, "{value}");
        }
        let off = WalletConfig::parse(
            r#"{"wallet_dir":"/w","network":0,"node_url":"http://a/","network_enabled":false}"#,
        )
        .unwrap();
        let e = off.node.require_enabled().unwrap_err();
        assert_eq!(e.code, EpicErrorCode::Node);
        assert_eq!(e.details.unwrap()["reason"], "network_disabled");
        // The disabled client answers without a connection and keeps the URL.
        let client = off.node.node_client().unwrap();
        assert!(matches!(client, FfiNodeClient::Disabled(_)));
        assert_eq!(client.node_url().unwrap(), "http://a");
        let e: EpicError = client.get_chain_tip().unwrap_err().into();
        assert_eq!(e.code, EpicErrorCode::Node);
        assert_eq!(e.details.unwrap()["reason"], "network_disabled");
        let e = WalletConfig::parse(
            r#"{"wallet_dir":"/w","network":0,"node_url":"ftp://a","network_enabled":false}"#,
        )
        .unwrap_err();
        assert_eq!(e.code, EpicErrorCode::InvalidArgument);

        let e = WalletConfig::parse("{").unwrap_err();
        assert_eq!(e.code, EpicErrorCode::Json);
        let e = WalletConfig::parse(r#"{"wallet_dir":"/w","network":9,"node_url":"http://a"}"#)
            .unwrap_err();
        assert_eq!(e.code, EpicErrorCode::InvalidArgument);
        let e = WalletConfig::parse(r#"{"wallet_dir":"/w","network":0,"node_url":"ftp://a"}"#)
            .unwrap_err();
        assert_eq!(e.code, EpicErrorCode::InvalidArgument);
        // A proxy cannot be honoured, so it is refused, not ignored.
        let e = WalletConfig::parse(
            r#"{"wallet_dir":"/w","network":0,"node_url":"http://a","socks_proxy":"127.0.0.1:9050"}"#,
        )
        .unwrap_err();
        assert_eq!(e.code, EpicErrorCode::NotSupported);
    }

    #[test]
    fn node_url_with_credentials_is_refused() {
        for url in [
            "https://user:hunter2@n.example",
            "https://user@n.example:3413/",
            "http://:hunter2@n.example",
        ] {
            let e = validate_node_url(url).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::InvalidArgument, "{url}");
            assert!(e.message.contains("node_api_secret"), "{}", e.message);
            assert!(!e.message.contains("hunter2"), "{}", e.message);
            assert!(e.details.is_none());

            let json = serde_json::json!({"wallet_dir": "/w", "network": 0, "node_url": url});
            let e = WalletConfig::parse(&json.to_string()).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::InvalidArgument, "{url}");
            // epic_node_test_connection and epic_wallet_update_network go
            // through NodeSettings::new as well.
            let e = NodeSettings::new(url, None, true).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::InvalidArgument, "{url}");
        }
        // An @ in the path is not userinfo.
        assert_eq!(
            validate_node_url("https://n.example/a@b").unwrap(),
            "https://n.example/a@b"
        );
    }

    #[test]
    fn debug_never_prints_the_api_secret() {
        let json = r#"{"wallet_dir":"/w","network":0,"node_url":"http://a","node_api_secret":"hunter2-secret"}"#;
        let raw: WalletConfigJson = serde_json::from_str(json).unwrap();
        let c = WalletConfig::parse(json).unwrap();
        assert_eq!(c.node.api_secret.as_deref(), Some("hunter2-secret"));
        for text in [
            format!("{raw:?}"),
            format!("{c:?}"),
            format!("{:?}", c.node),
        ] {
            assert!(!text.contains("hunter2"), "{text}");
            assert!(text.contains(REDACTED), "{text}");
        }
    }
}
