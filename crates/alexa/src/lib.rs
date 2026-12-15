//! Alexa verification primitives. The HTTPS handler must fetch only validated
//! URLs with redirects disabled and bounded size/time, then call verify_signature
//! against the original body bytes before parsing or modifying playback state.
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use openssl::{
    hash::MessageDigest,
    sign::Verifier,
    ssl::SslFiletype,
    stack::Stack,
    x509::{
        X509, X509StoreContext,
        store::{X509Lookup, X509StoreBuilder},
    },
};
use serde_json::Value;
use url::Url;

pub fn certificate_url(input: &str) -> Result<Url> {
    let mut url = Url::parse(input)?;
    ensure!(url.scheme() == "https", "invalid certificate scheme");
    ensure!(
        url.host_str() == Some("s3.amazonaws.com"),
        "invalid certificate host"
    );
    ensure!(
        url.port_or_known_default() == Some(443),
        "invalid certificate port"
    );
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "credentials prohibited"
    );
    ensure!(url.query().is_none(), "certificate query prohibited");
    let path = url.path();
    ensure!(
        !path.contains('%') && !path.contains('\\'),
        "encoded certificate path prohibited"
    );
    let normalized = format!(
        "/{}",
        path.split('/')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("/")
    );
    ensure!(
        normalized.starts_with("/echo.api/"),
        "invalid certificate path"
    );
    url.set_path(&normalized);
    url.set_fragment(None);
    Ok(url)
}

#[derive(Debug)]
pub enum CertificateFailure {
    Pem,
    SigningIdentity,
    TrustStore,
    ChainConstruction,
    ChainUntrusted(&'static str),
    SigningKey,
    SignatureEncoding,
    SignatureMismatch,
}

/// Trust roots come from the host's maintained CA bundle. No downloaded
/// certificate becomes a trust anchor. OpenSSL validates validity dates too.
pub fn verify_signature(
    pem: &[u8],
    signature: &str,
    body: &[u8],
) -> std::result::Result<(), CertificateFailure> {
    if pem.len() > 64 * 1024 || body.len() > 256 * 1024 {
        return Err(CertificateFailure::Pem);
    }
    let certificates = X509::stack_from_pem(pem).map_err(|_| CertificateFailure::Pem)?;
    let Some(leaf) = certificates.first() else {
        return Err(CertificateFailure::Pem);
    };
    let names = leaf
        .subject_alt_names()
        .ok_or(CertificateFailure::SigningIdentity)?;
    if !names
        .iter()
        .any(|name| name.dnsname() == Some("echo-api.amazon.com"))
    {
        return Err(CertificateFailure::SigningIdentity);
    }
    let locations = openssl_probe::probe();
    let mut roots = X509StoreBuilder::new().map_err(|_| CertificateFailure::TrustStore)?;
    let mut loaded_roots = false;
    if let Some(file) = locations.cert_file {
        let lookup = roots
            .add_lookup(X509Lookup::file())
            .map_err(|_| CertificateFailure::TrustStore)?;
        lookup
            .load_cert_file(&file, SslFiletype::PEM)
            .map_err(|_| CertificateFailure::TrustStore)?;
        loaded_roots = true;
    }
    for directory in locations.cert_dir {
        let lookup = roots
            .add_lookup(X509Lookup::hash_dir())
            .map_err(|_| CertificateFailure::TrustStore)?;
        lookup
            .add_dir(&directory.to_string_lossy(), SslFiletype::PEM)
            .map_err(|_| CertificateFailure::TrustStore)?;
        loaded_roots = true;
    }
    if !loaded_roots {
        roots
            .set_default_paths()
            .map_err(|_| CertificateFailure::TrustStore)?;
    }
    let roots = roots.build();
    let mut chain = Stack::new().map_err(|_| CertificateFailure::ChainConstruction)?;
    for certificate in certificates.iter().skip(1) {
        chain
            .push(certificate.clone())
            .map_err(|_| CertificateFailure::ChainConstruction)?;
    }
    let mut context = X509StoreContext::new().map_err(|_| CertificateFailure::ChainConstruction)?;
    let trusted = context
        .init(&roots, leaf, &chain, |ctx| ctx.verify_cert())
        .map_err(|_| CertificateFailure::ChainConstruction)?;
    if !trusted {
        return Err(CertificateFailure::ChainUntrusted(
            context.error().error_string(),
        ));
    }
    let key = leaf
        .public_key()
        .map_err(|_| CertificateFailure::SigningKey)?;
    if key.rsa().is_err() {
        return Err(CertificateFailure::SigningKey);
    }
    let signature = STANDARD
        .decode(signature)
        .map_err(|_| CertificateFailure::SignatureEncoding)?;
    let mut verifier =
        Verifier::new(MessageDigest::sha256(), &key).map_err(|_| CertificateFailure::SigningKey)?;
    verifier
        .update(body)
        .map_err(|_| CertificateFailure::SigningKey)?;
    if !verifier
        .verify(&signature)
        .map_err(|_| CertificateFailure::SignatureMismatch)?
    {
        return Err(CertificateFailure::SignatureMismatch);
    }
    Ok(())
}

/// Call only after signature verification. No unverified identifiers may be
/// enrolled, logged, or used to load playback state.
pub fn validate_envelope(body: &[u8], skill_id: &str, now: i64) -> Result<Value> {
    ensure!(!skill_id.is_empty(), "skill ID required");
    let value: Value = serde_json::from_slice(body)?;
    let application = value
        .pointer("/context/System/application/applicationId")
        .or_else(|| value.pointer("/session/application/applicationId"))
        .and_then(Value::as_str);
    ensure!(application == Some(skill_id), "wrong skill");
    if let Some(session_id) = value.pointer("/session/application/applicationId") {
        ensure!(session_id.as_str() == Some(skill_id), "wrong session skill");
    }
    let timestamp = value
        .pointer("/request/timestamp")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("missing timestamp"))?;
    let timestamp = chrono::DateTime::parse_from_rfc3339(timestamp)?.timestamp();
    ensure!(now.abs_diff(timestamp) <= 150, "expired request");
    for path in [
        "/request/requestId",
        "/context/System/user/userId",
        "/context/System/device/deviceId",
    ] {
        ensure!(
            value
                .pointer(path)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty()),
            "missing request identity"
        );
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_ssrf_urls() {
        for url in [
            "http://s3.amazonaws.com/echo.api/a",
            "https://evil.example/echo.api/a",
            "https://s3.amazonaws.com:444/echo.api/a",
            "https://s3.amazonaws.com/echo.api/../../bad",
            "https://user@s3.amazonaws.com/echo.api/a",
            "https://s3.amazonaws.com/echo.api/%2fsecret",
        ] {
            assert!(certificate_url(url).is_err(), "{url}");
        }
        assert!(certificate_url("https://s3.amazonaws.com/echo.api/../echo.api/cert.pem").is_ok());
    }
    #[test]
    fn rejects_empty_or_invalid_certificates() {
        assert!(verify_signature(b"", "", b"{}").is_err());
        assert!(verify_signature(b"not a certificate", "bad", b"{}").is_err());
    }
}

pub mod authenticator;

#[cfg(test)]
mod envelope_tests {
    use super::*;
    fn fixture() -> Value {
        serde_json::json!({
            "version":"1.0",
            "context":{"System":{
                "application":{"applicationId":"amzn1.ask.skill.test"},
                "user":{"userId":"test-user"},"device":{"deviceId":"test-device"}}},
            "request":{"type":"LaunchRequest","requestId":"test-request","timestamp":"2026-01-01T00:00:00Z"}
        })
    }
    #[test]
    fn timestamp_boundaries_and_skill_rejection() {
        let body = serde_json::to_vec(&fixture()).unwrap();
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .timestamp();
        assert!(validate_envelope(&body, "amzn1.ask.skill.test", now + 150).is_ok());
        assert!(validate_envelope(&body, "amzn1.ask.skill.test", now + 151).is_err());
        assert!(validate_envelope(&body, "amzn1.ask.skill.test", now - 151).is_err());
        assert!(validate_envelope(&body, "amzn1.ask.skill.other", now).is_err());
        let mut value = fixture();
        value["session"] = serde_json::json!({"application":{"applicationId":"wrong"}});
        assert!(
            validate_envelope(
                &serde_json::to_vec(&value).unwrap(),
                "amzn1.ask.skill.test",
                now
            )
            .is_err()
        );
    }
}
pub mod dispatch;

mod duration;
