// Better Cartography — proprietary, see app/LICENSE.
#if DEBUG
import CartoEngine
import Foundation
import FoundationModels
import HuggingFace
import MLXFoundationModels
import MLXLLM
import MLXLMCommon
import Tokenizers
import os

/// Spike for #4. With `-AgentSpike mlx` or `-AgentSpike system` on the
/// command line, ask the first document opened “What layers are in this
/// map?” through a `LanguageModelSession` that has `ListLayersTool`, and log
/// the timings and the transcript to `/tmp/BetterCartography-agent.log`.
/// `mlx` runs Qwen3 4B (4-bit) through `MLXLanguageModel`, downloading the
/// weights into Application Support on first use; `system` runs Apple's
/// on-device model. The session code is the same for both.
@MainActor
enum AgentSpike {
    static let path = "/tmp/BetterCartography-agent.log"
    static let prompt = "What layers are in this map?"
    static let instructions = "You help edit a map in Better Cartography. Use the tools to look at the map before answering."

    private static var started = false
    private static let log = Logger(subsystem: "com.bettercartography.app", category: "agent")

    static func runIfRequested(engine: Engine) {
        guard let which = UserDefaults.standard.string(forKey: "AgentSpike"), !started else { return }
        started = true
        Task {
            do {
                switch which {
                case "mlx": try await ask(model: try await mlxModel(), engine: engine, label: "mlx \(model.name)")
                case "system": try await ask(model: SystemLanguageModel.default, engine: engine, label: "system")
                default: note("unknown -AgentSpike \(which); use mlx or system")
                }
            } catch {
                note("failed: \(error)")
            }
            note("agent spike done")
        }
    }

    // MARK: - MLX

    private static let model = LLMRegistry.qwen3_4b_4bit

    /// Application Support/Better Cartography/Models, laid out as a Hugging
    /// Face cache.
    private static var modelsDirectory: URL {
        URL.applicationSupportDirectory
            .appending(path: "Better Cartography", directoryHint: .isDirectory)
            .appending(path: "Models", directoryHint: .isDirectory)
    }

    /// Download (first run) and load the weights, timing each, before the
    /// session starts, so the first-token latency below is inference alone.
    private static func mlxModel() async throws -> MLXLanguageModel {
        let cache = HubCache(cacheDirectory: modelsDirectory)
        let hub = HubClient(cache: cache)
        let mlx = MLXLanguageModel(
            configuration: model,
            capabilities: [.guidedGeneration, .toolCalling, .reasoning],
            weightsLocation: { id in
                guard let repo = Repo.ID(rawValue: id) else { return cache.cacheDirectory }
                if let commit = cache.resolveRevision(repo: repo, kind: .model, ref: "main"),
                   let snapshot = try? cache.snapshotPath(repo: repo, kind: .model, commitHash: commit) {
                    return snapshot
                }
                return cache.repoDirectory(repo: repo, kind: .model)
            },
            load: { configuration, progressHandler in
                try await loadModelContainer(
                    from: HubDownloader(hub: hub),
                    using: TransformersTokenizerLoader(),
                    configuration: configuration,
                    progressHandler: progressHandler)
            })
        note("mlx availability before load: \(await mlx.availability)")
        let start = ContinuousClock.now
        try await mlx.preload()
        note("mlx download + load: \(start.duration(to: .now)); weights \(sizeOnDisk(modelsDirectory)) in \(modelsDirectory.path)")
        return mlx
    }

    // MARK: - Session

    private static func ask(model: some FoundationModels.LanguageModel, engine: Engine, label: String) async throws {
        note("model: \(label); layers: \(engine.listLayers().map(\.name))")
        let session = LanguageModelSession(model: model, tools: [ListLayersTool(engine: engine)],
                                           instructions: instructions)
        let start = ContinuousClock.now
        var firstToken: Duration?
        var answer = ""
        for try await snapshot in session.streamResponse(to: prompt) {
            if firstToken == nil, !snapshot.content.isEmpty { firstToken = start.duration(to: .now) }
            answer = snapshot.content
        }
        note("first token: \(firstToken.map { "\($0)" } ?? "none"); total: \(start.duration(to: .now))")
        let calls = session.transcript.compactMap { entry -> String? in
            if case .toolCalls(let calls) = entry { return calls.map(\.toolName).joined(separator: ", ") }
            return nil
        }
        note("tool calls: \(calls.isEmpty ? "none" : calls.joined(separator: "; "))")
        for entry in session.transcript { note("transcript: \(entry)") }
        note("answer: \(answer)")
    }

    // MARK: - Log

    private static func sizeOnDisk(_ url: URL) -> String {
        let files = FileManager.default.enumerator(at: url, includingPropertiesForKeys: [.totalFileAllocatedSizeKey])
        var bytes = 0
        while let file = files?.nextObject() as? URL {
            bytes += (try? file.resourceValues(forKeys: [.totalFileAllocatedSizeKey]).totalFileAllocatedSize) ?? 0
        }
        return ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
    }

    /// Log one line and append it, timestamped, to the log file.
    private static func note(_ text: String) {
        let line = "\(Date()) \(text)"
        log.info("\(line, privacy: .public)")
        guard let data = (line + "\n").data(using: .utf8) else { return }
        if let file = FileHandle(forWritingAtPath: path) {
            file.seekToEndOfFile()
            file.write(data)
            file.closeFile()
        } else {
            FileManager.default.createFile(atPath: path, contents: data)
        }
    }
}
#endif
