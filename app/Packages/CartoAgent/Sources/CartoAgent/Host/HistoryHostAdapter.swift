// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization

/// Five history/privacy operations over the actual private store. Rust owns
/// argument validation, policy, immutable run scope and final publication proof.
/// A destination comes from a native picker or the headless run's owned root.
public final class HistoryHostAdapter: Sendable {
    public static let operationIDs: Set<String> = ["agent.history.list", "agent.history.export", "agent.history.remove",
        "agent.diagnostics.export", "agent.retention.set"]
    private static let exportIDs: Set<String> = ["agent.history.export", "agent.diagnostics.export"]
    private struct Preparation: Decodable {
        let document_id: String?
        let revision: UInt64?
        let request: JSONValue?
        let outcome: JSONValue
    }
    private struct Original: Decodable, Sendable {
        let operation_id: String
        let arguments: JSONValue?
        let expected_revision: UInt64?
        let idempotency_key: String?
        let approval_id: String?
        func matches(_ other: Self) -> Bool {
            operation_id == other.operation_id && (arguments ?? .object([:])) == (other.arguments ?? .object([:]))
                && expected_revision == other.expected_revision && idempotency_key == other.idempotency_key
        }
    }
    private struct Entry: Sendable {
        let owner: UUID
        let original: Original
        var outcome: String?
    }
    private let completed = Mutex<[String: Entry]>([:])
    private let documentID: String
    private let service: ConversationService
    private let ownedOutputRoot: URL?
    public init(documentID: String, service: ConversationService, ownedOutputRoot: URL? = nil) {
        self.documentID = documentID
        self.service = service
        self.ownedOutputRoot = ownedOutputRoot.map(HistoryStoreGate.canonicalURL)
    }

    private static func target(_ request: JSONValue) -> String? {
        let id = request["operation_id"]?.stringValue
        return id == "capability.registry.run" ? request["arguments"]?["id"]?.stringValue : id
    }
    static func accepts(_ request: JSONValue) -> Bool { target(request).map(operationIDs.contains) ?? false }
    func handlesDirectly(_ request: JSONValue) -> Bool {
        guard let target = Self.target(request), Self.operationIDs.contains(target) else { return false }
        return !Self.exportIDs.contains(target) || ownedOutputRoot != nil
    }

    /// The caller uses its serial GCD action slot, never MainActor. Actual I/O
    /// finishes before its result is cached; Stop cannot fabricate a rollback.
    func invoke(requestJSON: String, invoker: any NativeHostRunInvoker, owner: UUID) throws -> String {
        guard !invoker.isStopped else { return Outcome.cancelled(jobID: nil).jsonText }
        guard invoker.documentID == documentID else {
            return Outcome.denied(reasonCode: "host.document_closed_or_replaced", scope: "history").jsonText
        }
        let parsed = try JSONValue.parse(requestJSON)
        let allowed: Set<String> = ["operation_id", "arguments", "expected_revision", "idempotency_key", "approval_id"]
        let original = parsed.objectValue.map { Set($0.keys).isSubset(of: allowed) } == true
            ? try? JSONDecoder().decode(Original.self, from: Data(requestJSON.utf8)) : nil
        if let original, let key = original.idempotency_key, let entry = completed.withLock({ $0[key] }) {
            return replay(entry, original: original, owner: owner)
        }
        let preparation = try JSONDecoder().decode(Preparation.self,
            from: Data(try invoker.prepareNativeHostRequest(requestJSON: requestJSON).utf8))
        guard preparation.outcome["outcome"] == .string("needs_input"),
              preparation.outcome["field"] == .string("native_host_action"), preparation.document_id == documentID,
              let revision = preparation.revision, let request = preparation.request, let original,
              let operation = request["operation_id"]?.stringValue, Self.operationIDs.contains(operation),
              let key = request["idempotency_key"]?.stringValue else { return preparation.outcome.jsonText }
        let existing = completed.withLock { entries -> String? in
            if let entry = entries[key] { return replay(entry, original: original, owner: owner) }
            guard entries.count < NativeHostRouter.capacity else {
                return Outcome.denied(reasonCode: "host.request_capacity", scope: operation).jsonText
            }
            entries[key] = Entry(owner: owner, original: original, outcome: nil)
            return nil
        }
        if let existing { return existing }
        let result: String
        do {
            result = try perform(request: request, operation: operation, revision: revision, invoker: invoker)
        } catch {
            result = error is CancellationError ? Outcome.cancelled(jobID: nil).jsonText : Outcome.failed(message: error.localizedDescription).jsonText
        }
        completed.withLock { $0[key] = Entry(owner: owner, original: original, outcome: result) }
        return result
    }

    private func perform(request: JSONValue, operation: String, revision: UInt64,
                         invoker: any NativeHostRunInvoker) throws -> String {
            let proof = try invoker.prepareEffect(requestJSON: request.jsonText, effectKey: "history-host-result")
            let publication = HistoryPublication(proof: proof)
            let arguments = request["arguments"] ?? .object([:])
            let value: JSONValue
            do {
            switch operation {
            case "agent.history.list":
                let all = try readStore()?.conversations() ?? []
                let offset = Int(arguments["offset"]?.doubleValue ?? 0), limit = Int(arguments["limit"]?.doubleValue ?? 5)
                let end = min(all.count, offset + limit)
                value = .object(["document_id": .string(documentID),
                    "conversations": try historyJSON(Array(all.dropFirst(offset).prefix(limit))),
                    "offset": .integer(Int64(offset)), "limit": .integer(Int64(limit)), "total": .integer(Int64(all.count)),
                    "next_offset": end < all.count ? .integer(Int64(end)) : .null, "truncated": .bool(false)])
                guard publication.admit() else { return publication.refusal.jsonText }
            case "agent.history.remove":
                if let id = try conversationID(arguments, required: false) {
                    guard let store = try readStore() else { throw ConversationStoreError.notFound("history") }
                    try store.removeConversation(id, admitPublication: { publication.admit() })
                } else {
                    try service.remove(documentID: documentID, admitPublication: { publication.admit() })
                }
                value = .object(["document_id": .string(documentID), "removed": arguments["conversation_id"] ?? .string("all")])
            case "agent.retention.set":
                var policy = service.retention
                let days: Int
                switch arguments["days"] {
                case nil, .null?: days = 0
                case .integer(let value)? where value >= 0: days = Int(value)
                default: throw ConversationStoreError.notFound("nonnegative retention days in this runtime's integer range")
                }
                policy.days = days > 0 ? days : nil
                value = try historyJSON(service.setRetention(policy, admitPublication: { publication.admit() }))
            case "agent.history.export", "agent.diagnostics.export":
                guard let root = ownedOutputRoot, let path = arguments["path"]?.stringValue else {
                    throw ConversationStoreError.publicationRefused
                }
                let destination = URL(fileURLWithPath: path).standardizedFileURL
                // Foundation preserves the system /var spelling while the
                // owned root's canonical filesystem path uses /private/var.
                // Compare actual parent identities without relaxing the
                // unchanged requested-path or symbolic-link checks below.
                let parent = HistoryStoreGate.canonicalURL(destination.deletingLastPathComponent())
                guard destination.path == path, destination.resolvingSymlinksInPath() == destination,
                      parent.path == root.path || parent.path.hasPrefix(root.path + "/") else {
                    return Outcome.denied(reasonCode: "host.history_destination_outside_owned_output", scope: operation).jsonText
                }
                value = try export(operation: operation, arguments: arguments, to: destination,
                                   admitPublication: { publication.admit() })
            default: throw CocoaError(.featureUnsupported)
            }
            let summary: String
            switch operation {
            case "agent.retention.set":
                summary = value["pruning_diagnostic"]?.stringValue == nil
                    ? "Saved this Mac's global history retention policy and applied it while preserving protected work and facts"
                    : "Saved this Mac's global history retention policy, but pruning did not finish; inspect pruning_diagnostic before claiming a removal count"
            case "agent.history.list": summary = "Listed this document's local conversations"
            case "agent.history.remove": summary = "Removed the selected settled history from this document"
            default: summary = "Wrote the requested local history artifact"
            }
            return Outcome.success(revision: revision, result: value, summary: summary).jsonText
            } catch ConversationStoreError.publicationRefused {
                return publication.refusal.jsonText
            } catch ConversationStoreError.protectedHistory {
                return Outcome.denied(reasonCode: "history.protected", scope: operation,
                    diagnostic: ConversationStoreError.protectedHistory.localizedDescription).jsonText
            } catch ConversationStoreError.protectedStateUnknown {
                return Outcome.denied(reasonCode: "history.protected_state_unknown", scope: operation,
                    diagnostic: ConversationStoreError.protectedStateUnknown.localizedDescription).jsonText
            }
    }

    private func replay(_ entry: Entry, original: Original, owner: UUID) -> String {
        guard entry.owner == owner && entry.original.matches(original) else {
            return Outcome.denied(reasonCode: "host.operation_key_mismatch", scope: "history").jsonText
        }
        return entry.outcome ?? Outcome.needsInput(field: "history_operation_in_flight",
            question: "Wait for this exact history operation's actual outcome").jsonText
    }

    private func readStore() throws(ConversationStoreError) -> ConversationStore? {
        guard try service.knownStoreExists(documentID: documentID) else { return nil }
        return try service.open(documentID, create: false)
    }

    /// Only the native permission callback can supply a destination in the app.
    /// The exact original requested path remains bound to its picker decision.
    public func completeExport(request: NativeHostRequest, destination: URL,
                               admitPublication: @Sendable () -> Bool) throws -> NativeHostResult {
        guard request.documentID == documentID, Self.exportIDs.contains(request.operationID), destination.isFileURL,
              request.arguments["path"]?.stringValue == destination.path else {
            return .denied(reason: "host.history_destination_mismatch")
        }
        return .completed(result: try export(operation: request.operationID, arguments: request.arguments,
            to: destination, admitPublication: admitPublication), summary: "Wrote the selected local history artifact")
    }

    private func conversationID(_ arguments: JSONValue, required: Bool) throws -> UUID? {
        guard let value = arguments["conversation_id"], value != .null else {
            if required { throw ConversationStoreError.notFound("conversation_id") }
            return nil
        }
        guard let text = value.stringValue, let id = UUID(uuidString: text) else {
            throw ConversationStoreError.notFound("valid conversation_id")
        }
        return id
    }

    private func export(operation: String, arguments: JSONValue, to destination: URL,
                        admitPublication: @Sendable () -> Bool) throws -> JSONValue {
        let actual = HistoryStoreGate.canonicalURL(destination).path
        let privateRoot = HistoryStoreGate.canonicalURL(service.rootDirectory).path
        guard actual != privateRoot && !actual.hasPrefix(privateRoot + "/") else {
            throw ConversationStoreError.publicationRefused
        }
        let size: Int64
        if operation == "agent.history.export" {
            let id = try conversationID(arguments, required: true)
            size = try service.exportHistory(documentID: documentID, conversationID: id, to: destination, admitPublication: admitPublication)
        } else {
            size = try DiagnosticsExport.write(service: service, documentID: documentID,
                host: ["os": ProcessInfo.processInfo.operatingSystemVersionString, "app": service.appBuild],
                to: destination, admitPublication: admitPublication)
        }
        return .object(["document_id": .string(documentID), "path": .string(destination.path), "bytes": .integer(size)])
    }
}

private func historyJSON<T: Encodable>(_ value: T) throws -> JSONValue {
    try JSONValue.parse(String(decoding: ConversationCoding.encoder().encode(value), as: UTF8.self))
}

/// Keeps the actual scalar final admission, so a refused write can report Stop,
/// stale revision or replacement truthfully without claiming unknown I/O.
private final class HistoryPublication: Sendable {
    private let proof: any NativeHostEffectClaim
    private let result = Mutex<NativeEffectAdmission?>(nil)
    init(proof: any NativeHostEffectClaim) { self.proof = proof }
    func admit() -> Bool {
        let admission = proof.claim()
        result.withLock { $0 = admission }
        return admission == .issued
    }
    var refusal: Outcome {
        switch result.withLock({ $0 }) {
        case .stopped?: return .cancelled(jobID: nil)
        case .staleRevision(let expected, let actual)?: return .staleRevision(expected: expected, actual: actual)
        case .replaced?: return .denied(reasonCode: "host.document_closed_or_replaced", scope: "history")
        case .stateChanged?: return .denied(reasonCode: "host.native_effect_state_changed", scope: "history")
        case .alreadyIssued?: return .denied(reasonCode: "host.native_effect_already_issued", scope: "history")
        default: return .failed(message: "History publication was refused before any write was issued")
        }
    }
}
