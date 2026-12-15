use crate::{CertificateFailure, certificate_url, validate_envelope, verify_signature};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

struct Cached {
    pem: Vec<u8>,
    inserted: Instant,
}
struct Cache {
    certificates: HashMap<String, Cached>,
    last_fetch: Option<Instant>,
}

#[derive(Debug)]
pub enum FailureStage {
    InputLimit,
    CertificateUrl,
    CertificateFetch,
    CertificateVerification {
        reason: CertificateFailure,
        cert_path: String,
    },
    EnvelopeValidation,
    Busy,
}

pub struct Authenticator {
    client: reqwest::Client,
    cache: Mutex<Cache>,
    skill_id: String,
}

impl Authenticator {
    pub fn new(skill_id: String) -> Result<Self> {
        ensure!(
            skill_id.starts_with("amzn1.ask.skill."),
            "invalid skill ID configuration"
        );
        let client = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(4))
            .pool_max_idle_per_host(1)
            .build()?;
        Ok(Self {
            client,
            skill_id,
            cache: Mutex::new(Cache {
                certificates: HashMap::new(),
                last_fetch: None,
            }),
        })
    }

    pub async fn authenticate(
        &self,
        cert_url: &str,
        signature: &str,
        body: &[u8],
        now: i64,
    ) -> std::result::Result<Value, FailureStage> {
        if cert_url.len() > 2048 || signature.len() > 2048 || body.len() > 256 * 1024 {
            return Err(FailureStage::InputLimit);
        }
        let url = certificate_url(cert_url).map_err(|_| FailureStage::CertificateUrl)?;
        let cert_path = url.path().to_owned();
        let key = url.as_str().to_owned();
        // ponytail: one certificate fetch at a time; a personal skill has tiny
        // throughput. try_lock prevents an attacker building an unbounded queue.
        let mut cache = self.cache.try_lock().map_err(|_| FailureStage::Busy)?;
        cache
            .certificates
            .retain(|_, c| c.inserted.elapsed() < Duration::from_secs(3600));
        if let Some(cached) = cache.certificates.get(&key) {
            verify_signature(&cached.pem, signature, body).map_err(|reason| {
                FailureStage::CertificateVerification {
                    reason,
                    cert_path: cert_path.clone(),
                }
            })?;
        } else {
            if !cache
                .last_fetch
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
            {
                return Err(FailureStage::CertificateFetch);
            }
            cache.last_fetch = Some(Instant::now());
            let mut response = self
                .client
                .get(url)
                .send()
                .await
                .map_err(|_| FailureStage::CertificateFetch)?;
            if !response.status().is_success()
                || response.content_length().is_some_and(|n| n > 65536)
            {
                return Err(FailureStage::CertificateFetch);
            }
            let mut pem = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| FailureStage::CertificateFetch)?
            {
                if pem.len() + chunk.len() > 65536 {
                    return Err(FailureStage::CertificateFetch);
                }
                pem.extend_from_slice(&chunk);
            }
            verify_signature(&pem, signature, body).map_err(|reason| {
                FailureStage::CertificateVerification {
                    reason,
                    cert_path: cert_path.clone(),
                }
            })?;
            if cache.certificates.len() >= 4 {
                cache.certificates.clear();
            }
            cache.certificates.insert(
                key,
                Cached {
                    pem,
                    inserted: Instant::now(),
                },
            );
        }
        drop(cache);
        validate_envelope(body, &self.skill_id, now).map_err(|_| FailureStage::EnvelopeValidation)
    }
}
