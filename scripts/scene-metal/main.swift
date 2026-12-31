// xcrun swiftc -O scripts/scene-metal/*.swift -o app/build/scene-metal
// app/build/scene-metal --self-test
// app/build/scene-metal --orbit PRIVATE_PROBE_FOLDER (30 s, Ctrl-C to stop)
// /usr/bin/time -l app/build/scene-metal "/path/to/Scene Test …"
// Prints a result per backend. Use --compute before the folder to run the
// alternative alone. The default reports a failure if either differs.
// Only for private Tetons probes with opaque terrain and sampled CPU picks.
// A zero exit requires ≤0.25 px projection, ≤1 cm grid registration,
// ≤5 cm depth/pick differences, matching winners and exact coverage.
// Exit 1 records differences, exit 2 indicates a failed comparison.
// These experimental tolerances cover geometry, not shaded colour.
import Foundation
import Metal
import simd

typealias Point = SIMD3<Double>

struct Reference {
    let vertices: [Point]
    let winners: [Int]
    let overlaps: Int
    let depthError, hitError, pixelError: Double
}

func cast(start: Point, direction: Point, points: [Point], indices: [UInt32]) -> (Int, Double, Double) {
    var best = Double.infinity, farthest = -Double.infinity, winner = 0
    for j in stride(from: 0, to: indices.count, by: 3) {
        let v = points[Int(indices[j])]
        let e = points[Int(indices[j+1])] - v
        let f = points[Int(indices[j+2])] - v
        let h = cross(direction, f)
        let det = dot(e, h)
        if det == 0 { continue }
        let u = dot(start - v, h) / det
        if u < -1e-10 || u > 1 + 1e-10 { continue }
        let q = cross(start - v, e)
        let w = dot(direction, q) / det
        if w < -1e-10 || u + w > 1 + 1e-10 { continue }
        let d = dot(f, q) / det
        if d < best { best = d; winner = j / 3 + 1 }
        farthest = max(farthest, d)
    }
    return (winner, best, farthest)
}

// Shoot an orthographic ray from each pixel centre through all GLB faces.
// Its signed parameter is the depth in display metres, including negative
// values in front of the target plane. This never calls the Rust projector.
func reference(_ scene: Scene) throws -> Reference {
    let c = scene.camera
    let a = c.heading_deg * .pi / 180, b = c.depression_deg * .pi / 180
    let right = Point(cos(a), -sin(a), 0)
    let direction = Point(sin(a) * cos(b), cos(a) * cos(b), -sin(b))
    let up = cross(right, direction)
    let scale = Double(scene.width) / c.width_m
    let middle = SIMD2(Double(scene.width) / 2, Double(scene.height) / 2)
    let target = Point(c.target_e_m, c.target_n_m, c.target_h_m)
    let points = scene.vertices.map {
        (scene.origin + Point(Double($0.x), -Double($0.z), Double($0.y)) - target) * Point(1, 1, c.exaggeration)
    }
    let projected = points.map {
        Point(middle.x + dot(right, $0) * scale, middle.y - dot(up, $0) * scale, dot(direction, $0))
    }
    var winners = [Int](), overlaps = 0, depthError = 0.0, hitError = 0.0, pixelError = 0.0
    for p in scene.controls {
        let film = (SIMD2(Double(p.x) + 0.5, Double(p.y) + 0.5) - middle) / scale
        let start = right * film.x - up * film.y
        let (winner, best, farthest) = cast(start: start, direction: direction, points: points, indices: scene.indices)
        try check(winner != 0 && scene.proofAlpha[p.y * scene.width + p.x] > 0, "Control missing from model or proof.")
        winners.append(winner)
        if farthest - best > 0.05 { overlaps += 1 }
        depthError = max(depthError, abs(p.depth_m - best))
        let actual = Point(p.east_m, p.north_m, p.height_m) - target
        let hit = start + direction * best
        hitError = max(hitError, length(hit / Point(1, 1, c.exaggeration) - actual))
        let display = actual * Point(1, 1, c.exaggeration)
        let offset = SIMD2(dot(display, right), -dot(display, up)) - film
        pixelError = max(pixelError, length(offset) * scale)
    }
    return Reference(vertices: projected, winners: winners, overlaps: overlaps,
                     depthError: depthError, hitError: hitError, pixelError: pixelError)
}

// Two coincident footprints, far face first. A duplicate near face checks
// the strict depth tie. Surrounding empty pixels must stay empty.
func fixture(pitch: Double) -> Scene {
    let b = pitch * .pi / 180
    let camera = Camera(target_e_m: 520185, target_n_m: 4838715, target_h_m: 0,
                        heading_deg: 270, depression_deg: pitch, width_m: 193, pivot_m: 3005, exaggeration: 2)
    let base: [SIMD3<Float>] = [SIMD3(-40.25, 0, 32.3), SIMD3(-40.25, 0, -32.3), SIMD3(40.25, 0, 0)]
    let offset = SIMD3<Float>(Float(20 * cos(b)), Float(10 * sin(b)), 0)
    let control = Control(x: 96, y: 64, depth_m: -20, east_m: camera.target_e_m + 20 * cos(b),
                          north_m: camera.target_n_m, height_m: 10 * sin(b))
    let extent = 40.25 * sin(b)
    var alpha = [UInt8](repeating: 0, count: 193 * 129)
    for y in 0..<129 where abs(Double(y - 64)) < extent {
        for x in 0..<193 where abs(Double(x - 96)) < 16.15 * (1 - Double(y - 64) / extent) {
            alpha[y * 193 + x] = 255
        }
    }
    return Scene(width: 193, height: 129, camera: camera, origin: Point(camera.target_e_m, camera.target_n_m, 0),
                 vertices: base + base.map { $0 + offset }, indices: [0, 1, 2, 3, 4, 5, 3, 4, 5], controls: [control],
                 proofAlpha: alpha, gridError: 0, modelHash: "synthetic-west-\(pitch)")
}

func compare(_ scene: Scene, device: MTLDevice, synthetic: Bool, backend: Backend) throws -> Bool {
    let ref = try reference(scene)
    if synthetic { try check(ref.winners == [2] && ref.overlaps == 1, "Synthetic visibility oracle failed.") }
    var passes = [[String: Any]]()
    var ok = ref.depthError <= 0.05 && ref.hitError <= 0.05 && ref.pixelError <= 0.25
    var previous: [SIMD2<Float>]?
    for (width, height) in synthetic ? [(64, 59), (91, 41)] : [(900, 256), (823, 239)] {
        let gpu = try autoreleasepool { try render(scene, device: device, width: width, height: height, backend: backend) }
        var worst = [Int]()
        var vertexError = 0.0, pickError = 0.0, depthError = 0.0, mismatches = 0, changed = 0
        for (i, vertex) in ref.vertices.enumerated() {
            let delta = Point(gpu.projected[i]) - vertex
            vertexError = max(vertexError, hypot(delta.x, delta.y))
        }
        for (i, p) in scene.controls.enumerated() {
            let projected = gpu.projected[scene.vertices.count + i]
            pickError = max(pickError, hypot(Double(projected.x) - Double(p.x) - 0.5,
                                            Double(projected.y) - Double(p.y) - 0.5))
            let winner = gpu.winners[i]
            try check(winner.y.isFinite, "Invalid rasterized depth.")
            let error = abs(Double(winner.y) - p.depth_m)
            if error > depthError {
                worst = [p.x, p.y, ref.winners[i]]
                depthError = error
            }
            if winner.x != Float(ref.winners[i]) { mismatches += 1 }
            if let previous, previous[i].x != winner.x { changed += 1 }
        }
        previous = gpu.winners
        // Keep even single edge-rule differences visible. No hidden tolerance
        // or deletion of ambiguous controls from the comparison.
        if max(vertexError, pickError) > 0.25 || depthError > 0.05 || mismatches > 0
            || changed > 0 || gpu.silhouetteDifferences > 0 { ok = false }
        passes.append([
            "max_depth_xy_face": worst, "edge_examples_xy_cpu": gpu.sampleDifferences,
            "tile": [width, height], "max_vertex_px": vertexError, "max_pick_px": pickError,
            "max_metal_vs_cpu_depth_m": depthError, "winner_disagreements": mismatches,
            "changed_winners_vs_first_tile_size": changed, "proof_alpha_differences": gpu.silhouetteDifferences,
            "proof_alpha_differences_beyond_edge_px": gpu.interiorDifferences,
            "gpu_ms": gpu.gpuMS, "wall_including_pipeline_and_readback_ms": gpu.wallMS,
            "explicit_metal_resource_bytes": gpu.allocatedBytes,
        ])
    }
    let result: [String: Any] = [
        "backend": backend.rawValue, "metal": device.name, "model": scene.modelHash, "controls": scene.controls.count,
        "multi_depth_controls": ref.overlaps, "max_ray_vs_cpu_depth_m": ref.depthError,
        "max_ray_vs_cpu_pick_m": ref.hitError, "max_ray_vs_cpu_registration_px": ref.pixelError,
        "max_grid_registration_m": scene.gridError, "passes": passes, "within_limits": ok,
    ]
    let data = try JSONSerialization.data(withJSONObject: result, options: [.sortedKeys])
    print(String(decoding: data, as: UTF8.self))
    return ok
}

do {
    var args = CommandLine.arguments.dropFirst()
    let orbit = args.first == "--orbit"
    let backends = args.first == "--compute" ? [Backend.compute] : Backend.allCases
    if orbit || args.first == "--compute" { args = args.dropFirst() }
    guard args.count == 1, let path = args.first else {
        throw Failure("Usage: scene-metal [--compute] (--self-test | PRIVATE_PROBE_FOLDER) or --orbit PRIVATE_PROBE_FOLDER")
    }
    guard let device = MTLCreateSystemDefaultDevice() else { throw Failure("No Metal device. No comparison performed.") }
    var ok = true
    if orbit {
        ok = try runOrbit(folder: URL(fileURLWithPath: path), device: device)
    } else if path == "--self-test" {
        for pitch in [10.0, 30.0, 90.0] {
            for backend in backends {
                if try !compare(fixture(pitch: pitch), device: device, synthetic: true, backend: backend) { ok = false }
            }
        }
    } else {
        let scene = try readProbe(URL(fileURLWithPath: path))
        for backend in backends {
            if try !compare(scene, device: device, synthetic: false, backend: backend) { ok = false }
        }
    }
    if !ok { exit(1) }
} catch {
    FileHandle.standardError.write(Data("scene-metal: \(error)\n".utf8))
    exit(2)
}
