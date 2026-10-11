"""Direct terrain PROJ links must use the same pinned preview closure as GDAL."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("preview_native", ROOT / "scripts/bundle-preview-native.py")
BUNDLE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(BUNDLE)


class PreviewNativeLinksTests(unittest.TestCase):
    def test_direct_proj_alias_and_private_gdal_are_relocated(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            proj = root / "libproj.25.dylib"
            proj.touch()
            alias = root / "libproj.dylib"
            alias.symlink_to(proj)
            private_gdal = root / "libgdal.39.dylib"
            found = {proj: {"formula": "proj"}, private_gdal: {"formula": "gdal"}}
            dev_gdal = "/development/libgdal.39.dylib"
            self.assertEqual(BUNDLE.executable_native_changes([
                dev_gdal, str(alias), "/usr/lib/libc++.1.dylib",
                "/System/Library/Frameworks/Metal.framework/Metal", "@rpath/MLX.framework/MLX",
            ], found), [
                "-change", dev_gdal, "@executable_path/../Frameworks/libgdal.39.dylib",
                "-change", str(alias), "@executable_path/../Frameworks/libproj.25.dylib",
            ])

    def test_unpinned_direct_dependency_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            library = Path(directory) / "libunexpected.dylib"
            library.touch()
            with self.assertRaisesRegex(ValueError, "outside the pinned closure"):
                BUNDLE.executable_native_changes([str(library)], {})


if __name__ == "__main__":
    unittest.main()
