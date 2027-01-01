"""Deterministic synthetic OSM v0.6 snapshots. No service or real location data."""
import struct
from pathlib import Path

ROOT = Path(__file__).parent


def var(n):
    return bytes([n]) if n < 128 else bytes([(n & 127) | 128]) + var(n >> 7)


def field(key, value):
    if isinstance(value, int):
        return var(key * 8) + var(value)
    return var(key * 8 + 2) + var(len(value)) + value


def packed(key, *numbers):
    return field(key, b"".join(map(var, numbers)))


def blob(kind, raw):
    body = field(1, raw)
    header = field(1, kind) + field(3, len(body))
    return struct.pack(">I", len(header)) + header + body


def snapshot(version):
    bounds = b"".join(field(i + 1, n * 2) for i, n in enumerate(
        (9_500_000_000, 9_600_000_000, 47_200_000_000, 47_100_000_000)))
    header = (field(1, bounds) + field(4, b"OsmSchema-V0.6") + field(4, b"DenseNodes")
              + field(32, 1767302490) + field(34, b"https://never.invalid/replication"))
    strings = [b"", b"highway", b"path", b"name", b"Border path", b"route",
               b"hiking", b"residential", b"waterway", b"stream"]
    table = b"".join(field(1, s) for s in strings)
    # Delta-coded IDs 1,2,3 and increasing coordinates, positive zigzag.
    dense = (packed(1, 2, 2, 2) + field(5, packed(1, 1, 1, 1))
             + packed(8, 942_400_000, 200_000, 200_000)
             + packed(9, 190_400_000, 200_000, 200_000))

    def way(i, key, value, refs):
        return field(3, field(1, i) + packed(2, key, 3) + packed(3, value, 4)
                     + field(4, field(1, version if i == 10 else 1))
                     + packed(8, *(2 * ref for ref in refs)))

    ways = (way(10, 1, 2, [1, 1]) + way(11, 1, 7, [2, 1])
            + way(12, 8, 9, [1, 2]) + way(13, 1, 2, [1, 98]))
    # Relation 10 has way 10 and a missing cross-border member 99.
    relation = field(4, field(1, 10) + packed(2, 5) + packed(3, 6)
                     + field(4, field(1, 3)) + packed(8, 0, 0)
                     + packed(9, 20, 178) + packed(10, 1, 1))
    data = field(1, table) + field(2, field(2, dense)) + field(2, ways) + field(2, relation)
    return blob(b"OSMHeader", header) + blob(b"OSMData", data)


for edition in (1, 2):
    (ROOT / f"border-v{edition}.osm.pbf").write_bytes(snapshot(edition))
