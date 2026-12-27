//! One message to one device: encrypted for its browser alone (RFC 8291) and signed with this
//! server's key (RFC 8292), so the push service in the middle can neither read nor forge it.

use aws_lc_rs::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::agreement::{ECDH_P256, PrivateKey, UnparsedPublicKey, agree};
use aws_lc_rs::hkdf::{HKDF_SHA256, KeyType, Prk, Salt};
use aws_lc_rs::rand::{SystemRandom, fill};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::Timestamp;
use serde_json::json;
use slovar_kit::{App, Error, Result, Settings};
use std::time::Duration;

/// Still unread after this long, it is no use: the push service drops it.
const KEPT_SECONDS: u32 = 4 * 60 * 60;
/// One message is one record; the size only has to be larger than it.
const RECORD: u32 = 4096;

pub struct Device<'a> {
    pub endpoint: &'a str,
    pub p256dh: &'a str,
    pub auth: &'a str,
}

/// Delivers it; `false` when the push service says the device is gone.
pub async fn send(app: &App, settings: &Settings, device: &Device<'_>, payload: &str) -> Result<bool> {
    let request = if let Some(tests) = &settings.push_url {
        app.web.post(tests).json(&json!({"endpoint": device.endpoint, "payload": payload}))
    } else {
        let sealed = seal(device, payload.as_bytes())?;
        app.web
            .post(device.endpoint)
            .header("content-encoding", "aes128gcm")
            .header("content-type", "application/octet-stream")
            .header("ttl", KEPT_SECONDS)
            .header("authorization", signature(settings, device.endpoint)?)
            .body(sealed)
    };
    let answer = request.timeout(Duration::from_secs(10)).send().await.map_err(reqwest::Error::without_url)?;
    match answer.status().as_u16() {
        404 | 410 => Ok(false),
        200..=299 => Ok(true),
        status => Err(Error::internal(format!("the push service answered {status}"))),
    }
}

fn wrong(what: &'static str) -> impl Fn(aws_lc_rs::error::Unspecified) -> Error {
    move |_| Error::internal(what)
}

fn decoded(text: &str) -> Result<Vec<u8>> {
    // Browsers leave the padding out; some libraries put it in.
    URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).map_err(Error::internal)
}

fn seal(device: &Device<'_>, message: &[u8]) -> Result<Vec<u8>> {
    let mut salt = [0; 16];
    fill(&mut salt).map_err(wrong("no randomness"))?;
    let key = PrivateKey::generate(&ECDH_P256).map_err(wrong("no key"))?;
    seal_with(device, message, salt, &key)
}

struct Bytes(usize);
impl KeyType for Bytes {
    fn len(&self) -> usize {
        self.0
    }
}

/// `length` bytes out of a secret, for one use named by `info`.
fn drawn(secret: &Prk, info: &[&[u8]], length: usize) -> Result<Vec<u8>> {
    let mut out = vec![0; length];
    let drawn = secret.expand(info, Bytes(length)).and_then(|okm| okm.fill(&mut out));
    drawn.map_err(wrong("no key drawn"))?;
    Ok(out)
}

fn seal_with(device: &Device<'_>, message: &[u8], salt: [u8; 16], key: &PrivateKey) -> Result<Vec<u8>> {
    let (theirs, auth) = (decoded(device.p256dh)?, decoded(device.auth)?);
    let ours = key.compute_public_key().map_err(wrong("no public key"))?;
    let ours = ours.as_ref();
    let refused = || Error::internal("the device's key is wrong");
    let shared = agree(key, UnparsedPublicKey::new(&ECDH_P256, &theirs), refused(), |shared| {
        Ok(Salt::new(HKDF_SHA256, &auth).extract(shared))
    })?;
    let secret = drawn(&shared, &[b"WebPush: info\0", &theirs, ours], 32)?;
    let secret = Salt::new(HKDF_SHA256, &salt).extract(&secret);
    let key = drawn(&secret, &[b"Content-Encoding: aes128gcm\0"], 16)?;
    let nonce = drawn(&secret, &[b"Content-Encoding: nonce\0"], 12)?;

    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key).map_err(wrong("no cipher"))?);
    let nonce = Nonce::try_assume_unique_for_key(&nonce).map_err(wrong("no nonce"))?;
    // 2 marks the last record.
    let mut record = [message, &[2]].concat();
    key.seal_in_place_append_tag(nonce, Aad::empty(), &mut record).map_err(wrong("not sealed"))?;

    let mut body = Vec::with_capacity(21 + ours.len() + record.len());
    body.extend(salt);
    body.extend(RECORD.to_be_bytes());
    body.push(ours.len() as u8);
    body.extend(ours);
    body.extend(record);
    Ok(body)
}

/// Who sends it, for the push service: a token for its origin, good for half a day.
fn signature(settings: &Settings, endpoint: &str) -> Result<String> {
    let (public, private) = settings
        .vapid_public_key
        .as_deref()
        .zip(settings.vapid_private_key.as_deref())
        .ok_or_else(super::unavailable)?;
    let origin = reqwest::Url::parse(endpoint).map_err(Error::internal)?.origin().ascii_serialization();
    let claims = json!({
        "aud": origin,
        "exp": Timestamp::now().as_second() + 12 * 3600,
        "sub": settings.vapid_subject,
    });
    let part = |value: serde_json::Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let said = format!("{}.{}", part(json!({"typ": "JWT", "alg": "ES256"})), part(claims));
    let key = EcdsaKeyPair::from_private_key_and_public_key(
        &ECDSA_P256_SHA256_FIXED_SIGNING,
        &decoded(private)?,
        &decoded(public)?,
    )
    .map_err(|_| Error::internal("the VAPID keys are not a pair"))?;
    let signed = key.sign(&SystemRandom::new(), said.as_bytes()).map_err(wrong("not signed"))?;
    Ok(format!("vapid t={said}.{}, k={public}", URL_SAFE_NO_PAD.encode(signed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of RFC 8291, Appendix A, byte for byte.
    #[test]
    fn a_message_is_sealed_as_the_standard_says() {
        let device = Device {
            endpoint: "https://push.example.net/push/JzLQ3raZJfFBR0aqvOMsLrt54w4rJUsV",
            p256dh: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
            auth: "BTBZMqHH6r4Tts7J_aSIgg",
        };
        let key = decoded("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw").expect("a key");
        let key = PrivateKey::from_private_key(&ECDH_P256, &key).expect("a key");
        let salt = decoded("DGv6ra1nlYgDCS1FRnbzlw").expect("a salt").try_into().expect("16 bytes");
        let sealed = seal_with(&device, b"When I grow up, I want to be a watermelon", salt, &key).expect("sealed");
        assert_eq!(
            URL_SAFE_NO_PAD.encode(sealed),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6Tlz\
            AC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }
}
