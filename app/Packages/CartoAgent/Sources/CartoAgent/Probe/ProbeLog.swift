// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// One line of a probe log. Metadata only: tool names, entry kinds, booleans,
/// counts and durations. `detail` never carries prompt, response, tool-output or
/// reasoning text.
public struct ProbeEntry: Codable, Sendable {
    public var at: Date
    public var provider: ModelIdentity
    public var event: String
    public var durationMs: Double?
    public var ok: Bool?
    public var detail: [String: String]

    public init(at: Date = Date(), provider: ModelIdentity, event: String, durationMs: Double? = nil,
                ok: Bool? = nil, detail: [String: String] = [:]) {
        self.at = at
        self.provider = provider
        self.event = event
        self.durationMs = durationMs
        self.ok = ok
        self.detail = detail
    }

    /// Content-free facts about a finished generation.
    public static func detail(of result: GenerationResult) -> [String: String] {
        var detail = [
            "toolCalls": result.toolCallNames.joined(separator: ","),
            "entries": result.transcript.map(\.kindName).joined(separator: ","),
            "visibleChars": String(result.text.count),
            "structured": String(result.structured != nil),
        ]
        if let first = result.firstVisibleOutput { detail["firstVisibleMs"] = String(format: "%.1f", first.milliseconds) }
        if let usage = result.usage {
            if let tokens = usage.inputTokens { detail["inputTokens"] = String(tokens) }
            if let tokens = usage.outputTokens { detail["outputTokens"] = String(tokens) }
            if let tokens = usage.reasoningTokens { detail["reasoningTokens"] = String(tokens) }
        }
        return detail
    }
}

/// A private JSONL log of probe runs, one file per run, mode 0600 in a 0700
/// directory. #324 takes ownership of the diagnostics directory; #331 may reuse this.
public struct ProbeLog: Sendable {
    public let fileURL: URL
    private let lock = Locked(())

    /// `~/Library/Application Support/Better Cartography/Diagnostics`.
    public static var defaultDirectory: URL {
        URL.applicationSupportDirectory
            .appending(path: "Better Cartography", directoryHint: .isDirectory)
            .appending(path: "Diagnostics", directoryHint: .isDirectory)
    }

    public init(directory: URL = ProbeLog.defaultDirectory) throws {
        let fileManager = FileManager.default
        try fileManager.createDirectory(at: directory, withIntermediateDirectories: true,
                                        attributes: [.posixPermissions: 0o700])
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = TimeZone(identifier: "UTC")
        formatter.dateFormat = "yyyyMMdd'T'HHmmss'Z'"
        let stamp = formatter.string(from: Date())
        fileURL = directory.appending(path: "agent-probe-\(stamp)-\(ProcessInfo.processInfo.processIdentifier).jsonl")
        guard fileManager.createFile(atPath: fileURL.path, contents: nil, attributes: [.posixPermissions: 0o600]) else {
            throw CocoaError(.fileWriteUnknown, userInfo: [NSFilePathErrorKey: fileURL.path])
        }
        try fileManager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: fileURL.path)
    }

    /// Append one line; a write failure is dropped (diagnostics must not break the app).
    public func record(_ entry: ProbeEntry) {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        encoder.dateEncodingStrategy = .iso8601
        guard var line = try? encoder.encode(entry) else { return }
        line.append(0x0A)
        lock.withLock { _ in
            guard let handle = try? FileHandle(forWritingTo: fileURL) else { return }
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: line)
        }
    }
}

extension Duration {
    var milliseconds: Double {
        Double(components.seconds) * 1000 + Double(components.attoseconds) / 1e15
    }
}
