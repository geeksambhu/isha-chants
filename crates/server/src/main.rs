mod webhook;
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use isha_media::{MediaSigner, byte_range};
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

#[derive(Deserialize)]
struct Recording {
    file: PathBuf,
    content_type: String,
}
struct App {
    root: PathBuf,
    recordings: HashMap<String, Recording>,
    signer: MediaSigner,
    alexa: Option<webhook::Alexa>,
    web_credentials: Option<(String, String)>,
}
#[derive(Deserialize)]
struct Access {
    expires: i64,
    signature: String,
    download: Option<bool>,
}

async fn audio(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    Query(access): Query<Access>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    if app
        .signer
        .verify(&id, access.expires, &access.signature, now)
        .is_err()
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(recording) = app.recordings.get(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(path) = tokio::fs::canonicalize(app.root.join(&recording.file)).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !path.starts_with(&app.root) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(mut file) = tokio::fs::File::open(path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(metadata) = file.metadata().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if !metadata.is_file() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let size = metadata.len();
    let mut status = StatusCode::OK;
    let mut start = 0;
    let mut length = size;
    let mut content_range = None;
    // RFC Range applies to GET; HEAD returns the full representation headers.
    if method == Method::GET
        && let Some(range) = headers.get(header::RANGE)
    {
        match range.to_str().ok().and_then(|s| byte_range(s, size).ok()) {
            Some(range) => {
                start = range.start;
                length = range.end - range.start + 1;
                status = StatusCode::PARTIAL_CONTENT;
                content_range = Some(format!("bytes {}-{}/{size}", range.start, range.end));
            }
            None => {
                return (
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [(header::CONTENT_RANGE, format!("bytes */{size}"))],
                )
                    .into_response();
            }
        }
    }
    if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from_stream(ReaderStream::with_capacity(file.take(length), 64 * 1024))
    };
    let mut response = Response::builder()
        .status(status)
        .header(header::CONTENT_LENGTH, length.to_string())
        .header(header::CONTENT_TYPE, &recording.content_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, no-store")
        .header("x-content-type-options", "nosniff");
    if access.download.unwrap_or(false) {
        let extension = match recording.content_type.as_str() {
            "audio/mpeg" => "mp3",
            "audio/mp4" => "m4a",
            "audio/aac" => "aac",
            _ => return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response(),
        };
        response = response.header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{id}.{extension}\""),
        );
    }
    if let Some(value) = content_range {
        response = response.header(header::CONTENT_RANGE, value);
    }
    response
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn web_index() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        include_str!("../web/index.html"),
    )
}

async fn web_css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../web/site.css"),
    )
}

async fn web_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../web/app.js"),
    )
}

async fn web_wasm() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/wasm")],
        include_bytes!("../web/playback.wasm").as_slice(),
    )
}

fn same_bytes(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0_u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn web_authorized(headers: &HeaderMap, credentials: Option<&(String, String)>) -> bool {
    credentials.is_none_or(|(username, password)| {
        headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Basic "))
            .and_then(|value| base64::engine::general_purpose::STANDARD.decode(value).ok())
            .is_some_and(|credentials| {
                let expected = format!("{username}:{password}");
                same_bytes(&credentials, expected.as_bytes())
            })
    })
}

async fn web_catalog(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let Some(alexa) = &app.alexa else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let authorized = web_authorized(&headers, app.web_credentials.as_ref());
    if !authorized {
        return Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .header(
                header::WWW_AUTHENTICATE,
                "Basic realm=\"Isha Chants player\", charset=\"UTF-8\"",
            )
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let tracks: Vec<_> = alexa
        .tracks
        .iter()
        .filter_map(|track| {
            let recording = app.recordings.get(&track.id)?;
            let expires = now + 60 * 60;
            let signature = app.signer.sign(&track.id, expires).ok()?;
            let (description, source_url) = official_details(&track.title);
            Some(serde_json::json!({
                "id": track.id,
                "title": track.title,
                "album": track.album,
                "version": track.version,
                "durationMs": track.duration_ms,
                "contentType": recording.content_type,
                "audioUrl": format!("/audio/{}?expires={expires}&signature={signature}", track.id),
                "downloadUrl": format!("/audio/{}?expires={expires}&signature={signature}&download=true", track.id),
                "description": description,
                "sourceUrl": source_url,
            }))
        })
        .collect();
    Json(tracks).into_response()
}

fn official_details(title: &str) -> (&'static str, &'static str) {
    const VAIRAGYA: &str = "https://isha.sadhguru.org/en/blog/article/mystic-chants-vairagya";
    let description = match title {
        "Nirvana Shatakam" => {
            "An Adi Shankara composition that Isha describes as embodying the essence of Vairagya."
        }
        "Guru Paduka Stotram" => {
            "A devotional tribute expressing gratitude and praise for the Guru's sandals."
        }
        "Brahmananda Swarupa" | "Brahmananda Swaroopa" => {
            "A consecrated mantra that Isha describes as invoking stillness."
        }
        "Aum Namah Shivaya" => {
            "A powerful arrangement of sounds, described by Isha as the Maha Mantra."
        }
        "Shambho" | "Shiva Shambho" => {
            "A gentle and auspicious chant invoking Shiva; Isha describes Shambho as a gentle form of Shiva."
        }
        _ => "A chant from the Vairagya collection. See Isha's album notes for context.",
    };
    (description, VAIRAGYA)
}

async fn shutdown() {
    #[cfg(unix)]
    {
        if let Ok(mut terminate) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! { _ = terminate.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let root = tokio::fs::canonicalize(std::env::var("AUDIO_ROOT")?).await?;
    let recordings: HashMap<String, Recording> =
        serde_json::from_slice(&tokio::fs::read(std::env::var("MEDIA_MANIFEST")?).await?)?;
    for recording in recordings.values() {
        anyhow::ensure!(
            matches!(
                recording.content_type.as_str(),
                "audio/mpeg" | "audio/mp4" | "audio/aac"
            ),
            "unsupported content type"
        );
        anyhow::ensure!(
            !recording.file.is_absolute(),
            "recording paths must be relative"
        );
    }
    let signer = MediaSigner::new(STANDARD.decode(std::env::var("MEDIA_SIGNING_KEY")?)?)?;
    let alexa = webhook::Alexa::from_environment()?;
    let web_user = std::env::var("WEB_PLAYER_USER")
        .ok()
        .filter(|value| !value.trim().is_empty());
    let web_password = std::env::var("WEB_PLAYER_PASSWORD")
        .ok()
        .filter(|value| !value.trim().is_empty());
    anyhow::ensure!(
        web_user.is_some() == web_password.is_some(),
        "web player username and password must be configured together"
    );
    let web_credentials = web_user.zip(web_password);
    if let Some((username, password)) = &web_credentials {
        anyhow::ensure!(
            !username.is_empty() && username.len() <= 64 && !username.contains(':'),
            "web player username must be 1-64 bytes and cannot contain a colon"
        );
        anyhow::ensure!(
            password.len() >= 24,
            "web player password must be at least 24 bytes"
        );
    }
    let app = Arc::new(App {
        alexa: Some(alexa),
        root,
        recordings,
        signer,
        web_credentials,
    });
    let router = Router::new()
        .route("/", get(web_index))
        .route("/assets/site.css", get(web_css))
        .route("/assets/app.js", get(web_js))
        .route("/assets/playback.wasm", get(web_wasm))
        .route("/web/catalog", get(web_catalog))
        .route("/health", get(|| async { "ok" }))
        .route("/ready", get(webhook::ready))
        .route("/alexa", post(webhook::handle))
        .route("/audio/{track_id}", get(audio).head(audio))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(app);
    let port: u16 = std::env::var("PORT")
        .unwrap_or_else(|_| "8787".into())
        .parse()?;
    let address: std::net::IpAddr = std::env::var("BIND_ADDRESS")
        .unwrap_or_else(|_| "127.0.0.1".into())
        .parse()?;
    let listener = tokio::net::TcpListener::bind((address, port)).await?;
    tracing::info!(%address, port, "listening");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_player_is_open_without_credentials_and_checks_basic_auth_when_set() {
        let headers = HeaderMap::new();
        assert!(web_authorized(&headers, None));

        let credentials = (
            "listener".into(),
            "a-long-password-value-with-32-bytes".into(),
        );
        assert!(!web_authorized(&headers, Some(&credentials)));

        let value = base64::engine::general_purpose::STANDARD
            .encode("listener:a-long-password-value-with-32-bytes");
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Basic {value}").parse().unwrap(),
        );
        assert!(web_authorized(&headers, Some(&credentials)));
    }

    #[tokio::test]
    async fn partial_stream_head_missing_and_expiration() {
        let directory = tempfile::tempdir().unwrap();
        tokio::fs::write(directory.path().join("fixture.mp3"), b"0123456789")
            .await
            .unwrap();
        let signer = MediaSigner::new(vec![7; 32]).unwrap();
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 3600;
        let signature = signer.sign("fixture", expires).unwrap();
        let app = Arc::new(App {
            root: std::fs::canonicalize(directory.path()).unwrap(),
            alexa: None,
            signer,
            web_credentials: None,
            recordings: HashMap::from([(
                "fixture".into(),
                Recording {
                    file: "fixture.mp3".into(),
                    content_type: "audio/mpeg".into(),
                },
            )]),
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, "bytes=2-5".parse().unwrap());
        let response = audio(
            State(app.clone()),
            Path("fixture".into()),
            Query(Access {
                expires,
                signature: signature.clone(),
                download: None,
            }),
            Method::GET,
            headers.clone(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "4");
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 2-5/10");
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 100)
                .await
                .unwrap()
                .as_ref(),
            b"2345"
        );
        let response = audio(
            State(app.clone()),
            Path("fixture".into()),
            Query(Access {
                expires,
                signature: signature.clone(),
                download: Some(true),
            }),
            Method::GET,
            HeaderMap::new(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_DISPOSITION],
            "attachment; filename=\"fixture.mp3\""
        );
        let response = audio(
            State(app.clone()),
            Path("fixture".into()),
            Query(Access {
                expires,
                signature: signature.clone(),
                download: None,
            }),
            Method::HEAD,
            headers.clone(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "10");
        assert!(
            axum::body::to_bytes(response.into_body(), 100)
                .await
                .unwrap()
                .is_empty()
        );
        tokio::fs::remove_file(directory.path().join("fixture.mp3"))
            .await
            .unwrap();
        let response = audio(
            State(app.clone()),
            Path("fixture".into()),
            Query(Access {
                expires,
                signature: signature.clone(),
                download: None,
            }),
            Method::GET,
            headers.clone(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let response = audio(
            State(app),
            Path("fixture".into()),
            Query(Access {
                expires: 0,
                signature,
                download: None,
            }),
            Method::GET,
            headers,
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
}
