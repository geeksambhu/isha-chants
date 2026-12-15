use anyhow::{Context, Result, ensure};
use isha_catalog::{Permission, Track};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

fn download(track: &Track, directory: &Path) -> Result<(String, Value, u64)> {
    let source = track.source_url.as_deref().context("missing source URL")?;
    let url = url::Url::parse(source)?;
    ensure!(
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
        "source must use HTTPS without credentials"
    );
    let extension = Path::new(url.path())
        .extension()
        .and_then(|e| e.to_str())
        .context("missing media extension")?
        .to_ascii_lowercase();
    ensure!(
        matches!(extension.as_str(), "mp3" | "m4a" | "aac"),
        "unsupported format; conversion required"
    );
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(600))
        .build()?;
    let mut last_error = None;
    for attempt in 0..4 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(1 << attempt));
        }
        let result = (|| -> Result<_> {
            let mut response = client.get(url.clone()).send()?.error_for_status()?;
            ensure!(
                response.status().is_success(),
                "redirect or unsuccessful response"
            );
            ensure!(
                response
                    .content_length()
                    .is_none_or(|size| size <= 1024 * 1024 * 1024),
                "recording exceeds one GiB limit"
            );
            let mut temp = tempfile::NamedTempFile::new_in(directory)?;
            let mut total = 0u64;
            let mut buffer = [0u8; 65536];
            loop {
                let count = response.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                total += count as u64;
                ensure!(total <= 1024 * 1024 * 1024, "recording exceeds size limit");
                temp.write_all(&buffer[..count])?;
            }
            temp.as_file().sync_all()?;
            let metadata = super::probe(temp.path())?;
            super::integrity(temp.path())?;
            let duration = metadata["format"]["duration"]
                .as_str()
                .context("missing duration")?
                .parse::<f64>()?;
            ensure!(duration.is_finite() && duration > 0.0, "invalid duration");
            let hash = super::checksum(temp.path())?;
            let filename = format!("{hash}.{extension}");
            let target = directory.join(&filename);
            if target.exists() {
                ensure!(super::checksum(&target)? == hash, "existing media corrupt");
            } else {
                temp.persist(target)?;
                File::open(directory)?.sync_all()?;
            }
            let entry = json!({"file":filename,"content_type":match extension.as_str() {"mp3"=>"audio/mpeg","m4a"=>"audio/mp4",_=>"audio/aac"}});
            Ok((hash, entry, (duration * 1000.0).round() as u64))
        })();
        match result {
            Ok(value) => return Ok(value),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.context("download failed")?)
}

pub fn synchronize(tracks: &mut [Track], manifest: &mut Value, data: &Path) -> Result<()> {
    let root = fs::canonicalize(data.join("audio"))?;
    let mut jobs = Vec::new();
    for (index, track) in tracks.iter().enumerate() {
        if !matches!(&track.permission, Permission::PersonalDownload { evidence_url } if !evidence_url.is_empty())
        {
            eprintln!(
                "skipped {}: no verified personal download permission",
                track.id
            );
            continue;
        }
        if let (Some(hash), Some(file)) = (&track.sha256, manifest[&track.id]["file"].as_str())
            && let Ok(path) = fs::canonicalize(root.join(file))
            && path.starts_with(&root)
            && super::checksum(&path).is_ok_and(|actual| &actual == hash)
        {
            continue;
        }
        jobs.push((index, track.clone()));
    }
    let jobs = Arc::new(jobs);
    let cursor = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..3 {
            let jobs = &jobs;
            let cursor = &cursor;
            let results = &results;
            let root: PathBuf = root.clone();
            scope.spawn(move || {
                loop {
                    let position = cursor.fetch_add(1, Ordering::Relaxed);
                    let Some((index, track)) = jobs.get(position) else {
                        break;
                    };
                    let result = download(track, &root);
                    results
                        .lock()
                        .expect("result lock poisoned")
                        .push((*index, result));
                }
            });
        }
    });
    let mut failures = 0;
    for (index, result) in results
        .into_inner()
        .map_err(|_| anyhow::anyhow!("result lock poisoned"))?
    {
        let track = &mut tracks[index];
        match result {
            Ok((hash, entry, duration)) => {
                track.sha256 = Some(hash);
                track.duration_ms = Some(duration);
                manifest[&track.id] = entry;
                println!("synchronized {}", track.id);
            }
            Err(_) => {
                failures += 1;
                eprintln!("unavailable {}: download or verification failed", track.id);
            }
        }
    }
    super::write_json(&data.join("media.json"), manifest)?;
    super::write_json(&data.join("catalog.json"), &serde_json::to_value(tracks)?)?;
    ensure!(failures == 0, "{failures} recordings unavailable");
    Ok(())
}
