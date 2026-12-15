.PHONY: setup build web-wasm test import models list sync verify run status logs restart smoke log-limits

DATA_DIR ?= data
RECORDINGS ?= recordings
ATTESTATION ?=
INVOCATION ?= Isha Chants

setup:
	rustup target add wasm32-unknown-unknown
	cargo fetch

web-wasm:
	rustc --edition=2024 --target wasm32-unknown-unknown --crate-type cdylib -C opt-level=z -C panic=abort -o crates/server/web/playback.wasm crates/server/web/playback_core.rs

build: web-wasm
	cargo build --workspace --release

test:
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo test --workspace

import:
	@test -n "$(ATTESTATION)" || (echo 'Set ATTESTATION to confirm your right to store and stream these files.'; exit 2)
	cargo run --bin chants-cli -- --data "$(DATA_DIR)" import "$(RECORDINGS)" --attestation "$(ATTESTATION)"

models:
	cargo run --bin chants-cli -- --data "$(DATA_DIR)" models --invocation "$(INVOCATION)"

list:
	cargo run --bin chants-cli -- --data "$(DATA_DIR)" list

sync:
	cargo run --bin chants-cli -- --data "$(DATA_DIR)" sync

verify:
	cargo run --bin chants-cli -- --data "$(DATA_DIR)" verify

run:
	@test -f .env || (echo 'Copy .env.example to .env and configure it first.'; exit 2)
	@set -a; . ./.env; set +a; cargo run --bin isha-chants

status:
	systemctl status isha-chants --no-pager

logs:
	journalctl -u isha-chants -n 100 --no-pager

restart:
	sudo systemctl restart isha-chants

log-limits:
	./scripts/install-log-limits.sh

smoke:
	./scripts/smoke-test.sh
