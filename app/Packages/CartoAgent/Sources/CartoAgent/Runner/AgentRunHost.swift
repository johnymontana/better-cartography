// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine

/// Native host operations, kept outside the model's CapabilityInvoker surface. An
/// approval is granted only from an explicit client decision, never by model output.
public protocol AgentRunHost: CapabilityInvoker {
    func documentID() -> String
    func approve(approvalID: String) throws
    func revoke(approvalID: String)
    func invokeAuthorized(requestJSON: String) throws -> String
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
    public func invokeAuthorized(requestJSON: String) throws -> String { try invokeRequest(requestJson: requestJSON) }
    public func cancel(jobID: String) throws -> Bool { try cancelJob(jobId: jobID) }
}
