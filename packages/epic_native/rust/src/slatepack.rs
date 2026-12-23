//! Slatepacks: a slate as armored text, encrypted for one recipient or
//! plain.
//!
//! Both directions do what flutter_libepic did. A slatepack for a recipient
//! is encrypted to the recipient's ed25519 key and signed for with the
//! wallet's own key at address index 0; one without a recipient is not
//! encrypted and carries a fixed, well-known sender key. Decoding with a
//! wallet uses that same wallet key, and decoding without one reads plain
//! slatepacks only.

use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};

use ed25519_dalek::{PublicKey as DalekPublicKey, SecretKey as DalekSecretKey};
use epic_util::secp::Secp256k1;
use epic_wallet_libwallet::proof::proofaddress;
use epic_wallet_libwallet::{Slate, SlatePurpose, SlateVersion, SlatepackArmor, Slatepacker};
use serde::Serialize;

use crate::config::{chain_type_from_u8, enter_chain_type};
use crate::error::{
    caught_panic, json_u64, read_opt_nonempty, read_str, to_json, EpicError, EpicErrorCode,
    EpicFfiResult,
};
use crate::handle::{get_session, WalletSession};
use crate::transaction::{parse_slate, slate_json_out};

/// Index of the wallet address whose key encrypts and decrypts slatepacks.
const ADDRESS_INDEX: u32 = 0;

/// The secret key a plain slatepack is made and read with. It protects
/// nothing: a plain slatepack is not encrypted, and the format only needs a
/// sender key to be present.
const PLAIN_SECRET: [u8; 32] = [1u8; 32];

pub(crate) fn slate_error(message: impl Into<String>) -> EpicError {
    EpicError::new(EpicErrorCode::Slate, message)
}

fn plain_secret() -> Result<DalekSecretKey, EpicError> {
    DalekSecretKey::from_bytes(&PLAIN_SECRET)
        .map_err(|e| EpicError::internal(format!("plain slatepack key: {e}")))
}

/// The wallet's slatepack key.
fn wallet_secret(session: &WalletSession) -> Result<DalekSecretKey, EpicError> {
    let mask = session.mask();
    let mut w = session.wallet.lock();
    let backend = w.lc_provider()?.wallet_inst()?;
    let keychain = backend.keychain(mask.as_ref())?;
    Ok(proofaddress::payment_proof_address_dalek_secret(
        &keychain,
        Some(ADDRESS_INDEX),
    )?)
}

/// Reads a recipient: the ed25519 public key as 64 hex characters, alone
/// or followed by `@` and anything, which is ignored.
fn parse_recipient(input: &str) -> Result<DalekPublicKey, EpicError> {
    let invalid = |why: String| EpicError::new(EpicErrorCode::InvalidAddress, why);
    let hex = input.split('@').next().unwrap_or_default();
    if hex.is_empty() {
        return Err(invalid("the recipient has no public key".to_owned()));
    }
    let bytes = epic_util::from_hex(hex)
        .map_err(|e| invalid(format!("the recipient's public key is not hex: {e}")))?;
    if bytes.len() != 32 {
        return Err(invalid(format!(
            "the recipient's public key must be 32 bytes, got {}",
            bytes.len()
        )));
    }
    DalekPublicKey::from_bytes(&bytes)
        .map_err(|e| invalid(format!("the recipient's public key is not valid: {e}")))
}

/// What a slatepack says it holds, from how many of a two-party slate's
/// participants have signed: none is the sender's first slate, one is the
/// recipient's answer, and anything else is a full slate.
fn slate_purpose(slate: &Slate) -> SlatePurpose {
    if slate.num_participants == 2 && !slate.participant_data.is_empty() {
        let signed = slate
            .participant_data
            .iter()
            .filter(|p| p.part_sig.is_some())
            .count();
        return match signed {
            0 => SlatePurpose::SendInitial,
            1 => SlatePurpose::SendResponse,
            _ => SlatePurpose::FullSlate,
        };
    }
    SlatePurpose::FullSlate
}

fn purpose_name(purpose: &SlatePurpose) -> &'static str {
    match purpose {
        SlatePurpose::SendInitial => "SendInitial",
        SlatePurpose::SendResponse => "SendResponse",
        SlatePurpose::InvoiceInitial => "InvoiceInitial",
        SlatePurpose::InvoiceResponse => "InvoiceResponse",
        SlatePurpose::FullSlate => "FullSlate",
    }
}

/// Encodes slate JSON as a slatepack. With a recipient it is encrypted,
/// which needs a wallet for the sender's key.
fn encode(
    session: Option<&WalletSession>,
    slate_json: &str,
    recipient: Option<&str>,
) -> Result<String, EpicError> {
    // The slatepack holds the slate as this package hands slates out, in
    // the compact form the slatepack format requires.
    let mut slate = parse_slate(slate_json)?;
    slate.compact_slate = true;
    let mut slate = parse_slate(&slate_json_out(&slate, None)?)?;
    slate.compact_slate = true;

    let (secret, recipient) = match recipient {
        Some(recipient) => {
            let session = session.ok_or_else(|| {
                EpicError::invalid_argument("an encrypted slatepack needs an open wallet")
            })?;
            let recipient = parse_recipient(recipient)?;
            (wallet_secret(session)?, Some(recipient))
        }
        None => (plain_secret()?, None),
    };
    let sender = DalekPublicKey::from(&secret);
    let purpose = slate_purpose(&slate);
    Ok(Slatepacker::encrypt_to_send(
        slate,
        SlateVersion::SP,
        purpose,
        sender,
        recipient,
        &secret,
        false,
        &Secp256k1::new(),
    )?)
}

#[derive(Serialize)]
struct EncodeOut {
    slatepack: String,
    is_encrypted: bool,
}

/// Encodes slate JSON as a slatepack. `recipient` is NULL or empty for a
/// plain slatepack, or the recipient's ed25519 public key as 64 hex
/// characters for an encrypted one, which needs a wallet `handle`.
/// `network` is used when `handle` is 0. Returns
/// `{"slatepack", "is_encrypted"}`.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_slatepack_encode(
    handle: u64,
    network: u8,
    slate_json: *const c_char,
    recipient: *const c_char,
) -> EpicFfiResult {
    ffi_guard! {
        let session = if handle == 0 {
            enter_chain_type(chain_type_from_u8(network)?);
            None
        } else {
            Some(get_session(handle)?)
        };
        let slate_json = read_str(&slate_json, "slate_json")?;
        let recipient = read_opt_nonempty(&recipient, "recipient")?;
        to_json(&EncodeOut {
            slatepack: encode(session.as_deref(), slate_json, recipient)?,
            is_encrypted: recipient.is_some(),
        })
    }
}

#[derive(Serialize)]
struct DecodeOut {
    slate_id: String,
    amount: u64,
    fee: u64,
    /// "SendInitial", "SendResponse", "InvoiceInitial", "InvoiceResponse"
    /// or "FullSlate".
    content: &'static str,
    /// The sender's and the recipient's ed25519 public keys in hex. A plain
    /// slatepack has no recipient.
    sender: Option<String>,
    recipient: Option<String>,
    is_encrypted: bool,
    slate_json: String,
}

fn decode(session: Option<&WalletSession>, armored: &str) -> Result<DecodeOut, EpicError> {
    let secret = match session {
        Some(session) => wallet_secret(session)?,
        None => plain_secret()?,
    };
    // epic-wallet indexes into the decoded bytes without checking their
    // length, so text with the frame of a slatepack and too little in it
    // makes it panic. That is damaged input, not a fault of this library.
    let unpacked = catch_unwind(AssertUnwindSafe(|| {
        let (_, is_encrypted) = SlatepackArmor::decode(armored.as_bytes())?;
        if is_encrypted && session.is_none() {
            return Err(slate_error("an encrypted slatepack needs an open wallet"));
        }
        let pack =
            Slatepacker::decrypt_slatepack(armored.as_bytes(), &secret, 0, &Secp256k1::new())?;
        Ok((pack, is_encrypted))
    }));
    let (pack, is_encrypted) = unpacked.unwrap_or_else(|payload| {
        let panic = caught_panic(payload);
        Err(slate_error(format!(
            "the slatepack is damaged ({})",
            panic.message
        )))
    })?;
    let content = purpose_name(&pack.get_content());
    let sender = pack.get_sender().map(|k| epic_util::to_hex(k.as_bytes()));
    let recipient = pack.get_recipient().map(|k| epic_util::to_hex(k.as_bytes()));
    let slate = pack.to_result_slate();
    Ok(DecodeOut {
        slate_id: slate.id.to_string(),
        amount: json_u64(slate.amount),
        fee: json_u64(slate.fee),
        content,
        sender,
        recipient,
        is_encrypted,
        slate_json: serde_json::to_string(&slate)?,
    })
}

/// Decodes a slatepack. An encrypted one needs the `handle` of the wallet
/// it was made for; `network` is used when `handle` is 0. Returns
/// `{"slate_id", "amount", "fee", "content", "sender", "recipient",
/// "is_encrypted", "slate_json"}`.
// # Safety
// Every pointer argument must be NULL or point to a NUL-terminated string
// that stays valid and unchanged until the call returns.
#[no_mangle]
pub unsafe extern "C" fn epic_slatepack_decode(
    handle: u64,
    network: u8,
    armored_slatepack: *const c_char,
) -> EpicFfiResult {
    ffi_guard! {
        let session = if handle == 0 {
            enter_chain_type(chain_type_from_u8(network)?);
            None
        } else {
            Some(get_session(handle)?)
        };
        let armored = read_str(&armored_slatepack, "armored_slatepack")?;
        to_json(&decode(session.as_deref(), armored)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipients() {
        let key = DalekPublicKey::from(&plain_secret().unwrap());
        let hex = epic_util::to_hex(key.as_bytes());
        assert_eq!(parse_recipient(&hex).unwrap(), key);
        assert_eq!(
            parse_recipient(&format!("{hex}@epicbox.epic.mw:443")).unwrap(),
            key
        );
        for bad in [
            "",
            "@epicbox.epic.mw",
            "zz",
            "abcd",
            &hex[2..],
            &format!("{hex}00"),
        ] {
            let e = parse_recipient(bad).unwrap_err();
            assert_eq!(e.code, EpicErrorCode::InvalidAddress, "{bad}");
        }
    }
}
