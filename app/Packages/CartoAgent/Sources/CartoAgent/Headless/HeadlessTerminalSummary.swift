// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Private diagnostics from the last actual terminal runner event. This is not
/// model text, evidence of requested success, or part of the public IPC protocol.
enum HeadlessTerminalSummary {
    static let filename = "terminal-summary.json"
    static let messageLimit = 4 * 1024

    static func value(summary: AgentRunSummary?, runID: UUID?) -> JSONValue {
        var fields: [String: JSONValue] = [
            "schema_version": .integer(1), "summary_available": .bool(summary != nil),
            "scope": .string("last actual AgentRunSummary; diagnostic only"),
            "run_id": runID.map { .string($0.uuidString.lowercased()) } ?? .null,
        ]
        guard let summary else { return .object(fields) }
        let redacted = ConversationStore.redactedText(summary.message)
        let message = BoundedJSON.bounded(redacted, limit: messageLimit)
        fields["stage"] = .string(summary.stage.rawValue)
        fields["completion"] = summary.completion.map { .string($0.rawValue) } ?? .null
        fields["final_revision"] = .integer(Int64(clamping: summary.finalRevision))
        fields["tool_calls"] = .integer(Int64(summary.toolCalls))
        fields["has_in_flight_effect"] = .bool(summary.hasInFlightEffect)
        fields["message"] = .object([
            "text": .string(message.json), "utf8_bytes": .integer(Int64(message.bytes)),
            "sha256": .string(message.sha256), "truncated": .bool(message.truncated),
            "credentials_redacted": .bool(redacted != summary.message),
            "hash_scope": .string("complete credential-redacted terminal message"),
        ])
        return .object(fields)
    }
}
