"""Run a pinned, check-only callas pdfToolbox profile on the #899 corpus."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CORPUS = ROOT / "testdata/m5/pdfx"
CASES = {
    "press.pdf": None,
    "press-compressed.pdf": None,
    "missing-output-intent.pdf": "X4-07",
    "outside-trim.pdf": "X4-08",
    "missing-font.pdf": "X4-09",
}


def require(condition, why):
    if not condition:
        raise ValueError(why)


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def generate(directory):
    subprocess.run(
        ["cargo", "test", "--locked", "-p", "carto-render", "--lib", "--",
         "--ignored", "--exact", "pdf::pdfx::tests::export_pdfx_validation_corpus"],
        cwd=ROOT / "engine", check=True,
        env={**os.environ, "CARTO_PDFX_CORPUS": str(directory.resolve())},
    )
    check_corpus(directory)


def check_corpus(directory):
    require(directory.is_dir(), "missing corpus")
    found = {p.name for p in directory.iterdir() if p.suffix.lower() == ".pdf"}
    require(found == set(CASES), f"unexpected or missing PDF files: {sorted(found ^ set(CASES))}")
    seen = set()
    for name in CASES:
        path = directory / name
        require(path.is_file() and not path.is_symlink(), f"{name} is not a regular PDF")
        with path.open("rb") as f:
            require(f.read(5) == b"%PDF-", f"invalid PDF header in {name}")
        seen.add(digest(path))
    require(len(seen) == len(CASES), "duplicate PDF bytes in the corpus")


def verify_pins(tool, profile, lock):
    require(tool.is_file() and os.access(tool, os.X_OK), "missing callas pdfToolbox executable")
    require(profile.is_file() and profile.suffix.lower() == ".kfpx", "missing PDF/X-4 check profile")
    require(digest(tool) == lock["binary_sha256"], "pdfToolbox binary differs from the reviewed version")
    require(digest(profile) == lock["profile_sha256"], "PDF/X-4 profile differs from the reviewed one")
    codes = lock["error_ids"]
    require(set(codes) == set(CASES.values()) - {None}, "pin all three negative control IDs")
    require(all(isinstance(v, str) and v.strip() for v in codes.values())
            and len(set(codes.values())) == len(codes), "expected distinct non-empty error IDs")
    version = subprocess.run([str(tool), "--version"], check=True, capture_output=True,
                             text=True, timeout=30).stdout.strip()
    require(version and version == lock["version"], "pdfToolbox --version output differs from lock")


def error_groups(report):
    """One set per error hit. Never search comments, profile names or the PDF text."""
    steps = report["result"]["steps"]
    require(isinstance(steps, list) and steps, "no executed preflight steps")
    errors = []
    for step in steps:
        require(isinstance(step, dict) and not step.get("fixups"), "unexpected processing or fixups")
        checks = step["checks"]
        require(isinstance(checks, list) and checks, "the check-only profile contains no checks")
        for check in checks:
            severity = check["severity"].lower()
            require(severity in {"info", "warning", "error"}, "unknown check severity")
            hits = check.get("hits", [])
            require(isinstance(hits, list), "malformed hits")
            if severity != "error" or not hits:
                continue
            for hit in hits:
                ids = {t["id"] for t in hit.get("triggers", [])}
                if check.get("customId"):
                    ids.add(check["customId"])
                require(ids, "no stable ID for an error hit")
                errors.append(ids)
    return errors


def validate(tool, profile, lock, corpus, out):
    verify_pins(tool, profile, lock)
    check_corpus(corpus)
    entries = []
    for name, expected in CASES.items():
        # Work on a private copy. The validator must never change the original
        # or encounter a stale report left behind by a previous invocation.
        target = out / name
        shutil.copyfile(corpus / name, target)
        before = digest(target)
        report = out / (name + ".json")
        proc = subprocess.run(
            [str(tool), "--analyze", "--timeout=120",
             "--report=JSONV2,ALWAYS,ALLCHECKS,PATH=" + report.name, str(profile), name],
            cwd=out, timeout=150, capture_output=True,
        )
        require(proc.returncode in (0, 1, 2, 3), f"{name}: pdfToolbox exit {proc.returncode}")
        require(before == digest(target), f"{name}: validator changed its input")
        require(report.is_file() and not report.is_symlink(), f"{name}: missing JSON v2 report")
        groups = error_groups(json.loads(report.read_bytes()))
        if expected is None:
            ok = proc.returncode == 0 and not groups
        else:
            code = lock["error_ids"][expected]
            ok = proc.returncode == 3 and bool(groups) and all(code in group for group in groups)
        entries.append(dict(file=name, sha256=before, report=report.name, report_sha256=digest(report),
                            return_code=proc.returncode, expected=expected, matched=ok,
                            errors=[sorted(group) for group in groups]))
    # Never include CLI stdout, environment or the license section in the index.
    passed = all(entry["matched"] for entry in entries)
    pins = {k: lock[k] for k in ("version", "binary_sha256", "profile_sha256", "error_ids")}
    (out / "index.json").write_text(json.dumps(
        {"validator": pins, "matched": passed, "cases": entries}, indent=2, sort_keys=True) + "\n")
    for entry in entries:
        expected = entry["expected"]
        result = ("EXPECTED FAILURE " + expected if expected else "PASS") if entry["matched"] else "FAIL"
        print(result, entry["file"], entry["errors"])
    return 0 if passed else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tool", type=Path, default=shutil.which("pdfToolbox"))
    parser.add_argument("--profile", type=Path)
    parser.add_argument("--lock", type=Path, help="reviewed local binary, version, profile and check IDs")
    parser.add_argument("--corpus", type=Path, help="existing #899 PDF directory")
    parser.add_argument("--out", type=Path, help="new private report directory")
    parser.add_argument("--generate-only", type=Path, metavar="NEW_DIRECTORY")
    args = parser.parse_args()
    try:
        if args.generate_only:
            generate(args.generate_only)
            print("UNQUALIFIED: corpus exported without independent validation")
            return 2
        require(args.tool and args.profile and args.lock,
                "supply --tool, --profile and --lock for independent PDF/X-4 validation")
        lock = json.loads(args.lock.read_bytes())
        tool, profile = args.tool.resolve(), args.profile.resolve()
        if args.out:
            args.out.mkdir(mode=0o700, parents=True, exist_ok=False)
            out = args.out.resolve()
        else:
            out = Path(tempfile.mkdtemp(prefix="carto-pdfx-")).resolve()
        print("Private evidence directory", out, flush=True)
        corpus = args.corpus or CORPUS
        if not args.corpus and not corpus.exists():
            verify_pins(tool, profile, lock)
            corpus = out / "generated"
            generate(corpus)
        return validate(tool, profile, lock, corpus, out)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError) as exc:
        print("UNQUALIFIED:", exc, file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
