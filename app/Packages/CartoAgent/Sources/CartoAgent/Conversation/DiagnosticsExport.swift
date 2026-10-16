// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A reviewable, redacted diagnostics file the user exports on purpose (#324): no
/// telemetry, no upload, nothing written unless the user clicks Export Diagnostics….
///
/// JSONL, one object per event: `at`, `kind`, `run_id`, `capability_id`,
/// `outcome_kind`, `duration_ms`, `bytes`, `model` (ModelIdentity) and `host` (the
/// app/OS facts the caller passes). Metadata only: never `text`, never `payload`,
/// never a prompt, response, rationale, question, constraint or tool payload, and no
/// raw path (host values pass through `DiagnosticsRedactor.redact(text:)`).
public enum DiagnosticsExport {
    struct Line: Encodable {
        var at: Date
        var kind: String
        var runID: String?
        var capabilityID: String?
        var outcomeKind: String?
        var durationMs: Double?
        var bytes: Int?
        var model: ModelIdentity?
        var host: [String: String]
    }

    /// Writes the diagnostics of one document (or of every document when
    /// `documentID` is nil) to `url`, mode 0600. Stores that cannot be opened are
    /// skipped, with one `store.unavailable` line each.
    @discardableResult
    public static func write(service: ConversationService, documentID: String?, host: [String: String],
                             to url: URL, admitPublication: @Sendable () -> Bool = { true }) throws -> Int64 {
        try service.validateExportDestination(url)
        let data = lines(service: service, documentID: documentID, host: host)
        return try PrivateHistoryArtifact.write(data, to: url, admitPublication: admitPublication)
    }

    /// The file's bytes.
    static func lines(service: ConversationService, documentID: String?, host: [String: String]) -> Data {
        let host = host.mapValues(DiagnosticsRedactor.redact(text:))
        let encoder = ConversationCoding.encoder()
        var output = Data()
        func append(_ line: Line) {
            guard let encoded = try? encoder.encode(line) else { return }
            output.append(encoded)
            output.append(0x0A)
        }
        let ids: [String]
        do { ids = try documentID.map { [$0] } ?? service.knownDocuments() }
        catch {
            append(Line(at: service.clock(), kind: "store.unavailable", outcomeKind: unavailableKind(error), host: host))
            return output
        }
        for id in ids {
            let store: ConversationStore
            do { store = try service.open(id, create: false) } catch {
                append(Line(at: service.clock(), kind: "store.unavailable", outcomeKind: unavailableKind(error),
                            host: host))
                continue
            }
            var runStarts: [UUID: Date] = [:]
            for event in store.allEvents() {
                if event.kind == .runStarted, let run = event.runID { runStarts[run] = event.at }
                var duration: Double?
                if [.runEnded, .runInterrupted].contains(event.kind), let run = event.runID, let start = runStarts[run] {
                    duration = (event.at.timeIntervalSince(start) * 1000).rounded()
                }
                append(Line(at: event.at, kind: event.kind.rawValue, runID: event.runID?.key,
                            capabilityID: event.capabilityID, outcomeKind: outcomeKind(of: event),
                            durationMs: duration, bytes: event.payload?.bytes, model: event.model, host: host))
            }
        }
        return output
    }

    /// The kind of an outcome, never its content: #43's `"outcome"` tag for a tool
    /// result, the status for an effect, the state for a run's end.
    static func outcomeKind(of event: ConversationEvent) -> String? {
        guard let payload = event.payload, !payload.truncated,
              let object = (try? JSONSerialization.jsonObject(with: Data(payload.json.utf8))) as? [String: Any]
        else { return nil }
        let key = switch event.kind {
        case .toolResult: "outcome"
        case .effectPrepared, .effectCommitted, .effectFailed, .effectUnknown: "status"
        case .runEnded: "state"
        default: ""
        }
        guard let value = object[key] as? String, value.count <= 40,
              value.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "_" || $0 == "-" }) else { return nil }
        return value
    }

    static func unavailableKind(_ error: Error) -> String {
        switch error as? ConversationStoreError {
        case .incompatibleSchema: "incompatible_schema"
        case .corrupt: "corrupt"
        case .notFound: "not_found"
        case .protectedStateUnknown: "protected_state_unknown"
        default: "io"
        }
    }
}
