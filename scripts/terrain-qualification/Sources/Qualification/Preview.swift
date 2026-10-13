// Qualification adapter for the ordinary asynchronous canvas, never export.
import CartoEngine
import Foundation
import Metal

private struct PreviewSpec: Decodable {
    let package: String
    let layer: String
    let width: UInt32
    let height: UInt32
    let extent: [Double]
    let nodes: [String]
    let parameter: String
    let altitudes: [Double]
}

// The engine owns this observer; it does not own or reenter the engine. A
// generation counter coalesces notifications without accumulating callbacks.
private final class PreviewWake: SceneObserver, @unchecked Sendable {
    private let condition = NSCondition()
    private var revision: UInt64 = 0
    func sceneReady() {
        condition.lock()
        revision &+= 1
        condition.broadcast()
        condition.unlock()
    }
    func current() -> UInt64 {
        condition.lock()
        defer { condition.unlock() }
        return revision
    }
    func wait(after previous: UInt64) {
        condition.lock()
        defer { condition.unlock() }
        if revision == previous {
            _ = condition.wait(until: Date(timeIntervalSinceNow: 0.1))
        }
    }
}

enum Preview {
    private static let timeoutSeconds = 120.0
    private static func handle(_ object: AnyObject) -> UInt64 {
        UInt64(UInt(bitPattern: Unmanaged.passUnretained(object).toOpaque()))
    }
    private static func optional<T>(_ value: T?) -> Any { value as Any? ?? NSNull() }

    static func run(specPath: String, directory: String) throws {
        let input = URL(fileURLWithPath: specPath)
        let attributes = try FileManager.default.attributesOfItem(atPath: input.path)
        guard let size = attributes[.size] as? NSNumber, size.intValue <= 16 * 1024 else {
            throw fail("preview configuration exceeds 16KiB")
        }
        let spec = try JSONDecoder().decode(PreviewSpec.self, from: Data(contentsOf: input))
        guard [(UInt32(512), UInt32(320)), (2048, 1280)].contains(where: { $0 == (spec.width, spec.height) }),
              spec.extent.count == 4, spec.extent.allSatisfy(\.isFinite),
              spec.extent[2] > spec.extent[0], spec.extent[3] > spec.extent[1],
              spec.nodes.count == 1, spec.parameter == "altitude_deg",
              spec.altitudes == (45...55).map(Double.init) else {
            throw fail("configuration differs from the frozen preview workload")
        }
        let out = URL(fileURLWithPath: directory, isDirectory: true)
        let fm = FileManager.default
        guard (try fm.contentsOfDirectory(atPath: out.path)).isEmpty else { throw fail("output directory must be empty") }
        try String(ProcessInfo.processInfo.processIdentifier).write(to: out.appendingPathComponent("pid"), atomically: true, encoding: .utf8)
        func phase(_ name: String) throws {
            try name.write(to: out.appendingPathComponent("phase"), atomically: true, encoding: .utf8)
        }
        let path = out.appendingPathComponent("attempts.jsonl")
        guard fm.createFile(atPath: path.path, contents: nil) else { throw fail("cannot create preview receipt") }
        let log = try FileHandle(forWritingTo: path)
        defer { try? log.close() }
        try phase("process_baseline")
        Thread.sleep(forTimeInterval: 1)
        let engine = Engine()
        defer { try? engine.closeTerrainAuthoring() }
        let wake = PreviewWake()
        engine.setSceneObserver(observer: wake)
        defer { engine.setSceneObserver(observer: nil) }
        var failure: String?
        var seenRequests = Set<String>()
        var seenImages = Set<UInt64>()
        var device: MTLDevice?
        var queue: MTLCommandQueue?
        var texture: MTLTexture?
        var marker: MTLBuffer?
        do {
            try phase("opening_package")
            let start = ContinuousClock.now
            try engine.openPackage(path: spec.package)
            try row(["event": "opened", "open_seconds": Qualification.seconds(start.duration(to: ContinuousClock.now))], to: log)
            let original = try engine.projectJson()
            guard original.utf8.count <= 1024 * 1024 else { throw fail("project receipt exceeds 1MiB") }
            try original.write(to: out.appendingPathComponent("project-before.json"), atomically: true, encoding: .utf8)
            let pipeline = try engine.terrainPipeline(layerId: spec.layer)
            for id in spec.nodes {
                guard let node = pipeline.nodes.first(where: { $0.id == id }),
                      let parameter = try engine.terrainNodeParameters(node: node).first(where: { $0.key == spec.parameter }),
                      case let .number(value) = parameter.value, value == spec.altitudes[0] else {
                    throw fail("cold parameter is not the declared 45 degrees")
                }
            }
            device = MTLCreateSystemDefaultDevice()
            queue = device?.makeCommandQueue()
            let descriptor = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm,
                width: Int(spec.width), height: Int(spec.height), mipmapped: false)
            descriptor.storageMode = .private
            descriptor.usage = [.renderTarget, .shaderRead]
            texture = device?.makeTexture(descriptor: descriptor)
            marker = device?.makeBuffer(length: 256, options: .storageModeShared)
            guard let device, queue != nil, texture != nil, marker != nil else { throw fail("actual Metal device/queue/texture/marker unavailable") }
            try row(["event": "metal", "name": device.name, "registry_id": device.registryID,
                     "texture_storage": "private", "pixel_format": "bgra8Unorm", "scale": 1,
                     "completion_marker": "one_pixel_blit", "marker_buffer_bytes": 256], to: log)
        } catch { failure = String(describing: error) }
        try phase("loaded_baseline")
        Thread.sleep(forTimeInterval: 1)
        for index in 0...10 {
            var result: [String: Any] = ["event": "preview", "index": index,
                "kind": index == 0 ? "cold" : "warm", "altitude_deg": spec.altitudes[index],
                "attempted": failure == nil, "endpoint": "gpu_complete_canvas_texture"]
            if let failure {
                result["state"] = "not_attempted"
                result["diagnostic"] = failure
            } else if let device, let queue, let texture, let marker {
                try phase("preview_\(index)")
                let start = ContinuousClock.now
                do {
                    // Includes typed parameter update/accepted Command time.
                    // No render occurs during setup or before the cold timer.
                    if index > 0 { try edit(engine, spec: spec, altitude: spec.altitudes[index]) }
                    try draw(engine, wake: wake, device: device, queue: queue, texture: texture, marker: marker,
                             spec: spec, start: start, seenRequests: &seenRequests,
                             seenImages: &seenImages, result: &result)
                    result["state"] = "gpu_complete"
                } catch {
                    failure = String(describing: error)
                    result["state"] = "error"
                    result["diagnostic"] = failure
                    result["elapsed_seconds"] = Qualification.seconds(start.duration(to: ContinuousClock.now))
                }
            }
            // All 11 declared slots survive failure; no replacement run is made.
            try row(result, to: log)
        }
        let final = try engine.projectJson()
        guard final.utf8.count <= 1024 * 1024 else { throw fail("project receipt exceeds 1MiB") }
        try final.write(to: out.appendingPathComponent("project-after.json"), atomically: true, encoding: .utf8)
        try phase("settled_baseline")
        Thread.sleep(forTimeInterval: 1)
        try row(["event": "finished", "attempts": 11, "failures": failure == nil ? 0 : 1], to: log)
        if failure != nil { throw fail("preview cohort incomplete; all declared slots retained") }
    }

    private static func edit(_ engine: Engine, spec: PreviewSpec, altitude: Double) throws {
        let token = try engine.beginTerrainEdit(layerId: spec.layer)
        do {
            var pipeline = try engine.terrainEditPipeline(edit: token)
            for id in spec.nodes {
                guard let index = pipeline.nodes.firstIndex(where: { $0.id == id }) else { throw fail("missing warm edit node") }
                pipeline.nodes[index] = try engine.updateTerrainNodeParameter(node: pipeline.nodes[index],
                    key: spec.parameter, value: .number(value: altitude))
            }
            try engine.previewTerrainPipeline(edit: token, pipeline: pipeline)
            guard try engine.commitTerrainEdit(edit: token) else { throw fail("warm edit did not change the durable graph") }
        } catch {
            try? engine.cancelTerrainEdit(edit: token)
            throw error
        }
    }

    private static func draw(_ engine: Engine, wake: PreviewWake, device: MTLDevice,
                             queue: MTLCommandQueue, texture: MTLTexture, marker: MTLBuffer, spec: PreviewSpec,
                             start: ContinuousClock.Instant, seenRequests: inout Set<String>,
                             seenImages: inout Set<UInt64>, result: inout [String: Any]) throws {
        let extent = ViewExtent(minX: spec.extent[0], minY: spec.extent[1], maxX: spec.extent[2], maxY: spec.extent[3])
        var queryNs: UInt64 = 0
        var submitNs: UInt64 = 0
        for frame in 1...1024 {
            let revision = wake.current()
            guard Qualification.seconds(start.duration(to: ContinuousClock.now)) < timeoutSeconds else { throw fail("preview watchdog exceeded 120 seconds") }
            let before = ContinuousClock.now
            let report = try engine.renderIntoTextureWithReport(device: handle(device), queue: handle(queue),
                texture: handle(texture), width: spec.width, height: spec.height, scale: 1,
                extent: extent, frame: .settled)
            let after = ContinuousClock.now
            queryNs += report.sceneQueryNs
            submitNs += report.renderSubmitNs
            result["frames"] = frame
            result["scene_query_total_ns"] = queryNs
            result["render_submit_total_ns"] = submitNs
            result["last_report"] = reportJSON(report)
            // Match the existing Offscreen.finish whole-frame timing pattern:
            // read one pixel from the actual canvas texture on the same queue.
            // Include the blit/completion overhead, and never queue another draw
            // into this texture until completion. No drawable exists.
            guard let commands = queue.makeCommandBuffer(), let blit = commands.makeBlitCommandEncoder() else {
                throw fail("Metal completion marker unavailable")
            }
            blit.copy(from: texture, sourceSlice: 0, sourceLevel: 0,
                      sourceOrigin: MTLOrigin(x: 0, y: 0, z: 0), sourceSize: MTLSize(width: 1, height: 1, depth: 1),
                      to: marker, destinationOffset: 0, destinationBytesPerRow: 256, destinationBytesPerImage: 256)
            blit.endEncoding()
            let completed = DispatchSemaphore(value: 0)
            commands.addCompletedHandler { _ in completed.signal() }
            commands.commit()
            let remaining = timeoutSeconds - Qualification.seconds(start.duration(to: ContinuousClock.now))
            guard remaining > 0, completed.wait(timeout: .now() + remaining) == .success else {
                throw fail("Metal completion watchdog expired")
            }
            let end = ContinuousClock.now
            result["elapsed_seconds"] = Qualification.seconds(start.duration(to: end))
            result["command_buffer_completed"] = commands.status == .completed && commands.error == nil
            guard commands.status == .completed, commands.error == nil else {
                throw fail("Metal command failed: \(String(describing: commands.error))")
            }
            result["completion_marker"] = "one_pixel_blit"
            result["marker_bgra"] = Array(UnsafeBufferPointer(start: marker.contents().assumingMemoryBound(to: UInt8.self), count: 4))
            if !report.stale, report.targetWidth == spec.width, report.targetHeight == spec.height,
               report.images.count == 1, let image = report.images.first,
               image.layerId == spec.layer, image.currentRequestImage, image.stage == .ready,
               image.requestedQuality == .final, image.imageQuality == .final,
               image.originRequestId == image.currentRequestId,
               image.imageWidth == spec.width, image.imageHeight == spec.height,
               let identity = image.imageIdentity, let age = image.requestAgeNs,
               image.cpuNodes + image.metalNodes > 0, let timing = image.timings, !timing.saturated {
                guard !seenRequests.contains(image.currentRequestId), !seenImages.contains(identity) else {
                    throw fail("retained request/image cannot count as a new recomputation")
                }
                seenRequests.insert(image.currentRequestId)
                seenImages.insert(identity)
                result["origin_request_id"] = image.originRequestId
                result["image_identity"] = identity
                // Rust samples age inside the bracketed FFI call. This interval
                // conservatively contains request→GPU-completion latency.
                result["request_to_gpu_lower_seconds"] = Double(age) / 1e9 + Qualification.seconds(after.duration(to: end))
                result["request_to_gpu_upper_seconds"] = Double(age) / 1e9 + Qualification.seconds(before.duration(to: end))
                return
            }
            let statuses = try engine.terrainRenderStatus()
            if let failed = statuses.first(where: { $0.layerId == spec.layer && ($0.stage == .failed || $0.stage == .cancelled) }) {
                throw fail(failed.diagnostic ?? "canvas terrain failed or was cancelled")
            }
            wake.wait(after: revision) // timed and outside the engine lock
        }
        throw fail("preview exceeded the 1024-frame bound")
    }

    private static func reportJSON(_ r: TerrainCanvasReportSpec) -> [String: Any] {
        ["stale": r.stale, "target_width": r.targetWidth, "target_height": r.targetHeight,
         "scene_query_ns": r.sceneQueryNs, "render_submit_ns": r.renderSubmitNs,
         "ledger_limit_bytes": r.ledgerLimitBytes, "ledger_live_bytes": r.ledgerLiveBytes,
         "ledger_high_water_bytes": r.ledgerHighWaterBytes,
         "images": r.images.map { i -> [String: Any] in
            var value: [String: Any] = ["layer_id": i.layerId, "current_request_id": i.currentRequestId,
                "origin_request_id": optional(i.originRequestId), "image_identity": optional(i.imageIdentity),
                "requested_quality": i.requestedQuality == .final ? "final" : "preview",
                "image_quality": i.imageQuality.map { $0 == .final ? "final" : "preview" } as Any? ?? NSNull(),
                "stage": String(describing: i.stage), "current_request_image": i.currentRequestImage,
                "width": i.imageWidth, "height": i.imageHeight, "request_age_ns": optional(i.requestAgeNs),
                "queue_ns": optional(i.queueNs), "prepare_ns": optional(i.prepareNs), "worker_ns": optional(i.workerNs),
                "cpu_nodes": i.cpuNodes, "metal_nodes": i.metalNodes, "cache_hits": i.cacheHits,
                "fallback_reasons": i.fallbackReasons, "omitted_fallback_reasons": i.omittedFallbackReasons]
            if let t = i.timings {
                value["timings"] = ["source_ns": t.sourceNs, "crop_ns": t.cropNs, "node_wall_ns": t.nodeWallNs,
                    "cpu_ns": t.cpuNs, "upload_ns": t.uploadNs, "gpu_ns": t.gpuNs, "readback_ns": t.readbackNs,
                    "warp_ns": t.warpNs, "saturated": t.saturated] as [String: Any]
            }
            return value
         }]
    }
}
