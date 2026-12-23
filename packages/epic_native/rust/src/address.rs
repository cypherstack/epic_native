//! Epicbox addresses and HTTP URLs.

use std::os::raw::c_char;

use epic_wallet_config::EpicboxConfig;
use epic_wallet_libwallet::api_impl::owner;
use epic_wallet_libwallet::{Address, EpicboxAddress};
use serde::Serialize;

use crate::config::{chain_type_from_u8, NetworkLease};
use crate::error::{read_str, to_json, EpicError, EpicErrorCode, EpicFfiResult};
use crate::handle::get_session;

#[derive(Serialize)]
struct WalletAddressOut {
    public_key: String,
    index: u32,
}

/// Result of `epic_address_validate`.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ParsedAddress {
    pub kind: &'static str,
    /// The address in the form a send takes: `<key>@<domain>[:port]` or the
    /// base URL a synchronous send posts to (without `/v2/foreign`).
    pub address: String,
    /// The public key of an Epicbox address.
    pub public_key: Option<String>,
    /// The Epicbox server of an Epicbox address. An address written without
    /// one names epic-wallet's default server.
    pub domain: Option<String>,
    /// The port of an Epicbox address that names one.
    pub port: Option<u16>,
}

fn invalid_address(message: impl Into<String>) -> EpicError {
    EpicError::new(EpicErrorCode::InvalidAddress, message)
}

/// Strips a trailing `/v2/foreign` and slashes so the result is a base URL.
fn trim_base(path: &str) -> &str {
    let p = path.trim_end_matches('/');
    p.strip_suffix("/v2/foreign")
        .unwrap_or(p)
        .trim_end_matches('/')
}

/// Classifies and normalizes an address on the process's chain type, which
/// decides the version bytes an Epicbox public key must carry (one pair for
/// floonet, another for every other network). For a caller that holds the
/// process on its network, as an open wallet does.
pub fn parse_address(input: &str) -> Result<ParsedAddress, EpicError> {
    parse_address_on(input, || Ok(None))
}

/// `parse_address` for a caller that may not hold the network:
/// `hold_network` is called before the chain type is read, which only an
/// Epicbox address needs.
fn parse_address_on(
    input: &str,
    hold_network: impl FnOnce() -> Result<Option<NetworkLease>, EpicError>,
) -> Result<ParsedAddress, EpicError> {
    let s = input.trim();
    if s.is_empty() {
        return Err(invalid_address("address is empty"));
    }
    let lower = s.to_ascii_lowercase();

    if lower.starts_with("http://") || lower.starts_with("https://") {
        let parsed = url::Url::parse(s).map_err(|e| invalid_address(format!("bad URL: {e}")))?;
        let host = parsed
            .host_str()
            .filter(|h| !h.is_empty())
            .ok_or_else(|| invalid_address("URL has no host"))?;
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(invalid_address("URL must not have a query or fragment"));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(invalid_address("URL must not contain credentials"));
        }
        let mut base = format!("{}://{}", parsed.scheme(), host);
        if let Some(port) = parsed.port() {
            base.push_str(&format!(":{port}"));
        }
        base.push_str(trim_base(parsed.path()));
        return Ok(ParsedAddress {
            kind: "http",
            address: base,
            public_key: None,
            domain: None,
            port: None,
        });
    }

    // The same parser the wallet's Epicbox sender uses: the public key with
    // or without the scheme, then an optional `@domain[:port]`. Its port
    // pattern also matches an empty or oversized number and then panics, so
    // those are refused before it runs.
    if let Some((_, port)) = s
        .rsplit_once('@')
        .and_then(|(_, host)| host.split_once(':'))
    {
        if port.parse::<u16>().is_err() {
            return Err(invalid_address(
                "the port of an Epicbox address is not a number below 65536",
            ));
        }
    }
    let _network = hold_network()?;
    let epicbox = EpicboxAddress::from_str(s).map_err(|_| {
        invalid_address("expected an Epicbox address (<key>@<domain>) or an http(s) URL")
    })?;
    Ok(ParsedAddress {
        kind: "epicbox",
        address: epicbox.to_string(),
        public_key: Some(epicbox.public_key),
        domain: Some(epicbox.domain),
        port: epicbox.port,
    })
}

/// Validates `address` for `network` (0 mainnet, 1 floonet, 2 user testing,
/// 3 automated testing) and returns `{"kind", "address", "public_key",
/// "domain", "port"}`. `kind` is "epicbox" or "http".
///
/// epic-wallet reads the network from one value per process, so an Epicbox
/// address is refused with NotSupported while a wallet of another network
/// is open. An http(s) URL does not depend on the network.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_address_validate(
    address: *const c_char,
    network: u8,
) -> EpicFfiResult {
    ffi_guard! {
        let chain_type = chain_type_from_u8(network)?;
        let address = read_str(&address, "address")?;
        to_json(&parse_address_on(address, || {
            NetworkLease::claim(chain_type).map(Some)
        })?)
    }
}

/// Returns `{"public_key", "index"}`: the public key of the wallet's Epicbox
/// address at derivation `index`. The address is `<public_key>@<domain>` for
/// the Epicbox server the wallet listens on; a listener uses index 0.
#[no_mangle]
pub extern "C" fn epic_wallet_get_address(handle: u64, index: u32) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        let mask = session.mask();
        // The server named here does not enter the key.
        let address = owner::get_public_address(
            session.wallet.clone(),
            mask.as_ref(),
            EpicboxConfig::default(),
            index,
        )?;
        to_json(&WalletAddressOut {
            public_key: address.public_key,
            index,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::test_network;
    use epic_wallet_util::epic_core::global::ChainTypes;
    use epic_wallet_util::epic_util::secp::key::{PublicKey, SecretKey};
    use epic_wallet_util::epic_util::secp::{ContextFlag, Secp256k1};

    /// Scheme an Epicbox address may carry.
    const EPICBOX_SCHEME: &str = "epicbox://";

    /// An address key on the process's chain type, made on the spot so the
    /// checks do not depend on epic-wallet's fixtures.
    fn key() -> String {
        let secp = Secp256k1::with_caps(ContextFlag::Full);
        let secret = SecretKey::from_slice(&secp, &[7u8; 32]).unwrap();
        let public = PublicKey::from_secret_key(&secp, &secret).unwrap();
        EpicboxAddress::new(public, None, None).public_key
    }

    #[test]
    fn epicbox_addresses() {
        let _network = test_network(ChainTypes::Mainnet);
        let key = key();
        assert_eq!(key.len(), 52);

        // Without a server the address names epic-wallet's default one.
        for input in [
            key.clone(),
            format!("{EPICBOX_SCHEME}{key}"),
            format!(" {key} "),
        ] {
            let parsed = parse_address(&input).unwrap();
            assert_eq!(parsed.kind, "epicbox", "{input}");
            assert_eq!(parsed.public_key.as_deref(), Some(key.as_str()));
            assert_eq!(parsed.domain.as_deref(), Some("epicbox.epiccash.com"));
            assert_eq!(parsed.port, None);
            assert_eq!(parsed.address, format!("{key}@epicbox.epiccash.com"));
        }

        let parsed = parse_address(&format!("{key}@epicbox.example.org")).unwrap();
        assert_eq!(parsed.address, format!("{key}@epicbox.example.org"));
        assert_eq!(parsed.domain.as_deref(), Some("epicbox.example.org"));

        let parsed = parse_address(&format!("epicbox://{key}@box.example:13420")).unwrap();
        assert_eq!(parsed.address, format!("{key}@box.example:13420"));
        assert_eq!(parsed.port, Some(13420));

        // The default port is not written out.
        let parsed = parse_address(&format!("{key}@box.example:443")).unwrap();
        assert_eq!(parsed.address, format!("{key}@box.example"));
        assert_eq!(parsed.port, Some(443));
    }

    #[test]
    fn bad_epicbox_addresses_are_refused() {
        let _network = test_network(ChainTypes::Mainnet);
        let key = key();
        let mut wrong_checksum = key.clone().into_bytes();
        let last = wrong_checksum.len() - 1;
        wrong_checksum[last] = if wrong_checksum[last] == b'1' {
            b'2'
        } else {
            b'1'
        };
        let wrong_checksum = String::from_utf8(wrong_checksum).unwrap();
        for input in [
            String::new(),
            "   ".to_owned(),
            "nonsense".to_owned(),
            key[..51].to_owned(),
            format!("{key}x"),
            wrong_checksum,
            format!("{key}@"),
            format!("{key}@bad_host"),
            // A port the wallet's own parser would panic on.
            format!("{key}@box.example:"),
            format!("{key}@box.example:65536"),
            format!("{key}@box.example:99999999999999999999"),
            format!("mwcmqs://{key}"),
        ] {
            let e = parse_address(&input).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::InvalidAddress, "{input}");
        }
    }

    #[test]
    fn a_floonet_key_is_not_a_mainnet_key() {
        let floonet_key = {
            let _network = test_network(ChainTypes::Floonet);
            let key = key();
            assert!(parse_address(&key).is_ok());
            key
        };
        let _network = test_network(ChainTypes::Mainnet);
        assert_ne!(floonet_key, key());
        let e = parse_address(&floonet_key).unwrap_err();
        assert_eq!(e.code, EpicErrorCode::InvalidAddress);
    }

    #[test]
    fn http_addresses() {
        for (input, expected) in [
            ("http://127.0.0.1:3415", "http://127.0.0.1:3415"),
            ("https://example.com/", "https://example.com"),
            ("https://example.com/v2/foreign", "https://example.com"),
            (
                "https://example.com/wallet/v2/foreign/",
                "https://example.com/wallet",
            ),
            ("HTTPS://Example.com:8443/a", "https://example.com:8443/a"),
        ] {
            let parsed = parse_address(input).unwrap();
            assert_eq!(parsed.kind, "http", "{input}");
            assert_eq!(parsed.address, expected, "{input}");
            assert_eq!(parsed.public_key, None);
            assert_eq!(parsed.domain, None);
        }
        for input in [
            "http://",
            "https://example.com/?a=1",
            "https://example.com/#frag",
            "https://user:pass@example.com",
            "ftp://example.com",
        ] {
            let e = parse_address(input).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::InvalidAddress, "{input}");
        }
    }
}
