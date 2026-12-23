//! Epicbox addresses and HTTP URLs.

use std::os::raw::c_char;

use epic_wallet_impls::{Address, EpicboxAddress};
use epic_wallet_libwallet::api_impl::owner;
use epic_wallet_libwallet::proof::proofaddress::ProvableAddress;
use serde::Serialize;

use crate::config::{chain_type_from_u8, enter_chain_type};
use crate::error::{read_str, to_json, EpicError, EpicErrorCode, EpicFfiResult};
use crate::handle::get_session;

/// Scheme of an Epicbox address.
pub(crate) const EPICBOX_SCHEME: &str = "epicbox://";

#[derive(Serialize)]
struct WalletAddressOut {
    epicbox_address: String,
    public_key: String,
}

/// Result of `epic_address_validate`.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ParsedAddress {
    pub kind: &'static str,
    /// The address in the form a send takes: `epicbox://<key>[@domain[:port]]`
    /// or the base URL a synchronous send posts to (without `/v2/foreign`).
    pub address: String,
    /// The public key of an Epicbox address.
    pub public_key: Option<String>,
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

/// Classifies and normalizes an address on the thread's current chain type,
/// which decides the version bytes an Epicbox public key must carry.
pub fn parse_address(input: &str) -> Result<ParsedAddress, EpicError> {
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
        });
    }

    // The same parser the wallet's Epicbox sender uses: the public key with
    // or without the scheme, then an optional `@domain[:port]`.
    let epicbox = EpicboxAddress::from_str(s)
        .map_err(|_| invalid_address("expected an epicbox:// address or an http(s) URL"))?;
    Ok(ParsedAddress {
        kind: "epicbox",
        address: epicbox.get_full_name(),
        public_key: Some(epicbox.address.public_key),
    })
}

/// Validates `address` for `network` (0 mainnet, 1 floonet, 2 user testing,
/// 3 automated testing) and returns `{"kind", "address", "public_key"}`.
/// `kind` is "epicbox" or "http".
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_address_validate(address: *const c_char, network: u8) -> EpicFfiResult {
    ffi_guard! {
        let chain_type = chain_type_from_u8(network)?;
        enter_chain_type(chain_type);
        let address = read_str(&address, "address")?;
        to_json(&parse_address(address)?)
    }
}

/// Returns `{"epicbox_address", "public_key"}`: the wallet's Epicbox address
/// (`epicbox://<public_key>`, without a domain) and the key alone.
#[no_mangle]
pub extern "C" fn epic_wallet_get_address(handle: u64) -> EpicFfiResult {
    ffi_guard! {
        let session = get_session(handle)?;
        let mask = session.mask();
        let key = owner::get_epicbox_address(session.wallet.clone(), mask.as_ref())?;
        let public_key = ProvableAddress::from_pub_key(&key).public_key;
        to_json(&WalletAddressOut {
            epicbox_address: format!("{EPICBOX_SCHEME}{public_key}"),
            public_key,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use epic_core::global::{self, ChainTypes};

    // A key from epic-wallet's own address tests would tie these to its
    // fixtures; the checks here only need the parser's accept and reject
    // paths, so the valid key is made from a public key on the spot.
    fn mainnet_key() -> String {
        use epic_util::secp::key::{PublicKey, SecretKey};
        use epic_util::secp::{ContextFlag, Secp256k1};
        let secp = Secp256k1::with_caps(ContextFlag::Full);
        let secret = SecretKey::from_slice(&secp, &[7u8; 32]).unwrap();
        let public = PublicKey::from_secret_key(&secp, &secret).unwrap();
        ProvableAddress::from_pub_key(&public).public_key
    }

    #[test]
    fn epicbox_addresses() {
        global::set_local_chain_type(ChainTypes::Mainnet);
        let key = mainnet_key();
        assert_eq!(key.len(), 52);

        for input in [
            key.clone(),
            format!("epicbox://{key}"),
            format!(" epicbox://{key} "),
        ] {
            let parsed = parse_address(&input).unwrap();
            assert_eq!(parsed.kind, "epicbox");
            assert_eq!(parsed.address, format!("epicbox://{key}"));
            assert_eq!(parsed.public_key.as_deref(), Some(key.as_str()));
        }
        let parsed = parse_address(&format!("epicbox://{key}@relay.example:8443")).unwrap();
        assert_eq!(parsed.address, format!("epicbox://{key}@relay.example:8443"));
        // The default relay is not repeated.
        let parsed = parse_address(&format!("epicbox://{key}@epicbox.epic.mw:443")).unwrap();
        assert_eq!(parsed.address, format!("epicbox://{key}"));

        for bad in [
            "",
            "epicbox://",
            "epicbox://tooshort",
            &format!("epicbox://{}", "1".repeat(52)),
            &format!("epicmq://{key}"),
            &format!("{key}0"),
        ] {
            let e = parse_address(bad).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::InvalidAddress, "{bad}");
        }
    }

    #[test]
    fn a_key_belongs_to_one_network() {
        global::set_local_chain_type(ChainTypes::Mainnet);
        let key = mainnet_key();
        global::set_local_chain_type(ChainTypes::Floonet);
        let e = parse_address(&format!("epicbox://{key}")).unwrap_err();
        assert_eq!(e.code, EpicErrorCode::InvalidAddress);
    }

    #[test]
    fn http_urls() {
        global::set_local_chain_type(ChainTypes::Mainnet);
        let parsed = parse_address("https://wallet.example:3415/v2/foreign/").unwrap();
        assert_eq!(parsed.kind, "http");
        assert_eq!(parsed.address, "https://wallet.example:3415");
        assert_eq!(parsed.public_key, None);
        assert_eq!(
            parse_address("http://10.0.0.2:3415/base").unwrap().address,
            "http://10.0.0.2:3415/base"
        );
        for bad in [
            "http://",
            "https://user:pw@wallet.example",
            "https://wallet.example/?a=b",
            "https://wallet.example/#frag",
            "ftp://wallet.example",
        ] {
            let e = parse_address(bad).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::InvalidAddress, "{bad}");
        }
    }
}
