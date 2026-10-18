#!/usr/bin/env python3
"""Pin the model catalog (#42): repo + commit + per-file SHA-256 for every file installed.

For each catalog entry (ENTRIES below, the #499 shipped pair) this reads the Hugging Face
tree of the pinned commit,

    https://huggingface.co/api/models/<repo>/tree/<commit>?recursive=1

keeps the files an MLX snapshot needs (FILE_PATTERNS: weights, JSON configs, the chat
template, and README.md, the model card that carries the licence), and records for each
file its SHA-256 and size:

  * LFS files: the tree's `lfs.oid` is the SHA-256 of the content; when the local
    snapshot (default `~/Library/Application Support/Better Cartography/Models`) has the
    blob it is hashed and must agree.
  * Other files: the tree's `oid` is a git blob id (SHA-1 of "blob <size>\\0" + content).
    The local snapshot's copy is used when its git blob id matches, else the file is read
    from `https://huggingface.co/<repo>/raw/<commit>/<path>` and must match; its SHA-256 is
    then computed from those bytes.

It writes one receipt per entry, `docs/qa/model-catalog/<org>--<name>@<commit>.json` (the
tree response, the per-file results and how each was checked, and the date), and the
catalog resource `app/Packages/CartoAgent/Sources/CartoAgent/Catalog/Resources/model-catalog.json`.

    scripts/model-catalog/pin.py                 # network: re-read the trees and re-pin
    scripts/model-catalog/pin.py --from-receipts # offline: rebuild the catalog from receipts
    scripts/model-catalog/pin.py --check         # offline: fail if the catalog differs

Weights are never written into the repository.
"""
from __future__ import annotations

import argparse
import datetime as dt
import fnmatch
import hashlib
import json
import os
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RECEIPTS = ROOT / "docs/qa/model-catalog"
CATALOG = ROOT / "app/Packages/CartoAgent/Sources/CartoAgent/Catalog/Resources/model-catalog.json"
DEFAULT_MODELS = Path.home() / "Library/Application Support/Better Cartography/Models"

# mlx-swift-lm's own download patterns, plus the model card (licence metadata).
FILE_PATTERNS = ["*.safetensors", "*.json", "*.jinja", "README.md"]

# The #499 disposition (docs/m3-status.md "Model profiles"): the shipped pair, plus the
# Qwen3-30B-A3B text model the owner added as a second, non-default profile (#731).
ENTRIES = [
    {
        "id": "qwen3-4b-instruct-2507-4bit",
        "repo": "mlx-community/Qwen3-4B-Instruct-2507-4bit",
        "commit": "50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b",
        "role": "text",
        "licence": {"spdx": "Apache-2.0", "files": ["README.md"]},
        "notes": "Text and tool calling; non-thinking Instruct-2507. #499 shipped pair; "
                 "licence declared in the model card (upstream LICENSE: "
                 "https://huggingface.co/Qwen/Qwen3-4B-Instruct-2507/blob/main/LICENSE).",
    },
    {
        "id": "qwen3-vl-4b-instruct-4bit",
        "repo": "mlx-community/Qwen3-VL-4B-Instruct-4bit",
        "commit": "2fd8dacbdb8f1e54b8c005f081ec5bf79c56376b",
        "role": "vision",
        "licence": {"spdx": "Apache-2.0", "files": ["README.md"]},
        "notes": "Vision. #499 shipped pair; licence declared in the model card (upstream "
                 "LICENSE: https://huggingface.co/Qwen/Qwen3-VL-4B-Instruct/blob/main/LICENSE). "
                 "Ships a stale model.safetensors.index.json naming two shards; the snapshot "
                 "has one model.safetensors (LocalModelStore.missingFiles accepts this).",
    },
    {
        "id": "qwen3-30b-a3b-instruct-2507-4bit",
        "repo": "mlx-community/Qwen3-30B-A3B-Instruct-2507-4bit",
        "commit": "e9675aa3ca5f900ccef55267914466d55ab325fa",
        "role": "text",
        "licence": {"spdx": "Apache-2.0", "files": ["README.md"]},
        "notes": "Text and tool calling; non-thinking Instruct-2507, mixture of experts "
                 "(qwen3_moe, 128 experts, 8 active per token, ~3B active parameters). "
                 "Owner decision (#731) after the 4B could not form valid proposal calls; "
                 "licence declared in the model card (upstream LICENSE: "
                 "https://huggingface.co/Qwen/Qwen3-30B-A3B-Instruct-2507/blob/main/LICENSE).",
    },
]

# Candidate profiles: one record per text/vision pairing. None is recommended until #509
# records evidence on named hardware.
PROFILES = [
    {
        "id": "qwen3-4b-pair",
        "name": "Qwen3 4B text + Qwen3-VL 4B vision",
        "text": "qwen3-4b-instruct-2507-4bit",
        "vision": "qwen3-vl-4b-instruct-4bit",
        "recommended": False,
        "evidence": None,
        # Owner decision (#731): a 32k context budget, far below the model's 262144;
        # the 4096-token runner fallback refused short label requests. kv_cache_bytes
        # is the per-generation reservation the ResourceCoordinator checks against the
        # resource profile's KV budget, not a cap MLX enforces. A full 32768-token
        # window is ~4.5 GiB of fp16 KV (144 KiB/token), which no profile admits, so it
        # declares 3.5 GiB (~25.5k tokens), the most memory-higher's 4 GiB admits.
        # memory-16gb (1 GiB) refuses it; 16 GB qualification is #509's unmet gate.
        "run_limits": {
            "tool_calls": 20,
            "repairs_per_operation": 2,
            "visual_critiques": 3,
            "active_seconds": 120,
            "kv_cache_bytes": 3_758_096_384,
            "context_tokens": 32768,
            "reserved_output_tokens": 2048,
        },
    },
    {
        "id": "qwen3-30b-pair",
        "name": "Qwen3 30B-A3B text + Qwen3-VL 4B vision",
        "text": "qwen3-30b-a3b-instruct-2507-4bit",
        "vision": "qwen3-vl-4b-instruct-4bit",
        "recommended": False,
        "evidence": None,
        # Owner decision (#731): the same 32k context budget as the 4B pair. The MoE
        # has 48 layers x 4 KV heads x 128 dims, so fp16 K+V is 96 KiB/token and a full
        # 32768-token window is ~3 GiB; the 3.5 GiB reservation covers it. Its ~17.2 GB
        # of weights plus the vision model need the memory-48gb resource profile (more
        # than 36 GiB installed: 24 GiB weights, 4 GiB KV, 32 GiB declared);
        # memory-higher (12 GiB weights) and memory-16gb refuse it with budgetExceeded.
        "run_limits": {
            "tool_calls": 20,
            "repairs_per_operation": 2,
            "visual_critiques": 3,
            "active_seconds": 120,
            "kv_cache_bytes": 3_758_096_384,
            "context_tokens": 32768,
            "reserved_output_tokens": 2048,
        },
    },
    {
        "id": "apple-system-local",
        "name": "Apple’s on-device model",
        "text": None,  # The OS-managed system model, with no installable entry.
        "vision": None,
        "recommended": False,
        "evidence": None,
    },
]


def repo_dir(repo: str) -> str:
    return "models--" + repo.replace("/", "--")


def git_blob_id(data: bytes) -> str:
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(8 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def fetch(url: str) -> bytes:
    request = urllib.request.Request(url, headers={"User-Agent": "better-cartography-pin/1"})
    with urllib.request.urlopen(request, timeout=60) as response:
        return response.read()


def wanted(path: str) -> bool:
    name = path.rsplit("/", 1)[-1]
    return any(fnmatch.fnmatch(name, pattern) for pattern in FILE_PATTERNS)


def pin_entry(spec: dict, models: Path) -> dict:
    repo, commit = spec["repo"], spec["commit"]
    tree_url = f"https://huggingface.co/api/models/{repo}/tree/{commit}?recursive=1"
    tree = json.loads(fetch(tree_url))
    snapshot = models / repo_dir(repo) / "snapshots" / commit
    files = []
    for item in sorted(tree, key=lambda e: e["path"]):
        if item.get("type") != "file" or not wanted(item["path"]):
            continue
        path, size = item["path"], int(item["size"])
        local = snapshot / path
        result = {"path": path, "bytes": size}
        if "lfs" in item:
            sha = item["lfs"]["oid"]
            result["sha256"] = sha
            if local.exists():
                actual = sha256_file(local.resolve())
                if actual != sha or local.resolve().stat().st_size != size:
                    raise SystemExit(f"{repo}@{commit} {path}: local blob {actual} != tree {sha}")
                result["checked"] = "lfs.oid; local blob hashed and equal"
            else:
                result["checked"] = "lfs.oid (no local copy)"
        else:
            data = local.resolve().read_bytes() if local.exists() else None
            source = "local snapshot"
            if data is None or git_blob_id(data) != item["oid"]:
                data = fetch(f"https://huggingface.co/{repo}/raw/{commit}/{path}")
                source = "raw at commit"
            if git_blob_id(data) != item["oid"] or len(data) != size:
                raise SystemExit(f"{repo}@{commit} {path}: git blob id does not match the tree")
            result["sha256"] = hashlib.sha256(data).hexdigest()
            result["checked"] = f"git blob id equal to tree oid ({source}); sha256 computed"
        files.append(result)
    config = json.loads((snapshot / "config.json").read_bytes()) if (snapshot / "config.json").exists() else \
        json.loads(fetch(f"https://huggingface.co/{repo}/raw/{commit}/config.json"))
    return {
        "schema_version": 1,
        "repo": repo,
        "commit": commit,
        "pinned_at": dt.date.today().isoformat(),
        "tree_url": tree_url,
        "tree": tree,
        "files": files,
        "config": {
            "quantization": config.get("quantization"),
            "max_position_embeddings": config.get("max_position_embeddings")
            or (config.get("text_config") or {}).get("max_position_embeddings"),
        },
    }


def receipt_path(spec: dict) -> Path:
    return RECEIPTS / f"{repo_dir(spec['repo'])[len('models--'):]}@{spec['commit']}.json"


def quantization(config: dict) -> str | None:
    q = config.get("quantization")
    if not q:
        return None
    return f"{q.get('bits')}bit-g{q.get('group_size')}"


def build_catalog(receipts: dict[str, dict]) -> dict:
    entries = []
    for spec in ENTRIES:
        receipt = receipts[spec["id"]]
        files = [{"path": f["path"], "sha256": f["sha256"], "bytes": f["bytes"]} for f in receipt["files"]]
        entries.append({
            "id": spec["id"],
            "reference": {"kind": "mlx", "repo": spec["repo"], "revision": spec["commit"]},
            "role": spec["role"],
            "files": files,
            "total_bytes": sum(f["bytes"] for f in files),
            "licence": spec["licence"],
            "quantization": quantization(receipt["config"]),
            "context_tokens": receipt["config"].get("max_position_embeddings"),
            "ram_estimate_bytes": None,
            "notes": spec["notes"],
        })
    by_id = {e["id"]: e for e in entries}
    profiles = []
    for profile in PROFILES:
        profiles.append({
            "id": profile["id"],
            "name": profile["name"],
            "text": by_id[profile["text"]]["reference"] if profile["text"] else {
                "kind": "system", "repo": "apple.system.default", "revision": None,
            },
            "vision": by_id[profile["vision"]]["reference"] if profile["vision"] else None,
            "recommended": profile["recommended"],
            "evidence": profile["evidence"],
            # Absent for a profile that uses the runner's documented defaults.
            **({"run_limits": profile["run_limits"]} if "run_limits" in profile else {}),
        })
    pinned = max(receipts[s["id"]]["pinned_at"] for s in ENTRIES)
    return {"schema_version": 1, "pinned_at": pinned, "entries": entries, "profiles": profiles}


def dump(value: dict) -> str:
    return json.dumps(value, indent=2, sort_keys=True) + "\n"


def load_receipts() -> dict[str, dict]:
    return {spec["id"]: json.loads(receipt_path(spec).read_text()) for spec in ENTRIES}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--models", type=Path, default=DEFAULT_MODELS, help="local store to cross-check against")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--from-receipts", action="store_true", help="rebuild the catalog from the committed receipts")
    mode.add_argument("--check", action="store_true", help="fail when the catalog differs from the receipts")
    args = parser.parse_args()

    if args.check:
        expected = dump(build_catalog(load_receipts()))
        if CATALOG.read_text() != expected:
            print(f"{CATALOG.relative_to(ROOT)} differs from the receipts; run scripts/model-catalog/pin.py --from-receipts",
                  file=sys.stderr)
            return 1
        print("model catalog: matches receipts")
        return 0
    if args.from_receipts:
        receipts = load_receipts()
    else:
        receipts = {}
        RECEIPTS.mkdir(parents=True, exist_ok=True)
        for spec in ENTRIES:
            receipt = pin_entry(spec, args.models)
            receipt_path(spec).write_text(dump(receipt))
            receipts[spec["id"]] = receipt
            print(f"pinned {spec['repo']}@{spec['commit']}: {len(receipt['files'])} files")
    CATALOG.parent.mkdir(parents=True, exist_ok=True)
    CATALOG.write_text(dump(build_catalog(receipts)))
    print(f"wrote {CATALOG.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    os.umask(0o022)
    sys.exit(main())
