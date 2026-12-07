//! HTTP signature and body-integrity boundary for inbox requests.
use anyhow::{anyhow, ensure, Context};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{DateTime, Utc};
use dioxus::server::axum::http::{
    header::{DATE, HOST},
    HeaderMap, Method, Uri,
};
use http_signature_normalization::verify::{Algorithm, DeprecatedAlgorithm, Unverified};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::{
    pkcs1::DecodeRsaPrivateKey,
    pkcs1v15::{SigningKey, VerifyingKey},
    traits::PublicKeyParts,
    PrivateKey, PublicKey,
};
use sha2::{Digest, Sha256};
use signature::{SignatureEncoding, Signer, Verifier};
use std::time::Duration;
use subtle::ConstantTimeEq;

fn config(method: &Method) -> http_signature_normalization_http::Config {
    let mut config = http_signature_normalization::Config::new()
        .mastodon_compat()
        .require_header("(request-target)")
        .set_expiration(Duration::from_secs(300));
    if *method == Method::POST {
        config = config.require_digest();
    }
    http_signature_normalization_http::Config { config }
}
fn single<'a>(headers: &'a HeaderMap, name: &str) -> anyhow::Result<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next().context("missing required HTTP header")?;
    ensure!(values.next().is_none(), "duplicate security header");
    Ok(value.to_str()?)
}

fn signed_metadata(headers: &HeaderMap) -> anyhow::Result<()> {
    ensure!(
        headers.get("authorization").is_none(),
        "authorization signature is unsupported"
    );
    single(headers, "signature")?;
    single(headers, "host")?;
    let date = DateTime::parse_from_rfc2822(single(headers, "date")?)?.with_timezone(&Utc);
    let skew = (Utc::now() - date).num_seconds();
    ensure!(
        (-60..=300).contains(&skew),
        "signature date outside accepted window"
    );
    Ok(())
}

pub(super) fn prepare_public_get(
    headers: &HeaderMap,
    method: &Method,
    uri: &Uri,
) -> anyhow::Result<Unverified> {
    ensure!(
        matches!(*method, Method::GET | Method::HEAD),
        "expected GET or HEAD"
    );
    signed_metadata(headers)?;
    checked(headers, method, uri)
}
/// Check body digest and the signed-header list before resolving an actor key.
pub fn prepare(
    headers: &HeaderMap,
    method: &Method,
    uri: &Uri,
    body: &[u8],
) -> anyhow::Result<Unverified> {
    ensure!(*method == Method::POST, "inbox only accepts POST");
    signed_metadata(headers)?;

    let digest = single(headers, "digest")?;
    let mut sha = None;
    for part in digest.split(',') {
        let (algorithm, value) = part.trim().split_once('=').context("invalid Digest")?;
        if algorithm.eq_ignore_ascii_case("sha-256") {
            ensure!(sha.is_none(), "duplicate SHA-256 digest");
            sha = Some(STANDARD.decode(value.trim())?);
        }
    }
    let supplied = sha.context("missing SHA-256 digest")?;
    let computed = Sha256::digest(body);
    ensure!(
        supplied.len() == computed.len() && bool::from(supplied.ct_eq(computed.as_slice())),
        "body digest mismatch"
    );
    checked(headers, method, uri)
}

fn checked(headers: &HeaderMap, method: &Method, uri: &Uri) -> anyhow::Result<Unverified> {
    let checked = config(method)
        .begin_verify(method, uri.path_and_query(), headers.clone())
        .map_err(|e| anyhow!(e.to_string()))?;
    ensure!(
        matches!(
            checked.algorithm(),
            None | Some(Algorithm::Hs2019)
                | Some(Algorithm::Deprecated(DeprecatedAlgorithm::RsaSha256))
        ),
        "unsupported signature algorithm"
    );
    Ok(checked)
}
/// The fetched actor document must advertise precisely this key ID and owner.
pub fn verify(signature: &Unverified, key_id: &str, public_key_pem: &str) -> anyhow::Result<()> {
    ensure!(
        signature.key_id() == key_id,
        "signature key id differs from actor key"
    );
    let key = PublicKey::from_public_key_pem(public_key_pem)?;
    ensure!(
        (2048..=8192).contains(&key.n().bit_width()),
        "invalid RSA key size"
    );
    let bytes = STANDARD.decode(signature.signature())?;
    let verifier = VerifyingKey::<Sha256>::new(key);
    let rsa_sig = rsa::pkcs1v15::Signature::try_from(bytes.as_slice())?;
    ensure!(
        verifier
            .verify(signature.signing_string().as_bytes(), &rsa_sig)
            .is_ok(),
        "invalid HTTP signature"
    );
    Ok(())
}
pub fn sign(
    method: &Method,
    uri: &Uri,
    headers: &mut HeaderMap,
    body: &[u8],
    key_id: &str,
    private_key_pem: &str,
) -> anyhow::Result<()> {
    ensure!(
        *method == Method::POST || (*method == Method::GET && body.is_empty()),
        "unsupported federation request"
    );
    if !headers.contains_key(HOST) {
        headers.insert(
            HOST,
            uri.authority()
                .context("missing delivery authority")?
                .as_str()
                .parse()?,
        );
    }
    headers.insert(
        DATE,
        Utc::now()
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string()
            .parse()?,
    );
    if *method == Method::POST {
        headers.insert(
            "digest",
            format!("SHA-256={}", STANDARD.encode(Sha256::digest(body))).parse()?,
        );
    }

    let unsigned = config(method)
        .begin_sign(method, uri.path_and_query(), headers.clone())
        .map_err(|e| anyhow!(e.to_string()))?;
    // 이관은 Misskey 키를 원본 바이트(PKCS#1)로 보존하므로 두 컨테이너를 순서대로 시도한다.
    let private_key = PrivateKey::from_pkcs8_pem(private_key_pem)
        .or_else(|_| PrivateKey::from_pkcs1_pem(private_key_pem))?;
    let key = SigningKey::<Sha256>::new(private_key);
    let signed = unsigned.sign(key_id.to_owned(), |text| -> anyhow::Result<String> {
        Ok(STANDARD.encode(key.sign(text.as_bytes()).to_bytes()))
    })?;
    headers.insert("signature", signed.signed.signature_header().parse()?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs1::EncodeRsaPrivateKey;
    use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
    use rsa::Generate;
    #[test]
    fn pkcs1_imported_keys_round_trip() {
        let key = rsa::PrivateKey::generate();
        let pkcs1 = key.to_pkcs1_pem(LineEnding::LF).unwrap();
        assert!(pkcs1.contains("BEGIN RSA PRIVATE KEY"));
        let public = key
            .to_public_key()
            .to_public_key_pem(LineEnding::LF)
            .unwrap();
        let uri: Uri = "https://example.org/inbox".parse().unwrap();
        let mut headers = HeaderMap::new();
        sign(
            &Method::POST,
            &uri,
            &mut headers,
            b"{}",
            "https://sender.example/actor#main-key",
            &pkcs1,
        )
        .unwrap();
        let checked = prepare(&headers, &Method::POST, &uri, b"{}").unwrap();
        verify(&checked, "https://sender.example/actor#main-key", &public).unwrap();
    }

    #[test]
    fn digest_must_be_signed() {
        let key = rsa::PrivateKey::generate();
        let private = key.to_pkcs8_pem(LineEnding::LF).unwrap();
        let public = key
            .to_public_key()
            .to_public_key_pem(LineEnding::LF)
            .unwrap();
        let uri: Uri = "https://example.org/inbox".parse().unwrap();
        let mut headers = HeaderMap::new();
        sign(
            &Method::POST,
            &uri,
            &mut headers,
            b"{}",
            "https://sender.example/actor#main-key",
            &private,
        )
        .unwrap();

        let checked = prepare(&headers, &Method::POST, &uri, b"{}").unwrap();
        verify(&checked, "https://sender.example/actor#main-key", &public).unwrap();
        assert!(prepare(&headers, &Method::POST, &uri, b"{ }").is_err());
        assert!(verify(&checked, "https://victim.example/actor#main-key", &public).is_err());

        let actor_uri = "https://sender.example/actor".parse().unwrap();
        let mut person: super::super::actor::Person = serde_json::from_value(serde_json::json!({
            "id":actor_uri, "type":"Person", "preferredUsername":"sender",
            "inbox":"https://sender.example/inbox",
            "publicKey":{"id":"https://sender.example/actor#main-key", "owner":actor_uri, "publicKeyPem":public}
        })).unwrap();
        super::super::actor::verify_person(&person, &actor_uri).unwrap();
        person.public_key.owner = "https://victim.example/actor".parse().unwrap();
        assert!(super::super::actor::verify_person(&person, &actor_uri).is_err());
        person.public_key.owner = actor_uri.clone();
        person.public_key.id = "https://victim.example/actor#main-key".into();
        assert!(super::super::actor::verify_person(&person, &actor_uri).is_err());

        // A valid signature over an omitted digest is insufficient, even when
        // the attacker adds the correct unsigned Digest header afterward.
        let mut unsigned = HeaderMap::new();
        unsigned.insert(HOST, "example.org".parse().unwrap());
        unsigned.insert(
            DATE,
            Utc::now()
                .format("%a, %d %b %Y %H:%M:%S GMT")
                .to_string()
                .parse()
                .unwrap(),
        );
        let loose = http_signature_normalization_http::Config {
            config: http_signature_normalization::Config::new()
                .mastodon_compat()
                .require_header("(request-target)"),
        };

        let sig = loose
            .begin_sign(&Method::POST, uri.path_and_query(), unsigned.clone())
            .unwrap()
            .sign(
                "https://sender.example/actor#main-key".into(),
                |data| -> anyhow::Result<String> {
                    Ok(STANDARD.encode(
                        SigningKey::<Sha256>::new(key.clone())
                            .sign(data.as_bytes())
                            .to_bytes(),
                    ))
                },
            )
            .unwrap();
        unsigned.insert("signature", sig.signed.signature_header().parse().unwrap());
        unsigned.insert(
            "digest",
            format!("SHA-256={}", STANDARD.encode(Sha256::digest(b"{}")))
                .parse()
                .unwrap(),
        );
        assert!(prepare(&unsigned, &Method::POST, &uri, b"{}").is_err());
    }
}
