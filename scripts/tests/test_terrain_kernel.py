import importlib.util
from pathlib import Path
import tempfile
import unittest


SPEC = importlib.util.spec_from_file_location(
    "terrain_kernel", Path(__file__).parents[1] / "check-terrain-kernel.py"
)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class TerrainKernelPackagingTests(unittest.TestCase):
    def test_exact_payload_must_survive_both_linkage_paths(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory)
            output = target / "build/carto-terrain-current/out"
            output.mkdir(parents=True)
            payload = b"MTLB" + bytes(range(256)) * 8
            (output / "terrain.metallib").write_bytes(payload)
            static = target / "libcarto_ffi.a"
            dynamic = target / "libcarto_ffi.dylib"
            static.write_bytes(b"archive header" + payload + b"other objects")
            dynamic.write_bytes(b"Mach-O sections" + payload)
            self.assertEqual(MODULE.verify(target)["bytes"], len(payload))
            dynamic.write_bytes(b"Mach-O sections" + payload[:-1])
            with self.assertRaisesRegex(ValueError, "found 0"):
                MODULE.verify(target)

    def test_stale_cargo_outputs_cannot_satisfy_a_different_library_pair(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory)
            for identity in ["old", "new"]:
                output = target / f"build/carto-terrain-{identity}/out"
                output.mkdir(parents=True)
                (output / "terrain.metallib").write_bytes(
                    b"MTLB" + identity.encode() * 1024
                )
            (target / "libcarto_ffi.a").write_bytes(b"MTLB" + b"new" * 1024)
            (target / "libcarto_ffi.dylib").write_bytes(b"MTLB" + b"old" * 1024)
            with self.assertRaisesRegex(ValueError, "found 0"):
                MODULE.verify(target)


if __name__ == "__main__":
    unittest.main()
