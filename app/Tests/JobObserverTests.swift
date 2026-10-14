// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing

/// A fake `JobObserver` (#497): it only records, under its own lock, and
/// never calls back into the engine, as the observer contract asks (it may
/// be called on the export's thread while the engine lock is held).
final class RecordingJobObserver: JobObserver {
    private let events = Mutex<[JobEvent]>([])

    func jobChanged(event: JobEvent) {
        events.withLock { $0.append(event) }
    }

    var recorded: [JobEvent] { events.withLock { $0 } }

    /// The states one job went through, repeats collapsed.
    func states(of id: String) -> [JobState] {
        var out: [JobState] = []
        for event in recorded where event.job.id == id && out.last != event.job.state {
            out.append(event.job.state)
        }
        return out
    }
}

/// The engine's export jobs: the fixture's import is an import job of its
/// own since #505.
private func exportJobs(_ engine: Engine) -> [JobRecord] {
    engine.jobList().filter { $0.kind == .export }
}

/// Cancels the export at its first strip, as the export sheet's Cancel does.
final class CancellingListener: ExportListener {
    func progress(done: UInt32, total: UInt32) -> Bool { false }
    func cancelRequested() -> Bool { true }
}

/// The engine's job registry as Swift sees it: exports report their
/// lifecycle to the observer with no change to `ExportRunner`.
struct JobObserverTests {
    private func engineWithSquare() throws -> (Engine, URL) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let data = directory.appendingPathComponent("square.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}
        """#.utf8).write(to: data)
        let engine = Engine()
        _ = try engine.importVector(path: data.path, name: "Square")
        return (engine, directory)
    }

    private var options: RasterExportOptions {
        RasterExportOptions(
            format: .png,
            size: .pixels(width: 64, height: 64, dpi: 72),
            bits: 8,
            background: nil,
            worldFile: false,
            extent: nil)
    }

    @Test func exportRunReportsLifecycleToAFakeObserver() throws {
        let (engine, directory) = try engineWithSquare()
        defer { try? FileManager.default.removeItem(at: directory) }
        let observer = RecordingJobObserver()
        engine.setJobObserver(observer: observer)
        let output = directory.appendingPathComponent("map.png")

        let job = try engine.prepareRasterExport(options: options)
        _ = try job.run(path: output.path, listener: nil)

        #expect(FileManager.default.fileExists(atPath: output.path))
        let jobs = exportJobs(engine)
        #expect(jobs.count == 1)
        let record = try #require(jobs.first)
        #expect(record.kind == .export)
        #expect(record.operationId == "export.raster.run")
        #expect(record.state == .completed)
        #expect(record.outputs.map(\.path) == [output.path])
        #expect(observer.states(of: record.id) == [.queued, .running, .completed])
        let sequences = observer.recorded.map(\.sequence)
        #expect(sequences == sequences.sorted() && Set(sequences).count == sequences.count)
        #expect(engine.jobRecord(jobId: record.id) == record)
        #expect(try engine.cancelJob(jobId: record.id) == false, "a finished job")
    }

    @Test func cancelledExportEndsCancelledWithoutAFile() throws {
        let (engine, directory) = try engineWithSquare()
        defer { try? FileManager.default.removeItem(at: directory) }
        let observer = RecordingJobObserver()
        engine.setJobObserver(observer: observer)
        let output = directory.appendingPathComponent("cancelled.png")

        let job = try engine.prepareRasterExport(options: options)
        #expect(throws: EngineError.self) {
            _ = try job.run(path: output.path, listener: CancellingListener())
        }

        #expect(!FileManager.default.fileExists(atPath: output.path))
        let record = try #require(exportJobs(engine).first)
        #expect(record.state == .cancelled)
        #expect(record.outputs.isEmpty)
        #expect(observer.states(of: record.id) == [.queued, .running, .cancelled])
    }
}

/// Holds every job, as the resource coordinator (#325) does at warning
/// pressure while another export runs.
final class HoldingAdmission: JobAdmission {
    func registrationAborted(request: JobAdmissionRequest) {}
    func admit(request: JobAdmissionRequest, live: [JobRecord]) -> Admission { .hold }
}

/// The export sheet's Cancel reaches an export the coordinator holds: the
/// relay's flag (what `ExportRunner.cancel()` sets) cancels the queued job at
/// once, without a release.
struct HeldExportCancelTests {
    @Test func heldExportIsCancelledByTheSheetsRelay() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let data = directory.appendingPathComponent("square.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}
        """#.utf8).write(to: data)
        let engine = Engine()
        _ = try engine.importVector(path: data.path, name: "Square")
        engine.setJobAdmission(admission: HoldingAdmission())
        let output = directory.appendingPathComponent("held.png")
        let job = try engine.prepareRasterExport(options: RasterExportOptions(
            format: .png, size: .pixels(width: 64, height: 64, dpi: 72), bits: 8,
            background: nil, worldFile: false, extent: nil))
        let relay = ExportProgressRelay { _, _ in }
        let run = Task.detached { () -> Bool in
            do {
                _ = try job.run(path: output.path, listener: relay)
                return false
            } catch { return true }
        }
        var held: JobRecord?
        for _ in 0..<500 {
            held = exportJobs(engine).first
            if held != nil { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        let record = try #require(held)
        #expect(record.state == .queued)
        try await Task.sleep(for: .milliseconds(50))
        #expect(engine.jobRecord(jobId: record.id)?.state == .queued, "held until released or cancelled")
        let start = ContinuousClock.now
        relay.cancel()
        #expect(await run.value, "the held export fails as cancelled")
        #expect(start.duration(to: .now) < .seconds(2))
        #expect(engine.jobRecord(jobId: record.id)?.state == .cancelled)
        #expect(!FileManager.default.fileExists(atPath: output.path))
        #expect(engine.releaseJob(jobId: record.id) == false)
    }
}
