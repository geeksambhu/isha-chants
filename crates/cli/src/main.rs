mod models;
mod sync;
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use isha_catalog::{Permission, Track};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Parser)]
struct Args {
    #[arg(long, default_value = "data")]
    data: PathBuf,
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    Sync,
    Models {
        #[arg(long, default_value = "skill-package/interactionModels/custom")]
        output: PathBuf,
        #[arg(long, default_value = "isha chants")]
        invocation: String,
    },
    List,
    Verify,
    Import {
        directory: PathBuf,
        /// Affirm you have permission to store and personally stream these files.
        #[arg(long)]
        attestation: String,
    },
}
fn checksum(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>())
}
fn probe(path: &Path) -> Result<Value> {
    let result = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_format",
            "-show_streams",
            "-of",
            "json",
        ])
        .arg(path)
        .output()?;
    ensure!(result.status.success(), "ffprobe rejected recording");
    let value: Value = serde_json::from_slice(&result.stdout)?;
    ensure!(
        value["streams"]
            .as_array()
            .is_some_and(|streams| streams.iter().any(|s| s["codec_type"] == "audio")),
        "recording has no audio"
    );
    Ok(value)
}
fn integrity(path: &Path) -> Result<()> {
    let result = Command::new("ffmpeg")
        .args(["-v", "error", "-xerror", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-f", "null", "-"])
        .output()?;
    ensure!(
        result.status.success(),
        "audio integrity verification failed"
    );
    Ok(())
}
fn write_json(path: &Path, value: &Value) -> Result<()> {
    let parent = path.parent().context("missing parent")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut temporary, value)?;
    temporary.write_all(b"\n")?;
    temporary.as_file().sync_all()?;
    temporary.persist(path)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}
fn main() -> Result<()> {
    let args = Args::parse();
    fs::create_dir_all(args.data.join("audio"))?;
    // Exclusive lock prevents concurrent catalog writers. A crash leaves this
    // lock behind; remove only after confirming no ingestion process is live.
    let lock_path = args.data.join("ingest.lock");
    let _lock = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock_path)
        .context("another ingestion may be running")?;
    let outcome = run(&args);
    fs::remove_file(lock_path)?;
    outcome
}
fn run(args: &Args) -> Result<()> {
    let catalog_path = args.data.join("catalog.json");
    let manifest_path = args.data.join("media.json");
    let mut tracks: Vec<Track> = if catalog_path.exists() {
        serde_json::from_slice(&fs::read(&catalog_path)?)?
    } else {
        vec![]
    };
    let mut manifest: Value = if manifest_path.exists() {
        serde_json::from_slice(&fs::read(&manifest_path)?)?
    } else {
        json!({})
    };
    match &args.command {
        Action::Sync => sync::synchronize(&mut tracks, &mut manifest, &args.data)?,
        Action::Models { output, invocation } => models::generate(&tracks, output, invocation)?,
        Action::List => {
            for track in tracks {
                println!(
                    "{}\t{}\t{}\t{}",
                    track.id, track.title, track.album, track.version
                );
            }
        }
        Action::Verify => {
            for track in tracks {
                if matches!(track.permission, Permission::PersonalStream { .. }) {
                    println!("stream source {}", track.id);
                    continue;
                }
                let file = manifest[&track.id]["file"]
                    .as_str()
                    .context("missing manifest entry")?;
                let root = fs::canonicalize(args.data.join("audio"))?;
                let path = fs::canonicalize(root.join(file))?;
                ensure!(path.starts_with(&root), "invalid media path");
                ensure!(
                    track.sha256.as_deref() == Some(checksum(&path)?.as_str()),
                    "recording checksum mismatch"
                );
                probe(&path)?;
                integrity(&path)?;
                println!("verified {}", track.id);
            }
        }
        Action::Import {
            directory,
            attestation,
        } => {
            ensure!(
                !attestation.trim().is_empty(),
                "permission attestation required"
            );
            let mut paths = fs::read_dir(directory)?
                .map(|e| e.map(|e| e.path()))
                .collect::<std::io::Result<Vec<_>>>()?;
            paths.sort();
            for path in paths {
                if !path.is_file() {
                    continue;
                }
                let ext = path
                    .extension()
                    .and_then(|x| x.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !matches!(ext.as_str(), "mp3" | "m4a" | "aac") {
                    continue;
                }
                let hash = checksum(&path)?;
                if tracks
                    .iter()
                    .any(|t| t.sha256.as_deref() == Some(hash.as_str()))
                {
                    continue;
                }
                let metadata = probe(&path)?;
                integrity(&path)?;
                let duration = metadata["format"]["duration"]
                    .as_str()
                    .context("missing duration")?
                    .parse::<f64>()?;
                ensure!(duration.is_finite() && duration > 0.0, "invalid duration");
                let id = hash[..24].to_owned();
                let filename = format!("{hash}.{ext}");
                let destination = args.data.join("audio").join(&filename);
                let mut temporary = tempfile::NamedTempFile::new_in(args.data.join("audio"))?;
                std::io::copy(&mut File::open(&path)?, &mut temporary)?;
                temporary.as_file().sync_all()?;
                ensure!(
                    checksum(temporary.path())? == hash,
                    "source changed during import"
                );
                temporary.persist(&destination)?;
                let tags = &metadata["format"]["tags"];
                let title = tags["title"]
                    .as_str()
                    .or_else(|| path.file_stem().and_then(|v| v.to_str()))
                    .context("missing title")?;
                tracks.push(Track {
                    id: id.clone(),
                    title: title.into(),
                    album: tags["album"].as_str().unwrap_or("Local imports").into(),
                    version: String::new(),
                    aliases: vec![],
                    source_url: None,
                    permission: Permission::LocalImport {
                        attestation: attestation.clone(),
                    },
                    sha256: Some(hash),
                    duration_ms: Some((duration * 1000.0).round() as u64),
                });
                manifest[&id] = json!({"file":filename,"content_type":match ext.as_str(){"mp3"=>"audio/mpeg","m4a"=>"audio/mp4",_=>"audio/aac"}});
            }
            // Publish files first; catalog last. A crash can leave orphan media,
            // but cannot expose a catalog track without its manifest entry.
            write_json(&manifest_path, &manifest)?;
            write_json(&catalog_path, &serde_json::to_value(tracks)?)?;
        }
    }
    Ok(())
}
