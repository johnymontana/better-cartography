// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// A host-created run binding. Neither this object nor its authority is Codable,
/// a model argument, or a conversation fact. Native adapters keep the binding
/// with the exact pending request so child calls cannot borrow a later run.
public protocol NativeHostRunInvoker: Sendable {
    var documentID: String { get }
    var isStopped: Bool { get }
    /// Immediate commit revocation; never acquire Engine.session here.
    func stop()
    func invalidateDocument()
    /// Actual cancellation on this run's owned registry, including after Stop.
    func cancel(jobID: String) throws -> Bool
    func invoke(operationID: String, argumentsJSON: String,
                expectedRevision: UInt64?, idempotencyKey: String?) throws -> String
    func invokeAuthorized(requestJSON: String) throws -> String
    /// Attest only a fresh durable host user event, never restored facts.
    func authorizeUserConstraintRequest(requestJSON: String, userEventID: Int64) throws -> String
    /// Mint one exact trusted-built context request for this immutable run.
    func authorizeHostContextRequest(requestJSON: String) throws -> String
    func restoreConstraintFacts(json: String, expectedRevision: UInt64) throws -> String?
    func prepareNativeHostRequest(requestJSON: String) throws -> String
    /// Prepare off MainActor. The proof's claim takes only tiny admission locks.
    func prepareEffect(requestJSON: String, effectKey: String) throws -> any NativeHostEffectClaim
    func prepareSaveEffect(requestJSON:String,effectKey:String,destination:String) throws -> NativeHostSavePreparation
    func prepareModelVerification(requestJSON: String, cancellation: any ModelVerificationCancellation) throws -> ModelVerificationPreparation
    func approve(approvalID: String) throws
    /// Removes only this binding's unused approval, including after Stop.
    func revoke(approvalID: String)
}

public extension NativeHostRunInvoker {
    func prepareModelVerification(requestJSON: String, cancellation: any ModelVerificationCancellation) throws -> ModelVerificationPreparation {
        throw CocoaError(.featureUnsupported)
    }

    /// Legacy test hosts cannot assert that facts were restored. Production
    /// native and headless bindings implement the actual controlled engine path.
    func restoreConstraintFacts(json: String, expectedRevision: UInt64) throws -> String? { nil }
}

public enum NativeHostSavePreparation: Sendable {
    case prepared(any NativeHostEffectClaim)
    case existingOutcome(String)
}

public protocol NativeHostEffectClaim: Sendable {
    func claim() -> NativeEffectAdmission
    func closeDocument(control:DocumentLifecycleControl)->NativeEffectAdmission
    func applyDocumentEffect(path: String?) throws -> String
    func setHostContext(json: String) throws -> String
    func preparePackageWrite() throws -> PreparedPackageContents
    func finishSave(result:JSONValue?,diagnostic:String?)->String
    /// Off MainActor: resolve and cancel only the captured exact native target.
    func cancelOwnerJob() -> String
}

public extension NativeHostEffectClaim {
    func cancelOwnerJob() -> String { #"{"outcome":"unavailable","state":"native_owner_cancellation_unavailable"}"# }
}

private struct EngineNativeEffectClaim: NativeHostEffectClaim {
    let engine: Engine
    let proof: NativeEffectProof
    func claim() -> NativeEffectAdmission { proof.claim() }
    func closeDocument(control:DocumentLifecycleControl)->NativeEffectAdmission {proof.closeDocument(control:control)}
    func applyDocumentEffect(path: String?) throws -> String { try engine.applyNativeDocumentEffect(proof: proof, path: path) }
    func setHostContext(json: String) throws -> String { try engine.setNativeHostContextForEffect(proof: proof, json: json) }
    func preparePackageWrite() throws -> PreparedPackageContents { try engine.preparePackageWriteForNativeEffect(proof:proof) }
    func finishSave(result:JSONValue?,diagnostic:String?)->String { proof.finishNativeSave(resultJson:result?.jsonText,diagnostic:diagnostic) }
    func cancelOwnerJob() -> String { proof.cancelOwnerJob() }
}

public extension Engine {
    /// Called by the runner's private host factory for a fresh explicit run.
    func beginNativeAgentRun(documentID: String) throws -> any NativeHostRunInvoker {
        EngineNativeHostRunInvoker(engine: self, control: try beginAgentRun(documentId: documentID))
    }

    /// The originating trusted client supplies its immutable tool subset once.
    /// The engine rechecks it and actual constraints on every controlled dispatch.
    func beginNativeAgentRun(documentID: String, allowedOperationIDs: [String]?,
                             refuseConstrainedMutations: Bool) throws -> any NativeHostRunInvoker {
        EngineNativeHostRunInvoker(engine: self, control: try beginAgentRunScoped(
            documentId: documentID, allowedOperationIds: allowedOperationIDs,
            refuseConstrainedMutations: refuseConstrainedMutations))
    }
}

private final class EngineNativeHostRunInvoker: NativeHostRunInvoker, Sendable {
    private let engine: Engine
    private let control: AgentRunControl
    init(engine: Engine, control: AgentRunControl) {
        self.engine = engine
        self.control = control
    }
    var documentID: String { control.documentId() }
    var isStopped: Bool { control.isStopped() }
    func cancel(jobID: String) throws -> Bool { try control.cancelJob(jobId: jobID) }
    func invalidateDocument() { control.invalidateDocument() }
    func stop() {
        guard control.stop() else { return }
        let engine = engine, control = control
        // Cleanup may wait for an entered Rust call. Stop acknowledgement and
        // commit revocation have already completed without that engine lock.
        DispatchQueue.global(qos: .utility).async {
            _ = engine.revokeAgentApprovals(control: control)
        }
    }
    func invoke(operationID: String, argumentsJSON: String,
                expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try engine.invokeAgentControlled(control: control, operationId: operationID,
                                         argumentsJson: argumentsJSON, expectedRevision: expectedRevision,
                                         idempotencyKey: idempotencyKey)
    }
    func invokeAuthorized(requestJSON: String) throws -> String {
        try engine.invokeAgentRequestControlled(control: control, requestJson: requestJSON)
    }
    func authorizeUserConstraintRequest(requestJSON: String, userEventID: Int64) throws -> String {
        try engine.authorizeAgentUserConstraintRequest(control: control, requestJson: requestJSON,
                                                      userEventId: userEventID)
    }
    func authorizeHostContextRequest(requestJSON: String) throws -> String {
        try engine.authorizeAgentHostContextRequest(control: control, requestJson: requestJSON)
    }
    func restoreConstraintFacts(json: String, expectedRevision: UInt64) throws -> String? {
        try engine.restoreAgentConstraintFacts(control: control, factsJson: json, expectedRevision: expectedRevision)
    }
    func prepareNativeHostRequest(requestJSON: String) throws -> String {
        try engine.prepareNativeHostRequestControlled(control: control, requestJson: requestJSON)
    }
    func prepareEffect(requestJSON: String, effectKey: String) throws -> any NativeHostEffectClaim {
        EngineNativeEffectClaim(engine:engine,proof:try engine.prepareNativeEffect(control: control, requestJson: requestJSON, effectKey: effectKey))
    }
    func prepareSaveEffect(requestJSON:String,effectKey:String,destination:String) throws -> NativeHostSavePreparation {
        switch try engine.prepareNativeSaveEffect(control:control,requestJson:requestJSON,effectKey:effectKey,destination:destination) {
        case .prepared(let proof): return .prepared(EngineNativeEffectClaim(engine:engine,proof:proof))
        case .existing(let outcomeJSON): return .existingOutcome(outcomeJSON)
        }
    }
    func prepareModelVerification(requestJSON: String, cancellation: any ModelVerificationCancellation) throws -> ModelVerificationPreparation {
        try engine.prepareModelVerification(control: control, requestJson: requestJSON, cancellation: cancellation)
    }
    func approve(approvalID: String) throws {
        _ = try engine.grantAgentApproval(control: control, approvalId: approvalID)
    }
    func revoke(approvalID: String) {
        _ = engine.revokeAgentApproval(control: control, approvalId: approvalID)
    }
}
