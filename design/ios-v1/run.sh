#!/bin/bash
# Launch one scripted design state in an already booted simulator.
set -euo pipefail
cd "$(dirname "$0")"
exec python3 tools/concept.py "$@"
