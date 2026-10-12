// Increasing source extent adapter: ordinary durable export, budget and cache.
import CartoEngine
import Foundation

enum MemoryExport {
    static func run(package: String, directory: String) throws {
        let out = URL(fileURLWithPath: directory, isDirectory: true)
        let fm = FileManager.default
        guard (try fm.contentsOfDirectory(atPath: out.path)).isEmpty else {
            throw fail("memory output directory must be empty")
        }
        try String(ProcessInfo.processInfo.processIdentifier).write(
            to: out.appendingPathComponent("pid"), atomically: true, encoding: .utf8)
        let receipt = out.appendingPathComponent("attempts.jsonl")
        guard fm.createFile(atPath: receipt.path, contents: nil) else { throw fail("cannot create receipt") }
        let log = try FileHandle(forWritingTo: receipt)
        defer { try? log.close() }
        var control: MapExportControl?
        func timing() throws -> Any {
            guard let text = try control?.timingReportJson(), let bytes = text.data(using: .utf8) else {
                return NSNull()
            }
            return try JSONSerialization.jsonObject(with: bytes)
        }
        func phase(_ name: String) throws {
            try name.write(to: out.appendingPathComponent("phase"), atomically: true, encoding: .utf8)
            try row(["event": "phase", "phase": name, "timings": try timing()], to: log)
        }
        try phase("process_baseline")
        Thread.sleep(forTimeInterval: 1)
        var result: [String: Any] = ["event": "export", "index": 0, "kind": "single_extent",
            "output": out.appendingPathComponent("sample-00.png").path,
            "quality": "final", "prepared_baseline_hold_seconds": 1]
        let started = ContinuousClock.now
        do {
            let admitted = try MapExportControl()
            control = admitted
            try admitted.enableTimings()
            // Job/document objects leave scope before the settled sample;
            // only the small timing control remains retained in this function.
            let written = try export(package: package, path: out.appendingPathComponent("sample-00.png").path,
                control: admitted, phase: phase, log: log)
            result["state"] = switch written.state {
            case .committed: "committed"
            case .uncommitted: "uncommitted"
            case .recoveryRequired: "recovery_required"
            }
            result["cancelled"] = written.cancelled
            result["width"] = written.width
            result["height"] = written.height
            result["extent"] = [written.extent.minX, written.extent.minY, written.extent.maxX, written.extent.maxY]
            result["dpi"] = written.dpi
            result["warnings"] = written.warnings
            result["diagnostic"] = written.diagnostic as Any? ?? NSNull()
            result["files"] = written.files
        } catch {
            result["state"] = "error"
            result["diagnostic"] = String(describing: error)
        }
        // Includes explicit holds and telemetry I/O; engine spans exclude the
        // holds. This memory series is not an export-latency qualification.
        result["elapsed_seconds"] = Qualification.seconds(started.duration(to: ContinuousClock.now))
        result["timings"] = try timing()
        try row(result, to: log)
        try phase("settled_baseline")
        Thread.sleep(forTimeInterval: 1)
        let failed = result["state"] as? String != "committed"
        try row(["event": "finished", "attempts": 1, "failures": failed ? 1 : 0,
                 "timings": try timing()], to: log)
        if failed { throw fail("memory extent export failed; receipt retained") }
    }

    private static func export(package: String, path: String, control: MapExportControl,
                               phase: (String) throws -> Void, log: FileHandle) throws -> MapExportResult {
        let engine = Engine()
        try phase("opening_package")
        let start = ContinuousClock.now
        try engine.openPackage(path: package)
        try row(["event": "opened", "open_seconds": Qualification.seconds(start.duration(to: ContinuousClock.now))], to: log)
        try phase("loaded_baseline")
        Thread.sleep(forTimeInterval: 1)
        let options = RasterExportOptions(format: .png,
            size: .pixels(width: 2048, height: 1280, dpi: 300), bits: 8,
            background: nil, worldFile: true, extent: nil)
        try phase("capturing")
        let capture = try engine.captureMapRasterExport(options: options, terrainLayer: nil, control: control)
        try phase("preparing")
        let job = try engine.prepareCapturedMapExport(capture: capture)
        try phase("prepared_baseline")
        Thread.sleep(forTimeInterval: 1)
        try phase("rendering")
        return try job.run(path: path, listener: nil)
    }
}
