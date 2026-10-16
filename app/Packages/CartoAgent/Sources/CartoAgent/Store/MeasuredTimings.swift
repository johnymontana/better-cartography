// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Stage timings of one real run of an installed model on this Mac (#503): how long the
/// weights took to load into a process that did not hold them, the first-token shader
/// work (a coordinator-tracked one-token generation, #522: the task's whole duration,
/// not GPU compile time alone) and one
/// short warm reply. Written only by the model manager's explicit Measure action from
/// what that run measured; never filled from estimates. `host` names the hardware and
/// build it was measured on (`cpu`, `memoryBytes`, `os`, `app`), so a reader can tell
/// which machine a number belongs to.
///
/// Stored at `<repo-dir>/measured/<commit>.json`, next to the install record, and
/// deleted with the snapshot.
public struct MeasuredStageTimings: Codable, Sendable, Equatable {
    public var repo: String
    public var commit: String
    public var coldLoadMs: Double
    /// nil when the shader warm-up failed or was not run.
    public var shaderCompileMs: Double?
    /// nil when the warm reply failed or was not run.
    public var warmResponseMs: Double?
    public var measuredAt: Date
    public var host: [String: String]
    public var appBuild: String

    public init(repo: String, commit: String, coldLoadMs: Double, shaderCompileMs: Double?, warmResponseMs: Double?,
                measuredAt: Date = InstallRecord.now(), host: [String: String], appBuild: String) {
        self.repo = repo
        self.commit = commit
        self.coldLoadMs = coldLoadMs
        self.shaderCompileMs = shaderCompileMs
        self.warmResponseMs = warmResponseMs
        self.measuredAt = measuredAt
        self.host = host
        self.appBuild = appBuild
    }
}

extension LocalModelStore {
    /// `<repo-dir>/measured/<commit>.json`.
    public func measuredTimingsURL(repo: String, commit: String) -> URL {
        repoDirectory(repo: repo).appending(path: "measured").appending(path: "\(commit).json")
    }

    /// nil when the model was never measured at this commit, or the file does not decode.
    public func measuredTimings(repo: String, commit: String) -> MeasuredStageTimings? {
        guard let data = FileManager.default.contents(atPath: measuredTimingsURL(repo: repo, commit: commit).path) else { return nil }
        return try? Self.recordDecoder.decode(MeasuredStageTimings.self, from: data)
    }

    /// Atomic replacement of the commit's timings.
    public func writeMeasuredTimings(_ timings: MeasuredStageTimings) throws {
        let url = measuredTimingsURL(repo: timings.repo, commit: timings.commit)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try AtomicFile.write(Self.recordEncoder.encode(timings), to: url)
    }

    /// Removes the commit's timings (after its snapshot was deleted); absent is fine.
    public func removeMeasuredTimings(repo: String, commit: String) throws {
        let url = measuredTimingsURL(repo: repo, commit: commit)
        if FileManager.default.fileExists(atPath: url.path) { try FileManager.default.removeItem(at: url) }
    }
}
