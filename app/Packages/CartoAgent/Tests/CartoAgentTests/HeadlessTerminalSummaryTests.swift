// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

struct HeadlessTerminalSummaryTests {
    @Test func actualFailureIsBoundedAndCredentialRedactedWithoutInventingMissingSummary() throws {
        let id = UUID()
        let secret = "private-test-secret682"
        let text = "SDK failure: PRIVATE_FAILURE_682 https://example.invalid/?token=\(secret) " + String(repeating: "🗺", count: 2000)
        let summary = AgentRunSummary(goal: "Private goal", stage: .failed, toolCompletions: [],
            message: text, finalRevision: 38)
        let value = HeadlessTerminalSummary.value(summary: summary, runID: id)
        let message = try #require(value["message"])
        let retained = try #require(message["text"]?.stringValue)
        #expect(value["stage"] == .string("failed") && value["completion"] == .null)
        #expect(value["run_id"] == .string(id.uuidString.lowercased()) && value["final_revision"] == .integer(38))
        #expect(retained.contains("PRIVATE_FAILURE_682") && !retained.contains(secret))
        #expect(retained.utf8.count <= HeadlessTerminalSummary.messageLimit)
        #expect(message["truncated"] == .bool(true) && message["credentials_redacted"] == .bool(true))
        let redacted = ConversationStore.redactedText(text)
        #expect(message["sha256"] == .string(BoundedJSON.sha256(Data(redacted.utf8))))
        #expect(message["utf8_bytes"] == .integer(Int64(redacted.utf8.count)))
        let encoded = value.jsonText
        #expect(try JSONValue.parse(encoded) == value && !encoded.contains(secret) && !encoded.contains("Private goal"))
        let absent = HeadlessTerminalSummary.value(summary: nil, runID: nil)
        #expect(absent["summary_available"] == .bool(false) && absent["run_id"] == .null)
        #expect(absent["message"] == nil && absent["stage"] == nil)
    }
}
