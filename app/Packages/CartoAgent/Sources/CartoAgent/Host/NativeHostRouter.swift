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

public enum NativeHostSaveEffectPreparation: Sendable {
    case prepared(NativeHostEffectHandle)
    case existingOutcome(String)
}

/// Native-only ownership of an admitted async action. Call beginEffect on the
/// main actor immediately before issuing each AppKit effect. Stop wins while the
/// callback is still queued; after issue the actual callback remains authoritative.
public struct NativeHostEffectHandle: Sendable {
    fileprivate let begin: @Sendable () -> Bool
    fileprivate let prepare: @Sendable (String) async throws -> NativeHostEffectHandle
    fileprivate let prepareSave: @Sendable (String,String) async throws -> NativeHostSaveEffectPreparation
    fileprivate let invoker: any NativeHostRunInvoker
    fileprivate let claim: (any NativeHostEffectClaim)?
    public func beginEffect() -> Bool { begin() }
    public func closeDocument(control:DocumentLifecycleControl)->Bool { claim?.closeDocument(control:control) == .issued }
    /// Prepare away from MainActor immediately before each native issuance.
    public func prepareEffect(key: String) async throws -> NativeHostEffectHandle { try await prepare(key) }
    public func prepareSaveEffect(key:String,destination:String) async throws -> NativeHostSaveEffectPreparation { try await prepareSave(key,destination) }
    public func finishSave(result:JSONValue?,diagnostic:String?) async -> String {
        guard let claim else { return "{\"outcome\":\"failed\",\"message\":\"Native save proof is missing\"}" }
        return await Task.detached { claim.finishSave(result:result,diagnostic:diagnostic) }.value
    }
    public func invokeChild(operationID: String, argumentsJSON: String, expectedRevision: UInt64, idempotencyKey: String) async throws -> String {
        try await Task.detached { [invoker] in
            try invoker.invoke(operationID: operationID, argumentsJSON: argumentsJSON, expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
        }.value
    }
    public func invokeAuthorizedChild(requestJSON: String) async throws -> String {
        try await Task.detached { [invoker] in try invoker.invokeAuthorized(requestJSON: requestJSON) }.value
    }
    public func approveChild(approvalID: String) async throws {
        try await Task.detached { [invoker] in try invoker.approve(approvalID: approvalID) }.value
    }
    public func revokeChild(approvalID: String) async {
        await Task.detached { [invoker] in invoker.revoke(approvalID: approvalID) }.value
    }
    public func applyDocumentEffect(path: String? = nil) async throws -> String {
        guard let claim else { throw CocoaError(.coderInvalidValue) }
        return try await Task.detached { try claim.applyDocumentEffect(path: path) }.value
    }
    public func preparePackageWrite() throws -> PreparedPackageContents {
        guard let claim else { throw CocoaError(.coderInvalidValue) };return try claim.preparePackageWrite()
    }
    public func cancelOwnerJob() async -> String {
        guard let claim else { return #"{"outcome":"failed","message":"Native cancellation proof is missing"}"# }
        return await Task.detached { claim.cancelOwnerJob() }.value
    }
    public func setHostContext(json: String) async throws -> String {
        guard let claim else { throw CocoaError(.coderInvalidValue) }
        return try await Task.detached { try claim.setHostContext(json: json) }.value
    }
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
    func beginNativeAgentRun(documentID: String) throws -> any NativeHostRunInvoker
    func beginNativeAgentRun(documentID: String, allowedOperationIDs: [String]?, refuseConstrainedMutations: Bool) throws -> any NativeHostRunInvoker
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
public extension NativeHostEngine {
    func beginNativeAgentRun(documentID: String, allowedOperationIDs: [String]?, refuseConstrainedMutations: Bool) throws -> any NativeHostRunInvoker {
        // Legacy full-mode fakes may provide their existing binding. A scoped
        // client must supply actual scope enforcement; never silently downgrade.
        guard allowedOperationIDs == nil, !refuseConstrainedMutations else { throw CocoaError(.fileReadNoPermission) }
        return try beginNativeAgentRun(documentID: documentID)
    }
}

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
    fileprivate struct RunOwner: Sendable {
        let id = UUID()
        let invoker: any NativeHostRunInvoker
    }
    private struct Entry {
        let owner: RunOwner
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
    private let defaultOwner: RunOwner
    private let target: String
    private let identity = UUID()
    private let state = Mutex(State())
    private let hostOperations: Set<String>
    private let modelAdapter: ModelHostAdapter?
    private let historyAdapter: HistoryHostAdapter?
    public static let capacity = 256

    public init(engine: any NativeHostEngine, modelAdapter: ModelHostAdapter? = nil, historyService: ConversationService? = nil) throws {
        self.engine = engine
        self.modelAdapter = modelAdapter
        let documentID = engine.documentId()
        target = documentID
        historyAdapter = historyService.map { HistoryHostAdapter(documentID: documentID, service: $0) }
        defaultOwner = RunOwner(invoker: try engine.beginNativeAgentRun(documentID: documentID))
        let manifest = try CapabilityManifest(json: engine.capabilitiesJson())
        hostOperations = Set(manifest.rows.filter { $0.availability.state == "host-only" }.map(\.id)).union(["document.package.open", "document.package.save", "document.project.open_blank", "capability.registry.run"]).union(ModelHostAdapter.operationIDs).union(HistoryHostAdapter.operationIDs)
    }

    public var boundDocumentID: String { target }
    public func bindAgentRun(documentID: String, allowedOperationIDs: [String]? = nil, refuseConstrainedMutations: Bool = false) throws -> NativeHostRouterRun {
        guard documentID == target, isCurrent else { throw CocoaError(.fileNoSuchFile) }
        return NativeHostRouterRun(router: self, owner: RunOwner(invoker: try engine.beginNativeAgentRun(documentID: documentID, allowedOperationIDs: allowedOperationIDs, refuseConstrainedMutations: refuseConstrainedMutations)))
    }
    public func capabilitiesJSON() -> String { engine.capabilitiesJson() }
    public func describeCapability(id: String) throws -> String { try engine.describeCapability(id: id) }
    public func currentRevision() -> UInt64 { engine.revision() }
    public func documentID() -> String { state.withLock { $0.closed } || defaultOwner.invoker.isStopped ? "" : engine.documentId() }
    public func close() {
        let owners = state.withLock { state in
            state.closed = true
            for key in Array(state.entries.keys) { state.entries[key]?.permission = nil; state.entries[key]?.revoked = true }
            return state.entries.values.map(\.owner)
        }
        defaultOwner.invoker.invalidateDocument(); for owner in owners { owner.invoker.stop() }
    }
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
        state.withLock { $0.entries.values.filter { $0.resultJSON == nil && !$0.running && !$0.revoked && !$0.owner.invoker.isStopped }.map(\.request).sorted { $0.operationKey < $1.operationKey } }
    }

    public func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try invoke(owner: defaultOwner, operationID: operationID, argumentsJSON: argumentsJSON, expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    fileprivate func invoke(owner: RunOwner, operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        if !hostOperations.contains(operationID) {
            guard isCurrent else { return denied("host.document_closed_or_replaced", operationID) }
            return try owner.invoker.invoke(operationID: operationID, argumentsJSON: argumentsJSON, expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
        }
        let arguments: JSONValue
        do { arguments = try JSONValue.parse(argumentsJSON) }
        catch { return JSONValue.object(["outcome": .string("validation_error"), "errors": .array([.object(["path":.string(""),"code":.string("invalid_json"),"message":.string("Arguments are not JSON")])])]).jsonText }
        let request = RequestWire(operation_id: operationID, arguments: arguments,
                                  expected_revision: expectedRevision, idempotency_key: idempotencyKey, approval_id: nil)
        return try prepare(encode(request), owner: owner)
    }

    public func invokeAuthorized(requestJSON: String) throws -> String { try invokeAuthorized(requestJSON: requestJSON, owner: defaultOwner) }
    fileprivate func invokeAuthorized(requestJSON: String, owner: RunOwner) throws -> String {
        let request = try JSONValue.parse(requestJSON)
        guard isCurrent else { return denied("host.document_closed_or_replaced", target) }
        guard let operation = request["operation_id"]?.stringValue else { return try owner.invoker.invokeAuthorized(requestJSON: requestJSON) }
        if hostOperations.contains(operation) { return try prepare(requestJSON, owner: owner) }
        guard isCurrent else { return denied("host.document_closed_or_replaced", operation) }
        return try owner.invoker.invokeAuthorized(requestJSON: requestJSON)
    }
    public func approve(approvalID: String) throws { guard isCurrent else { throw CocoaError(.fileNoSuchFile) }; try defaultOwner.invoker.approve(approvalID: approvalID) }
    public func revoke(approvalID: String) { defaultOwner.invoker.revoke(approvalID: approvalID) }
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
                  var entry = state.entries[key], entry.resultJSON == nil, !entry.running, !entry.revoked, !entry.owner.invoker.isStopped, entry.permission == nil else { return nil }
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
            do {
                let handle = effectHandle(key: key, request: request)
                let proof = try handle.invoker.prepareEffect(requestJSON: request.requestJSON, effectKey: "synchronous")
                result = proof.claim() == .issued && claimEffect(key) ? try effect(request, permission.decision) : .cancelled
            }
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
            let handle = effectHandle(key: key, request: request)
            do { result = try await effect(request, permission.decision, handle) }
            catch { result = .failed(message: error.localizedDescription) }
            return finish(key: key, request: request, result: wire(result, request: request))
        }
    }

    private func effectHandle(key: String, request: NativeHostRequest) -> NativeHostEffectHandle {
        let owner = state.withLock { $0.entries[key]?.owner } ?? defaultOwner
        func prepared(_ proof: (any NativeHostEffectClaim)?) -> NativeHostEffectHandle {
            NativeHostEffectHandle(begin: { [self] in
                guard let proof, proof.claim() == .issued else { return false }
                return claimEffect(key)
            }, prepare: { [self] effectKey in
                let proof = try await Task.detached {
                    try owner.invoker.prepareEffect(requestJSON: request.requestJSON, effectKey: effectKey)
                }.value
                return effectHandle(key: key, request: request, owner: owner, proof: proof)
            }, prepareSave: { [self] effectKey,destination in
                try await saveEffectHandle(key:key,request:request,owner:owner,effectKey:effectKey,destination:destination)
            }, invoker: owner.invoker, claim: proof)
        }
        return prepared(nil)
    }
    private func effectHandle(key: String, request: NativeHostRequest, owner: RunOwner, proof: any NativeHostEffectClaim) -> NativeHostEffectHandle {
        NativeHostEffectHandle(begin: { [self] in proof.claim() == .issued && claimEffect(key) }, prepare: { [self] effectKey in
            let next = try await Task.detached { try owner.invoker.prepareEffect(requestJSON: request.requestJSON, effectKey: effectKey) }.value
            return effectHandle(key: key, request: request, owner: owner, proof: next)
        }, prepareSave: { [self] effectKey,destination in
            try await saveEffectHandle(key:key,request:request,owner:owner,effectKey:effectKey,destination:destination)
        }, invoker: owner.invoker, claim: proof)
    }
    private func saveEffectHandle(key:String,request:NativeHostRequest,owner:RunOwner,effectKey:String,destination:String) async throws -> NativeHostSaveEffectPreparation {
        let prepared=try await Task.detached { try owner.invoker.prepareSaveEffect(requestJSON:request.requestJSON,effectKey:effectKey,destination:destination) }.value
        switch prepared {
        case .prepared(let proof): return .prepared(effectHandle(key:key,request:request,owner:owner,proof:proof))
        case .existingOutcome(let outcome): return .existingOutcome(outcome)
        }
    }
    fileprivate func stop(owner: RunOwner) {
        owner.invoker.stop()
        state.withLock { state in
            for key in Array(state.entries.keys) where state.entries[key]?.owner.id == owner.id {
                state.entries[key]?.permission = nil; state.entries[key]?.revoked = true
            }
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
            let owner = state.withLock { $0.entries[key]?.owner }
            owner?.invoker.revoke(approvalID: approval)
        }
        state.withLock { $0.entries[key]?.resultJSON = result; $0.entries[key]?.running = false }
        return result
    }

    private var isCurrent: Bool { !state.withLock { $0.closed } && !defaultOwner.invoker.isStopped && engine.documentId() == target }
    private func prepare(_ text: String, owner: RunOwner) throws -> String {
        guard !owner.invoker.isStopped else { return denied("host.native_permission_revoked", target) }
        guard isCurrent else { return denied("host.document_closed_or_replaced", target) }
        if let request = try? JSONValue.parse(text), ModelHostAdapter.accepts(request) {
            guard let modelAdapter else { return try owner.invoker.invokeAuthorized(requestJSON: text) }
            return try modelAdapter.invoke(requestJSON: text, invoker: owner.invoker, owner: owner.id)
        }
        if let request = try? JSONValue.parse(text), HistoryHostAdapter.accepts(request) {
            guard let historyAdapter else { return try owner.invoker.invokeAuthorized(requestJSON: text) }
            if historyAdapter.handlesDirectly(request) {
                return try historyAdapter.invoke(requestJSON: text, invoker: owner.invoker, owner: owner.id)
            }
        }
        // Known completed calls are replayed before a now-stale revision or
        // consumed approval is checked. The exact original payload stays bound.
        let allowed = Set(["operation_id", "arguments", "expected_revision", "idempotency_key", "approval_id"])
        let fields = (try? JSONValue.parse(text).objectValue).map { Set($0.keys) }
        let original = fields?.isSubset(of: allowed) == true ? try? JSONDecoder().decode(RequestWire.self, from: Data(text.utf8)) : nil
        if let original, let key = original.idempotency_key {
            if let replay = state.withLock({ state -> String? in
                guard let existing = state.entries[key] else { return nil }
                guard existing.owner.id == owner.id, existing.original.matches(original) else { return denied("host.operation_key_mismatch", original.operation_id) }
                if existing.revoked && existing.resultJSON == nil { return denied("host.native_permission_revoked", original.operation_id) }
                return existing.resultJSON
            }) { return replay }
        }
        let generation = state.withLock { $0.admissionGeneration }
        let preparation = try JSONDecoder().decode(PreparationWire.self, from: Data(try owner.invoker.prepareNativeHostRequest(requestJSON: text).utf8))
        let outcome = preparation.outcome
        // Rust resolved/validated the generic wrapper and classified its target;
        // domain calls continue through ordinary atomic agent invocation.
        if outcome["reason_code"]?.stringValue == "native.not_host_only" {
            return try owner.invoker.invokeAuthorized(requestJSON: text)
        }
        guard outcome["outcome"]?.stringValue == "needs_input", outcome["field"]?.stringValue == "native_host_action" else { return outcome.jsonText }
        guard let original, preparation.document_id == target,
              let revision = preparation.revision, let request = preparation.request,
              let key = request.idempotency_key else { return denied("host.invalid_preparation", target) }
        return state.withLock { state in
            guard !state.closed else { return denied("host.document_closed_or_replaced", target) }
            guard state.admissionGeneration == generation, !owner.invoker.isStopped else { return denied("host.native_permission_revoked", request.operation_id) }
            if let existing = state.entries[key] {
                guard existing.owner.id == owner.id, existing.original.matches(original), existing.request.revision == revision else { return denied("host.operation_key_mismatch", request.operation_id) }
                if existing.revoked && existing.resultJSON == nil { return denied("host.native_permission_revoked", request.operation_id) }
                return existing.resultJSON ?? existing.pendingJSON
            }
            guard state.entries.count < Self.capacity else { return denied("host.request_capacity", request.operation_id) }
            let item = NativeHostRequest(id: UUID(), documentID: target, revision: revision, operationID: request.operation_id,
                                         arguments: request.arguments ?? .object([:]), operationKey: key, requestJSON: encode(request))
            state.entries[key] = Entry(owner: owner, request: item, original: original, pendingJSON: outcome.jsonText)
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

/// Run-private wrapper. UI sees the router's pending requests and permissions;
/// only the runner owns this invocation binding and its Stop gate.
public final class NativeHostRouterRun: CapabilityInvoker, Sendable {
    private let router: NativeHostRouter
    private let owner: NativeHostRouter.RunOwner
    fileprivate init(router: NativeHostRouter, owner: NativeHostRouter.RunOwner) { self.router = router; self.owner = owner }
    public var boundDocumentID: String { owner.invoker.documentID }
    public func capabilitiesJSON() -> String { router.capabilitiesJSON() }
    public func describeCapability(id: String) throws -> String { try router.describeCapability(id: id) }
    public func currentRevision() -> UInt64 { router.currentRevision() }
    public func documentID() -> String { owner.invoker.isStopped ? "" : router.documentID() }
    public func stopCommitAdmission() { router.stop(owner: owner) }
    public func revokeNativePermissions() { router.stop(owner: owner) }
    public func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try router.invoke(owner: owner, operationID: operationID, argumentsJSON: argumentsJSON, expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    public func invokeAuthorized(requestJSON: String) throws -> String { try router.invokeAuthorized(requestJSON: requestJSON, owner: owner) }
    public func approve(approvalID: String) throws { try owner.invoker.approve(approvalID: approvalID) }
    public func revoke(approvalID: String) { owner.invoker.revoke(approvalID: approvalID) }
    public func authorizeUserConstraintRequest(requestJSON: String, userEventID: Int64) throws -> String {
        try owner.invoker.authorizeUserConstraintRequest(requestJSON: requestJSON, userEventID: userEventID)
    }
    public func authorizeHostContextRequest(requestJSON: String) throws -> String {
        try owner.invoker.authorizeHostContextRequest(requestJSON: requestJSON)
    }
    public func restoreConstraintFacts(json: String, expectedRevision: UInt64) throws -> String? {
        try owner.invoker.restoreConstraintFacts(json: json, expectedRevision: expectedRevision)
    }
    public func invokeForDocument(documentID: String, operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        guard documentID == boundDocumentID else { throw CocoaError(.fileNoSuchFile) }
        return try invoke(operationID:operationID,argumentsJSON:argumentsJSON,expectedRevision:expectedRevision,idempotencyKey:idempotencyKey)
    }
    public func invokeAuthorizedForDocument(documentID: String, requestJSON: String) throws -> String {
        guard documentID == boundDocumentID else { throw CocoaError(.fileNoSuchFile) }
        return try invokeAuthorized(requestJSON:requestJSON)
    }
    public func cancel(jobID: String) throws -> Bool { try owner.invoker.cancel(jobID: jobID) }
}
