"""Check two private Studio probes in a disposable Blender 4.3+ process.

blender --background --factory-startup --python-exit-code 1 \
    --python scripts/check-scene-probe-blender.py -- BEFORE AFTER NEW_DIRECTORY

The inputs are Studio's complete Test GLB and Proof folders. The local .blend
keeps both composite colors. This checks a recipient's import at physical scale,
not independent survey accuracy, separable water or the 2x page renderer.
"""

import hashlib
import json
import math
from pathlib import Path
import struct
import sys

import bpy
from bpy_extras.object_utils import world_to_camera_view
from mathutils import Vector
import numpy as np


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read_probe(folder):
    receipt = json.loads((folder / "receipt.json").read_text())
    require(receipt["writer"] == "scene-development-probe/1", "Expected a Studio probe")
    files = {a["name"]: a for a in receipt["artifacts"]}
    require(len(receipt["artifacts"]) == 3 and set(files) == {"measurement.json", "proof.png", "probe.glb"},
            "Incomplete probe")
    for name, metadata in files.items():
        path = folder / name
        require(not path.is_symlink() and path.is_file() and path.stat().st_size == metadata["bytes"] <= 128 << 20,
                f"Unexpected file type or size for {name}")
        require(hashlib.sha256(path.read_bytes()).hexdigest() == metadata["sha256"],
                f"Receipt mismatch for {name}")
    info = json.loads((folder / "measurement.json").read_text())
    require(info["model_height_factor"] == 1 and info["profile_fingerprint"] == receipt["fingerprint"],
            "Expected a reviewed true-scale probe")
    return receipt, info


def source_positions(path):
    # This private writer packs xyzuv little-endian float32 in its first view.
    data = path.read_bytes()
    magic, version, size, length, kind = struct.unpack_from("<4sIII4s", data)
    require((magic, version, size, kind) == (b"glTF", 2, len(data), b"JSON"), "Invalid GLB")
    doc = json.loads(data[20:20 + length])
    view = doc["bufferViews"][0]
    require(doc["asset"]["generator"] == "Better Cartography development probe"
            and not any("uri" in item for item in doc["images"] + doc["buffers"])
            and view["byteStride"] == 20, "Expected embedded Studio probe data")
    rows = np.frombuffer(data, "<f4", 5 * doc["accessors"][0]["count"],
                         28 + length + view.get("byteOffset", 0)).reshape(-1, 5)
    # glTF X east, Y up, Z south → Blender X east, Y north, Z up.
    return rows[:, [0, 2, 1]] * [1, -1, 1]


def values(items, field, width, dtype=np.float32):
    array = np.empty((len(items), width), dtype=dtype)
    items.foreach_get(field, array.ravel())
    return array


def geometry(obj):
    mesh = obj.data
    matrix = np.array(obj.matrix_world, dtype=float)
    xyz = values(mesh.vertices, "co", 3) @ matrix[:3, :3].T + matrix[:3, 3]
    indices = values(mesh.loops, "vertex_index", 1, np.int32).ravel()
    uv = values(mesh.uv_layers.active.uv, "vector", 2)
    digest = hashlib.sha256()
    for array in (xyz, indices, uv):
        digest.update(array.tobytes())
    return xyz, indices, uv, digest.hexdigest()


def import_probe(folder, receipt, info):
    path = folder / "probe.glb"
    source = source_positions(path)
    previous = set(bpy.data.objects)
    bpy.ops.import_scene.gltf(filepath=str(path), import_pack_images=True)
    obj, = set(bpy.data.objects) - previous
    texture, = [n for n in obj.active_material.node_tree.nodes if n.type == "TEX_IMAGE"]
    obj.active_material.node_tree.nodes.active = texture
    require(texture.image.packed_file is not None, "Expected a packed color image")
    xyz, indices, uv, digest = geometry(obj)
    require(len(xyz) == info["model_vertices"] == len(source)
            and len(obj.data.polygons) == info["triangles"] == len(indices) // 3,
            "Imported mesh counts differ from the measurement")

    def ordered(points):
        return points[np.lexsort((points[:, 1], points[:, 0]))]

    error = np.linalg.norm(ordered(xyz) - ordered(source), axis=1).max()
    require(error <= 0.01, "Position, height or axis conversion error exceeds 1 cm")
    registration = receipt["registration"]
    step = registration["spacing_m"]
    size = registration["samples"]
    require(list(texture.image.size) == size, "Wrong texture dimensions")
    origin = info["model_local_origin_east_north_height_m"]
    cells = (xyz[:, :2] + origin[:2] - registration["origin_center_m"]) / [step, -step]
    sample = np.rint(cells)
    grid_error = np.linalg.norm((sample - cells) * step, axis=1).max()
    require(grid_error <= 0.01 and np.all((sample >= 0) & (sample < size)),
            "Terrain misses the registered lattice")
    # Blender UVs start at bottom left. A vertex must hit the exact texel centre.
    texels = (uv.astype(float) * [1, -1] + [0, 1]) * size
    uv_error = np.linalg.norm(texels - (sample[indices] + 0.5), axis=1).max()
    require(uv_error < 0.001, "Imported UVs miss the terrain samples")
    a, b, c = xyz[indices.reshape(-1, 3)].transpose(1, 0, 2)
    normals = np.cross(b - a, c - a)
    normals /= np.linalg.norm(normals, axis=1)[:, None]
    require(normals[:, 2].min() > 0, "Reversed or degenerate terrain faces")
    # Choose two real vertices far apart, retaining the actual height difference.
    i, j = np.argmin(xyz[:, 0] + xyz[:, 1]), np.argmax(xyz[:, 0] + xyz[:, 1])
    reference = np.linalg.norm((sample[i] - sample[j]) * step)
    measured = np.linalg.norm(xyz[i, :2] - xyz[j, :2])
    require(abs(reference - measured) <= 0.01, "Horizontal scale error exceeds 1 cm")
    # The Tetons worksheet also calls for exactly five adjacent horizontal
    # intervals. Do not mistake the sloping 3D distance for the plan distance.
    lookup = {tuple(cell): k for k, cell in enumerate(sample)}
    segment = None
    if size[0] >= 6:
        for x, y in sorted(lookup, key=lambda cell: math.dist(cell, (size[0] / 2, size[1] / 2))):
            if all((x + offset, y) in lookup for offset in range(6)):
                ends = xyz[[lookup[(x, y)], lookup[(x + 5, y)]]]
                distance = float(np.linalg.norm(ends[0, :2] - ends[1, :2]))
                require(abs(distance - 5 * step) <= 0.01, "Five-interval plan distance failed")
                segment = {"endpoints_local_m": ends.tolist(), "horizontal_m": distance,
                           "slope_m": float(np.linalg.norm(ends[0] - ends[1]))}
                break
        require(segment is not None, "No intact five-interval control")
    return obj, texture, {
        "five_intervals": segment,
        "vertices": len(xyz), "triangles": len(normals), "mesh_uv_sha256": digest,
        "control_points_local_m": xyz[[i, j]].tolist(), "horizontal_reference_m": float(reference),
        "horizontal_import_m": float(measured), "max_import_error_m": float(error),
        "max_grid_error_m": float(grid_error), "max_uv_error_texels": float(uv_error),
        "min_face_normal_up": float(normals[:, 2].min()),
        "normals": "Computed from imported winding. The probe omits glTF NORMAL.",
    }


def local_target(info):
    pose = info["camera"]
    origin = info["model_local_origin_east_north_height_m"]
    return Vector([pose[k] - origin[i] for i, k in enumerate(("target_e_m", "target_n_m", "target_h_m"))])


def setup(scene, info):
    pose = info["camera"]
    camera = bpy.data.objects.new("Guide view • 1×", bpy.data.cameras.new("Guide view"))
    scene.collection.objects.link(camera)
    camera.data.type = "ORTHO"
    camera.data.ortho_scale = pose["width_m"]
    camera.data.clip_end = 250000
    camera.rotation_euler = (math.radians(90 - pose["depression_deg"]), 0,
                             -math.radians(pose["heading_deg"]))
    camera.location = local_target(info) + camera.rotation_euler.to_matrix() @ Vector((0, 0, 100000))
    scene.camera = camera
    sun = bpy.data.objects.new("Sun", bpy.data.lights.new("Sun", "SUN"))
    scene.collection.objects.link(sun)
    sun.data.energy = 3.0
    sun.data.angle = 0
    # Keep the stronger ridge shadows for the review camera.
    sun.rotation_euler = (math.radians(55), 0, math.radians(245))
    scene.world = bpy.data.worlds.new("Skylight")
    scene.world.color = (0.32, 0.37, 0.42)
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = 4
    scene.cycles.max_bounces = 0
    scene.cycles.use_denoising = False
    scene.cycles.use_adaptive_sampling = False
    scene.cycles.seed = 17
    scene.render.threads_mode = "FIXED"
    scene.render.threads = 4
    scene.render.resolution_x, scene.render.resolution_y = 960, 640
    scene.render.resolution_percentage = 100
    scene.render.dither_intensity = 0
    scene.render.image_settings.file_format = "PNG"
    return sun


def proof_controls(scene, info):
    """Reproject CPU controls with Blender and cast through the imported 1× surface."""
    controls = info.get("depth_controls")
    if not controls:
        return {"controls": 0}
    scene_camera = scene.camera
    graph = bpy.context.evaluated_depsgraph_get()
    width, height = info["plate_px"]
    step = scene_camera.data.ortho_scale / width
    scale = info["camera"]["exaggeration"]
    pivot = local_target(info).z  # The camera and terrain share a pivot, so it cancels.
    origin = info["model_local_origin_east_north_height_m"]
    direction = -scene_camera.matrix_world.col[2].xyz
    direction.z /= scale
    reprojection, separation, misses = 0, 0, 0
    for p in controls:
        x, y = p["x"] + 0.5, p["y"] + 0.5
        local = Vector((p["east_m"] - origin[0], p["north_m"] - origin[1], p["height_m"] - origin[2]))
        displayed = local.copy()
        displayed.z = pivot + (local.z - pivot) * scale
        uv = world_to_camera_view(scene, scene_camera, displayed)
        reprojection = max(reprojection, math.hypot(uv.x * width - x, (1 - uv.y) * height - y))
        # Invert the display-only vertical scaling on the ray, never on Blender's mesh.
        start = scene_camera.matrix_world @ Vector(((x - width / 2) * step, (height / 2 - y) * step, 0))
        start.z = pivot + (start.z - pivot) / scale
        hit, point, *_ = scene.ray_cast(graph, start, direction)
        if hit:
            separation = max(separation, (point - local).length)
        else:
            misses += 1
    return {"controls": len(controls), "missed_rays": misses, "max_projection_error_px": reprojection,
            "max_first_hit_difference_m": separation}


def pixels(image):
    rgba = np.empty(image.size[0] * image.size[1] * 4, dtype=np.float32)
    image.pixels.foreach_get(rgba)
    return rgba.reshape(-1, 4)


def render(scene, path):
    scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(str(path), check_existing=False)
    result = pixels(image)
    bpy.data.images.remove(image)
    return result


def changed(a, b):
    return int(np.count_nonzero(np.any(a != b, axis=1)))


def main(before, after, output):
    require(bpy.app.background and "--factory-startup" in sys.argv[:sys.argv.index("--")]
            and not bpy.data.filepath, "Run in a fresh background Blender process")
    require(not any(p in (before, after) or p.suffix.lower() == ".bcarto" for p in (output, *output.parents)),
            "Choose a new directory outside the inputs and projects")
    receipt_a, info_a = read_probe(before)
    receipt_b, info_b = read_probe(after)
    require(info_a["camera"] == info_b["camera"] and receipt_a["registration"] == receipt_b["registration"],
            "Camera or surface registration changed")
    require(info_a.get("depth_controls") == info_b.get("depth_controls"), "Visibility controls changed")
    require(receipt_a["water_fingerprint"] != receipt_b["water_fingerprint"], "Water did not change")
    output.mkdir(mode=0o700)
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.unit_settings.system = "METRIC"
    scene.unit_settings.scale_length = 1.0
    terrain, node, report = import_probe(before, receipt_a, info_a)
    other, revised, second = import_probe(after, receipt_b, info_b)
    require(report == second, "Revised geometry or UVs differ from the original")
    original, replacement = node.image, revised.image
    original.name, replacement.name = "A • Original albedo", "B • Revised albedo"
    original.use_fake_user = True
    count = changed(pixels(original), pixels(replacement))
    require(count > 0, "No change in the imported base color")
    bpy.data.objects.remove(other, do_unlink=True)
    sun = setup(scene, info_a)

    def state():
        bpy.context.view_layer.update()
        return (terrain.data.as_pointer(), geometry(terrain)[-1], scene.camera.matrix_world.copy(),
                scene.camera.data.ortho_scale, sun.matrix_world.copy(), sun.data.energy)

    baseline = state()
    report["proof_check"] = proof_controls(scene, info_a)
    first = render(scene, output / "before.png")
    angle = sun.rotation_euler.z
    sun.rotation_euler.z = angle - math.pi
    relit = render(scene, output / "relit.png")
    sun.rotation_euler.z = angle
    repeat = render(scene, output / "repeat.png")
    require(changed(first, repeat) == 0, "Unchanged control render failed reproducibility")
    require(changed(first, relit) > 0, "Sun rotation had no effect")
    node.image = replacement
    final = render(scene, output / "after.png")
    require(state() == baseline, "Camera, Sun, mesh or UVs changed during replacement")
    require(changed(first, final) > 0, "The revised color had no visible effect")

    # Open directly in a textured camera view without starting a GPU render.
    scene.render.filepath = "//new-render.png"
    for screen in bpy.data.screens:
        for area in screen.areas:
            if area.type == "VIEW_3D":
                space = area.spaces.active
                space.clip_end = 250000
                space.shading.type = "SOLID"
                space.shading.color_type = "TEXTURE"
                space.overlay.show_overlays = False
                space.region_3d.view_perspective = "CAMERA"
    bpy.ops.wm.save_as_mainfile(filepath=str(output / "Tetons-review.blend"))
    require(read_probe(before) == (receipt_a, info_a) and read_probe(after) == (receipt_b, info_b),
            "Probe inputs changed while testing")
    report.update(blender=bpy.app.version_string, renderer="Cycles CPU 960 × 640, 4 samples",
                  before_sha256={a["name"]: a["sha256"] for a in receipt_a["artifacts"]},
                  after_sha256={a["name"]: a["sha256"] for a in receipt_b["artifacts"]},
                  changed_albedo_texels=count, relit_pixels=changed(first, relit),
                  repeat_pixels_changed=0, swapped_pixels=changed(first, final),
                  axes="X east, Y north, Z up in metres", model_height_factor=1,
                  unchanged=["mesh", "UV", "camera", "Sun after restoring azimuth"],
                  sun_rotation_degrees_xyz=[55, 0, 245],
                  texture="Replaced the composite base color. Water remains baked into that image.")
    result = json.dumps(report, indent=2, allow_nan=False)
    (output / "blender.json").write_text(result + "\n")
    print(result)
    check = report["proof_check"]
    if check["controls"]:
        require(check["missed_rays"] == 0 and check["max_projection_error_px"] <= 0.25
                and check["max_first_hit_difference_m"] / info_a["camera"]["width_m"]
                * info_a["plate_px"][0] <= 0.25, "Check the reported Blender proof controls")


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[sys.argv.index("--") + 1:]))
