#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
if (( $# )); then
  exec nice -n 10 swift run --package-path Studio -j 4 Studio "$@"
fi
./Studio/build.sh
open "Studio/.build/Cartography Studio.app"
