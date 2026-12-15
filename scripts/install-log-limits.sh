#!/bin/sh
set -eu

source_file="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)/deploy/60-local-journal-limits.conf"
destination=/etc/systemd/journald.conf.d/60-local-journal-limits.conf

if [ ! -f "$source_file" ]; then
  echo "Missing journald limits file: $source_file" >&2
  exit 1
fi

sudo install -d -m 0755 /etc/systemd/journald.conf.d
sudo install -m 0644 "$source_file" "$destination"
sudo systemctl restart systemd-journald
sudo journalctl --vacuum-size=64M --vacuum-time=30d

echo "Effective journal limits:"
sudo systemd-analyze cat-config systemd/journald.conf | grep -E '^(RuntimeMaxUse|RuntimeKeepFree|RuntimeMaxFileSize|SystemMaxUse|SystemKeepFree|SystemMaxFileSize|MaxFileSec|MaxRetentionSec)='
sudo journalctl --disk-usage
