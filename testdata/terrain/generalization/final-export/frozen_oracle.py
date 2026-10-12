#!/usr/bin/env python3
"""Frozen #32 functional export recipe. Default performs no rendering.

Standard-library only. --execute requires an entirely new directory. The
sampling oracle is independent Python, not carto layout/warp/resampling code.
It checks a fixed graph's sampling, not the correctness of its shade algorithm.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import shlex
import struct
import subprocess
import zlib

ROOT = Path(__file__).resolve().parent
PLAN_PATH = ROOT / "plan.json"
PLAN = json.loads(PLAN_PATH.read_text())
LUT = [v / 255 / 12.92 if v / 255 <= .04045 else ((v / 255 + .055) / 1.055) ** 2.4 for v in range(256)]
Q = PLAN["quantization_straight_codes"]
ERR = [max(LUT[v] - LUT[max(0, v-Q)], LUT[min(255, v+Q)] - LUT[v]) for v in range(256)]
EPS = PLAN["backend_pair_error_linear"] + PLAN["arithmetic_slack_linear"]


def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def inventory(path):
    return {str(p.relative_to(path)): {"bytes": p.stat().st_size, "sha256": sha(p)}
            for p in sorted(path.rglob("*")) if p.is_file()}


def save(path, obj):
    path.write_text(json.dumps(obj, indent=2, ensure_ascii=False) + "\n")


def document(package):
    project = json.loads((package / "project.json").read_text())
    assert project["crs"] == PLAN["grid"]["crs"], "reference needs identical map/processing CRS"
    return next(layer["document"] for layer in project["layers"] if layer["id"] == PLAN["layer"])


def check_plan():
    source = Path(PLAN["source_package"])
    assert inventory(source) == PLAN["source_inventory"], "original fixture changed since predeclaration"
    d = document(source)
    assert d["processing"]["grid"] == PLAN["grid"]
    assert [n["operation"] for n in d["pipeline"]["nodes"]] == PLAN["node_operations"]
    assert d["map_scale_denominator"] == PLAN["source_scale"]
    assert [x["width"] for x in PLAN["outputs"]] == [177, 354, 709]
    assert PLAN["grid"]["resolution_m"] == 30


def decode(path):
    data = path.read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n"
    pos, payload, density = 8, [], None
    while pos < len(data):
        size = struct.unpack(">I", data[pos:pos+4])[0]
        name, value = data[pos+4:pos+8], data[pos+8:pos+8+size]
        crc = struct.unpack(">I", data[pos+8+size:pos+12+size])[0]
        assert zlib.crc32(name+value) & 0xffffffff == crc
        pos += size + 12
        if name == b"IHDR":
            w, h, bits, color, compression, filtering, interlace = struct.unpack(">IIBBBBB", value)
        elif name == b"IDAT":
            payload.append(value)
        elif name == b"pHYs":
            density = struct.unpack(">IIB", value)
    assert (bits, color, compression, filtering, interlace) == (8, 6, 0, 0, 0)
    raw = zlib.decompress(b"".join(payload))
    stride = 4*w
    assert len(raw) == h*(stride+1)
    out, previous = bytearray(w*h*4), bytearray(stride)
    for y in range(h):
        start = y*(stride+1)
        kind, row = raw[start], bytearray(raw[start+1:start+1+stride])
        assert 0 <= kind <= 4
        for x in range(stride):
            a = row[x-4] if x >= 4 else 0
            b = previous[x]
            c = previous[x-4] if x >= 4 else 0
            if kind == 1:
                prediction = a
            elif kind == 2:
                prediction = b
            elif kind == 3:
                prediction = (a+b)//2
            elif kind == 4:
                p = a+b-c
                da, db, dc = abs(p-a), abs(p-b), abs(p-c)
                prediction = a if da <= db and da <= dc else b if db <= dc else c
            else:
                prediction = 0
            row[x] = (row[x]+prediction) & 255
        out[y*stride:(y+1)*stride] = row
        previous = row
    return {"w": w, "h": h, "rgba": bytes(out), "density": density}


def pgw(path, extent, w, h, dpi):
    values = [float(s) for s in path.with_suffix(".pgw").read_text().split()]
    dx, dy = (extent[2]-extent[0])/w, (extent[3]-extent[1])/h
    expected = [dx, 0, 0, -dy, extent[0]+dx/2, extent[3]-dy/2]
    assert len(values) == 6
    assert max(abs(a-b) for a, b in zip(values, expected)) <= PLAN["worldfile_tolerance_m"]
    return values


def code(image, x, y):
    assert 0 <= x < image["w"] and 0 <= y < image["h"]
    p = (y*image["w"]+x)*4
    r, g, b, a = image["rgba"][p:p+4]
    assert a == 255, f"oracle requires opaque support; unexpected alpha{a} at {x},{y}"
    assert r == g == b, f"unexpected colored sample {x},{y}"
    return r


def point_weights(x, y):
    # Sample centres lie at column/row + 0.5 in the fixed donor lattice.
    ix, iy = math.floor(x-.5), math.floor(y-.5)
    fx, fy = x-.5-ix, y-.5-iy
    return {(ix+dx, iy+dy): wx*wy for dx, wx in [(0, 1-fx), (1, fx)]
            for dy, wy in [(0, 1-fy), (1, fy)] if wx*wy > 0}


def hat_primitive(x):
    if x <= -1:
        return 0.
    if x < 0:
        return .5*(x+1)**2
    if x < 1:
        return 1-.5*(1-x)**2
    return 1.


def axis_area(a, b):
    assert b > a
    out = {}
    for i in range(math.floor(a-.5), math.ceil(b+.5)):
        w = (hat_primitive(b-i-.5)-hat_primitive(a-i-.5))/(b-a)
        if w > 0:
            out[i] = w
    assert abs(sum(out.values())-1) < 1e-11
    return out


def area_weights(x0, x1, y0, y1):
    return {(x, y): wx*wy for x, wx in axis_area(x0, x1).items()
            for y, wy in axis_area(y0, y1).items()}


def donor_coordinates(x, y, w, h):
    e, grid = PLAN["extent"], PLAN["grid"]
    world_x = e[0] + x*(e[2]-e[0])/w
    world_y = e[3] - y*(e[3]-e[1])/h
    return ((world_x-grid["origin"][0])/grid["resolution_m"],
            (grid["origin"][1]-world_y)/grid["resolution_m"])


def output_weights(x, y, w, h):
    return point_weights(*donor_coordinates(x+.5, y+.5, w, h))


def evaluate(reference, weights):
    value = uncertainty = 0.
    for (x, y), weight in weights.items():
        c = code(reference, x, y)
        value += weight*LUT[c]
        uncertainty += abs(weight)*ERR[c]
    return value, uncertainty


def overlap_axis(i, coarse, fine):
    # All maps have one exact world extent; normalized edges avoid assuming a
    # nominal2x/4x resize. 709 is deliberately not four times177.
    a, b = i/coarse, (i+1)/coarse
    out = []
    for j in range(math.floor(a*fine), min(fine, math.ceil(b*fine))):
        weight = max(0., min(b, (j+1)/fine)-max(a, j/fine))/(b-a)
        if weight > 0:
            out.append((j, weight))
    assert abs(sum(weight for _, weight in out)-1) < 1e-11
    return out


class Metric:
    def __init__(self):
        self.n = self.failures = 0
        self.square = self.max_abs = self.max_bound = self.max_utilization = 0.
        self.worst = None

    def add(self, residual, bound, xy):
        self.n += 1
        error = abs(residual)
        self.square += residual*residual
        self.max_abs = max(self.max_abs, error)
        self.max_bound = max(self.max_bound, bound)
        if error/bound >= self.max_utilization:
            self.max_utilization = error/bound
            self.worst = {"pixel": xy, "residual": residual, "bound": bound}
        self.failures += error > bound

    def result(self):
        return {"samples": self.n, "failed_samples": self.failures,
                "max_absolute_residual": self.max_abs,
                "rmse_residual": math.sqrt(self.square/self.n) if self.n else None,
                "maximum_bound": self.max_bound, "maximum_bound_utilization": self.max_utilization,
                "worst": self.worst}


def point_check(reference, image):
    metrics = {name: Metric() for name in ["all", "interior", "rim", "tile_seams"]}
    w, h = image["w"], image["h"]
    for y in range(h):
        for x in range(w):
            c = code(image, x, y)
            expected, uncertainty = evaluate(reference, output_weights(x, y, w, h))
            residual, bound = LUT[c]-expected, uncertainty+ERR[c]+EPS
            metrics["all"].add(residual, bound, [x, y])
            metrics["rim" if x in (0, w-1) or y in (0, h-1) else "interior"].add(residual, bound, [x, y])
            if (x > 0 and x % 256 in (0, 255)) or (y > 0 and y % 256 in (0, 255)):
                metrics["tile_seams"].add(residual, bound, [x, y])
    return {name: m.result() for name, m in metrics.items()}


def footprint_check(reference, coarse, fine):
    metric = Metric()
    raw_square = bias_square = raw_max = bias_max = 0.
    centre_area_bias_max = {"coarse": 0., "fine": 0.}
    cw, ch, fw, fh = coarse["w"], coarse["h"], fine["w"], fine["h"]
    xs = [overlap_axis(x, cw, fw) for x in range(cw)]
    ys = [overlap_axis(y, ch, fh) for y in range(ch)]
    for y in range(ch):
        for x in range(cw):
            cc = code(coarse, x, y)
            coarse_weights = output_weights(x, y, cw, ch)
            sampled_weights = {}
            measured = output_uncertainty = 0.
            for fy, wy in ys[y]:
                for fx, wx in xs[x]:
                    weight = wx*wy
                    fc = code(fine, fx, fy)
                    measured += weight*LUT[fc]
                    output_uncertainty += weight*ERR[fc]
                    for key, value in output_weights(fx, fy, fw, fh).items():
                        sampled_weights[key] = sampled_weights.get(key, 0.)+weight*value
            difference = dict(sampled_weights)
            for key, value in coarse_weights.items():
                difference[key] = difference.get(key, 0.)-value
            predicted_delta, donor_uncertainty = evaluate(reference, difference)
            raw_delta = measured-LUT[cc]
            reference_backend = PLAN["backend_per_field_error_linear"] * sum(abs(v) for v in difference.values())
            bound = donor_uncertainty+output_uncertainty+ERR[cc]+EPS+reference_backend
            metric.add(raw_delta-predicted_delta, bound, [x, y])
            raw_square += raw_delta*raw_delta
            bias_square += predicted_delta*predicted_delta
            raw_max, bias_max = max(raw_max, abs(raw_delta)), max(bias_max, abs(predicted_delta))
            x0, y0 = donor_coordinates(x, y, cw, ch)
            x1, y1 = donor_coordinates(x+1, y+1, cw, ch)
            physical_mean, _ = evaluate(reference, area_weights(x0, x1, y0, y1))
            for name, weights in [("coarse", coarse_weights), ("fine", sampled_weights)]:
                value, _ = evaluate(reference, weights)
                centre_area_bias_max[name] = max(centre_area_bias_max[name], abs(value-physical_mean))
    n = cw*ch
    return {"residual_after_independent_sampling_bias": metric.result(),
            "raw_fine_area_minus_coarse_centre_max": raw_max,
            "raw_fine_area_minus_coarse_centre_rmse": math.sqrt(raw_square/n),
            "predicted_sampling_bias_max": bias_max,
            "predicted_sampling_bias_rmse": math.sqrt(bias_square/n),
            "predicted_centre_vs_exact_bilinear_footprint_max": centre_area_bias_max,
            "alpha": "all coarse/fine pixels and all referenced donors exactly opaque"}


def analyze(directory):
    assert json.loads((directory/"plan.json").read_text()) == PLAN, "plan changed after execution"
    ref_path = directory/"donor-grid.png"
    reference = decode(ref_path)
    g = PLAN["grid"]
    assert (reference["w"], reference["h"]) == (g["width"], g["height"])
    grid_extent = [g["origin"][0], g["origin"][1]-g["height"]*30,
                   g["origin"][0]+g["width"]*30, g["origin"][1]]
    pgw(ref_path, grid_extent, g["width"], g["height"], 25.4/30*100)
    assert reference["density"] == (3333, 3333, 1)
    images, point_results = {}, {}
    projection = ref_path.with_suffix(".prj").read_bytes()
    for item in PLAN["outputs"]:
        dpi, w, h = item["dpi"], item["width"], item["height"]
        path = directory/f"scale100k-{dpi}.png"
        image = decode(path)
        assert (image["w"], image["h"]) == (w, h)
        density = math.floor(dpi/0.0254+.5)
        assert image["density"] == (density, density, 1)
        pgw(path, PLAN["extent"], w, h, dpi)
        assert path.with_suffix(".prj").read_bytes() == projection
        images[dpi] = image
        point_results[str(dpi)] = point_check(reference, image)
    footprints = {str(dpi): footprint_check(reference, images[150], images[dpi]) for dpi in [300, 600]}
    failures = sum(r["all"]["failed_samples"] for r in point_results.values())
    failures += sum(r["residual_after_independent_sampling_bias"]["failed_samples"] for r in footprints.values())
    result = {"status": "PASS" if failures == 0 else "FAIL", "failed_samples": failures,
              "pointwise_fixed_grid_oracle": point_results, "physical_150dpi_footprints": footprints,
              "limits": PLAN["known_limits"], "image_hashes": {
                  str(dpi): hashlib.sha256(image["rgba"]).hexdigest() for dpi, image in images.items()}}
    save(directory/"analysis.json", result)
    assert failures == 0, f"{failures} samples outside predeclared bound; see analysis.json"
    return result


def execute(directory, assessment_pair):
    check_plan()
    cli, source = Path(PLAN["cli"]), Path(PLAN["source_package"])
    assert sha(cli) == PLAN["cli_sha256"], "immutable CLI binary changed"
    directory.mkdir(parents=True, exist_ok=False)
    save(directory/"plan.json", PLAN)
    save(directory/"script-provenance.json", {"verify_sha256": sha(Path(__file__)), "cli_sha256": sha(cli)})
    commands = []

    def run(args, label):
        command = [str(cli), *map(str, args)]
        try:
            completed = subprocess.run(command, capture_output=True, text=True, timeout=300)
        except subprocess.TimeoutExpired as error:
            commands.append({"label": label, "argv": command, "timeout_seconds": 300, "status": "FAILED_TIMEOUT"})
            save(directory/"commands.json", commands)
            for suffix, content in [("stdout", error.stdout), ("stderr", error.stderr)]:
                (directory/(label+"."+suffix)).write_bytes(content or b"")
            raise
        (directory/(label+".stdout")).write_text(completed.stdout)
        (directory/(label+".stderr")).write_text(completed.stderr)
        commands.append({"label": label, "argv": command, "shell": shlex.join(command), "exit": completed.returncode})
        save(directory/"commands.json", commands)
        assert completed.returncode == 0, f"{label} failed; preserved logs"

    def clone(scale, name):
        package = directory/(name+".bcarto")
        subprocess.run(["/bin/cp", "-cR", str(source), str(package)], check=True)
        assert inventory(package) == PLAN["source_inventory"]
        run(["terrain", "project", package, "scale", PLAN["layer"], scale], name+"-scale")
        run(["terrain", "project", package, "validate", PLAN["layer"]], name+"-validate")
        original, edited = document(source), document(package)
        expected = dict(original, map_scale_denominator=float(scale))
        assert edited == expected, "typed scale command changed another terrain field"
        save(directory/(name+"-document.json"), edited)
        files = inventory(package)
        assert {k: v for k, v in files.items() if k.startswith("assets/")} == {
            k: v for k, v in PLAN["source_inventory"].items() if k.startswith("assets/")}
        return package, files

    def export(package, name, extent, args):
        run(["export", package, "--out", directory/(name+".png"), "--extent", ",".join(map(str, extent)),
             *args, "--terrain-layer", PLAN["layer"], "--transparent", "--world-file"], name+"-export")

    package, before = clone(100000, "scale100k")
    save(directory/"package-before-export.json", before)
    g = PLAN["grid"]
    grid_extent = [g["origin"][0], g["origin"][1]-g["height"]*30,
                   g["origin"][0]+g["width"]*30, g["origin"][1]]
    export(package, "donor-grid", grid_extent, ["--width", g["width"], "--height", g["height"], "--dpi", 25.4/30*100])
    for item in PLAN["outputs"]:
        export(package, f"scale100k-{item['dpi']}", PLAN["extent"], ["--page", "30x30", "--dpi", item["dpi"]])
    assert inventory(package) == before, "read-only export changed package"
    save(directory/"package-after-export.json", inventory(package))
    if assessment_pair:
        for scale in [25000, 500000]:
            pair, pair_before = clone(scale, f"assessment-{scale}")
            export(pair, f"assessment-{scale}", PLAN["extent"], ["--page", "30x30", "--dpi", 600])
            assert inventory(pair) == pair_before
        save(directory/"assessment-scope.json", {"purpose": "fixed viewport/sampling engineering comparison only",
             "physical_scale": 100000, "authoring_scales": [25000, 500000],
             "warning": "These controlled comparison images are not matched-scale25k/500k printed products or a human cartographer review."})
    assert inventory(source) == PLAN["source_inventory"], "original source mutated"
    save(directory/"source-after.json", inventory(source))
    save(directory/"output-inventory.json", {p.name: {"bytes": p.stat().st_size, "sha256": sha(p)}
         for p in sorted(directory.iterdir()) if p.suffix in (".png", ".pgw", ".prj")})
    analyze(directory)


def self_test():
    # Exact independent affine/bilinear surfaces prove coordinate, hat integral,
    # rounded-size overlap and bias arithmetic without reading/exporting a map.
    surface = lambda x, y: .1 + .003*x + .002*y + .0001*x*y
    for x, y in [(14.5, 17.2), (23.137, 24.281), (101.1, 77.9)]:
        assert abs(sum(w*surface(i+.5, j+.5) for (i, j), w in point_weights(x, y).items())-surface(x, y)) < 1e-12
    for box in [(14.2, 15.7, 17.1, 17.9), (45.13, 47.8, 63.0, 64.2)]:
        a, b, c, d = box
        got = sum(w*surface(i+.5, j+.5) for (i, j), w in area_weights(*box).items())
        assert abs(got-surface((a+b)/2, (c+d)/2)) < 1e-12
    for fine in [354, 709]:
        for i in [0, 1, 88, 176]:
            assert abs(sum(w for _, w in overlap_axis(i, 177, fine))-1) < 1e-12
    print("PASS: literal bilinear/integral/rounded-overlap arithmetic; no map exported")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--execute", type=Path, help="authorized functional run; new output directory required")
    mode.add_argument("--analyze", type=Path, help="analyze an existing run without re-exporting")
    mode.add_argument("--self-test", action="store_true", help="tiny analytical arithmetic checks only")
    parser.add_argument("--assessment-pair", action="store_true", help="also export25k/500k at fixed viewport for engineering review")
    args = parser.parse_args()
    if args.execute:
        execute(args.execute, args.assessment_pair)
    elif args.analyze:
        analyze(args.analyze)
    elif args.self_test:
        self_test()
    else:
        check_plan()
        print("Plan/source hashes verified. No CLI invoked. Use --execute NEW_DIRECTORY only after coordinator clearance.")
