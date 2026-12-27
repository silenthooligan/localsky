//! What a push service is handed for one browser: the message, sealed so that
//! nobody but that browser can read it (RFC 8291, in the one record of
//! RFC 8188), and the token that says who sends it (VAPID, RFC 8292).

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::Aes128Gcm;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use hkdf::Hkdf;
use p256::ecdsa::{signature::Signer, Signature, SigningKey};
use p256::elliptic_curve::{sec1::ToSec1Point, Generate};
use p256::pkcs8::DecodePrivateKey;
use p256::{PublicKey, SecretKey};
use sha2::Sha256;
use zeroize::Zeroizing;

/// The longest message every push service takes.
const LONGEST: usize = 3052;
/// Messages are filled up to a multiple of this, so that their length does not
/// tell what they say.
const BLOCK: usize = 128;
/// The record size named in the header. A message is always one record.
const RECORD: u32 = 4096;
/// How long a token is good for. A push service takes 24 hours at most.
const TOKEN_LIFE_S: i64 = 12 * 3600;

/// The private key in a PEM file, in either form its tools write: PKCS#8
/// ("PRIVATE KEY"), or SEC1 ("EC PRIVATE KEY"), which openssl writes after a
/// block that names the curve.
pub(super) fn read_key(pem: &str) -> Result<SecretKey, String> {
    let sec1 = pem
        .split_once("-----BEGIN EC PRIVATE KEY-----")
        .and_then(|(_, rest)| rest.split_once("-----END EC PRIVATE KEY-----"));
    let Some((text, _)) = sec1 else {
        return SecretKey::from_pkcs8_pem(pem).map_err(|e| e.to_string());
    };
    let text: String = text.split_whitespace().collect();
    let der = STANDARD.decode(text).map_err(|e| e.to_string())?;
    SecretKey::from_sec1_der(&der).map_err(|e| e.to_string())
}

/// The public half as browsers and push services take it (base64url).
pub(super) fn public_half(key: &SecretKey) -> String {
    URL_SAFE_NO_PAD.encode(key.public_key().to_sec1_point(false).as_bytes())
}

/// The message as the body of the request, for the browser with these keys.
pub(super) fn seal(p256dh: &str, auth: &str, message: &[u8]) -> Result<Vec<u8>, String> {
    if message.len() > LONGEST {
        return Err(format!("{} bytes are too many", message.len()));
    }
    let browser = URL_SAFE_NO_PAD
        .decode(p256dh)
        .ok()
        .and_then(|key| PublicKey::from_sec1_bytes(&key).ok())
        .ok_or("the browser's key cannot be used")?;
    let secret: [u8; 16] = URL_SAFE_NO_PAD
        .decode(auth)
        .ok()
        .and_then(|secret| secret.try_into().ok())
        .ok_or("the browser's secret cannot be used")?;
    // A key pair and a salt of its own for every message.
    let once = SecretKey::try_generate().map_err(|e| e.to_string())?;
    let salt = <[u8; 16]>::try_generate().map_err(|e| e.to_string())?;
    // The 2 ends the text of the last record, zeros fill it up. The room for
    // all of it is made first: growing would leave a copy that is not wiped.
    let filled = (message.len() / BLOCK + 1) * BLOCK;
    let mut content = Zeroizing::new(Vec::<u8>::with_capacity(filled));
    content.extend_from_slice(message);
    content.push(2);
    content.resize(filled, 0);
    seal_with(&once, &salt, &browser, &secret, &content)
}

/// What is worked out on the way (`Zeroizing`) is wiped at the end, like the
/// key made for the message and the secret shared with the browser, which their
/// own types wipe.
fn seal_with(
    once: &SecretKey,
    salt: &[u8; 16],
    browser: &PublicKey,
    secret: &[u8; 16],
    content: &[u8],
) -> Result<Vec<u8>, String> {
    let ours = once.public_key().to_sec1_point(false);
    let theirs = browser.to_sec1_point(false);
    let mut shared = Zeroizing::new([0u8; 32]);
    once.diffie_hellman(browser)
        .extract::<Sha256>(Some(&secret[..]))
        .expand_multi_info(
            &[b"WebPush: info\0", theirs.as_bytes(), ours.as_bytes()],
            &mut shared[..],
        )
        .map_err(|e| e.to_string())?;
    let keys = Hkdf::<Sha256>::new(Some(&salt[..]), &shared[..]);
    let mut key = Zeroizing::new([0u8; 16]);
    let mut nonce = Zeroizing::new([0u8; 12]);
    keys.expand(b"Content-Encoding: aes128gcm\0", &mut key[..])
        .and_then(|()| keys.expand(b"Content-Encoding: nonce\0", &mut nonce[..]))
        .map_err(|e| e.to_string())?;
    // Lent to the cipher, not copied: a copy would not be wiped.
    let (key, nonce): (&[u8; 16], &[u8; 12]) = (&key, &nonce);
    let record = Aes128Gcm::new(key.into())
        .encrypt(nonce.into(), content)
        .map_err(|e| e.to_string())?;
    let sender = ours.as_bytes();
    Ok([
        &salt[..],
        &RECORD.to_be_bytes(),
        &[sender.len() as u8],
        sender,
        &record,
    ]
    .concat())
}

/// The `Authorization` header: a token for this push service, signed with the
/// installation's key, and the public half to check it with. `contact` is whom
/// the service may turn to.
pub(super) fn authorization(
    key: &SecretKey,
    service: &reqwest::Url,
    contact: &str,
    now: i64,
) -> Result<String, String> {
    let origin = service.origin();
    if !origin.is_tuple() {
        return Err("not a web address".to_string());
    }
    let claims = serde_json::json!({
        "aud": origin.ascii_serialization(),
        "sub": contact,
        "iat": now,
        "nbf": now,
        "exp": now + TOKEN_LIFE_S,
    });
    let token = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(r#"{"alg":"ES256","typ":"JWT"}"#),
        URL_SAFE_NO_PAD.encode(claims.to_string()),
    );
    let signature: Signature = SigningKey::from(key).sign(token.as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(signature.to_bytes());
    Ok(format!(
        "vapid t={token}.{signature}, k={}",
        public_half(key)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of RFC 8291 (section 5 and appendix A), byte for byte.
    #[test]
    fn the_example_of_the_standard_is_sealed_as_printed_there() {
        let bytes = |text: &str| URL_SAFE_NO_PAD.decode(text).unwrap();
        let once =
            SecretKey::from_slice(&bytes("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")).unwrap();
        let browser = PublicKey::from_sec1_bytes(&bytes(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        ))
        .unwrap();
        let sealed = seal_with(
            &once,
            &bytes("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap(),
            &browser,
            &bytes("BTBZMqHH6r4Tts7J_aSIgg").try_into().unwrap(),
            b"When I grow up, I want to be a watermelon\x02",
        )
        .unwrap();
        assert_eq!(
            URL_SAFE_NO_PAD.encode(sealed),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    /// `aud` is the origin of the push service (RFC 8292, section 2): with its
    /// port, unless that is the one its scheme stands for.
    #[test]
    fn a_token_is_made_out_to_the_origin_of_its_push_service() {
        let key = SecretKey::generate();
        let made_out_to = |address: &str| {
            let service = address.parse().unwrap();
            let header = authorization(&key, &service, "mailto:owner@example.com", 0)?;
            let claims = header.split('.').nth(1).unwrap();
            let claims = URL_SAFE_NO_PAD.decode(claims).unwrap();
            let claims: serde_json::Value = serde_json::from_slice(&claims).unwrap();
            Ok::<_, String>(claims["aud"].as_str().unwrap().to_string())
        };
        for (address, origin) in [
            ("https://push.example/send/id", "https://push.example"),
            ("https://push.example:443/send/id", "https://push.example"),
            (
                "https://push.example:8443/send/id",
                "https://push.example:8443",
            ),
            ("http://[fd12::7]:8080/id", "http://[fd12::7]:8080"),
        ] {
            assert_eq!(made_out_to(address).unwrap(), origin);
        }
        // Without its scheme this reads as an address of the scheme
        // "push.example".
        assert!(made_out_to("push.example:443/send/id").is_err());
    }

    /// What a damaged row of the device list, or too long a text, comes to.
    #[test]
    fn what_cannot_be_sealed_is_an_error() {
        let browser = public_half(&SecretKey::generate());
        let secret = URL_SAFE_NO_PAD.encode([7; 16]);
        assert!(seal(&browser, &secret, &[b'x'; LONGEST]).is_ok());
        assert!(seal(&browser, &secret, &[b'x'; LONGEST + 1]).is_err());
        assert!(seal("", &secret, b"text").is_err());
        assert!(seal(&browser[..40], &secret, b"text").is_err());
        assert!(seal(&browser, "", b"text").is_err());
        assert!(seal(&browser, &secret[..10], b"text").is_err());
    }
}
