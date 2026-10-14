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

public enum NativeHostResult: Sendable {
    case completed(result: JSONValue, summary: String)
    case cancelled
    case denied(reason: String)
    case failed(message: String)
}

/// App-specific invocation boundary. The engine keeps host-only classification;
/// only the bound native adapter may stage the UI step and report its real result.
/// Domain operations continue through the ordinary Rust agent invocation path.
public final class NativeHostRouter: CapabilityInvoker, @unchecked Sendable {
    private struct Entry {
        let request: NativeHostRequest
        var permission: UUID?
        var running = false
        var resultJSON: String?
    }
    private struct State {
        var closed = false
        var entries: [String: Entry] = [:]
    }
    private let engine: Engine
    private let target: String
    private let identity = UUID()
    private let state = Mutex(State())
    private let hostOperations: Set<String>
    public static let capacity = 256

    public init(engine: Engine) throws {
        self.engine = engine
        target = engine.documentId()
        let manifest = try CapabilityManifest.load(from: engine)
        hostOperations = Set(manifest.rows.filter { $0.availability.state == "host-only" }.map(\.id))
    }

    public func capabilitiesJSON() -> String { engine.capabilitiesJson() }
    public func describeCapability(id: String) throws -> String { try engine.describeCapability(id: id) }
    public func currentRevision() -> UInt64 { engine.revision() }
    public func documentID() -> String { state.withLock { $0.closed } ? "" : engine.documentId() }
    public func close() { state.withLock { $0.closed = true; for key in $0.entries.keys { $0.entries[key]?.permission = nil } } }
    public var pendingRequests: [NativeHostRequest] {
        state.withLock { $0.entries.values.filter { $0.resultJSON == nil && !$0.running }.map(\.request).sorted { $0.operationKey < $1.operationKey } }
    }

    public func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        if !hostOperations.contains(operationID) {
            guard isCurrent else { return denied("host.document_closed_or_replaced", operationID) }
            return try engine.invokeAgent(operationId: operationID, argumentsJson: argumentsJSON, expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
        }
        let arguments: JSONValue
        do { arguments = try JSONValue.parse(argumentsJSON) }
        catch { return JSONValue.object(["outcome": .string("validation_error"), "errors": .array([.object(["path":.string(""),"code":.string("invalid_json"),"message":.string("Arguments are not JSON")])])]).jsonText }
        var request: [String: JSONValue] = ["operation_id": .string(operationID), "arguments": arguments]
        if let revision = expectedRevision { request["expected_revision"] = .integer(Int64(clamping: revision)) }
        if let key = idempotencyKey { request["idempotency_key"] = .string(key) }
        return try prepare(JSONValue.object(request).jsonText)
    }

    public func invokeAuthorized(requestJSON: String) throws -> String {
        let request = try JSONValue.parse(requestJSON)
        guard let operation = request["operation_id"]?.stringValue else { return try engine.invokeAgentRequest(requestJson: requestJSON) }
        if hostOperations.contains(operation) { return try prepare(requestJSON) }
        guard isCurrent else { return denied("host.document_closed_or_replaced", operation) }
        return try engine.invokeAgentRequest(requestJson: requestJSON)
    }
    public func approve(approvalID: String) throws { guard isCurrent else { throw CocoaError(.fileNoSuchFile) }; _ = try engine.grantApproval(approvalId: approvalID) }
    public func revoke(approvalID: String) { _ = engine.revokeApproval(approvalId: approvalID) }
    public func cancel(jobID: String) throws -> Bool { try engine.cancelJob(jobId: jobID) }

    /// Native UI only. A permission never changes the document or grants model
    /// calls ambient rights; completion revalidates its original target and revision.
    public func authorize(requestID: UUID, decision: NativeHostDecision) -> NativeHostPermission? {
        guard isCurrent else { return nil }
        return state.withLock { state in
            guard let key = state.entries.first(where: { $0.value.request.id == requestID })?.key,
                  var entry = state.entries[key], entry.resultJSON == nil, !entry.running, entry.permission == nil else { return nil }
            let nonce = UUID(); entry.permission = nonce; state.entries[key] = entry
            return NativeHostPermission(router: identity, request: requestID, nonce: nonce, decision: decision)
        }
    }

    /// Called by #329's native continuation in the serial action slot. The app
    /// callback returns only after the actual host action's outcome is known.
    public func complete(permission: NativeHostPermission, effect: @Sendable (NativeHostRequest, NativeHostDecision) throws -> NativeHostResult) -> String {
        guard permission.router == identity, isCurrent else { return denied("host.permission_stale", target) }
        let selected: (String, NativeHostRequest)? = state.withLock { state in
            guard !state.closed, let key = state.entries.first(where: { $0.value.request.id == permission.request })?.key,
                  var entry = state.entries[key], entry.permission == permission.nonce, !entry.running, entry.resultJSON == nil else { return nil }
            entry.permission = nil; entry.running = true; state.entries[key] = entry
            return (key, entry.request)
        }
        guard let (key, request) = selected else { return denied("host.permission_consumed", target) }
        let result: String
        if engine.documentId() != request.documentID || state.withLock({ $0.closed }) {
            result = denied("host.document_closed_or_replaced", request.operationID)
        } else if engine.revision() != request.revision {
            result = JSONValue.object(["outcome":.string("stale_revision"),"expected":.integer(Int64(clamping:request.revision)),"actual":.integer(Int64(clamping:engine.revision()))]).jsonText
        } else if permission.decision == .cancel {
            result = JSONValue.object(["outcome":.string("cancelled"),"job_id":.null]).jsonText
        } else {
            do { result = wire(try effect(request,permission.decision), operation: request.operationID) }
            catch { result = wire(.failed(message: error.localizedDescription),operation: request.operationID) }
        }
        state.withLock { $0.entries[key]?.resultJSON = result; $0.entries[key]?.running = false }
        return result
    }

    private var isCurrent: Bool { !state.withLock { $0.closed } && engine.documentId() == target }
    private func prepare(_ text: String) throws -> String {
        guard isCurrent else { return denied("host.document_closed_or_replaced", target) }
        let preparation = try JSONValue.parse(engine.prepareNativeHostRequest(requestJson: text))
        guard let outcome = preparation["outcome"] else { return denied("host.invalid_preparation", target) }
        guard outcome["outcome"]?.stringValue == "needs_input", outcome["field"]?.stringValue == "native_host_action" else { return outcome.jsonText }
        guard preparation["document_id"]?.stringValue == target,
              let revision = preparation["revision"]?.integerValue.flatMap(UInt64.init(exactly:)),
              let request = preparation["request"], let operation = request["operation_id"]?.stringValue,
              let arguments = request["arguments"], let key = request["idempotency_key"]?.stringValue else { return denied("host.invalid_preparation", target) }
        return state.withLock { state in
            if let existing = state.entries[key] {
                guard existing.request.operationID == operation, existing.request.arguments == arguments,
                      existing.request.revision == revision else { return denied("host.operation_key_mismatch", operation) }
                return existing.resultJSON ?? outcome.jsonText
            }
            guard state.entries.count < Self.capacity else { return denied("host.request_capacity", operation) }
            let item = NativeHostRequest(id: UUID(), documentID: target, revision: revision, operationID: operation,
                                         arguments: arguments, operationKey: key, requestJSON: request.jsonText)
            state.entries[key] = Entry(request: item)
            return outcome.jsonText
        }
    }
    private func denied(_ reason: String, _ scope: String) -> String {
        JSONValue.object(["outcome":.string("denied"),"reason_code":.string(reason),"scope":.string(scope)]).jsonText
    }
    private func wire(_ result: NativeHostResult, operation: String) -> String {
        switch result {
        case .completed(let value, let summary):
            return JSONValue.object(["outcome":.string("success"),"revision":.integer(Int64(clamping:engine.revision())),"result":value,"summary":.string(summary)]).jsonText
        case .cancelled: return JSONValue.object(["outcome":.string("cancelled"),"job_id":.null]).jsonText
        case .denied(let reason): return denied(reason,operation)
        case .failed(let message): return JSONValue.object(["outcome":.string("failed"),"message":.string(message)]).jsonText
        }
    }
}
