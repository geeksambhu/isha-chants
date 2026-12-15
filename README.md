# Isha Chants

[![Build](https://github.com/geeksambhu/isha-chants/actions/workflows/ci.yml/badge.svg)](https://github.com/geeksambhu/isha-chants/actions/workflows/ci.yml)

A self-hosted Rust Alexa AudioPlayer skill and passwordless-by-default web player for chants. Each operator creates their own Alexa skill, supplies audio they are allowed to store and stream, and hosts the service. This repository contains **no recordings** and does not provide a shared public audio service.

This is an independent community project and is not affiliated with or endorsed by Isha Foundation. Isha names and recordings remain their owners’ property. Permission to download or listen to a recording does not automatically grant permission to re-host it or stream it to other people. The permissions for Isha Vairagya recordings have not been established for redistribution; do not use `sync` or enable public downloads for those recordings without written authorization. See [Isha’s Vairagya page](https://isha.sadhguru.org/en/blog/article/mystic-chants-vairagya) and [download terms](https://isha.sadhguru.org/us/en/free-sadhguru-downloads/terms-conditions).

## Features

- Rust Alexa endpoint with request-signature validation and per-device SQLite playback state.
- Continuous single-track repeat by default, plus pause, resume, stop, skip, finite cycles, and timers.
- Local catalog with titles, albums, versions, aliases, checksums, and durations.
- Import and verify audio you are authorized to use; no audio is bundled.
- Passwordless-by-default personal web player; add files directly from your device for browser-local playback, or import authorized files to your server for Alexa and signed downloads.
- WebAssembly repeat controller; the browser’s native audio engine streams MP3/AAC files.
- Cloudflare Tunnel or another HTTPS reverse proxy can expose the service without a public server certificate.

## Requirements

- Rust stable and Cargo.
- `ffmpeg` and `ffprobe` for importing or verifying recordings.
- An Alexa Developer account and an Echo registered to that account for device testing.
- An HTTPS endpoint on port 443 for Alexa. A Cloudflare Tunnel can proxy this to the local service.

## Quick start

1. Copy the environment template and create a private media directory:

   ```sh
   cp .env.example .env
   mkdir -p recordings data/audio
   ```

2. Put only recordings you have the right to store and stream into `recordings/`. Import them:

   ```sh
   make import RECORDINGS=./recordings ATTESTATION="I have permission to store and stream these recordings"
   ```

   Import checks audio integrity, extracts duration and metadata, hashes each file, and writes private catalog files under `data/`. The attestation is stored locally in `data/catalog.json`; keep `data/` out of Git.

3. Create or update voice models after editing track titles, versions, or aliases in `data/catalog.json`:

   ```sh
   make models INVOCATION="isha chants"
   ```

   The generated English (US) and English (India) models go under `skill-package/interactionModels/custom/`.

4. Configure `.env`:

   - Set `PUBLIC_URL` to your HTTPS origin, without a path (for example `https://chants.example.org`).
   - Set your Alexa `ALEXA_SKILL_ID` and add your own hashed Alexa user ID to `ALEXA_USER_HASHES`.
   - Generate `MEDIA_SIGNING_KEY` locally with `openssl rand -base64 48`.
   - Leave `WEB_PLAYER_USER` and `WEB_PLAYER_PASSWORD` blank for passwordless access. Set both to require HTTP Basic authentication.

   Keep `.env`, the database, `data/`, and recordings private. Do not paste credentials or raw Alexa request JSON into issues.

5. Run locally behind a trusted HTTPS reverse proxy or tunnel:

   ```sh
   make build
   make test
   make run
   ```

   The server defaults to `127.0.0.1:8787`; `BIND_ADDRESS` and `PORT` are configurable. Keep the app bound to loopback when a local reverse proxy or tunnel connects to it. `PUBLIC_URL` must match the public HTTPS hostname.

## Alexa setup

1. Create a **Custom** skill in the Alexa Developer Console. Use the invocation name you passed to `make models`.
2. Add `AUDIO_PLAYER` to the skill interfaces. Copy the generated locale models into the skill.
3. In `skill-package/skill.json`, replace `https://chants.example.org/alexa` with your endpoint in the default and regional endpoint fields. Update the manifest with ASK CLI or the Developer Console.
4. Configure `.env` with the skill ID, public origin, signing key, and an allowlist hash. Never store a raw Alexa account ID.
5. Start with `ALEXA_ENROLLMENT_MODE=hash-only`, invoke the development skill once, add the logged SHA-256 user hash to `ALEXA_USER_HASHES`, then set enrollment mode to `off` and restart. Enrollment mode denies unknown users; it never disables Amazon signature verification.
6. Enable **Development** testing in the Alexa Developer Console. For a physical Echo, use the same Amazon account as the developer account and a device locale supported by the skill.

Voice examples:

- “Alexa, ask Isha Chants to play Shambho”
- “Alexa, pause” / “Alexa, resume” / “Alexa, stop”
- “Alexa, ask Isha Chants to play Shambho 5 times”
- “Alexa, ask Isha Chants to play Shambho for 30 minutes”

The skill must be separately certified and published before other Amazon accounts can use a shared listing. This repository is intended for each listener to operate their own skill and endpoint. Public hosting of recordings requires explicit rights for those recordings and territories.

## Catalog and audio

### Use the web player with personal recordings

Open the web player and choose **Add recordings**. Select MP3, M4A, or AAC files from your phone or computer. The browser saves those files in its local site storage and plays them without uploading. They remain available on that browser until you choose **Clear my files** or clear the browser's site data. The player supports seek, previous/next, repeat forever, finite repeat cycles, sleep timers, and browser media controls. For files to be available to Alexa or across devices, import them into the self-hosted service using the CLI below.

`chants-cli import` accepts MP3, M4A, and AAC files. It preserves the source bytes, rejects corrupt media, deduplicates by SHA-256, and stores files under `data/audio/`. Add pronunciation alternatives to the track’s `aliases` array in `data/catalog.json`, then run `make models` again.

The optional `chants-cli sync` downloader only fetches catalog entries explicitly marked with a non-empty `PersonalDownload` permission evidence URL. The checked-in catalog starts empty. Do not mark a file downloadable unless the license or rights holder permits local storage and streaming. No source URL or recording is included in this template.

The player catalog and download links are passwordless when both web credentials are blank. Set both credentials to protect them with HTTP Basic authentication. Downloads use short-lived signed URLs; anyone who receives a URL can download that recording until it expires. Passwordless mode makes the catalog and recordings reachable by anyone who can access the endpoint. Use it for a personal collection only when the endpoint and media are intended to be public, and only host recordings you are allowed to serve.

## Configuration

Copy `.env.example` to `.env`. Important settings:

| Variable | Purpose |
| --- | --- |
| `BIND_ADDRESS`, `PORT` | Local listener address and port; defaults to loopback and 8787. |
| `PUBLIC_URL` | Public HTTPS origin used for Alexa and signed media URLs. |
| `AUDIO_ROOT`, `MEDIA_MANIFEST`, `CATALOG_PATH`, `DATABASE_PATH` | Local media, catalog, and playback database paths. |
| `ALEXA_SKILL_ID` | Skill identifier from the Developer Console. |
| `ALEXA_USER_HASHES` | Comma-separated SHA-256 hashes of allowed Alexa user IDs. |
| `ALEXA_ENROLLMENT_MODE` | `hash-only` logs hashes for denied signed users; `off` disables enrollment logging. |
| `MEDIA_SIGNING_KEY` | Base64-encoded random key of at least 32 bytes for expiring media URLs. |
| `WEB_PLAYER_USER`, `WEB_PLAYER_PASSWORD` | Leave both blank for passwordless access; set both to require HTTP Basic authentication. |

## Raspberry Pi and Cloudflare Tunnel

The service unit in `deploy/isha-chants.service` runs as a dedicated unprivileged account and reads `/etc/isha-chants/environment`. Adapt its paths and service ownership to your host. Install with:

```sh
sudo install -m 0644 deploy/isha-chants.service /etc/systemd/system/isha-chants.service
sudo install -d -m 0750 /etc/isha-chants
sudo install -m 0600 .env /etc/isha-chants/environment
sudo systemctl daemon-reload
sudo systemctl enable --now isha-chants
```

Keep the audio directory, catalog, database, and environment file readable only by the service account or administrator. Back up the database and authorized local media to encrypted storage.

For Cloudflare Tunnel, add a Public Hostname pointing to `http://127.0.0.1:8787`. Do not put Cloudflare Access, a browser challenge, or interactive authentication in front of `/alexa` or `/audio/`; Alexa must fetch them directly. The web player can be passwordless for a personal self-hosted collection; set the optional Basic credentials if its catalog and recordings should remain private.

### Bounded logs on Raspberry Pi

This service sends stdout and stderr to systemd-journald. Journald rotates its own binary journal files; do not run `logrotate` against journal files. The supplied drop-in caps volatile logs at 64 MiB, keeps at least 256 MiB free in the runtime journal filesystem, limits individual runtime files to 8 MiB, and retains at most 30 days. It also caps persistent journals at 128 MiB and reserves 1 GiB if persistent storage is enabled later. The config leaves the Pi's current `Storage=volatile` policy unchanged, avoiding persistent SD-card log writes. These are system-wide journal limits, so they bound Cloudflare Tunnel and other systemd service logs too.

From the repository checkout on the Pi, install and verify the limits with:

```sh
make log-limits
journalctl --disk-usage
journalctl -u cloudflared -n 50 --no-pager
journalctl -u isha-chants -n 50 --no-pager
```

The installer uses `sudo` to add `/etc/systemd/journald.conf.d/60-local-journal-limits.conf`, restart only journald, and vacuum archived entries to the size/age limits. The unit file already directs service output to journald and rate-limits bursts. The chant unit must be installed before its journal will contain service entries.

## Build, test, and operate

```sh
make setup       # fetch Rust dependencies and install wasm target
make build       # build service, CLI, and playback WASM
make test        # format, clippy, and Rust tests
make list        # list imported tracks
make verify      # verify local audio checksums and decode integrity
make sync        # download only entries with explicit permission metadata
make status      # systemd status on this host
make logs        # recent service journal
make restart     # restart the systemd service
make log-limits  # install bounded journald rotation/retention on this Pi
./scripts/smoke-test.sh https://your-host.example.org
```

GitHub Actions runs format, lint, test, and build checks on pushes and pull requests. For your own fork, update the badge URL to your repository path.

## Safety and privacy

- Signature verification, request timestamp checks, skill-ID validation, HTTPS-only Alexa certificate retrieval, and media URL signatures are required.
- User and device IDs are hashed for playback state and access control. Raw IDs and request bodies are not logged.
- `.env`, `data/`, audio files, databases, and credentials are ignored by Git. Review `git status` before committing.
- Do not publish Isha recordings, album artwork, private endpoints, account IDs, hashes, tokens, passwords, or deployment logs.

## License

The source code is MIT licensed. This license does not cover recordings, trademarks, album artwork, or other third-party materials.
