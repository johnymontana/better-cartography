# Network-denied agent run receipts

One directory per run of [`scripts/agent-offline/launch.py`](../../../scripts/agent-offline/README.md),
copied from `~/Library/Application Support/Better Cartography/Diagnostics/agent-launch-<stamp>/`
with the home directory written as `~` (the only change to the files). The matching probe
log is copied verbatim to `docs/qa/agent-providers/`; `probe-log.json` holds its SHA-256.

| Run | Probe log | Result |
|-----|-----------|--------|
| [`518-network-denied-all`](518-network-denied-all/) | [`20-518-network-denied-all.jsonl`](../agent-providers/20-518-network-denied-all.jsonl) | confinement and probe log qualified, `network.loopback` `EPERM` (#518) |
