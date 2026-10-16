// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine

/// Native host operations, kept outside the model's CapabilityInvoker surface. An
/// approval is granted only from an explicit client decision, never by model output.
public protocol AgentRunInvocation: CapabilityInvoker {
    func documentID() -> String
    func approve(approvalID: String) throws
    func revoke(approvalID: String)
    func invokeAuthorized(requestJSON: String) throws -> String
    /// The immutable target is checked atomically with dispatch by the host.
    func invokeForDocument(documentID: String, operationID: String, argumentsJSON: String,
                           expectedRevision: UInt64?, idempotencyKey: String?) throws -> String
    func invokeAuthorizedForDocument(documentID: String, requestJSON: String) throws -> String
    func cancel(jobID: String) throws -> Bool
    /// Synchronous, host-local revocation only; already admitted native callbacks
    /// retain their actual result. Never wait on AppKit or acquire the engine here.
    func revokeNativePermissions()
}

public extension AgentRunInvocation {
    func revokeNativePermissions() {}
}

/// Document host factory. The runner binds one fresh opaque engine control for
/// each explicit run, before metadata or inference; a binding cannot be retargeted.
public protocol AgentRunHost: AgentRunInvocation {
    func beginRun(documentID: String, capabilityScope: AgentCapabilityScope) throws -> any AgentRunBinding
}

public extension AgentRunHost {
    func beginRun(documentID: String) throws -> any AgentRunBinding {
        try beginRun(documentID: documentID, capabilityScope: .full)
    }
}

/// Kept privately by the runner's preparation/monitor and native pending entries.
/// Neither the binding nor its minting methods are model tools or saved facts.
public protocol AgentRunBinding: AgentRunInvocation {
    func stopCommitAdmission()
    func authorizeUserConstraintRequest(requestJSON: String, userEventID: Int64) throws -> String
    func authorizeHostContextRequest(requestJSON: String) throws -> String
    func restoreConstraintFacts(json: String, expectedRevision: UInt64) throws -> String?
}

public extension AgentRunBinding {
    func restoreConstraintFacts(json: String, expectedRevision: UInt64) throws -> String? { nil }
}

extension Engine: AgentRunHost {
    public func beginRun(documentID: String, capabilityScope: AgentCapabilityScope) throws -> any AgentRunBinding {
        EngineAgentRunBinding(engine: self, invoker: try beginNativeAgentRun(documentID: documentID,
            allowedOperationIDs: capabilityScope.allowedOperationIDs.map { $0.sorted() },
            refuseConstrainedMutations: capabilityScope.refuseConstrainedMutations))
    }
    public func documentID() -> String { documentId() }
    public func approve(approvalID: String) throws { _ = try grantApproval(approvalId: approvalID) }
    public func revoke(approvalID: String) { _ = revokeApproval(approvalId: approvalID) }
    public func invokeAuthorized(requestJSON: String) throws -> String { try invokeAgentRequest(requestJson: requestJSON) }
    public func invokeForDocument(documentID: String, operationID: String, argumentsJSON: String,
                                  expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try invokeAgentForDocument(documentId: documentID, operationId: operationID,
                                   argumentsJson: argumentsJSON, expectedRevision: expectedRevision,
                                   idempotencyKey: idempotencyKey)
    }
    public func invokeAuthorizedForDocument(documentID: String, requestJSON: String) throws -> String {
        try invokeAgentRequestForDocument(documentId: documentID, requestJson: requestJSON)
    }
    public func cancel(jobID: String) throws -> Bool { try cancelJob(jobId: jobID) }
}

extension NativeHostRouter: AgentRunHost {
    public func beginRun(documentID: String, capabilityScope: AgentCapabilityScope) throws -> any AgentRunBinding {
        try bindAgentRun(documentID: documentID,
            allowedOperationIDs: capabilityScope.allowedOperationIDs.map { $0.sorted() },
            refuseConstrainedMutations: capabilityScope.refuseConstrainedMutations)
    }
    public func invokeForDocument(documentID: String, operationID: String, argumentsJSON: String,
                                  expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        guard documentID == boundDocumentID else {
            return Outcome.denied(reasonCode: "host.document_closed_or_replaced", scope: operationID).jsonText
        }
        return try invoke(operationID: operationID, argumentsJSON: argumentsJSON,
                          expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    public func invokeAuthorizedForDocument(documentID: String, requestJSON: String) throws -> String {
        guard documentID == boundDocumentID else {
            return Outcome.denied(reasonCode: "host.document_closed_or_replaced", scope: documentID).jsonText
        }
        return try invokeAuthorized(requestJSON: requestJSON)
    }
}

extension NativeHostRouterRun: AgentRunBinding {}

private final class EngineAgentRunBinding: AgentRunBinding, Sendable {
    private let engine: Engine
    private let invoker: any NativeHostRunInvoker
    init(engine: Engine, invoker: any NativeHostRunInvoker) {
        self.engine = engine
        self.invoker = invoker
    }
    func capabilitiesJSON() -> String { engine.capabilitiesJson() }
    func describeCapability(id: String) throws -> String { try engine.describeCapability(id: id) }
    func currentRevision() -> UInt64 { engine.revision() }
    func documentID() -> String { invoker.isStopped ? "" : engine.documentId() }
    func stopCommitAdmission() { invoker.stop() }
    func revokeNativePermissions() { invoker.stop() }
    func approve(approvalID: String) throws { try invoker.approve(approvalID: approvalID) }
    func revoke(approvalID: String) { invoker.revoke(approvalID: approvalID) }
    func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try invoker.invoke(operationID: operationID, argumentsJSON: argumentsJSON,
                           expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    func invokeAuthorized(requestJSON: String) throws -> String { try invoker.invokeAuthorized(requestJSON: requestJSON) }
    func invokeForDocument(documentID: String, operationID: String, argumentsJSON: String,
                           expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        guard documentID == invoker.documentID else {
            return Outcome.denied(reasonCode: "host.document_closed_or_replaced", scope: operationID).jsonText
        }
        return try invoke(operationID: operationID, argumentsJSON: argumentsJSON,
                          expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    func invokeAuthorizedForDocument(documentID: String, requestJSON: String) throws -> String {
        guard documentID == invoker.documentID else {
            return Outcome.denied(reasonCode: "host.document_closed_or_replaced", scope: documentID).jsonText
        }
        return try invokeAuthorized(requestJSON: requestJSON)
    }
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
}
