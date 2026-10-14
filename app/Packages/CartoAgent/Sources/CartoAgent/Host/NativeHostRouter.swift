// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization

/// The actual user/native decision. No JSON decoder can fabricate a permission;
/// the app's picker or confirmation callback supplies one to the bound router.
public enum NativeHostDecision: Sendable, Equatable {
    case perform
    case files([URL])
    case destination(URL)
    case discardUnsavedWork
    case saveThenClose(URL)
    case revertFrom(URL)
    case cancel
}

public struct NativeHostRequest: Sendable, Equatable {
    public let id: UUID
    public let documentID: String
    public let revision: UInt64
    public let operationID: String
    public let arguments: JSONValue
    public let operationKey: String
    public let requestJSON: String
}

/// An opaque, one-use native decision, bound to the exact pending request.
/// It is intentionally neither Codable nor a model/tool argument.
public struct NativeHostPermission: Sendable {
    fileprivate let router: UUID
    fileprivate let request: UUID
    fileprivate let nonce: UUID
    public let decision: NativeHostDecision
}

/// Native-only ownership of an admitted async action. Call beginEffect on the
/// main actor immediately before issuing each AppKit effect. Stop wins while the
/// callback is still queued; after issue the actual callback remains authoritative.
public struct NativeHostEffectHandle: Sendable {
    fileprivate let begin: @Sendable () -> Bool
    public func beginEffect() -> Bool { begin() }
}

public enum NativeHostResult: Sendable {
    case completed(result: JSONValue, summary: String)
    /// A freshly observed shared-engine outcome, preserving its actual tag.
    case engineOutcome(String)
    case cancelled
    case denied(reason: String)
    case failed(message: String)
}

/// App-specific invocation boundary. The engine keeps host-only classification;
/// only the bound native adapter may stage the UI step and report its real result.
/// Domain operations continue through the ordinary Rust agent invocation path.
public protocol NativeHostEngine: Sendable {
    func capabilitiesJson() -> String
    func describeCapability(id: String) throws -> String
    func documentId() -> String
    func revision() -> UInt64
    func invokeAgentForDocument(documentId: String, operationId: String, argumentsJson: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String
    func invokeAgentRequestForDocument(documentId: String, requestJson: String) throws -> String
    func prepareNativeHostRequestForDocument(documentId: String, requestJson: String) throws -> String
    func grantApproval(approvalId: String) throws -> String
    func revokeApproval(approvalId: String) -> Bool
    func cancelJob(jobId: String) throws -> Bool
}
extension Engine: NativeHostEngine {}

public final class NativeHostRouter: CapabilityInvoker, @unchecked Sendable {
    private struct RequestWire: Codable, Equatable {
        let operation_id: String
        let arguments: JSONValue?
        let expected_revision: UInt64?
        let idempotency_key: String?
        let approval_id: String?
        func matches(_ other: Self) -> Bool {
            operation_id == other.operation_id && (arguments ?? .object([:])) == (other.arguments ?? .object([:])) && expected_revision == other.expected_revision && idempotency_key == other.idempotency_key
        }
    }
    private struct PreparationWire: Decodable {
        let document_id: String?
        let revision: UInt64?
        let request: RequestWire?
        let outcome: JSONValue
    }
    private struct SuccessWire: Encodable {
        let outcome = "success"
        let revision: UInt64
        let result: JSONValue
        let summary: String
    }
    private struct StaleWire: Encodable {
        let outcome = "stale_revision"
        let expected: UInt64
        let actual: UInt64
    }
    private struct Entry {
        let request: NativeHostRequest
        let original: RequestWire
        let pendingJSON: String
        var permission: UUID?
        var running = false
        var issued = false
        var revoked = false
        var resultJSON: String?
    }
    private struct State {
        var closed = false
        var admissionGeneration = UUID()
        var entries: [String: Entry] = [:]
    }
    private let engine: any NativeHostEngine
    private let target: String
    private let identity = UUID()
    private let state = Mutex(State())
    private let hostOperations: Set<String>
    public static let capacity = 256

    public init(engine: any NativeHostEngine) throws {
        self.engine = engine
        target = engine.documentId()
        let manifest = try CapabilityManifest(json: engine.capabilitiesJson())
        hostOperations = Set(manifest.rows.filter { $0.availability.state == "host-only" }.map(\.id)).union(["document.package.open", "document.package.save", "document.project.open_blank", "capability.registry.run"])
    }

    public var boundDocumentID: String { target }
    public func capabilitiesJSON() -> String { engine.capabilitiesJson() }
    public func describeCapability(id: String) throws -> String { try engine.describeCapability(id: id) }
    public func currentRevision() -> UInt64 { engine.revision() }
    public func documentID() -> String { state.withLock { $0.closed } ? "" : engine.documentId() }
    public func close() { state.withLock { $0.closed = true; for key in Array($0.entries.keys) { $0.entries[key]?.permission = nil } } }
    /// Stop revokes new admissions; an already admitted callback keeps its
    /// ownership and reports what it really wrote/opened.
    public func revokeNativePermissions() {
        state.withLock { state in
            state.admissionGeneration = UUID()
            for key in Array(state.entries.keys) {
                state.entries[key]?.permission = nil
                state.entries[key]?.revoked = true
            }
        }
    }
    public var pendingRequests: [NativeHostRequest] {
        state.withLock { $0.entries.values.filter { $0.resultJSON == nil && !$0.running && !$0.revoked }.map(\.request).sorted { $0.operationKey < $1.operationKey } }
    }

    public func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        if !hostOperations.contains(operationID) {
            guard isCurrent else { return denied("host.document_closed_or_replaced", operationID) }
            return try engine.invokeAgentForDocument(documentId: target, operationId: operationID, argumentsJson: argumentsJSON, expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
        }
        let arguments: JSONValue
        do { arguments = try JSONValue.parse(argumentsJSON) }
        catch { return JSONValue.object(["outcome": .string("validation_error"), "errors": .array([.object(["path":.string(""),"code":.string("invalid_json"),"message":.string("Arguments are not JSON")])])]).jsonText }
        let request = RequestWire(operation_id: operationID, arguments: arguments,
                                  expected_revision: expectedRevision, idempotency_key: idempotencyKey, approval_id: nil)
        return try prepare(encode(request))
    }

    public func invokeAuthorized(requestJSON: String) throws -> String {
        let request = try JSONValue.parse(requestJSON)
        guard isCurrent else { return denied("host.document_closed_or_replaced", target) }
        guard let operation = request["operation_id"]?.stringValue else { return try engine.invokeAgentRequestForDocument(documentId: target, requestJson: requestJSON) }
        if hostOperations.contains(operation) { return try prepare(requestJSON) }
        guard isCurrent else { return denied("host.document_closed_or_replaced", operation) }
        return try engine.invokeAgentRequestForDocument(documentId: target, requestJson: requestJSON)
    }
    public func approve(approvalID: String) throws { guard isCurrent else { throw CocoaError(.fileNoSuchFile) }; _ = try engine.grantApproval(approvalId: approvalID) }
    public func revoke(approvalID: String) { _ = engine.revokeApproval(approvalId: approvalID) }
    public func cancel(jobID: String) throws -> Bool { guard isCurrent else { return false };return try engine.cancelJob(jobId: jobID) }

    /// Native UI only. A permission never changes the document or grants model
    /// calls ambient rights; completion revalidates its original target and revision.
    public func authorize(requestID: UUID, decision: NativeHostDecision) -> NativeHostPermission? {
        guard isCurrent else { return nil }
        switch decision {
        case .files(let files): guard !files.isEmpty, files.allSatisfy(\.isFileURL) else { return nil }
        case .destination(let file), .saveThenClose(let file), .revertFrom(let file): guard file.isFileURL else { return nil }
        default: break
        }
        return state.withLock { state in
            guard let key = state.entries.first(where: { $0.value.request.id == requestID })?.key,
                  var entry = state.entries[key], entry.resultJSON == nil, !entry.running, !entry.revoked, entry.permission == nil else { return nil }
            let nonce = UUID(); entry.permission = nonce; state.entries[key] = entry
            return NativeHostPermission(router: identity, request: requestID, nonce: nonce, decision: decision)
        }
    }

    /// Short synchronous effects in #329's serial action slot.
    public func complete(permission: NativeHostPermission, effect: @Sendable (NativeHostRequest, NativeHostDecision) throws -> NativeHostResult) -> String {
        switch begin(permission) {
        case .finished(let result): return result
        case .ready(let key, let request):
            let result: NativeHostResult
            do { result = claimEffect(key) ? try effect(request, permission.decision) : .cancelled }
            catch { result = .failed(message: error.localizedDescription) }
            return finish(key: key, request: request, result: wire(result, request: request))
        }
    }

    /// AppKit writes/open completion may finish asynchronously. The caller admits
    /// the action before entering this bridge and records its actual completion;
    /// a Stop after admission cannot convert a completed external write to Cancel.
    /// No router mutex or engine lock is held across the async callback.
    public func completeAsync(permission: NativeHostPermission, effect: @Sendable (NativeHostRequest, NativeHostDecision, NativeHostEffectHandle) async throws -> NativeHostResult) async -> String {
        switch begin(permission) {
        case .finished(let result): return result
        case .ready(let key, let request):
            let result: NativeHostResult
            let handle = NativeHostEffectHandle(begin: { [self] in claimEffect(key) })
            do { result = try await effect(request, permission.decision, handle) }
            catch { result = .failed(message: error.localizedDescription) }
            return finish(key: key, request: request, result: wire(result, request: request))
        }
    }

    private enum Admission {
        case finished(String)
        case ready(String, NativeHostRequest)
    }
    private func begin(_ permission: NativeHostPermission) -> Admission {
        guard permission.router == identity, isCurrent else { return .finished(denied("host.permission_stale", target)) }
        let selected: (String, NativeHostRequest)? = state.withLock { state in
            guard !state.closed, let key = state.entries.first(where: { $0.value.request.id == permission.request })?.key,
                  var entry = state.entries[key], entry.permission == permission.nonce, !entry.running, entry.resultJSON == nil else { return nil }
            entry.permission = nil; entry.running = true; state.entries[key] = entry
            return (key, entry.request)
        }
        guard let (key, request) = selected else { return .finished(denied("host.permission_consumed", target)) }
        let result: String?
        if engine.documentId() != request.documentID || state.withLock({ $0.closed }) {
            result = denied("host.document_closed_or_replaced", request.operationID)
        } else if engine.revision() != request.revision {
            result = encode(StaleWire(expected: request.revision, actual: engine.revision()))
        } else if permission.decision == .cancel {
            result = JSONValue.object(["outcome":.string("cancelled"),"job_id":.null]).jsonText
        } else { result = nil }
        if let result { return .finished(finish(key: key, request: request, result: result)) }
        return .ready(key, request)
    }
    private func claimEffect(_ key: String) -> Bool {
        state.withLock { state in
            guard !state.closed, var entry = state.entries[key], entry.running, !entry.revoked else { return false }
            entry.issued = true; state.entries[key] = entry
            return true
        }
    }
    private func finish(key: String, request: NativeHostRequest, result: String) -> String {
        if let approval = try? JSONDecoder().decode(RequestWire.self, from: Data(request.requestJSON.utf8)).approval_id {
            _ = engine.revokeApproval(approvalId: approval)
        }
        state.withLock { $0.entries[key]?.resultJSON = result; $0.entries[key]?.running = false }
        return result
    }

    private var isCurrent: Bool { !state.withLock { $0.closed } && engine.documentId() == target }
    private func prepare(_ text: String) throws -> String {
        guard isCurrent else { return denied("host.document_closed_or_replaced", target) }
        // Known completed calls are replayed before a now-stale revision or
        // consumed approval is checked. The exact original payload stays bound.
        let allowed = Set(["operation_id", "arguments", "expected_revision", "idempotency_key", "approval_id"])
        let fields = (try? JSONValue.parse(text).objectValue).map { Set($0.keys) }
        let original = fields?.isSubset(of: allowed) == true ? try? JSONDecoder().decode(RequestWire.self, from: Data(text.utf8)) : nil
        if let original, let key = original.idempotency_key {
            if let replay = state.withLock({ state -> String? in
                guard let existing = state.entries[key] else { return nil }
                guard existing.original.matches(original) else { return denied("host.operation_key_mismatch", original.operation_id) }
                if existing.revoked && existing.resultJSON == nil { return denied("host.native_permission_revoked", original.operation_id) }
                return existing.resultJSON
            }) { return replay }
        }
        let generation = state.withLock { $0.admissionGeneration }
        let preparation = try JSONDecoder().decode(PreparationWire.self, from: Data(try engine.prepareNativeHostRequestForDocument(documentId: target, requestJson: text).utf8))
        let outcome = preparation.outcome
        // Rust resolved/validated the generic wrapper and classified its target;
        // domain calls continue through ordinary atomic agent invocation.
        if outcome["reason_code"]?.stringValue == "native.not_host_only" {
            return try engine.invokeAgentRequestForDocument(documentId: target, requestJson: text)
        }
        guard outcome["outcome"]?.stringValue == "needs_input", outcome["field"]?.stringValue == "native_host_action" else { return outcome.jsonText }
        guard let original, preparation.document_id == target,
              let revision = preparation.revision, let request = preparation.request,
              let key = request.idempotency_key else { return denied("host.invalid_preparation", target) }
        return state.withLock { state in
            guard !state.closed else { return denied("host.document_closed_or_replaced", target) }
            guard state.admissionGeneration == generation else { return denied("host.native_permission_revoked", request.operation_id) }
            if let existing = state.entries[key] {
                guard existing.original.matches(original), existing.request.revision == revision else { return denied("host.operation_key_mismatch", request.operation_id) }
                if existing.revoked && existing.resultJSON == nil { return denied("host.native_permission_revoked", request.operation_id) }
                return existing.resultJSON ?? existing.pendingJSON
            }
            guard state.entries.count < Self.capacity else { return denied("host.request_capacity", request.operation_id) }
            let item = NativeHostRequest(id: UUID(), documentID: target, revision: revision, operationID: request.operation_id,
                                         arguments: request.arguments ?? .object([:]), operationKey: key, requestJSON: encode(request))
            state.entries[key] = Entry(request: item, original: original, pendingJSON: outcome.jsonText)
            return outcome.jsonText
        }
    }
    private func encode<T: Encodable>(_ value: T) -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let data = try? encoder.encode(value) else { return "null" }
        return String(decoding: data, as: UTF8.self)
    }
    private func denied(_ reason: String, _ scope: String) -> String {
        JSONValue.object(["outcome":.string("denied"),"reason_code":.string(reason),"scope":.string(scope)]).jsonText
    }
    private func wire(_ result: NativeHostResult, request: NativeHostRequest) -> String {
        switch result {
        case .completed(let value, let summary):
            // A callback from an old document must never borrow its replacement's
            // revision. Saves retain the exact revision actually written.
            let written = value["written_revision"]?.stringValue.flatMap(UInt64.init)
            let evidenceDocument = value["document_id"]?.stringValue ?? request.documentID
            let revision = engine.documentId() == evidenceDocument ? engine.revision() : (written ?? request.revision)
            return encode(SuccessWire(revision: revision, result: value, summary: summary))
        case .engineOutcome(let text):
            guard (try? JSONDecoder().decode(Outcome.self, from: Data(text.utf8))) != nil else {
                return wire(.failed(message: "The native adapter received an invalid engine outcome"), request: request)
            }
            return text
        case .cancelled: return JSONValue.object(["outcome":.string("cancelled"),"job_id":.null]).jsonText
        case .denied(let reason): return denied(reason,request.operationID)
        case .failed(let message): return JSONValue.object(["outcome":.string("failed"),"message":.string(message)]).jsonText
        }
    }
}
