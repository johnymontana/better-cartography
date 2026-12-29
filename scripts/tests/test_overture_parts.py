"""Offline checks for regenerating a reviewed Overture release (#1139)."""
import importlib.util
import json
from pathlib import Path
import struct
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("overture_parts", ROOT / "scripts/overture-parts.py")
parts = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(parts)


class OvertureParts(unittest.TestCase):
    def test_only_same_edition_part_keys_can_be_pinned(self):
        d = next(d for d in json.loads(parts.BUNDLE.read_text())["descriptors"] if d["id"] == "overture.places")
        prefix = parts.prefix_of(d)
        with self.assertRaises(SystemExit):
            parts.prefix_of({**d, "release": {"id": "wrong"}})
        for key in ["../part-0.parquet", prefix + "part-0?key=x.parquet"]:
            xml = f'<ListBucketResult xmlns="{parts.S3_NS[1:-1]}"><Contents><Key>{key}</Key></Contents></ListBucketResult>'
            with patch.object(parts, "get", return_value=(xml.encode(), {})), self.assertRaises(SystemExit):
                parts.list_keys(prefix)

    def test_trailer_and_footer_must_match_one_object(self):
        data = (ROOT / "testdata/catalog-fixtures/vector/overture/part-0.parquet").read_bytes()
        length = len(data)
        footer_len = struct.unpack("<I", data[-8:-4])[0]
        first = length - footer_len - 8
        headers = {"ETag": '"abc-1"', "Last-Modified": "date", "Content-Range": f"bytes {length-8}-{length-1}/{length}"}
        footer = {**headers, "Content-Range": f"bytes {first}-{length-9}/{length}"}

        def pin(trailer, response):
            replies = [(data[-8:], trailer), (data[first:-8], response)]
            with patch.object(parts, "get", side_effect=replies):
                return parts.part("part-0.parquet")

        self.assertEqual(pin(headers, footer)["bbox"]["west"], 10.01)
        with self.assertRaises(SystemExit):
            pin(headers, {**footer, "ETag": '"abcd-2"'})
        with self.assertRaises(SystemExit):
            pin(headers, headers)
        with self.assertRaises(SystemExit):
            pin({**headers, "Content-Range": "bytes 0-7/8"}, footer)
