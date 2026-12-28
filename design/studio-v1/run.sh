#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
./Studio/build.sh
open "Studio/.build/Cartography Studio.app"
