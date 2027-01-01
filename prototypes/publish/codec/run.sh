#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p target
data=$(mktemp -d "$PWD/target/planes.XXXXXXXX")
trap 'rm -rf -- "$data"' EXIT
cargo run --locked --release -- "$data"
xcrun swiftc -O -swift-version 6 -module-cache-path "$PWD/target/swift-cache" Probe.swift -o target/probe
target/probe "$data"
