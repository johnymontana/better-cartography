"""Guard the shared floor and document declarations in the XcodeGen specs."""

from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]


class IOSSpecTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        for name in (
            "scripts/check-uti-declarations.py",
            "app/project.yml",
            "app/iOS/project.yml",
        ):
            target = self.root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / name, target)
        self.ios = self.root / "app/iOS/project.yml"
        self.original = self.ios.read_text()

    def check(self, ios=None):
        if ios is not None:
            self.assertNotEqual(ios, self.original)
            self.ios.write_text(ios)
        result = subprocess.run(
            [str(self.root / "scripts" / "check-uti-declarations.py")], capture_output=True, text=True
        )
        if ios is None:
            self.assertEqual(result.returncode, 0, result.stderr)
        else:
            self.assertNotEqual(result.returncode, 0, result.stdout)
        return result

    def test_document_type_requires_matching_exports(self):
        self.check()
        for before, after in (
            ("com.bettercartography.bcarto.project", "com.example.other"),
            ("public.composite-content", "public.data"),
            ("[bcarto]", "[carto]"),
            ("UTExportedTypeDeclarations", "UTImportedTypeDeclarations"),
        ):
            with self.subTest(before=before):
                self.check(self.original.replace(before, after))

    def test_reader_cannot_export_or_import_projects(self):
        for key in ("UTExportedTypeDeclarations", "UTImportedTypeDeclarations"):
            with self.subTest(key=key):
                result = self.check(self.original.replace(
                    "properties:\n", f"properties:\n        {key}:\n"
                    "          - UTTypeIdentifier: com.bettercartography.bcarto.project\n", 1
                ))
                self.assertIn("com.bettercartography.bcarto.project", result.stderr)


if __name__ == "__main__":
    unittest.main()
