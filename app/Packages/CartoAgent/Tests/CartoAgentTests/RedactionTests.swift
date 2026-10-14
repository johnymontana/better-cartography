// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct RedactionTests {
    @Test func everyPatternCompiles() {
        #expect(DiagnosticsRedactor.patternsCompile)
    }

    @Test func homePathsBecomeTilde() {
        let home = NSHomeDirectory()
        #expect(DiagnosticsRedactor.redact(path: home + "/Maps/data.geojson") == "~/Maps/data.geojson")
        #expect(DiagnosticsRedactor.redact(path: home) == "~")
        #expect(DiagnosticsRedactor.redact(path: "/Users/x/Documents/rivers.gpkg") == "~/Documents/rivers.gpkg")
        #expect(DiagnosticsRedactor.redact(text: "reading /Users/x/Documents/rivers.gpkg failed")
            == "reading ~/Documents/rivers.gpkg failed")
    }

    @Test func otherPathsAndMapPackagesAreHashed() {
        let package = DiagnosticsRedactor.redact(path: "/Users/x/Clients/Acme Survey.bcarto")
        #expect(package.hasPrefix("<path:") && package.hasSuffix(">") && package.count == "<path:12345678>".count)
        #expect(!package.contains("Acme"))
        #expect(DiagnosticsRedactor.redact(path: "/Users/x/Clients/Acme Survey.bcarto/") == package)
        let volume = DiagnosticsRedactor.redact(path: "/Volumes/Secret/map.png")
        #expect(volume.hasPrefix("<path:"))
        #expect(DiagnosticsRedactor.redact(path: "/Volumes/Secret/map.png") == volume)
        let text = DiagnosticsRedactor.redact(text: "wrote /Volumes/Secret/map.png and /private/tmp/x.svg")
        #expect(!text.contains("Secret") && !text.contains("/private"))
        #expect(!DiagnosticsRedactor.redact(text: "saved /Users/x/Work/Acme.bcarto").contains("Acme"))
        // A URL path is not a file path.
        #expect(DiagnosticsRedactor.redact(text: "https://example.org/Users/list") == "https://example.org/Users/list")
    }

    @Test func credentialsAreReplaced() {
        let cases: [(String, String)] = [
            ("token hf_abcdefghijklmnopqrstuvwxyz123456 used", "hf_abcdefghijklmnopqrstuvwxyz123456"),
            ("Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig", "eyJhbGciOiJIUzI1NiJ9"),
            ("key AKIAIOSFODNN7EXAMPLE in config", "AKIAIOSFODNN7EXAMPLE"),
            ("https://alice:s3cretpw@tiles.example.com/{z}/{x}/{y}.png", "s3cretpw"),
            ("https://tiles.example.com/{z}.png?api_key=abc123secret&style=dark", "abc123secret"),
            (#"{"password": "hunter22", "user": "a"}"#, "hunter22"),
            ("ghp_abcdefghijklmnopqrstuvwxyz0123", "ghp_abcdefghijklmnopqrstuvwxyz0123"),
        ]
        for (input, secret) in cases {
            let output = DiagnosticsRedactor.redact(text: input)
            #expect(!output.contains(secret), "\(output)")
            #expect(output.contains("<redacted"), "\(output)")
            #expect(!DiagnosticsRedactor.redactCredentials(input).contains(secret))
        }
        // Text around a credential is kept.
        #expect(DiagnosticsRedactor.redactCredentials("https://tiles.example.com/a.png?api_key=x1y2z3&style=dark")
            == "https://tiles.example.com/a.png?api_key=<redacted>&style=dark")
        #expect(DiagnosticsRedactor.redactCredentials("plain words stay") == "plain words stay")
    }

    @Test func theStoreRedactsCredentialsBeforeWriting() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let seeded = try ConversationFixtures.seed(store, prompt: "use Bearer abcdefghijklmnop1234 please")
        let payload = BoundedJSON.bounded(#"{"url":"https://u:pw12345@h.example/x"}"#, limit: BoundedJSON.argumentLimit)
        try store.record(ConversationEvent(conversationID: seeded.conversation, runID: seeded.run, kind: .toolCall,
                                           payload: payload))
        let raw = try store.withConnection { (db) throws(ConversationStoreError) in
            try db.query("SELECT text, payload_json FROM events").map { "\($0.string("text") ?? "") \($0.string("payload_json") ?? "")" }
        }.joined(separator: "\n")
        #expect(!raw.contains("abcdefghijklmnop1234"))
        #expect(!raw.contains("pw12345"))
        // The original's size and hash are kept for audit.
        let stored = try #require(store.events(conversationID: seeded.conversation).last?.payload)
        #expect(stored.sha256 == payload.sha256)
        #expect(stored.bytes == payload.bytes)
        // Slashes escaped the way JSONEncoder writes them are recognised too.
        try store.record(ConversationEvent(conversationID: seeded.conversation, runID: seeded.run, kind: .toolCall,
                                           payload: .bounded(#"{"url":"https:\/\/u:escaped99@h.example\/x"}"#,
                                                             limit: BoundedJSON.argumentLimit)))
        #expect(store.events(conversationID: seeded.conversation).last?.payload?.json.contains("escaped99") == false)
    }

    /// Release builds log nothing of a conversation: no agent source compiled into a
    /// release build calls a logging API (the probe and Install/ are DEBUG-only, and
    /// the probe's log is metadata-only). A Console check of a Release build is still
    /// a native step (docs/m3/324-conversation-history-store.md).
    @Test func agentSourcesInReleaseBuildsDoNotLog() throws {
        let sources = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Sources/CartoAgent")
        let enumerator = try #require(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        let logging = try NSRegularExpression(pattern: #"\b(print|debugPrint|NSLog|os_log|Logger|FileHandle\.standardError)\b"#)
        var checked = 0
        for case let url as URL in enumerator where url.pathExtension == "swift" {
            let text = try String(contentsOf: url, encoding: .utf8)
            if text.contains("\n#if DEBUG") || text.hasPrefix("#if DEBUG") { continue }
            checked += 1
            let code = text.split(separator: "\n").filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }
                .joined(separator: "\n")
            let hits = logging.numberOfMatches(in: code, range: NSRange(code.startIndex..., in: code))
            #expect(hits == 0, "\(url.lastPathComponent) calls a logging API")
        }
        #expect(checked > 10)
    }

    @Test func diagnosticsHoldMetadataOnly() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(service, id, packagePath: NSHomeDirectory() + "/Maps/Acme.bcarto")
        let seeded = try ConversationFixtures.seed(store, prompt: "PROMPT-MARKER make the coast teal")
        try store.record(ConversationEvent(conversationID: seeded.conversation, runID: seeded.run, kind: .agentRationale,
                                           text: "RATIONALE-MARKER because the user asked"))
        try store.record(ConversationEvent(conversationID: seeded.conversation, runID: seeded.run, kind: .toolResult,
                                           operationKey: OperationKey(runID: seeded.run, index: 1),
                                           capabilityID: "layer.opacity.set",
                                           payload: .bounded(#"{"outcome":"success","revision":4,"result":{"name":"PAYLOAD-MARKER"},"summary":"done"}"#,
                                                             limit: BoundedJSON.resultLimit)))
        try store.record(ConversationEvent(conversationID: seeded.conversation, runID: seeded.run, kind: .agentResponse,
                                           text: "RESPONSE-MARKER done"))
        _ = try store.openQuestion(conversationID: seeded.conversation, text: "QUESTION-MARKER?", sourceEventID: seeded.prompt)
        try store.endRun(seeded.run, state: .completed, finalRevision: 4,
                         transcript: Transcript(entries: try Fixtures.conversation().prefix(6)))
        let url = directory.url.appending(path: "diagnostics.jsonl")
        try DiagnosticsExport.write(service: service, documentID: id,
                                    host: ["os": "macOS 27.0", "app": "0.2.0 (2)", "build_dir": NSHomeDirectory() + "/src/app"],
                                    to: url)
        #expect(ConversationFixtures.posixMode(url) == 0o600)
        let text = try String(contentsOf: url, encoding: .utf8)
        for marker in ["PROMPT-MARKER", "RATIONALE-MARKER", "PAYLOAD-MARKER", "RESPONSE-MARKER", "QUESTION-MARKER",
                       "Acme", "layer_id", "hidden thoughts", "There are three layers", NSHomeDirectory()] {
            #expect(!text.contains(marker), "diagnostics contain \(marker)")
        }
        let lines = text.split(separator: "\n").compactMap {
            try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any]
        }
        #expect(lines.count == text.split(separator: "\n").count)
        #expect(lines.allSatisfy { $0["text"] == nil && $0["payload"] == nil })
        let allowed: Set<String> = ["at", "kind", "run_id", "capability_id", "outcome_kind", "duration_ms", "bytes",
                                    "model", "host"]
        #expect(lines.allSatisfy { Set($0.keys).isSubset(of: allowed) })
        #expect(lines.contains { $0["kind"] as? String == "tool.result" && $0["outcome_kind"] as? String == "success" })
        #expect(lines.contains { $0["kind"] as? String == "run.ended" && $0["outcome_kind"] as? String == "completed"
                && $0["duration_ms"] != nil })
        #expect(lines.contains { $0["kind"] as? String == "run.started" && $0["model"] != nil })
        #expect((lines.first?["host"] as? [String: String])?["build_dir"] == "~/src/app")
    }
}
