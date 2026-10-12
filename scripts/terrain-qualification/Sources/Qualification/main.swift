// Measurement/setup adapter only: no alternate renderer or terrain math.
import CartoEngine
import Foundation

func fail(_ message: String) -> NSError {
    NSError(domain: "TerrainQualification", code: 1,
        userInfo: [NSLocalizedDescriptionKey: message])
}
func row(_ value: [String: Any], to file: FileHandle) throws {
    var bytes = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
    guard bytes.count < 64 * 1024 else { throw fail("receipt row exceeds 64KiB") }
    bytes.append(10)
    try file.write(contentsOf: bytes)
}
@main struct Qualification {
    static func main() throws {
        let a = CommandLine.arguments
        if a.count == 4, a[1] == "preview" {
            try Preview.run(specPath: a[2], directory: a[3])
            return
        }
        if a.count == 4, a[1] == "memory-export" {
            try MemoryExport.run(package: a[2], directory: a[3])
            return
        }
        // Setup-only viewport mutation, never included in a timed export.
        if a.count == 7, a[1] == "freeze-view" {
            let v = try a[3...6].map { text -> Double in
                guard let x = Double(text), x.isFinite else { throw fail("invalid extent") }; return x
            }
            let engine = Engine()
            try engine.openPackage(path: a[2])
            try engine.setViewExtent(extent: ViewExtent(minX: v[0], minY: v[1], maxX: v[2], maxY: v[3]))
            try engine.savePackage(path: a[2])
            return
        }
        guard a.count == 4, a[1] == "export" else {
            throw fail("usage: Qualification export package.bcarto existing-empty-receipt-directory | freeze-view package minx miny maxx maxy")
        }
        let out = URL(fileURLWithPath: a[3], isDirectory: true)
        let fm = FileManager.default
        guard (try fm.contentsOfDirectory(atPath: out.path)).isEmpty else { throw fail("output directory must be empty") }
        try String(ProcessInfo.processInfo.processIdentifier).write(to: out.appendingPathComponent("pid"), atomically: true, encoding: .utf8)
        func phase(_ name: String) throws {
            try name.write(to: out.appendingPathComponent("phase"), atomically: true, encoding: .utf8)
        }
        let receipt = out.appendingPathComponent("attempts.jsonl")
        guard fm.createFile(atPath: receipt.path, contents: nil) else { throw fail("cannot create receipt") }
        let log = try FileHandle(forWritingTo: receipt)
        defer { try? log.close() }
        try phase("process_baseline")
        Thread.sleep(forTimeInterval: 1) // untimed sampler baseline; never UI
        let engine = Engine()
        let openStart = ContinuousClock.now
        try phase("opening_package")
        try engine.openPackage(path: a[2])
        let opening = seconds(openStart.duration(to: ContinuousClock.now))
        try row(["event": "opened", "open_seconds": opening], to: log)
        try phase("loaded_baseline")
        Thread.sleep(forTimeInterval: 1)
        var failures = 0
        for index in 0...10 {
            var control: MapExportControl?
            let path = out.appendingPathComponent(String(format: "sample-%02d.png", index)).path
            try phase("export_\(index)")
            let start = ContinuousClock.now
            var result: [String: Any] = ["event": "export", "index": index,
                "kind": index == 0 ? "cold" : "warm", "output": path]
            do {
                let admitted = try MapExportControl()
                control = admitted
                try admitted.enableTimings()
                let options = RasterExportOptions(format: .png,
                    size: .page(widthMm: 100, heightMm: 100, dpi: 300),
                    bits: 8, background: nil, worldFile: true, extent: nil)
                let capture = try engine.captureMapRasterExport(options: options, terrainLayer: nil, control: admitted)
                let job = try engine.prepareCapturedMapExport(capture: capture)
                let written = try job.run(path: path, listener: nil)
                result["elapsed_seconds"] = seconds(start.duration(to: ContinuousClock.now))
                result["state"] = switch written.state {
                case .committed: "committed"
                case .uncommitted: "uncommitted"
                case .recoveryRequired: "recovery_required"
                }
                result["cancelled"] = written.cancelled
                result["width"] = written.width
                result["height"] = written.height
                result["warnings"] = written.warnings
                result["diagnostic"] = written.diagnostic as Any? ?? NSNull()
                if written.state != .committed { failures += 1 }
            } catch {
                result["elapsed_seconds"] = seconds(start.duration(to: ContinuousClock.now))
                result["state"] = "error"
                result["diagnostic"] = String(describing: error)
                failures += 1
            }
            if let control, let text = try control.timingReportJson(), let data = text.data(using: .utf8) {
                result["timings"] = try JSONSerialization.jsonObject(with: data)
            }
            // Receipt encoding/disk I/O occurs after the measured job; never
            // suppress failures or silently replace a run with another attempt.
            try row(result, to: log)
        }
        try phase("settled_baseline")
        Thread.sleep(forTimeInterval: 1)
        try row(["event": "finished", "attempts": 11, "failures": failures], to: log)
        if failures != 0 { throw fail("one or more retained export attempts failed") }
    }
    static func seconds(_ d: Duration) -> Double {
        let c = d.components
        return Double(c.seconds) + Double(c.attoseconds) / 1e18
    }
}
