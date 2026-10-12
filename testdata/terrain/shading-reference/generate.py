#!/usr/bin/env python3
"""Regenerate the small GDAL 3.13.1 shading diagnostic, without network access."""
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import tempfile


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    version = run("gdal_translate", "--version").strip()
    if not version.startswith("GDAL 3.13.1 "):
        raise SystemExit(f"Pinned GDAL 3.13.1 required, found {version}")
    width, height, resolution = 17, 13, 10
    values = []
    for row in range(height):
        for column in range(width):
            value = -35 + 3 * max(0, 6 - abs(column - 8)) + column / 4 + row / 2
            if 1 <= column <= 5 and 1 <= row <= 5:
                value = -20
            if (column, row) in [(11, 8), (12, 8), (11, 9)]:
                value = -9999
            values.append(value)
    commands = {
        "classic": ["gdaldem", "hillshade", "input.vrt", "classic.tif", "-alg", "Horn", "-az", "315", "-alt", "45", "-z", "1", "-s", "1"],
        "mark": ["gdaldem", "hillshade", "input.vrt", "mark.tif", "-alg", "Horn", "-multidirectional", "-alt", "45", "-z", "1", "-s", "1"],
        "slope": ["gdaldem", "slope", "input.vrt", "slope.tif", "-alg", "Horn", "-s", "1"],
        "aspect": ["gdaldem", "aspect", "input.vrt", "aspect.tif", "-alg", "Horn"],
    }
    with tempfile.TemporaryDirectory(prefix="carto-shading-reference-") as temporary:
        directory = Path(temporary)
        (directory / "input.f32").write_bytes(struct.pack("<" + "f" * len(values), *values))
        (directory / "input.vrt").write_text(
            f'<VRTDataset rasterXSize="{width}" rasterYSize="{height}">\n'
            '<SRS>EPSG:2056</SRS><GeoTransform>2600000,10,0,1200000,0,-10</GeoTransform>\n'
            '<VRTRasterBand dataType="Float32" band="1" subClass="VRTRawRasterBand">\n'
            '<NoDataValue>-9999</NoDataValue><UnitType>m</UnitType>\n'
            '<SourceFilename relativeToVRT="1">input.f32</SourceFilename><ImageOffset>0</ImageOffset>\n'
            f'<PixelOffset>4</PixelOffset><LineOffset>{width * 4}</LineOffset><ByteOrder>LSB</ByteOrder>\n'
            '</VRTRasterBand></VRTDataset>\n'
        )
        outputs = {}
        for name, command in commands.items():
            command += ["-of", "GTiff", "-co", "COMPRESS=NONE", "-q"]
            subprocess.run(command, cwd=directory, check=True, capture_output=True)
            path = directory / f"{name}.tif"
            xyz = run("gdal_translate", "-q", "-of", "XYZ", str(path), "/vsistdout/")
            samples = [float(line.split()[2]) for line in xyz.splitlines()]
            assert len(samples) == width * height
            outputs[name] = {"file_sha256": digest(path), "values": samples}
        record = {
            "version": 1, "gdal_version": version,
            "provenance": "Synthetic analytical ridge, flat patch and three-cell nodata hole; repository-authored, Apache-2.0.",
            "width": width, "height": height, "resolution_m": resolution,
            "crs": "EPSG:2056", "nodata": -9999, "input_values": values,
            "input_f32_sha256": digest(directory / "input.f32"),
            "input_vrt_sha256": digest(directory / "input.vrt"),
            "commands": commands,
            "readback_command": ["gdal_translate", "-q", "-of", "XYZ", "<output>.tif", "/vsistdout/"],
            "outputs": outputs,
        }
        (Path(__file__).parent / "reference.json").write_text(json.dumps(record, indent=2) + "\n")


if __name__ == "__main__":
    main()
