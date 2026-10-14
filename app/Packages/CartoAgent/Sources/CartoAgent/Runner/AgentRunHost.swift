// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine

/// Native host operations, kept outside the model's CapabilityInvoker surface. An
/// approval is granted only from an explicit client decision, never by model output.
public protocol AgentRunHost: CapabilityInvoker {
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

public extension AgentRunHost {
    func revokeNativePermissions() {}
}

extension Engine: AgentRunHost {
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
