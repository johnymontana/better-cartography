// Standalone sequential visibility benchmark. There is no swap chain, frame
// pacing, shading, label pass, app event handling or model inference here.
import Foundation
import Metal
import os
import simd

private let width = 1920, height = 1080

private func orbitView(_ source: Scene, heading: Double) -> Scene {
    let c = source.camera
    let camera = Camera(target_e_m: c.target_e_m, target_n_m: c.target_n_m, target_h_m: c.target_h_m,
                        heading_deg: heading, depression_deg: c.depression_deg, width_m: c.width_m,
                        pivot_m: c.pivot_m, exaggeration: c.exaggeration)
    return Scene(width: width, height: height, camera: camera, origin: source.origin, vertices: source.vertices,
                 indices: source.indices, controls: [], proofAlpha: [], gridError: source.gridError, modelHash: source.modelHash)
}

// Independent rays include clear pixels and hidden surfaces. There is no
// assumption about which points or triangles remain visible after rotating.
private func sampleOrbit(_ scene: Scene, output: MTLBuffer) throws -> ([String: Any], Bool) {
    let c = scene.camera
    let a = c.heading_deg * .pi / 180, b = c.depression_deg * .pi / 180
    let right = Point(cos(a), -sin(a), 0)
    let direction = Point(sin(a) * cos(b), cos(a) * cos(b), -sin(b))
    let up = cross(right, direction)
    let target = Point(c.target_e_m, c.target_n_m, c.target_h_m)
    let points = scene.vertices.map {
        (scene.origin + Point(Double($0.x), -Double($0.z), Double($0.y)) - target) * Point(1, 1, c.exaggeration)
    }
    let pixels = output.contents().assumingMemoryBound(to: SIMD2<Float>.self)
    var tested = 0, covered = 0, overlaps = 0, wrong = 0, error = 0.0
    for y in stride(from: 60, to: height, by: 120) {
        for x in stride(from: 60, to: width, by: 120) {
            let r = Double(x - width/2) + 0.5, u = Double(height/2 - y) - 0.5
            let start = (right * r + up * u) * (c.width_m / Double(width))
            let (winner, near, far) = cast(start: start, direction: direction, points: points, indices: scene.indices)
            let result = pixels[y*width + x]
            try check(result.y.isFinite, "Invalid orbit depth.")
            tested += 1
            if result.x != Float(winner) { wrong += 1 }
            if winner != 0 {
                covered += 1
                if far - near > 0.05 { overlaps += 1 }
                error = max(error, abs(Double(result.y) - near))
            }
        }
    }
    return (["heading_deg": c.heading_deg, "samples": tested, "covered": covered, "multi_depth": overlaps,
             "winner_disagreements": wrong, "max_depth_error_m": error], wrong == 0 && error <= 0.05 && covered > 0)
}

private func timings(_ values: [Double]) -> [String: Double] {
    let sorted = values.sorted()
    guard let peak = sorted.last else { return [:] }
    func rank(_ p: Double) -> Double { sorted[Int(ceil(p * Double(sorted.count))) - 1] }
    return ["p50": rank(0.5), "p95": rank(0.95), "peak": peak]
}

func runOrbit(folder: URL, device: MTLDevice) throws -> Bool {
    let stop = OSAllocatedUnfairLock(initialState: false)
    signal(SIGINT, SIG_IGN)
    let interrupt = DispatchSource.makeSignalSource(signal: SIGINT, queue: .global())
    interrupt.setEventHandler { stop.withLock { $0 = true } }
    interrupt.resume()
    defer { interrupt.cancel() }
    func cancelled() -> Bool { stop.withLock { $0 } }
    func now() -> Double { ProcessInfo.processInfo.systemUptime }

    let start = now()
    let source = try readProbe(folder)
    let loadMS = (now() - start) * 1000
    let options = MTLCompileOptions()
    options.mathMode = .safe
    let library = try device.makeLibrary(source: "#include <metal_stdlib>\nusing namespace metal;\n" + visibilityShader,
                                         options: options)
    let count = source.vertices.count
    guard let queue = device.makeCommandQueue(),
          let project = library.makeFunction(name: "projectSplit"), let visible = library.makeFunction(name: "visible"),
          let vertices = device.makeBuffer(bytes: source.vertices, length: count * 16),
          let index = device.makeBuffer(bytes: source.indices, length: source.indices.count * 4),
          let film = device.makeBuffer(length: count * 16, options: .storageModeShared),
          let low = device.makeBuffer(length: count * 8),
          let output = device.makeBuffer(length: width * height * 8, options: .storageModeShared)
    else { throw Failure("Orbit GPU resources unavailable.") }
    let projection = try device.makeComputePipelineState(function: project)
    let visibility = try device.makeComputePipelineState(function: visible)
    var peakBytes = 0

    // Serial fences bound the queue to one in-flight operation. Stop drops
    // this frame after the active fence, before another frame can start.
    func frame(_ scene: Scene) throws -> Double {
        try autoreleasepool {
            guard let cmd = queue.makeCommandBuffer(), let encoder = cmd.makeComputeCommandEncoder(),
                  let draw = queue.makeCommandBuffer() else { throw Failure("Orbit command unavailable.") }
            let matrix = splitMatrix(scene)
            encoder.setComputePipelineState(projection)
            encoder.setBuffer(vertices, offset: 0, index: 0)
            encoder.setBuffer(film, offset: 0, index: 1)
            encoder.setBytes(matrix, length: matrix.count * 16, index: 2)
            encoder.setBuffer(low, offset: 0, index: 3)
            encoder.dispatchThreads(MTLSize(width: count, height: 1, depth: 1),
                                    threadsPerThreadgroup: MTLSize(width: projection.threadExecutionWidth, height: 1, depth: 1))
            encoder.endEncoding()
            func finish(_ buffer: MTLCommandBuffer) throws -> Double {
                buffer.commit()
                buffer.waitUntilCompleted()
                if let error = buffer.error { throw error }
                try check(buffer.status == .completed, "Orbit GPU work interrupted.")
                return (buffer.gpuEndTime - buffer.gpuStartTime) * 1000
            }
            let gpu = try finish(cmd)
            if cancelled() { return gpu }
            let points = Array(UnsafeBufferPointer(start: film.contents().assumingMemoryBound(to: SIMD3<Float>.self), count: count))
            try check(points.allSatisfy { $0.x.isFinite && $0.y.isFinite && $0.z.isFinite }, "Invalid orbit projection.")
            let stage = try Visibility(device: device, library: library, projected: points, scene: scene,
                                       width: width, height: height, cached: (visibility, output))
            peakBytes = max(peakBytes, stage.bytes + vertices.allocatedSize + film.allocatedSize + low.allocatedSize + index.allocatedSize)
            try stage.encode(draw, 0, 0, width, height, film, low, index)
            return try gpu + finish(draw)
        }
    }

    let heading = source.camera.heading_deg
    let first = try frame(orbitView(source, heading: heading))
    let cold = (now() - start) * 1000
    var wall = [Double](), gpu = [Double]()
    let begin = now()
    while !cancelled() {
        let t = now(), fraction = min(1, (t - begin) / 30)
        let angle = (heading + fraction * 360).truncatingRemainder(dividingBy: 360)
        let ms = try frame(orbitView(source, heading: angle))
        if cancelled() { break }
        wall.append((now() - t) * 1000)
        gpu.append(ms)
        if fraction == 1 { break }
    }
    let elapsed = now() - begin
    var checks = [[String: Any]](), valid = true
    for angle in [0.0, 90, 180, 270] {
        if cancelled() { break }
        let scene = orbitView(source, heading: angle)
        _ = try frame(scene)
        if cancelled() { break }
        let (report, ok) = try sampleOrbit(scene, output: output)
        checks.append(report)
        valid = valid && ok
    }
    let complete = !cancelled() && checks.count == 4
    let result: [String: Any] = [
        "scope": "Standalone serial geometry visibility. No shading, presentation, labels, inference or app interaction.",
        "device": device.name, "model_sha256": source.modelHash, "viewport_px": [width, height],
        "start_heading_deg": heading, "rotation_deg": min(360, elapsed * 12), "elapsed_s": elapsed,
        "cold_including_load_and_setup_ms": cold, "probe_load_ms": loadMS, "cold_gpu_ms": first,
        "warm_frames": wall.count, "warm_wall_ms": timings(wall), "warm_gpu_ms": timings(gpu),
        "peak_explicit_metal_buffer_bytes": peakBytes, "cancelled": !complete,
        "independent_rays_outside_timing": checks, "independent_checks_passed": complete && valid,
    ]
    let data = try JSONSerialization.data(withJSONObject: result, options: [.prettyPrinted, .sortedKeys])
    print(String(decoding: data, as: UTF8.self))
    return complete && valid
}
