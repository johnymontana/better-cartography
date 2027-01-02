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
    def test_install_names_resolve_to_the_bundled_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            proj, gdal = root / "libproj.25.9.8.1.dylib", root / "libgdal.39.3.13.1.dylib"
            for library, alias in ((proj, "libproj.25.dylib"), (gdal, "libgdal.39.dylib")):
                library.touch()
                (root / alias).symlink_to(library.name)
            found = {proj: {"component": "proj"}, gdal: {"component": "gdal"}}
            self.assertEqual(BUNDLE.executable_native_changes([
                "@rpath/libgdal.39.dylib", str(root / "libproj.25.dylib"), "/usr/lib/libc++.1.dylib",
                "/System/Library/Frameworks/Metal.framework/Metal", "@rpath/MLX.framework/MLX",
            ], found, root), [
                "-change", "@rpath/libgdal.39.dylib", "@executable_path/../Frameworks/libgdal.39.3.13.1.dylib",
                "-change", str(root / "libproj.25.dylib"), "@executable_path/../Frameworks/libproj.25.9.8.1.dylib",
            ])

    def test_homebrew_and_unknown_libraries_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            with self.assertRaisesRegex(ValueError, "outside the pinned closure"):
                BUNDLE.executable_native_changes(["/opt/homebrew/opt/proj/lib/libproj.25.dylib"], {}, root)
            self.assertEqual(BUNDLE.component_for(root / "libgeos_c.1.20.5.dylib", root), "geos")
            for path in (root / "libunexpected.1.dylib", Path("/opt/homebrew/lib/libproj.25.dylib")):
                with self.assertRaisesRegex(ValueError, "outside the pinned native prefix"):
                    BUNDLE.component_for(path, root)


if __name__ == "__main__":
    unittest.main()
