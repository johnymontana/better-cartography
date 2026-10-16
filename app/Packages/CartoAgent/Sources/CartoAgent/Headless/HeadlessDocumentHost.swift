// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// A windowless engine host. Package/import/export operations use the ordinary
/// controlled engine dispatch. OS-only actions use the same native preparation
/// and policy checks as the app, then explicitly require an interactive host.
/// Scripted approvals cannot manufacture an OS permission or native effect proof.
public final class HeadlessDocumentHost: AgentRunHost, Sendable {
    private let engine: Engine
    private let modelAdapter: ModelHostAdapter?
    private let historyAdapter: HistoryHostAdapter?
    public init(engine: Engine, modelAdapter: ModelHostAdapter? = nil, historyService: ConversationService? = nil, historyOutputRoot: URL? = nil) {
        self.engine = engine
        self.modelAdapter = modelAdapter
        historyAdapter = historyService.map { HistoryHostAdapter(documentID: engine.documentId(), service: $0, ownedOutputRoot: historyOutputRoot) }
    }
    public func beginRun(documentID: String, capabilityScope: AgentCapabilityScope) throws -> any AgentRunBinding {
        let manifest = try CapabilityManifest(json: engine.capabilitiesJSON())
        return Binding(engine: engine, modelAdapter: modelAdapter, historyAdapter: historyAdapter, invoker: try engine.beginNativeAgentRun(documentID: documentID,
            allowedOperationIDs: capabilityScope.allowedOperationIDs.map { $0.sorted() },
            refuseConstrainedMutations: capabilityScope.refuseConstrainedMutations),
            nativeOperationIDs: Set(manifest.rows.filter { $0.availability.state == "host-only" }.map(\.id)))
    }
    public func capabilitiesJSON() -> String { engine.capabilitiesJSON() }
    public func describeCapability(id: String) throws -> String { try engine.describeCapability(id: id) }
    public func currentRevision() -> UInt64 { engine.currentRevision() }
    public func documentID() -> String { engine.documentID() }
    public func approve(approvalID: String) throws { try engine.approve(approvalID: approvalID) }
    public func revoke(approvalID: String) { engine.revoke(approvalID: approvalID) }
    public func cancel(jobID: String) throws -> Bool { try engine.cancel(jobID: jobID) }
    public func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try engine.invoke(operationID: operationID, argumentsJSON: argumentsJSON,
            expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    public func invokeAuthorized(requestJSON: String) throws -> String { try engine.invokeAuthorized(requestJSON: requestJSON) }
    public func invokeForDocument(documentID: String, operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try engine.invokeForDocument(documentID: documentID, operationID: operationID, argumentsJSON: argumentsJSON,
            expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    public func invokeAuthorizedForDocument(documentID: String, requestJSON: String) throws -> String {
        try engine.invokeAuthorizedForDocument(documentID: documentID, requestJSON: requestJSON)
    }

    private final class Binding: AgentRunBinding, Sendable {
        let engine: Engine
        let historyAdapter: HistoryHostAdapter?
        let historyOwner = UUID()
        let invoker: any NativeHostRunInvoker
        let nativeOperationIDs: Set<String>
        let modelAdapter: ModelHostAdapter?
        let modelOwner = UUID()
        init(engine: Engine, modelAdapter: ModelHostAdapter?, historyAdapter: HistoryHostAdapter?, invoker: any NativeHostRunInvoker, nativeOperationIDs: Set<String>) {
            self.engine = engine; self.modelAdapter = modelAdapter; self.historyAdapter = historyAdapter; self.invoker = invoker; self.nativeOperationIDs = nativeOperationIDs
        }
        func capabilitiesJSON() -> String { engine.capabilitiesJSON() }
        func describeCapability(id: String) throws -> String { try engine.describeCapability(id: id) }
        func currentRevision() -> UInt64 { engine.currentRevision() }
        func documentID() -> String { invoker.isStopped ? "" : engine.documentID() }
        func stopCommitAdmission() { invoker.stop() }
        func revokeNativePermissions() { invoker.stop() }
        func approve(approvalID: String) throws { try invoker.approve(approvalID: approvalID) }
        func revoke(approvalID: String) { invoker.revoke(approvalID: approvalID) }
        func cancel(jobID: String) throws -> Bool { try invoker.cancel(jobID: jobID) }
        func authorizeUserConstraintRequest(requestJSON: String, userEventID: Int64) throws -> String {
            try invoker.authorizeUserConstraintRequest(requestJSON: requestJSON, userEventID: userEventID)
        }
        func authorizeHostContextRequest(requestJSON: String) throws -> String {
            try invoker.authorizeHostContextRequest(requestJSON: requestJSON)
        }
        func restoreConstraintFacts(json: String, expectedRevision: UInt64) throws -> String? {
            try invoker.restoreConstraintFacts(json: json, expectedRevision: expectedRevision)
        }
        func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
            var fields: [String: JSONValue] = ["operation_id":.string(operationID),
                "arguments":try JSONValue.parse(argumentsJSON)]
            if let expectedRevision {
                guard let exact = Int64(exactly: expectedRevision) else { throw CocoaError(.coderInvalidValue) }
                fields["expected_revision"] = .integer(exact)
            }
            if let idempotencyKey { fields["idempotency_key"] = .string(idempotencyKey) }
            return try invokeAuthorized(requestJSON: JSONValue.object(fields).jsonText)
        }
        func invokeAuthorized(requestJSON: String) throws -> String {
            let request = try JSONValue.parse(requestJSON)
            if let modelAdapter, ModelHostAdapter.accepts(request) {
                return try modelAdapter.invoke(requestJSON: requestJSON, invoker: invoker, owner: modelOwner)
            }
            if let historyAdapter, HistoryHostAdapter.accepts(request) {
                return try historyAdapter.invoke(requestJSON: requestJSON, invoker: invoker, owner: historyOwner)
            }
            let operation = request["operation_id"]?.stringValue
            let target = operation == "capability.registry.run" ? request["arguments"]?["id"]?.stringValue : operation
            guard let target, nativeOperationIDs.contains(target) else {
                return try invoker.invokeAuthorized(requestJSON: requestJSON)
            }
            let preparation = try JSONValue.parse(invoker.prepareNativeHostRequest(requestJSON: requestJSON))
            guard let answer = preparation["outcome"] else { throw CocoaError(.coderInvalidValue) }
            let outcome = Outcome.decode(answer.jsonText)
            switch outcome {
            case .denied(let reason, _, _) where reason == "native.not_host_only":
                return try invoker.invokeAuthorized(requestJSON: requestJSON)
            case .needsInput(let field, _) where field == "native_host_action":
                return Outcome.needsInput(field: "needs_user_interaction",
                    question: "This operation requires an interactive native host. Run it in Better Cartography and complete the requested OS interaction.").jsonText
            default: return answer.jsonText
            }
        }
        func invokeForDocument(documentID: String, operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
            guard documentID == invoker.documentID else { return wrongDocument }
            return try invoke(operationID: operationID, argumentsJSON: argumentsJSON,
                expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
        }
        func invokeAuthorizedForDocument(documentID: String, requestJSON: String) throws -> String {
            guard documentID == invoker.documentID else { return wrongDocument }
            return try invokeAuthorized(requestJSON: requestJSON)
        }
        private var wrongDocument: String {
            Outcome.denied(reasonCode: "host.document_closed_or_replaced", scope: invoker.documentID).jsonText
        }
    }
}
