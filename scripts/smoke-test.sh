#!/bin/sh
set -eu
base=${1:-http://127.0.0.1:8787}
code=$(curl --silent --show-error --output /dev/null --write-out '%{http_code}' "$base/health")
test "$code" = 200
code=$(curl --silent --show-error --output /dev/null --write-out '%{http_code}' "$base/ready")
test "$code" = 200
printf 'health and readiness passed\n'
