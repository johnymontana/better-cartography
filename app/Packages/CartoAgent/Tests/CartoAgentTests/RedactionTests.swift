// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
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

    @Test func firmsPathsAndAssignmentsPreserveSurroundingTextAndJSON() throws {
        let cases = [
            ("https://firms.modaps.eosdis.nasa.gov/api/area/csv/test-only/VIIRS/world/1",
             "https://firms.modaps.eosdis.nasa.gov/api/area/csv/<redacted>/VIIRS/world/1"),
            (#"{"note":"API\/country\/GeoJSON\/test-only\/NOAA","MAP_KEY":"test-only"}"#,
             #"{"note":"API\/country\/GeoJSON\/<redacted>\/NOAA","MAP_KEY":"<redacted>"}"#),
            (#"{"args":"{\"MAP_KEY\":\"test-only\"}","MAP-KEY":1234}"#,
             #"{"args":"{\"MAP_KEY\":\"<redacted>\"}","MAP-KEY":null}"#),
            (#"{"url":"api\u002farea\u002fkml\u002ftest-only\u002fdata"}"#,
             #"{"url":"api\u002farea\u002fkml\u002f<redacted>\u002fdata"}"#),
            ("Été 🌎 20% a%70i%252Farea%2Fshp%2F%74est-only%2FVIIRS?name=A%20B",
             "Été 🌎 20% a%70i%252Farea%2Fshp%2F<redacted>%2FVIIRS?name=A%20B"),
            ("map%255Fkey%253Dtest-only&name=A%20B", "map%255Fkey%253D<redacted>&name=A%20B"),
            ("MAP_KEY%C2%A0=%E2%80%89test-only", "MAP_KEY%C2%A0=%E2%80%89<redacted>"),
            ("MAP_KEY%25C2%25A0=test-only", "MAP_KEY%25C2%25A0=<redacted>"),
            (#"{"text":"MAP_KEY\u00a0=\u2009test-only"}"#, #"{"text":"MAP_KEY\u00a0=\u2009<redacted>"}"#),
            ("MAP_KEY = test-only\nNext line", "MAP_KEY = <redacted>\nNext line"),
            ("MAP_KEY=\nNext line", "MAP_KEY=\nNext line"),
            ("MAP_KEY=\n\t0123456789abcdef0123456789abcdef", "MAP_KEY=\n\t<redacted>"),
            ("MAP_KEY: \t'  test-only '", "MAP_KEY: \t'  <redacted> '"),
            ("{\"MAP_KEY\":\n  \"synthetic-key-123\"}", "{\"MAP_KEY\":\n  \"<redacted>\"}"),
            (#"{"MAP_KEY":" synthetic-key-123 "}"#, #"{"MAP_KEY":" <redacted> "}"#),
            (#"{"text":"line\nMAP_KEY=\n\t0123456789abcdef0123456789abcdef\nok"}"#,
             #"{"text":"line\nMAP_KEY=\n\t<redacted>\nok"}"#),
            (#"{"args":"{\"MAP_KEY\":\n \" synthetic-key-123 \"}"}"#,
             #"{"args":"{\"MAP_KEY\":\n \" <redacted> \"}"}"#),
            (#"{"label":"A\\/B","url":"api/area/csv/test-only/VIIRS"}"#,
             #"{"label":"A\\/B","url":"api/area/csv/<redacted>/VIIRS"}"#),
        ]
        for (input, expected) in cases {
            #expect(DiagnosticsRedactor.containsFirmsCredential(input))
            let output = DiagnosticsRedactor.redactCredentials(input)
            #expect(output == expected)
            #expect(ConversationStore.redactedText(input) == expected)
            #expect(DiagnosticsRedactor.containsFirmsCredential(output))
            #expect(DiagnosticsRedactor.redactCredentials(output) == output)
            if output.hasPrefix("{") { _ = try JSONSerialization.jsonObject(with: Data(output.utf8)) }
        }
        let detail = String(repeating: #"{"map_revision":1,"detail":"map\nlayer \"A\""}"#, count: 10_000)
        let spaced = "MAP_KEY" + String(repeating: " ", count: 900_000)
        #expect(!DiagnosticsRedactor.containsFirmsCredential(spaced))
        #expect(DiagnosticsRedactor.redactFirms(spaced + "=test-only") == spaced + "=<redacted>")
        #expect(!DiagnosticsRedactor.containsFirmsCredential(detail))
        #expect(DiagnosticsRedactor.redactFirms(detail) == detail)
        for text in ["Enter the MAP_KEY only in Connections.", "Use FIRMS for 3 days",
                     "https://firms.modaps.eosdis.nasa.gov/api/area/", "Map key: trails, roads and rivers"] {
            #expect(!DiagnosticsRedactor.containsFirmsCredential(text))
            #expect(DiagnosticsRedactor.redactCredentials(text) == text)
        }
    }

    @Test func firmsCredentialsAreMaskedOnWriteAndWhenReadingExportingOrCopyingOldStores() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let document = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(service, document)
        let secret = "synthetic-key-123"
        let goal = "Check api/area/csv/\(secret)/VIIRS"
        let title = "MAP_KEY=\(secret)"
        let id = try store.createConversation(title: title)
        let run = try store.beginRun(conversationID: id, model: ConversationFixtures.model, goal: goal, baseRevision: 1)
        let payload = BoundedJSON.bounded(#"{"url":"api\/area\/csv\/\#(secret)\/VIIRS"}"#, limit: BoundedJSON.resultLimit)
        let event = try store.record(ConversationEvent(conversationID: id, runID: run, kind: .toolResult,
                                                        text: goal, payload: payload))
        _ = try store.setConstraint(conversationID: id, text: goal, sourceEventID: event)
        _ = try store.openQuestion(conversationID: id, text: title, sourceEventID: event)
        let transcript = Transcript(entries: [
            .prompt(Transcript.Prompt(id: "p1", segments: [Fixtures.text("s1", goal)]))
        ])
        try store.endRun(run, state: .interrupted, finalRevision: 1, transcript: transcript)

        func rawHistory(_ source: ConversationStore) throws -> String {
            try source.withConnection { (db) throws(ConversationStoreError) -> String in
                let rows = try db.query("""
                    SELECT title AS value FROM conversations UNION ALL SELECT goal FROM conversations
                    UNION ALL SELECT goal FROM runs UNION ALL SELECT transcript_json FROM runs
                    UNION ALL SELECT text FROM events UNION ALL SELECT payload_json FROM events
                    UNION ALL SELECT text FROM questions UNION ALL SELECT text FROM constraints
                    """)
                return rows.compactMap { $0.string("value") }.joined(separator: "\n")
            }
        }
        let raw = try rawHistory(store)
        #expect(!raw.contains(secret) && raw.contains("<redacted>"))
        let recorded = try #require(store.allEvents().first { $0.id == event }?.payload)
        #expect(recorded.sha256 == payload.sha256 && recorded.bytes == payload.bytes)
        _ = try JSONSerialization.jsonObject(with: Data(recorded.json.utf8))

        // An older app wrote the original values directly. Reads and export
        // must protect them without editing the source database.
        let original = String(decoding: try JSONEncoder().encode(transcript), as: UTF8.self)
        let blob = try #require(ConversationCoding.string(payload))
        try store.withConnection { (db) throws(ConversationStoreError) in
            try db.run("UPDATE conversations SET title = ?, goal = ?", [.text(title), .text(goal)])
            try db.run("UPDATE runs SET goal = ?, transcript_json = ?", [.text(goal), .text(original)])
            try db.run("UPDATE events SET text = ?, payload_json = ? WHERE seq = ?",
                       [.text(goal), .text(blob), .integer(event)])
            try db.run("UPDATE questions SET text = ?", [.text(title)])
            try db.run("UPDATE constraints SET text = ?", [.text(goal)])
        }
        let masked = "Check api/area/csv/<redacted>/VIIRS"
        #expect(store.conversations().first?.title == "MAP_KEY=<redacted>")
        #expect(store.goal(conversationID: id) == masked)
        #expect(store.run(run)?.goal == masked)
        let stored = try #require(store.run(run)?.transcript)
        guard case .prompt(let prompt) = stored.first, case .text(let segment) = prompt.segments.first else {
            Issue.record("Missing saved prompt")
            return
        }
        #expect(segment.content == masked)
        let saved = try #require(store.allEvents().first { $0.id == event })
        #expect(saved.text == masked && saved.payload?.json.contains(secret) == false)
        #expect(store.openQuestions(conversationID: id).first?.text == "MAP_KEY=<redacted>")
        #expect(store.activeConstraints(conversationID: id).first?.text == masked)
        let url = directory.url.appending(path: "review.json")
        try service.exportHistory(documentID: document, conversationID: id, to: url)
        let data = try Data(contentsOf: url)
        _ = try JSONSerialization.jsonObject(with: data)
        #expect(!String(decoding: data, as: UTF8.self).contains(secret))
        let child = ConversationFixtures.documentID()
        #expect(try service.importHistory(from: document, into: child) == 1)
        let (copy, _) = try ConversationFixtures.open(service, child, parent: document)
        #expect(!(try rawHistory(copy)).contains(secret))
        #expect(try rawHistory(store).contains(secret))
    }

    /// A long run of scheme characters used to cost a scan per position (minutes for
    /// 100 KB); redaction runs on every recorded payload, so it must stay linear.
    @Test func redactingALongRunOfLettersIsFast() {
        let text = String(repeating: "x", count: 200_000) + " https://u:pw5555@h.example/"
        let start = ContinuousClock.now
        let output = DiagnosticsRedactor.redactCredentials(text)
        #expect(ContinuousClock.now - start < .seconds(5))
        #expect(!output.contains("pw5555"))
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

    /// Release builds log nothing of a conversation: no agent source and none of the
    /// app's conversation-history sources calls a logging API outside `#if DEBUG`
    /// (the probe and Install/ are DEBUG-only, and the probe's log is metadata-only).
    /// `#if DEBUG` regions are stripped, not whole files skipped, so a file with a
    /// DEBUG block is still checked in its release part. A Console check of a Release
    /// build is still a native step (docs/m3/324-conversation-history-store.md).
    @Test func agentSourcesInReleaseBuildsDoNotLog() throws {
        let package = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let enumerator = try #require(FileManager.default.enumerator(at: package.appending(path: "Sources/CartoAgent"),
                                                                     includingPropertiesForKeys: nil))
        var files = enumerator.compactMap { $0 as? URL }.filter { $0.pathExtension == "swift" }
        let document = package.deletingLastPathComponent().deletingLastPathComponent().appending(path: "Sources/Document")
        let appFiles = try FileManager.default.contentsOfDirectory(at: document, includingPropertiesForKeys: nil)
            .filter { $0.lastPathComponent.hasPrefix("Conversation") && $0.pathExtension == "swift" }
        #expect(appFiles.count >= 2, "the app's Conversation* sources were not found at \(document.path)")
        files += appFiles
        let logging = try Self.releaseLoggingPattern()
        var checked = 0
        for url in files {
            let code = Self.releaseCode(try String(contentsOf: url, encoding: .utf8))
            guard !code.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { continue }
            checked += 1
            let hits = logging.numberOfMatches(in: code, range: NSRange(code.startIndex..., in: code))
            #expect(hits == 0, "\(url.lastPathComponent) calls a logging API outside #if DEBUG")
        }
        #expect(checked > 10)
    }

    /// The playbooks and their request matchers contain ordinary print
    /// vocabulary. Distinguish the Swift function from that word. Keep
    /// scanning interpolations and references, including qualified calls.
    static func releaseLoggingPattern() throws -> NSRegularExpression {
        try NSRegularExpression(pattern:
            #"\b(debugPrint|NSLog|os_log|Logger|FileHandle\.standardError)\b"# +
            #"|\bprint\b(?=\s*(?:\(|/))|(?:\bSwift\s*\.|[=(,{]|(?<!\?):|\breturn)\s*print\b"#)
    }

    @Test func loggingGuardSeparatesPrintVocabularyFromCode() throws {
        let guardPattern = try Self.releaseLoggingPattern()
        func matches(_ input: String) -> Bool {
            guardPattern.firstMatch(in: input, range: NSRange(input.startIndex..., in: input)) != nil
        }
        for line in [#"let medium = "print""#, #"let question = "Can I send this to print?""#,
                     #"let role = "print-scale""#, #"let goal = "Review print size""#,
                     #"let pattern = "(?:print|pdf)""#] {
            #expect(!matches(line), "\(line)")
        }
        for line in ["print(secret)", "Swift.print (message)", "print /* details */ (secret)",
                     "let output = print", "let output = Swift.print", #"let text = "\(print(secret))""#,
                     "debugPrint(message)", "NSLog(message)", "os_log(secret)", "Logger()", "FileHandle.standardError"] {
            #expect(matches(line), "\(line)")
        }
    }

    /// `source` as a release build compiles it: `#if DEBUG` regions (up to their
    /// `#else`/`#elseif` or `#endif`, nesting respected) and comment lines removed.
    static func releaseCode(_ source: String) -> String {
        // One frame per open #if: whether its active branch is DEBUG-only.
        var frames: [Bool] = []
        var kept: [Substring] = []
        for line in source.split(separator: "\n", omittingEmptySubsequences: false) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("#if") {
                frames.append(trimmed.hasPrefix("#if DEBUG"))
            } else if trimmed.hasPrefix("#else") || trimmed.hasPrefix("#elseif") {
                // The branch after a DEBUG test is the release branch; after any other
                // test, either branch may be compiled in release.
                if !frames.isEmpty { frames[frames.count - 1] = false }
            } else if trimmed.hasPrefix("#endif") {
                _ = frames.popLast()
            } else if !frames.contains(true), !trimmed.hasPrefix("//") {
                kept.append(line)
            }
        }
        return kept.joined(separator: "\n")
    }

    @Test func releaseCodeStripsDebugRegionsOnly() {
        let source = """
            let a = 1
            #if DEBUG
            print("debug")
            #if os(macOS)
            NSLog("nested")
            #endif
            #else
            let release = 2
            #endif
            // print("comment")
            Logger()
            """
        let code = Self.releaseCode(source)
        #expect(!code.contains("debug") && !code.contains("nested") && !code.contains("comment"))
        #expect(code.contains("let a = 1") && code.contains("let release = 2") && code.contains("Logger()"))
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
