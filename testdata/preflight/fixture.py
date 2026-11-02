#!/usr/bin/env python3
"""Build the small #893 synthetic print fixture at a new path, offline."""
import argparse
import ctypes
import ctypes.util
import hashlib
import json
from pathlib import Path
import struct
import zlib


def chunk(tag, data):
    checksum = zlib.crc32(tag + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", checksum)


def rgb_press():
    """Generate #862's synthetic RGB-output profile using the engine's Little CMS dependency."""
    library = ctypes.util.find_library("lcms2")
    if library is None:
        # Cargo filters dynamic-loader search paths in its test executables.
        # Homebrew's install prefix can still be used explicitly.
        library = next(
            (str(path) for path in (Path("/opt/homebrew/lib/liblcms2.dylib"), Path("/usr/local/lib/liblcms2.dylib")) if path.is_file()),
            None,
        )
    if library is None:
        raise RuntimeError("The print fixture requires Little CMS 2 (brew install little-cms2).")
    cms = ctypes.CDLL(library)
    cms.cmsCreate_sRGBProfile.restype = ctypes.c_void_p
    cms.cmsCloseProfile.argtypes = [ctypes.c_void_p]
    cms.cmsSetProfileVersion.argtypes = [ctypes.c_void_p, ctypes.c_double]
    cms.cmsSetDeviceClass.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
    cms.cmsSaveProfileToMem.argtypes = [
        ctypes.c_void_p, ctypes.c_void_p, ctypes.POINTER(ctypes.c_uint32)
    ]
    profile = cms.cmsCreate_sRGBProfile()
    if not profile:
        raise RuntimeError("Could not create a synthetic RGB profile.")
    try:
        cms.cmsSetProfileVersion(profile, 2.1)
        cms.cmsSetDeviceClass(profile, int.from_bytes(b"prtr", "big"))
        size = ctypes.c_uint32()
        if not cms.cmsSaveProfileToMem(profile, None, ctypes.byref(size)):
            raise RuntimeError("Could not size the synthetic RGB profile.")
        buffer = ctypes.create_string_buffer(size.value)
        if not cms.cmsSaveProfileToMem(profile, buffer, ctypes.byref(size)):
            raise RuntimeError("Could not serialize the synthetic RGB profile.")
        data = bytearray(buffer.raw)
        data[24:36] = struct.pack(">6H", 2000, 1, 1, 0, 0, 0)
        return data
    finally:
        cms.cmsCloseProfile(profile)


def write_fixture(destination):
    pixels = b"".join(
        b"\0" + bytes(x * 5 + y * 3 for x in range(32)) for y in range(16)
    )
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", 32, 16, 8, 0, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(pixels))
        + chunk(b"IEND", b"")
    )
    project = json.loads(Path(__file__).with_name("project.json").read_bytes())
    image = next(n["kind"] for n in project["pages"][0]["items"] if n["name"] == "Locator relief")
    image["sha256"] = hashlib.sha256(png).hexdigest()
    profile = rgb_press()
    destination.mkdir()
    assets = destination / "assets"
    assets.mkdir()
    (assets / "test-rgb-press.icc").write_bytes(profile)
    (assets / "gradient.png").write_bytes(png)
    (destination / "project.json").write_text(json.dumps(project, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    write_fixture(parser.parse_args().destination)
