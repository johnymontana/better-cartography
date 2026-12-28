"""Rebuild the illustrative Tetons mesh and compare projected occlusion offline."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import struct
import subprocess

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter

SOURCES = Path(__file__).resolve().parents[2] / "testdata/tetons"
BOUNDS = ["-te", "502400", "4827000", "528000", "4865400", "-tr", "25", "25"]


def prepare(tile, folder):
    dem = json.loads((SOURCES / "sources.json").read_text())["dem"]
    if tile.stat().st_size != dem["source_bytes"] or (
        hashlib.sha256(tile.read_bytes()).hexdigest() != dem["source_sha256"]
    ):
        raise ValueError("Expected the pinned full USGS tile from testdata/tetons")
    folder.mkdir()
    subprocess.run(["gdalwarp", "-q", "-r", "bilinear", *BOUNDS, "-t_srs",
                    "EPSG:26912", "-ot", "Float32", tile, folder / "area.tif"], check=True)
    for name in ("lakes", "rivers"):
        local = folder / (name + ".gpkg")
        subprocess.run(["ogr2ogr", "-t_srs", "EPSG:26912", local,
                        SOURCES / (name + ".geojson")], check=True)
        subprocess.run(["gdal_rasterize", "-q", "-burn", "1", "-ot", "Byte",
                        *BOUNDS, local, folder / (name + ".tif")], check=True)
    return dem


def compare(label, terrain, lakes, angle, factor):
    # Each row starts at the near edge. A higher projected foreground hides this cell.
    a = np.radians(angle)
    distance = 25 * np.arange(terrain.shape[1])
    projected = distance * np.sin(a) + (terrain - 1900) * factor * np.cos(a)
    hidden = projected < np.maximum.accumulate(projected, axis=1) - 0.000025
    print(f"{label:22} {100*hidden.mean():6.2f}% {100*hidden[lakes].mean():6.2f}%")


def texture(z, lake, river):
    def light(radius):
        south, east = np.gradient(gaussian_filter(z, radius), 25)
        return (.57*east - .68*south + .46) / np.sqrt(1 + east**2 + south**2)

    ramp = np.array([
        [1930, 232, 216, 177], [2110, 207, 204, 159], [2400, 130, 161, 134],
        [2700, 96, 132, 119], [3000, 150, 152, 132], [3350, 190, 175, 154],
        [3750, 228, 225, 213], [4000, 254, 254, 245],
    ])
    rgb = np.stack([np.interp(z, ramp[:, 0], v) for v in ramp.T[1:]], axis=-1)
    shade = .55*light(1) + .25*light(4.2) + .2*light(12)
    tone = ((shade - .42)*.87 + (z - gaussian_filter(z, 14))*.00095)[..., None]
    rgb *= 1 + np.minimum(0, tone)*[.86, .73, .58]
    rgb += np.maximum(tone, 0)*[124, 114, 104]
    rgb *= 1 - .43*gaussian_filter(river, 1.7)[..., None]
    rgb[river > 0] = [36, 126, 154]
    rgb[lake] = [32, 125, 151]
    encoded = io.BytesIO()
    Image.fromarray(np.clip(rgb, 0, 255).astype("uint8")).save(
        encoded, format="JPEG", subsampling=0, quality=96)
    return encoded.getvalue()


def write_model(folder, terrain, jpeg, dem):
    h = terrain.reshape(768, 2, 512, 2).mean(axis=(1, 3))
    x, z = np.meshgrid((np.arange(512)-255.5)*50, (np.arange(768)-383.5)*50)
    pos = np.stack([x, h-1900, z], -1).astype("<f4")
    dz, dx = np.gradient(h, 50)
    normal = np.stack([-dx, np.ones_like(dx), -dz], -1)
    normal /= np.linalg.norm(normal, axis=-1, keepdims=True)
    uv = np.stack([.5 + x/25600, .5 + z/38400], -1).astype("<f4")
    i = np.arange(h.size, dtype="<u4").reshape(h.shape)[:-1, :-1].ravel()
    indices = np.stack([i, i+512, i+1, i+1, i+512, i+513], -1)
    buf = bytearray()
    views = []
    for block in (pos, normal.astype("<f4"), uv, indices, jpeg):
        data = bytes(block)
        views.append(dict(buffer=0, byteOffset=len(buf), byteLength=len(data)))
        buf.extend(data)
        buf.extend(bytes(-len(buf) % 4))
    accessors = [dict(bufferView=j, componentType=5126, count=h.size, type=t)
                 for j, t in enumerate(["VEC3", "VEC3", "VEC2"])]
    accessors[0].update(min=pos.min(axis=(0, 1)).tolist(), max=pos.max(axis=(0, 1)).tolist())
    accessors.append(dict(bufferView=3, componentType=5125, count=indices.size, type="SCALAR"))
    meta = dict(horizontal_CRS="EPSG:26912", vertical_CRS="NAVD88 metres",
                axes="E=515200+x, N=4846200-z, H=1900+y", exaggeration=1,
                vertices=h.size, triangles=indices.size//3, source=dem["source_url"],
                dem_sha256=dem["source_sha256"])
    material = dict(baseColorTexture=dict(index=0), metallicFactor=0, roughnessFactor=1)
    primitive = dict(attributes=dict(POSITION=0, NORMAL=1, TEXCOORD_0=2), indices=3, material=0)
    model = dict(
        asset=dict(version="2.0", copyright="USGS 3DEP and NHD 17040101, 17040103"),
        scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0, name="Teton Range")],
        meshes=[dict(primitives=[primitive])], extensionsUsed=["KHR_materials_unlit"],
        materials=[dict(pbrMetallicRoughness=material, extensions={"KHR_materials_unlit": {}})],
        images=[dict(bufferView=4, mimeType="image/jpeg")], textures=[dict(source=0, sampler=0)],
        samplers=[dict(wrapS=33071, wrapT=33071)], accessors=accessors, bufferViews=views,
        buffers=[dict(byteLength=len(buf))], extras=meta)
    header = json.dumps(model).encode()
    header += b" " * (-len(header) % 4)
    with (folder / "Tetons.glb").open("wb") as file:
        file.write(struct.pack("<4sIII4s", b"glTF", 2, len(buf)+len(header)+28, len(header), b"JSON"))
        file.write(header)
        file.write(struct.pack("<I4s", len(buf), b"BIN\0"))
        file.write(buf)
    (folder / "Tetons.json").write_text(json.dumps(meta, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tile", type=Path)
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()
    dem = prepare(args.tile, args.folder)

    def grid(name):
        with Image.open(args.folder / (name + ".tif")) as image:
            return np.array(image, dtype=np.float32)

    terrain, lakes, rivers = grid("area"), grid("lakes") > 0, grid("rivers")
    if terrain.shape != (1536, 1024) or not np.all(terrain > 1900) or not lakes.any():
        raise ValueError("Unexpected coverage in the Tetons study area")
    print("View                   All cells  Lakes")
    for side, step in [("East", -1), ("West", 1)]:
        for angle, factor in [(90, 1), (45, 1), (25, 1), (25, 2), (35, 2)]:
            compare(f"{side} {angle} deg {factor}x", terrain[:, ::step].astype(float),
                    lakes[:, ::step], angle, factor)
    write_model(args.folder, terrain, texture(terrain, lakes, rivers), dem)


if __name__ == "__main__":
    main()
