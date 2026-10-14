"""The offline model bundle recipe (#503), offline, on a tiny fake store.

`scripts/model-catalog/bundle.py` must write exactly the layout the app's
`OfflineBundleImporter` reads, refuse (writing nothing) on any hash, size, missing-file,
licence or notice problem, and the committed notices must match their pins and cover the
shipped catalog. No network, no real model store.
"""
from pathlib import Path
import argparse
import hashlib
import importlib.util
import json
import sys
import tempfile
import unittest

ROOT = Path(__file__).parents[2]
sys.path.insert(0, str(ROOT / "scripts/model-catalog"))
import bundle  # noqa: E402

COMMIT = "a" * 40
REPO = "test-org/fake-model-4bit"
FILES = {"config.json": b'{"model_type": "fake"}', "tokenizer.json": b"{}" * 40,
         "templates/chat.jinja": b"{{ messages }}", "model.safetensors": bytes(range(256)) * 64,
         "README.md": b"---\nlicense: apache-2.0\n---\n"}


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


class Fixture:
    """A Hugging Face cache layout with one entry, its catalog and its notices."""

    def __init__(self, root: Path, spdx="Apache-2.0", entry_id="fake-model-4bit"):
        self.root = root
        self.store = root / "Models"
        repo_dir = self.store / bundle.repo_directory(REPO)
        snapshot = repo_dir / "snapshots" / COMMIT
        (repo_dir / "blobs").mkdir(parents=True)
        files = []
        for path, data in FILES.items():
            blob = repo_dir / "blobs" / digest(data)
            blob.write_bytes(data)
            link = snapshot / path
            link.parent.mkdir(parents=True, exist_ok=True)
            depth = path.count("/")
            link.symlink_to("../" * (depth + 2) + "blobs/" + digest(data))
            files.append({"path": path, "sha256": digest(data), "bytes": len(data)})
        self.entry_id = entry_id
        self.catalog = {"schema_version": 1, "pinned_at": "2026-10-13", "profiles": [],
                        "entries": [{"id": entry_id, "role": "text",
                                     "reference": {"kind": "mlx", "repo": REPO, "revision": COMMIT},
                                     "files": files, "total_bytes": sum(f["bytes"] for f in files),
                                     "licence": {"spdx": spdx, "files": ["README.md"]}}]}
        self.notices = root / "notices"
        (self.notices / entry_id).mkdir(parents=True)
        (self.notices / entry_id / "LICENSE").write_bytes(b"Apache License 2.0 (fake)\n")
        (self.notices / entry_id / "NOTICE").write_bytes(b"Fake notice\n")
        self.pins = {entry_id: {name: {"sha256": digest((self.notices / entry_id / name).read_bytes())}
                                for name in bundle.NOTICE_FILES}}
        self.output = root / "out" / "Better-Cartography-0.3.0-m3-models"

    def build(self, **kwargs):
        return bundle.build_model_bundle(self.catalog, self.store, self.output, self.notices,
                                         notice_pins=kwargs.pop("notice_pins", self.pins), **kwargs)

    def blob(self, path):
        return self.store / bundle.repo_directory(REPO) / "blobs" / digest(FILES[path])


class ModelBundleTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.fixture = Fixture(Path(self.temporary.name))

    def tearDown(self):
        self.temporary.cleanup()

    def assertRefused(self, fragment, **kwargs):
        with self.assertRaises(bundle.BundleError) as caught:
            self.fixture.build(**kwargs)
        self.assertTrue(any(fragment in p for p in caught.exception.problems), caught.exception.problems)
        self.assertFalse(self.fixture.output.exists())
        parent = self.fixture.output.parent
        self.assertEqual([p.name for p in parent.iterdir()] if parent.exists() else [], [])

    def test_round_trip_layout_manifest_notices_and_sums(self):
        manifest = self.fixture.build()
        out = self.fixture.output
        # OfflineBundleImporter.Manifest, snake_case, exactly.
        self.assertEqual(manifest, {"schema_version": 1, "catalog_pinned_at": "2026-10-13",
                                    "entries": [{"id": "fake-model-4bit", "repo": REPO, "commit": COMMIT,
                                                 "files": self.fixture.catalog["entries"][0]["files"]}]})
        self.assertEqual(json.loads((out / "model-bundle.json").read_text()), manifest)
        # DirectoryTransport.entryDirectory: <bundle>/models--<org>--<name>/<commit>/<path>, real files.
        entry_dir = out / "models--test-org--fake-model-4bit" / COMMIT
        for path, data in FILES.items():
            self.assertFalse((entry_dir / path).is_symlink())
            self.assertEqual((entry_dir / path).read_bytes(), data)
        for name in bundle.NOTICE_FILES:
            self.assertEqual((out / "notices/fake-model-4bit" / name).read_bytes(),
                             (self.fixture.notices / "fake-model-4bit" / name).read_bytes())
        sums = [line.split("  ", 1) for line in (out / "SHA256SUMS").read_text().splitlines()]
        listed = {path for _, path in sums}
        expected = {f"models--test-org--fake-model-4bit/{COMMIT}/{p}" for p in FILES}
        expected |= {"notices/fake-model-4bit/LICENSE", "notices/fake-model-4bit/NOTICE", "model-bundle.json"}
        self.assertEqual(listed, expected)
        self.assertEqual([p for _, p in sums], sorted(p for _, p in sums))
        for sha, path in sums:
            self.assertEqual(sha, digest((out / path).read_bytes()), path)
        everything = {p.relative_to(out).as_posix() for p in out.rglob("*") if p.is_file()}
        self.assertEqual(everything, expected | {"SHA256SUMS"})
        record = bundle.bundle_record(out.name, out, self.fixture.catalog)
        self.assertEqual(record["manifest_sha256"], digest((out / "model-bundle.json").read_bytes()))
        self.assertEqual(record["entries"], [{"id": "fake-model-4bit", "repo": REPO, "commit": COMMIT,
                                              "bytes": self.fixture.catalog["entries"][0]["total_bytes"]}])
        self.assertEqual(record["notices"], ["notices/fake-model-4bit/LICENSE", "notices/fake-model-4bit/NOTICE"])

    def test_a_flipped_byte_refuses_before_copying(self):
        blob = self.fixture.blob("model.safetensors")
        data = bytearray(blob.read_bytes())
        data[100] ^= 1
        blob.write_bytes(bytes(data))
        self.assertRefused("model.safetensors SHA-256")

    def test_a_wrong_size_refuses(self):
        self.fixture.blob("config.json").write_bytes(FILES["config.json"] + b" ")
        self.assertRefused("config.json has")

    def test_a_missing_file_refuses(self):
        (self.fixture.store / bundle.repo_directory(REPO) / "snapshots" / COMMIT / "README.md").unlink()
        self.assertRefused("README.md is missing")

    def test_a_licence_outside_the_allowlist_refuses(self):
        self.fixture.catalog["entries"][0]["licence"]["spdx"] = "Qwen-Research"
        self.assertRefused("not redistributable")

    def test_a_changed_or_unpinned_notice_refuses(self):
        (self.fixture.notices / "fake-model-4bit/NOTICE").write_bytes(b"edited\n")
        self.assertRefused("notice NOTICE SHA-256")
        self.assertRefused("no notice pins", notice_pins={})

    def test_an_existing_destination_is_never_overwritten(self):
        self.fixture.output.mkdir(parents=True)
        with self.assertRaisesRegex(bundle.BundleError, "refusing to overwrite"):
            self.fixture.build()

    def test_check_only_writes_nothing(self):
        manifest = self.fixture.build(check_only=True)
        self.assertEqual(manifest["entries"][0]["id"], "fake-model-4bit")
        self.assertFalse(self.fixture.output.exists())

    def test_the_command_line_exits_non_zero_on_refusal(self):
        pins = Path(self.temporary.name) / "pins.json"
        pins.write_text(json.dumps(self.fixture.pins))
        catalog = Path(self.temporary.name) / "catalog.json"
        catalog.write_text(json.dumps(self.fixture.catalog))
        args = ["--catalog", str(catalog), "--models", str(self.fixture.store), "--notices", str(self.fixture.notices),
                "--notice-pins", str(pins), "--output", str(self.fixture.output)]
        self.assertEqual(bundle.main(args + ["--check"]), 0)
        self.assertEqual(bundle.main(args), 0)
        self.assertEqual(bundle.main(args), 1)  # exists


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, ROOT / path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class PreviewPackagingTests(unittest.TestCase):
    """package-preview.py --model-bundle and collect-preview-licenses.py use the recipe."""

    def test_package_preview_records_the_bundle_and_refuses_a_bad_store(self):
        package = load("package_preview", "scripts/package-preview.py")
        with tempfile.TemporaryDirectory() as directory:
            fixture = Fixture(Path(directory))
            module = package.model_bundle_module()
            # The fixture's notices stand in for the committed ones.
            module.NOTICES = fixture.notices
            record = package.write_model_bundle(module, fixture.catalog, fixture.pins, fixture.store, fixture.output)
            self.assertEqual(record["name"], fixture.output.name)
            self.assertEqual([e["id"] for e in record["entries"]], ["fake-model-4bit"])
            self.assertEqual(record["manifest_sha256"], digest((fixture.output / "model-bundle.json").read_bytes()))
            fixture.blob("README.md").write_bytes(b"tampered")
            with self.assertRaisesRegex(ValueError, "Offline model bundle refused: .*README.md"):
                package.write_model_bundle(module, fixture.catalog, fixture.pins, fixture.store,
                                           fixture.output.with_name("second"))
        catalog, pins = package.model_bundle_inputs(package.model_bundle_module())
        self.assertEqual(sorted(pins), sorted(e["id"] for e in catalog["entries"]))

    def test_collected_notices_list_the_model_notices(self):
        licenses = load("collect_preview_licenses", "scripts/collect-preview-licenses.py")
        with tempfile.TemporaryDirectory() as directory:
            collector = licenses.Collector(argparse.Namespace(output=Path(directory)))
            collector.model_notices()
            self.assertEqual(collector.missing, [])
            catalog = json.loads(bundle.CATALOG.read_text())
            self.assertEqual([e["name"] for e in collector.entries], [e["id"] for e in catalog["entries"]])
            for entry in collector.entries:
                self.assertEqual(entry["ecosystem"], "model")
                self.assertEqual(entry["license_expression"], "Apache-2.0")
                self.assertEqual([Path(f["file"]).name for f in entry["files"]], ["LICENSE", "NOTICE"])
                for file in entry["files"]:
                    self.assertEqual(digest((Path(directory) / file["file"]).read_bytes()), file["sha256"])


class CommittedNoticesTests(unittest.TestCase):
    """deps/preview/model-notices covers exactly the shipped catalog and matches its pins."""

    def test_every_shipped_entry_is_apache_and_its_notices_match_their_pins(self):
        catalog = json.loads(bundle.CATALOG.read_text())
        pins = json.loads(bundle.NOTICE_PINS.read_text())
        self.assertEqual(sorted(pins), sorted(e["id"] for e in catalog["entries"]))
        for entry in catalog["entries"]:
            with self.subTest(entry=entry["id"]):
                self.assertIn(entry["licence"]["spdx"], bundle.ALLOWED_SPDX)
                self.assertTrue(pins[entry["id"]]["LICENSE"]["source"].startswith("https://huggingface.co/Qwen/"))
                for name in bundle.NOTICE_FILES:
                    data = (bundle.NOTICES / entry["id"] / name).read_bytes()
                    self.assertEqual(digest(data), pins[entry["id"]][name]["sha256"], name)
                licence = (bundle.NOTICES / entry["id"] / "LICENSE").read_text()
                self.assertIn("Apache License", licence)
                self.assertIn("Version 2.0, January 2004", licence)
                notice = (bundle.NOTICES / entry["id"] / "NOTICE").read_text()
                repo, commit = entry["reference"]["repo"], entry["reference"]["revision"]
                self.assertIn(f"{repo}\n", notice)
                self.assertIn(commit, notice)
                self.assertIn("mlx-community", notice)
                self.assertIn("Alibaba Cloud", notice)

    def test_the_shipped_manifest_lists_every_catalog_file(self):
        catalog = json.loads(bundle.CATALOG.read_text())
        manifest = bundle.manifest_for(catalog)
        self.assertEqual(manifest["catalog_pinned_at"], catalog["pinned_at"])
        for entry, listed in zip(catalog["entries"], manifest["entries"]):
            self.assertEqual(listed["files"], entry["files"])
            self.assertEqual(listed["commit"], entry["reference"]["revision"])


if __name__ == "__main__":
    unittest.main()
