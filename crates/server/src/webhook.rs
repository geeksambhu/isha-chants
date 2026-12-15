use crate::App;
use axum::{
    Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use isha_alexa::{authenticator::Authenticator, dispatch::dispatch};
use isha_catalog::Track;
use isha_playback::store::{Store, identity_hash};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

pub struct Alexa {
    auth: Authenticator,
    store: Mutex<Store>,
    allowed: HashSet<String>,
    log_unallowed_hashes: bool,
    pub tracks: Vec<Track>,
    public_url: String,
    in_flight: Arc<tokio::sync::Semaphore>,
}
impl Alexa {
    pub fn from_environment() -> anyhow::Result<Self> {
        let public = url::Url::parse(&std::env::var("PUBLIC_URL")?)?;
        anyhow::ensure!(
            public.scheme() == "https"
                && public.port_or_known_default() == Some(443)
                && public.host_str().is_some()
                && public.username().is_empty()
                && public.password().is_none()
                && public.query().is_none()
                && public.fragment().is_none()
                && public.path() == "/",
            "invalid public origin"
        );
        let allowed: HashSet<String> = std::env::var("ALEXA_USER_HASHES")?
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        anyhow::ensure!(
            !allowed.is_empty()
                && allowed
                    .iter()
                    .all(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
            "user hash allowlist required"
        );
        let tracks = serde_json::from_slice(&std::fs::read(std::env::var("CATALOG_PATH")?)?)?;
        Ok(Self {
            auth: Authenticator::new(std::env::var("ALEXA_SKILL_ID")?)?,
            store: Mutex::new(Store::open(std::env::var("DATABASE_PATH")?)?),
            allowed,
            log_unallowed_hashes: std::env::var("ALEXA_ENROLLMENT_MODE")
                .is_ok_and(|mode| mode == "hash-only"),
            tracks,
            public_url: public.as_str().trim_end_matches('/').to_owned(),
            in_flight: Arc::new(tokio::sync::Semaphore::new(8)),
        })
    }
}

pub async fn ready(State(app): State<Arc<App>>) -> StatusCode {
    let Some(alexa) = &app.alexa else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    if alexa.tracks.is_empty() || app.recordings.is_empty() {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    for track in &alexa.tracks {
        let Some(recording) = app.recordings.get(&track.id) else {
            return StatusCode::SERVICE_UNAVAILABLE;
        };
        if !tokio::fs::metadata(app.root.join(&recording.file))
            .await
            .is_ok_and(|m| m.is_file() && m.len() > 0)
        {
            return StatusCode::SERVICE_UNAVAILABLE;
        }
    }
    StatusCode::OK
}

pub async fn handle(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(alexa) = &app.alexa else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(permit) = alexa.in_flight.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let header = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let (Some(cert), Some(signature)) = (header("signaturecertchainurl"), header("signature-256"))
    else {
        tracing::warn!("Alexa request rejected: signature headers missing");
        return StatusCode::BAD_REQUEST.into_response();
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let envelope = match alexa.auth.authenticate(cert, signature, &body, now).await {
        Ok(envelope) => envelope,
        Err(stage) => {
            // Never log the body, certificate URL, signature, or raw account/device IDs.
            tracing::warn!(?stage, "Alexa request rejected during validation");
            return StatusCode::BAD_REQUEST.into_response();
        }
    };
    let user = envelope["context"]["System"]["user"]["userId"]
        .as_str()
        .unwrap_or("");
    let user_hash = identity_hash(user);
    if !alexa.allowed.contains(&user_hash) {
        if alexa.log_unallowed_hashes {
            tracing::warn!(alexa_user_hash = %user_hash, "Authenticated Alexa user needs allowlist enrollment");
        }
        return StatusCode::FORBIDDEN.into_response();
    }
    let request_type = envelope["request"]["type"]
        .as_str()
        .unwrap_or("unknown")
        .to_owned();
    let intent_name = envelope["request"]["intent"]["name"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    // SQLite and crypto work remain bounded; database transactions run off the
    // Tokio event loop and roll back if URL generation or dispatch fails.
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let _permit = permit;
        let alexa = app
            .alexa
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing configuration"))?;
        let user = envelope["context"]["System"]["user"]["userId"]
            .as_str()
            .unwrap_or("");
        let device = envelope["context"]["System"]["device"]["deviceId"]
            .as_str()
            .unwrap_or("");
        let request = envelope["request"]["requestId"].as_str().unwrap_or("");
        let mut store = alexa
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("database lock unavailable"))?;
        store.transition(user, device, request, now, |state| {
            dispatch(&envelope, state, &alexa.tracks, |track| {
                let catalog_track = alexa
                    .tracks
                    .iter()
                    .find(|t| t.id == track)
                    .ok_or_else(|| anyhow::anyhow!("unknown recording"))?;
                anyhow::ensure!(
                    matches!(
                        catalog_track.permission,
                        isha_catalog::Permission::PersonalDownload { .. }
                            | isha_catalog::Permission::LocalImport { .. }
                    ),
                    "local playback permission unverified"
                );
                let recording = app
                    .recordings
                    .get(track)
                    .ok_or_else(|| anyhow::anyhow!("recording unavailable"))?;
                let path = std::fs::canonicalize(app.root.join(&recording.file))?;
                anyhow::ensure!(
                    path.starts_with(&app.root) && path.is_file(),
                    "recording unavailable"
                );
                let expires = now + 7 * 24 * 3600;
                let signature = app.signer.sign(track, expires)?;
                Ok(format!(
                    "{}/audio/{track}?expires={expires}&signature={signature}",
                    alexa.public_url
                ))
            })
        })
    })
    .await;
    match result {
        Ok(Ok(response)) => {
            let directives: Vec<&str> = response["response"]["directives"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|directive| directive["type"].as_str())
                .collect();
            tracing::info!(
                request_type,
                intent_name,
                directives = ?directives,
                "Alexa response generated"
            );
            Json(response).into_response()
        }
        _ => {
            tracing::warn!(request_type, intent_name, "Alexa transaction failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}
