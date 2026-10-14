// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct ProbeLogTests {
    static let secret = "SECRET-CONVERSATION-TEXT"

    @Test func aLineCarriesMetadataButNoConversationText() throws {
        let directory = try TemporaryDirectory()
        let log = try ProbeLog(directory: directory.url)
        let call = Transcript.ToolCall(id: "c1", toolName: "listLayers", arguments: try GeneratedContent(json: "{}"))
        let transcript = Transcript(entries: [
            .prompt(Transcript.Prompt(segments: [Fixtures.text("p", "prompt \(Self.secret)")])),
            .reasoning(Transcript.Reasoning(segments: [Fixtures.text("r", "reasoning \(Self.secret)")])),
            .toolCalls(Transcript.ToolCalls([call])),
            .toolOutput(Transcript.ToolOutput(id: "c1", toolName: "listLayers", segments: [Fixtures.text("o", "output \(Self.secret)")])),
            .response(Transcript.Response(segments: [Fixtures.text("a", "answer \(Self.secret)")])),
        ])
        let result = GenerationResult(transcript: transcript, text: "answer \(Self.secret)", toolCallNames: ["listLayers"],
                                      firstVisibleOutput: .milliseconds(12), total: .milliseconds(40),
                                      usage: GenerationUsage(inputTokens: 10, outputTokens: 5))
        log.record(ProbeEntry(provider: Fixtures.textIdentity, event: "generation.completed", durationMs: 40, ok: true,
                              detail: ProbeEntry.detail(of: result)))

        let contents = try String(contentsOf: log.fileURL, encoding: .utf8)
        #expect(!contents.contains(Self.secret))
        let lines = contents.split(separator: "\n")
        #expect(lines.count == 1)
        let object = try #require(try JSONSerialization.jsonObject(with: Data(lines[0].utf8)) as? [String: Any])
        #expect(object["event"] as? String == "generation.completed")
        let detail = try #require(object["detail"] as? [String: String])
        #expect(detail["toolCalls"] == "listLayers")
        #expect(detail["entries"] == "prompt,reasoning,toolCalls,toolOutput,response")
        #expect(detail["inputTokens"] == "10")
        let provider = try #require(object["provider"] as? [String: Any])
        #expect(provider["runtime"] as? String == "fake")
    }

    @Test func theLogIsPrivate() throws {
        let directory = try TemporaryDirectory()
        let log = try ProbeLog(directory: directory.url.appending(path: "Diagnostics"))
        log.record(ProbeEntry(provider: Fixtures.textIdentity, event: "probe.start"))
        let attributes = try FileManager.default.attributesOfItem(atPath: log.fileURL.path)
        #expect((attributes[.posixPermissions] as? NSNumber)?.intValue == 0o600)
        let folder = try FileManager.default.attributesOfItem(atPath: log.fileURL.deletingLastPathComponent().path)
        #expect((folder[.posixPermissions] as? NSNumber)?.intValue == 0o700)
        #expect(log.fileURL.lastPathComponent.hasPrefix("agent-probe-"))
        #expect(log.fileURL.pathExtension == "jsonl")
    }

    @Test func theDefaultDirectoryIsApplicationSupportDiagnostics() {
        #expect(ProbeLog.defaultDirectory.path.hasSuffix("Application Support/Better Cartography/Diagnostics"))
        #expect(LocalModelStore.defaultRoot.path.hasSuffix("Application Support/Better Cartography/Models"))
    }
}
