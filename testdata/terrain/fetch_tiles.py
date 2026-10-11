#!/usr/bin/env python3
"""Fetch pinned adjacent Terrarium tiles explicitly; verify/decode offline.

No flags prints the recipe and performs no network access. Uses PNG bytes and an
independent integer RGB decoder, never the production elevation sampler/GDAL.
"""
from __future__ import annotations
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import struct
import tempfile
import zlib

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("terrain_fixture_fetch", HERE / "fetch.py")
fetch = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fetch)
DEFAULT_ROOT = HERE.parent / "downloads" / "terrain" / "tiles"


def paeth(a: int, b: int, c: int) -> int:
    p = a + b - c
    distances = (abs(p - a), abs(p - b), abs(p - c))
    return (a, b, c)[distances.index(min(distances))]


def decode_png(data: bytes, width: int = 256, height: int = 256) -> bytes:
    """Strict bounded RGB8 PNG decoding, including CRC and every row filter."""
    if not (0 < width <= 512 and 0 < height <= 512) or len(data) > 2_000_000:
        raise ValueError("PNG fixture exceeds dimensions/byte budget")
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("invalid PNG signature")
    offset, compressed, chunks = 8, bytearray(), []
    while offset < len(data):
        if offset + 12 > len(data):
            raise ValueError("truncated PNG chunk")
        size = struct.unpack_from(">I", data, offset)[0]
        kind = data[offset + 4:offset + 8]
        end = offset + 12 + size
        if end > len(data):
            raise ValueError("truncated PNG payload")
        body = data[offset + 8:end - 4]
        crc = struct.unpack_from(">I", data, end - 4)[0]
        if zlib.crc32(kind + body) != crc:
            raise ValueError("PNG CRC mismatch")
        chunks.append(kind)
        if kind == b"IHDR":
            if len(chunks) != 1 or body != struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0):
                raise ValueError("fixture must be expected-size noninterlaced RGB8")
        elif kind == b"IDAT":
            if chunks[0] != b"IHDR" or b"IEND" in chunks:
                raise ValueError("invalid PNG chunk order")
            compressed.extend(body)
        elif kind == b"IEND":
            if body or end != len(data):
                raise ValueError("invalid PNG end")
        elif kind[0] & 32 == 0:
            raise ValueError("unsupported critical PNG chunk")
        offset = end
    if not chunks or chunks[0] != b"IHDR" or chunks[-1] != b"IEND" or not compressed:
        raise ValueError("missing PNG data/header/end")
    stride = width * 3
    expected = height * (stride + 1)
    inflater = zlib.decompressobj()
    packed = inflater.decompress(compressed, expected + 1)
    if len(packed) != expected or not inflater.eof or inflater.unused_data or inflater.unconsumed_tail:
        raise ValueError("PNG decoded bytes exceed or differ from exact dimensions")
    output = bytearray()
    previous = bytes(stride)
    for y in range(height):
        pos = y * (stride + 1)
        filtering = packed[pos]
        if filtering > 4:
            raise ValueError("invalid PNG row filter")
        row = bytearray(packed[pos + 1:pos + 1 + stride])
        for x in range(stride):
            a, b, c = (row[x - 3] if x >= 3 else 0), previous[x], (previous[x - 3] if x >= 3 else 0)
            predictor = (0, a, b, (a + b) // 2, paeth(a, b, c))[filtering]
            row[x] = (row[x] + predictor) & 255
        output.extend(row)
        previous = row
    return bytes(output)


def height_metres(rgb: bytes) -> float:
    r, g, b = rgb
    return (r * 65536 + g * 256 + b - 8388608) / 256


def verify_and_decode(manifest: dict, root: Path) -> bytes:
    decoded = []
    for tile in manifest["tiles"]:
        path = root / tile["filename"]
        fetch.verify_bytes(path, tile["bytes"], tile["sha256"])
        rgb = decode_png(path.read_bytes(), *tile["dimensions"])
        for sample in tile["samples"]:
            x, y = sample["pixel"]
            triple = rgb[3 * (y * 256 + x):3 * (y * 256 + x + 1)]
            if list(triple) != sample["channels"] or height_metres(triple) != sample["height_m"]:
                raise ValueError("independent known-height sample differs")
        decoded.append(rgb)
    # Fixed west/east recipe: physical adjacent cells, not duplicated edge pixels.
    if len(decoded) != 2 or manifest["tiles"][1]["xyz"] != [12, 2134, 1454]:
        raise ValueError("unexpected mosaic recipe")
    mosaic = bytearray()
    for y in range(256):
        for rgb in decoded:
            for x in range(256):
                offset = 3 * (y * 256 + x)
                mosaic.extend(struct.pack("<f", height_metres(rgb[offset:offset + 3])))
    expected = manifest["decoded_mosaic"]
    if len(mosaic) != expected["bytes"] or hashlib.sha256(mosaic).hexdigest() != expected["sha256"]:
        raise ValueError("decoded mosaic identity differs")
    cached_mosaic = root / expected["filename"]
    if cached_mosaic.exists():
        fetch.verify_bytes(cached_mosaic, expected["bytes"], expected["sha256"])
    cross = expected["cross_edge_sample"]
    values = [struct.unpack_from("<f", mosaic, 4 * (127 * 512 + x))[0] for x in cross["columns"]]
    if values != cross["heights_m"] or (-values[0] + 9 * values[1] + 9 * values[2] - values[3]) / 16 != 8329267 / 4096:
        raise ValueError("independent cross-edge point-cubic fixture differs")
    return bytes(mosaic)


def publish_mosaic(manifest: dict, root: Path, data: bytes) -> None:
    target = root / manifest["decoded_mosaic"]["filename"]
    if target.exists():
        fetch.verify_bytes(target, len(data), hashlib.sha256(data).hexdigest())
        return
    fd, name = tempfile.mkstemp(prefix=".terrain-tile-", dir=root)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
        os.link(name, target)
    finally:
        Path(name).unlink(missing_ok=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--fetch", action="store_true", help="explicit network opt-in, pinned S3 object versions")
    action.add_argument("--verify", action="store_true", help="offline PNG identity/height/mosaic checks")
    parser.add_argument("--root", type=Path, default=DEFAULT_ROOT)
    args = parser.parse_args()
    manifest = json.loads((HERE / "tiles.json").read_text())
    if not (args.fetch or args.verify):
        print(f'{manifest["id"]}: 2 adjacent 256px RGB8 tiles, 271837 source bytes; use --fetch or --verify')
        return
    try:
        if args.fetch:
            for tile in manifest["tiles"]:
                fetch.download(tile["versioned_url"], args.root / tile["filename"], tile["bytes"], tile["sha256"], manifest["maximum_source_bytes"])
        mosaic = verify_and_decode(manifest, args.root)
        if args.fetch:
            publish_mosaic(manifest, args.root, mosaic)
        print(f'verified {manifest["id"]}; decoded mosaic SHA256 {hashlib.sha256(mosaic).hexdigest()}')
    except (ValueError, OSError, zlib.error) as error:
        parser.exit(1, f"terrain tile check failed: {error}\n")


if __name__ == "__main__":
    main()
