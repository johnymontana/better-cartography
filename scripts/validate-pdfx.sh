#!/usr/bin/env bash
# Keep original report data private. JSON v2 can include license metadata.
set -euo pipefail
umask 077
exec python3 "$(dirname "$0")/validate_pdfx.py" "$@"
