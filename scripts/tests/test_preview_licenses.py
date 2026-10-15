"""Pinned Skia mirror notices use the official source without weakening validation."""
import argparse
import base64
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("preview_licenses", ROOT / "scripts/collect-preview-licenses.py")
LICENSES = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(LICENSES)

REVISION = "169895d529dfce00390a20e69c2f516066fe7a3b"
MIRROR = "https://skia.googlesource.com/external/github.com/GPUOpen-LibrariesAndSDKs/D3D12MemoryAllocator.git"
UPSTREAM = "https://github.com/GPUOpen-LibrariesAndSDKs/D3D12MemoryAllocator"
COMPONENT = "embedded/skia-deps/d3d12allocator"


def git_blob(data):
    return hashlib.sha1(b"blob " + str(len(data)).encode() + b"\0" + data).hexdigest()


class PreviewLicenseTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        root = Path(self.directory.name)
        self.collector = LICENSES.Collector(argparse.Namespace(
            output=root / "notices", cache=root / "cache", fetch=False))

    def github_fixture(self, notices=None):
        notices = notices or {"LICENSE.txt": b"fixture license\n", "NOTICES.txt": b"fixture attribution\n"}
        base = UPSTREAM.removeprefix("https://github.com/")
        tree_url = f"https://api.github.com/repos/{base}/git/trees/{REVISION}?recursive=1"
        tree = {"truncated": False, "tree": [
            {"path": name, "type": "blob", "size": len(data), "sha": git_blob(data)}
            for name, data in notices.items()]}
        responses = {tree_url: json.dumps(tree).encode()}
        responses.update({f"https://raw.githubusercontent.com/{base}/{REVISION}/{name}": data
                          for name, data in notices.items()})
        return tree_url, tree, responses

    def test_explicit_mirrors_map_to_official_repository(self):
        for host in ("skia.googlesource.com", "chromium.googlesource.com"):
            for suffix in ("", ".git", "/", ".git/"):
                with self.subTest(host=host, suffix=suffix):
                    source = f"https://{host}/external/github.com/GPUOpen-LibrariesAndSDKs/D3D12MemoryAllocator{suffix}"
                    self.assertEqual(LICENSES.skia_notice_repository(source), UPSTREAM)
        # A single-character owner and a repository with punctuation remain safe.
        self.assertEqual(LICENSES.skia_notice_repository(
            "https://skia.googlesource.com/external/github.com/a/repo_name-1.2.git"),
            "https://github.com/a/repo_name-1.2")

    def test_actual_mirror_revision_uses_bounded_tree_and_verified_blobs(self):
        tree_url, _, responses = self.github_fixture()
        with patch.object(self.collector, "get", side_effect=lambda url, limit: responses[url]) as get:
            files = self.collector.googlesource_notices(MIRROR, REVISION, COMPONENT)
        self.assertEqual(get.call_args_list[0].args, (tree_url, LICENSES.MAX_TREE))
        self.assertEqual(len(files), 2)
        self.assertEqual([Path(file["file"]).name for file in files], ["LICENSE.txt", "NOTICES.txt"])
        for file, call in zip(files, get.call_args_list[1:]):
            self.assertEqual(call.args[1], LICENSES.MAX_FILE)
            self.assertEqual(file["origin"], call.args[0])
            self.assertIn(f"/{REVISION}/", file["origin"])
            self.assertTrue(file["origin"].startswith("https://raw.githubusercontent.com/"))
            data = (self.collector.args.output / file["file"]).read_bytes()
            self.assertEqual(file["sha256"], hashlib.sha256(data).hexdigest())
            self.assertEqual(file["bytes"], len(data))

    def test_non_github_google_notices_keep_gitiles_and_blob_validation(self):
        data = b"non-GitHub fixture license\n"
        tree = b")]}'\n" + json.dumps({"entries": [
            {"name": "LICENSE", "type": "blob", "id": git_blob(data)}]}).encode()
        for source in ("https://chromium.googlesource.com/webm/libwebp",
                       "https://skia.googlesource.com/external/freetype.git/"):
            with self.subTest(source=source):
                repository = source.removesuffix("/")
                self.assertEqual(LICENSES.skia_notice_repository(source), repository)
                tree_url = f"{repository}/+/{REVISION}/?format=JSON"
                file_url = f"{repository}/+/{REVISION}/LICENSE?format=TEXT"
                responses = {tree_url: tree, file_url: base64.b64encode(data)}
                with patch.object(self.collector, "get", side_effect=lambda url, limit: responses[url]):
                    files = self.collector.googlesource_notices(source, REVISION, "embedded/non-github")
                self.assertEqual([file["origin"] for file in files], [file_url])

    def test_ambiguous_or_untrusted_repository_paths_fail_before_fetch(self):
        invalid = [
            MIRROR.replace("https:", "http:"),
            MIRROR.replace("skia.googlesource.com", "evil.example"),
            MIRROR.replace("skia.googlesource.com", "skia.googlesource.com.evil.example"),
            MIRROR.replace("skia.googlesource.com", "user@skia.googlesource.com"),
            MIRROR.replace("skia.googlesource.com", "skia.googlesource.com:443"),
            MIRROR + "?", MIRROR + "#", MIRROR + "?branch=main", MIRROR + "#main",
            MIRROR + "/extra", MIRROR + "//", MIRROR + "/../other",
            MIRROR.replace("/external/", "/external//"),
            MIRROR.replace("/github.com/", "/github.com/../"),
            MIRROR.replace("/github.com/", "/github.com/%2f"),
            MIRROR.replace("/github.com/", "/github.com/\\"),
            MIRROR.replace("/GPUOpen-", "/-GPUOpen-"),
            MIRROR.replace("/GPUOpen-", "/GPU.Open-"),
            MIRROR.replace("/D3D12MemoryAllocator.git", "/.git"),
            "https://skia.googlesource.com/external/github.com",
            "https://skia.googlesource.com/external/github.com/owner",
            MIRROR + "\n",
        ]
        with patch.object(self.collector, "get") as get, patch.object(self.collector, "upstream") as upstream:
            for source in invalid:
                with self.subTest(source=source), self.assertRaises(ValueError):
                    self.collector.googlesource_notices(source, REVISION, COMPONENT)
            get.assert_not_called()
            upstream.assert_not_called()

    def test_mutable_or_malformed_revisions_fail_before_fetch(self):
        with patch.object(self.collector, "get") as get, patch.object(self.collector, "upstream") as upstream:
            for revision in ("main", "v1.0", REVISION[:-1], REVISION + "0", REVISION.upper(), "g" * 40):
                with self.subTest(revision=revision), self.assertRaises(ValueError):
                    self.collector.googlesource_notices(MIRROR, revision, COMPONENT)
            get.assert_not_called()
            upstream.assert_not_called()

    def test_truncated_upstream_tree_is_still_rejected(self):
        tree_url, tree, responses = self.github_fixture()
        tree["truncated"] = True
        responses[tree_url] = json.dumps(tree).encode()
        with patch.object(self.collector, "get", side_effect=lambda url, limit: responses[url]):
            with self.assertRaisesRegex(ValueError, "Incomplete upstream tree"):
                self.collector.googlesource_notices(MIRROR, REVISION, COMPONENT)

    def test_tampered_upstream_blob_is_still_rejected(self):
        _, _, responses = self.github_fixture()
        raw = next(url for url in responses if "raw.githubusercontent.com" in url)
        responses[raw] += b"tampered"
        with patch.object(self.collector, "get", side_effect=lambda url, limit: responses[url]):
            with self.assertRaisesRegex(ValueError, "Pinned Git blob mismatch"):
                self.collector.googlesource_notices(MIRROR, REVISION, COMPONENT)
        self.assertFalse(self.collector.args.output.exists())

    def test_oversized_upstream_notice_is_still_rejected(self):
        tree_url, tree, responses = self.github_fixture()
        tree["tree"][0]["size"] = LICENSES.MAX_FILE + 1
        responses[tree_url] = json.dumps(tree).encode()
        with patch.object(self.collector, "get", side_effect=lambda url, limit: responses[url]) as get:
            with self.assertRaisesRegex(ValueError, "Upstream notice too large"):
                self.collector.googlesource_notices(MIRROR, REVISION, COMPONENT)
        self.assertEqual(get.call_count, 1)

    def test_skia_deps_records_original_pin_and_actual_notice_origins(self):
        _, _, responses = self.github_fixture()
        skia_revision = "61e7ca4e99062cdd0ab69445d5963fb3365778f6"
        deps_url = f"https://raw.githubusercontent.com/rust-skia/skia/{skia_revision}/DEPS"
        responses[deps_url] = f'  "third_party/externals/d3d12allocator": "{MIRROR}@{REVISION}",\n'.encode()
        original_upstream = self.collector.upstream

        def upstream(repository, revision, component):
            if repository == "https://github.com/rust-skia/skia":
                return []  # The enclosing Skia notice inventory is outside this focused fixture.
            return original_upstream(repository, revision, component)

        with patch.object(self.collector, "get", side_effect=lambda url, limit: responses[url]), \
                patch.object(self.collector, "upstream", side_effect=upstream):
            self.collector.skia_deps()
        dependency = self.collector.entries[-1]
        self.assertEqual(dependency["name"], "skia-deps-d3d12allocator")
        self.assertEqual(dependency["repository"], MIRROR)
        self.assertEqual(dependency["revision"], REVISION)
        self.assertEqual(len(dependency["files"]), 2)
        for file in dependency["files"]:
            self.assertTrue(file["origin"].startswith(
                f"https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/D3D12MemoryAllocator/{REVISION}/"))


if __name__ == "__main__":
    unittest.main()
