// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// The client-selected tool boundary follows the originating Rust control.
/// Neither an SDK call nor a saved replay can expand it. Trusted host context
/// carries a private, freshly minted exact lease, separate from model calls.
final class ScopedAgentRunBinding: AgentRunBinding, Sendable {
    private let binding: any AgentRunBinding
    private let boundDocumentID: String
    let scope: AgentCapabilityScope
    private let hostContextReceipts = Mutex<Set<String>>([])

    init(_ binding: any AgentRunBinding, documentID: String, scope: AgentCapabilityScope) {
        self.binding = binding
        boundDocumentID = documentID
        self.scope = scope
    }

    // The monitor filters this immutable metadata on its dedicated worker before
    // exposing it to ToolBridge. Keeping errors there preserves strict decoding.
    func capabilitiesJSON() -> String { binding.capabilitiesJSON() }
    func describeCapability(id: String) throws -> String {
        if let refusal = scope.refusal(for: id) { return refusal.jsonText }
        return try binding.describeCapability(id: id)
    }
    func currentRevision() -> UInt64 { binding.currentRevision() }
    func documentID() -> String { binding.documentID() }
    func stopCommitAdmission() { binding.stopCommitAdmission() }
    func revokeNativePermissions() { binding.revokeNativePermissions() }
    func approve(approvalID: String) throws { try binding.approve(approvalID: approvalID) }
    func revoke(approvalID: String) {
        hostContextReceipts.withLock { _ = $0.remove(approvalID) }
        binding.revoke(approvalID: approvalID)
    }
    func cancel(jobID: String) throws -> Bool { try binding.cancel(jobID: jobID) }
    func restoreConstraintFacts(json: String, expectedRevision: UInt64) throws -> String? {
        try binding.restoreConstraintFacts(json: json, expectedRevision: expectedRevision)
    }

    func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try invokeForDocument(documentID: boundDocumentID, operationID: operationID,
                              argumentsJSON: argumentsJSON, expectedRevision: expectedRevision,
                              idempotencyKey: idempotencyKey)
    }

    func invokeForDocument(documentID: String, operationID: String, argumentsJSON: String,
                           expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        if let refusal = scope.refusal(for: operationID) { return refusal.jsonText }
        if operationID == "capability.registry.describe",
           let target = try? JSONValue.parse(argumentsJSON)["id"]?.stringValue,
           let refusal = scope.refusal(for: target) { return refusal.jsonText }
        let raw = try binding.invokeForDocument(documentID: documentID, operationID: operationID,
                                               argumentsJSON: argumentsJSON, expectedRevision: expectedRevision,
                                               idempotencyKey: idempotencyKey)
        return try filtered(raw, operationID: operationID)
    }

    func invokeAuthorized(requestJSON: String) throws -> String {
        try invokeAuthorizedForDocument(documentID: boundDocumentID, requestJSON: requestJSON)
    }

    func invokeAuthorizedForDocument(documentID: String, requestJSON: String) throws -> String {
        let request = try JSONValue.parse(requestJSON)
        guard let operationID = request["operation_id"]?.stringValue else {
            return Outcome.validationError([ValidationProblem(path: "/operation_id", code: "missing_required",
                message: "An authorized request needs its original operation ID.")]).jsonText
        }
        let trustedContext = operationID == "host.context.set"
            && request["approval_id"]?.stringValue.map { id in
                hostContextReceipts.withLock { $0.remove(id) != nil }
            } == true
        if !trustedContext, let refusal = scope.refusal(for: operationID) { return refusal.jsonText }
        if operationID == "capability.registry.describe",
           let target = request["arguments"]?["id"]?.stringValue,
           let refusal = scope.refusal(for: target) { return refusal.jsonText }
        let raw = try binding.invokeAuthorizedForDocument(documentID: documentID, requestJSON: requestJSON)
        return try filtered(raw, operationID: operationID)
    }

    private func filtered(_ raw: String, operationID: String) throws -> String {
        guard !scope.isFull, operationID == "capability.registry.list" else { return raw }
        return try scope.filteredRegistryListOutcome(Outcome.decode(raw)).jsonText
    }

    func authorizeUserConstraintRequest(requestJSON: String, userEventID: Int64) throws -> String {
        let request = try JSONValue.parse(requestJSON)
        guard let id = request["operation_id"]?.stringValue, scope.allows(id) else {
            throw ProviderError.generationFailed("Constraints are outside this client’s selected tool scope.")
        }
        return try binding.authorizeUserConstraintRequest(requestJSON: requestJSON, userEventID: userEventID)
    }

    func authorizeHostContextRequest(requestJSON: String) throws -> String {
        let request = try JSONValue.parse(requestJSON)
        guard request["operation_id"]?.stringValue == "host.context.set" else {
            throw ProviderError.generationFailed("Trusted host context covers only host.context.set.")
        }
        let receipt = try binding.authorizeHostContextRequest(requestJSON: requestJSON)
        let value = try JSONValue.parse(receipt)
        guard let id = value["approval_id"]?.stringValue, !id.isEmpty else {
            throw ProviderError.generationFailed("The host context authorizer did not return an exact receipt.")
        }
        hostContextReceipts.withLock { _ = $0.insert(id) }
        return receipt
    }
}
