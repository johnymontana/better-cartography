// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation
import Synchronization
import Testing

private final class ScriptedNativeEngine: NativeHostEngine, @unchecked Sendable {
    struct State {
        var document = "document-a"
        var revision: UInt64 = 7
        var requests: [String] = []
        var direct = 0
        var revoked: [String] = []
        var runCancelled: [String] = []
        var genericCancelled: [String] = []
        var preparationHook: (@Sendable () -> Void)?
    }
    let state = Mutex(State())
    func beginNativeAgentRun(documentID: String) throws -> any NativeHostRunInvoker { ScriptedNativeRun(engine:self,documentID:documentID) }
    func capabilitiesJson() -> String {
        """
        {"operations":[{"id":"host.file.pick_import","version":1,"domain":"host","kind":"action","summary":"Choose files","availability":{"state":"host-only"},"effect":"host_mediated","arguments":[],"result":{"type":"object"}},{"id":"layer.tree.list","version":1,"domain":"layer","kind":"inspect","summary":"List layers","availability":{"state":"implemented"},"effect":"inspect","arguments":[],"result":{"type":"object"}}]}
        """
    }
    func describeCapability(id: String) throws -> String { "{}" }
    func documentId() -> String { state.withLock { $0.document } }
    func revision() -> UInt64 { state.withLock { $0.revision } }
    func invokeAgentForDocument(documentId: String, operationId: String, argumentsJson: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        guard documentId == self.documentId() else { return "{\"outcome\":\"denied\",\"reason_code\":\"host.document_closed_or_replaced\",\"scope\":\"test\"}" };state.withLock { $0.direct += 1 }; return "{\"outcome\":\"success\",\"revision\":7,\"result\":[],\"summary\":\"Direct domain result\"}"
    }
    func invokeAgentRequestForDocument(documentId: String, requestJson: String) throws -> String { try invokeAgentForDocument(documentId:documentId,operationId:"",argumentsJson:"{}",expectedRevision:nil,idempotencyKey:nil) }
    func prepareNativeHostRequestForDocument(documentId: String, requestJson: String) throws -> String {
        guard documentId == self.documentId() else { return "{\"outcome\":{\"outcome\":\"denied\",\"reason_code\":\"host.document_closed_or_replaced\",\"scope\":\"test\"}}" };state.withLock { $0.requests.append(requestJson) }
        let hook = state.withLock { $0.preparationHook }
        hook?()
        let request = try JSONValue.parse(requestJson)
        if request["operation_id"]?.stringValue == "capability.registry.run" {
            return "{\"outcome\":{\"outcome\":\"denied\",\"reason_code\":\"native.not_host_only\",\"scope\":\"layer.tree.list\"}}"
        }
        struct Request: Codable { let operation_id:String;let arguments:JSONValue?;let expected_revision:UInt64?;let idempotency_key:String?;let approval_id:String? }
        struct Wire: Encodable { let document_id: String; let revision: UInt64; let request: Request; let outcome: JSONValue }
        let exact=try JSONDecoder().decode(Request.self,from:Data(requestJson.utf8))
        let wire=Wire(document_id:self.documentId(),revision:revision(),request:exact,outcome:.object(["outcome":.string("needs_input"),"field":.string("native_host_action"),"question":.string("Choose files")]))
        return String(decoding:try JSONEncoder().encode(wire),as:UTF8.self)
    }
    func grantApproval(approvalId: String) throws -> String { "{}" }
    func revokeApproval(approvalId: String) -> Bool { state.withLock { $0.revoked.append(approvalId) }; return true }
    func cancelJob(jobId: String) throws -> Bool { state.withLock { $0.genericCancelled.append(jobId) }; return false }
}

private final class ScriptedNativeRun: NativeHostRunInvoker, Sendable {
    let engine: ScriptedNativeEngine
    let documentID: String
    let stopped = Mutex(false)
    init(engine: ScriptedNativeEngine, documentID: String) { self.engine=engine;self.documentID=documentID }
    var isStopped: Bool { stopped.withLock { $0 } }
    func stop() { stopped.withLock { $0=true } }
    func invalidateDocument() { stop() }
    func cancel(jobID:String) throws -> Bool { engine.state.withLock { $0.runCancelled.append("\(documentID):\(jobID)") }; return true }
    func invoke(operationID:String,argumentsJSON:String,expectedRevision:UInt64?,idempotencyKey:String?) throws -> String {
        if isStopped { return "{\"outcome\":\"cancelled\",\"job_id\":null}" }
        return try engine.invokeAgentForDocument(documentId:documentID,operationId:operationID,argumentsJson:argumentsJSON,expectedRevision:expectedRevision,idempotencyKey:idempotencyKey)
    }
    func invokeAuthorized(requestJSON:String) throws -> String { try engine.invokeAgentRequestForDocument(documentId:documentID,requestJson:requestJSON) }
    func prepareNativeHostRequest(requestJSON:String) throws -> String { try engine.prepareNativeHostRequestForDocument(documentId:documentID,requestJson:requestJSON) }
    func prepareEffect(requestJSON:String,effectKey:String) throws -> any NativeHostEffectClaim { ScriptedNativeClaim(run:self,revision:engine.revision()) }
    func prepareSaveEffect(requestJSON:String,effectKey:String,destination:String) throws -> NativeHostSavePreparation { .prepared(ScriptedNativeClaim(run:self,revision:engine.revision())) }
    func approve(approvalID:String) throws { _ = try engine.grantApproval(approvalId:approvalID) }
    func revoke(approvalID:String) { _ = engine.revokeApproval(approvalId:approvalID) }
    func authorizeUserConstraintRequest(requestJSON:String,userEventID:Int64) throws -> String { throw CocoaError(.coderInvalidValue) }
    func authorizeHostContextRequest(requestJSON:String) throws -> String { throw CocoaError(.coderInvalidValue) }
}
private final class ScriptedNativeClaim: NativeHostEffectClaim, Sendable {
    let run: ScriptedNativeRun
    let revision: UInt64
    let issued=Mutex(false)
    init(run:ScriptedNativeRun,revision:UInt64) { self.run=run;self.revision=revision }
    func claim() -> NativeEffectAdmission {
        if run.isStopped { return .stopped }
        if run.engine.documentId() != run.documentID { return .replaced }
        if run.engine.revision() != revision { return .staleRevision(expected:revision,actual:run.engine.revision()) }
        return issued.withLock { if $0 { return .alreadyIssued };$0=true;return .issued }
    }
    func closeDocument(control:DocumentLifecycleControl)->NativeEffectAdmission { .replaced }
    func applyDocumentEffect(path:String?) throws -> String { throw CocoaError(.coderInvalidValue) }
    func setHostContext(json:String) throws -> String { throw CocoaError(.coderInvalidValue) }
    func preparePackageWrite() throws -> PreparedPackageContents { throw CocoaError(.coderInvalidValue) }
    func finishSave(result:JSONValue?,diagnostic:String?)->String { "{}" }
}

struct NativeHostRouterTests {
    private func staged(_ router: NativeHostRouter, key: String = "run:tool:1") throws -> NativeHostRequest {
        let outcome=try router.invoke(operationID:"host.file.pick_import",argumentsJSON:"{}",expectedRevision:router.currentRevision(),idempotencyKey:key)
        #expect(try JSONValue.parse(outcome)["outcome"]?.stringValue == "needs_input")
        return try #require(router.pendingRequests.first(where: { $0.operationKey == key }))
    }
    @Test func permissionIsOneUseAndCompletedRetryReturnsRealOutcome() throws {
        let engine=ScriptedNativeEngine();let router=try NativeHostRouter(engine:engine);let request=try staged(router)
        let permission=try #require(router.authorize(requestID:request.id,decision:.files([URL(fileURLWithPath:"/tmp/chosen.geojson")])))
        let count=Mutex(0)
        let result=router.complete(permission:permission) { actual,decision in
            #expect(actual.operationKey == "run:tool:1");#expect(actual.documentID == "document-a")
            #expect(decision == .files([URL(fileURLWithPath:"/tmp/chosen.geojson")]))
            count.withLock { $0 += 1 };engine.state.withLock { $0.revision = 8 }
            return .completed(result:.object(["layer_id":.string("actual-layer")]),summary:"Imported chosen file")
        }
        #expect(try JSONValue.parse(result)["result"]?["layer_id"]?.stringValue == "actual-layer")
        #expect(router.complete(permission:permission) { _,_ in count.withLock { $0 += 1 };return .failed(message:"duplicate") }.contains("host.permission_consumed"))
        let replay=try router.invoke(operationID:"host.file.pick_import",argumentsJSON:"{}",expectedRevision:7,idempotencyKey:"run:tool:1")
        #expect(replay == result);#expect(count.withLock { $0 } == 1);#expect(router.pendingRequests.isEmpty)
        #expect(try router.invoke(operationID:"host.file.pick_import",argumentsJSON:"{\"path\":\"changed\"}",expectedRevision:7,idempotencyKey:"run:tool:1").contains("host.operation_key_mismatch"))
    }
    @Test func revisionReplacementCloseAndOtherRouterInvalidatePermissions() throws {
        for change in ["revision","document","close","router"] {
            let engine=ScriptedNativeEngine();let router=try NativeHostRouter(engine:engine);let request=try staged(router)
            let permission=try #require(router.authorize(requestID:request.id,decision:.perform));let count=Mutex(0)
            let receiver:NativeHostRouter
            switch change {
            case "revision":engine.state.withLock { $0.revision += 1 };receiver=router
            case "document":engine.state.withLock { $0.document = "document-b" };receiver=router
            case "close":router.close();receiver=router
            default:receiver=try NativeHostRouter(engine:engine)
            }
            let result=receiver.complete(permission:permission) { _,_ in count.withLock { $0 += 1 };return .completed(result:.null,summary:"wrong") }
            #expect(count.withLock { $0 } == 0);#expect(try JSONValue.parse(result)["outcome"]?.stringValue != "success")
        }
    }
    @Test func pickerCancellationAndRemoteURLCannotPerformEffect() throws {
        let engine=ScriptedNativeEngine();let router=try NativeHostRouter(engine:engine);let request=try staged(router)
        #expect(router.authorize(requestID:request.id,decision:.files([])) == nil)
        #expect(router.authorize(requestID:request.id,decision:.destination(try #require(URL(string:"https://example.com/out")))) == nil)
        let permission=try #require(router.authorize(requestID:request.id,decision:.cancel))
        let result=router.complete(permission:permission) { _,_ in Issue.record("Cancelled picker executed an effect");return .failed(message:"wrong") }
        #expect(try JSONValue.parse(result)["outcome"]?.stringValue == "cancelled")
    }
    @Test func concurrentCompletionAdmitsOnlyOneEffect() async throws {
        let engine=ScriptedNativeEngine();let router=try NativeHostRouter(engine:engine);let request=try staged(router)
        let permission=try #require(router.authorize(requestID:request.id,decision:.perform));let count=Mutex(0)
        await withTaskGroup(of:Void.self) { group in
            for _ in 0..<8 { group.addTask { _ = router.complete(permission:permission) { _,_ in count.withLock { $0 += 1 };return .completed(result:.null,summary:"one") } } }
        }
        #expect(count.withLock { $0 } == 1)
    }
    @Test func asyncCompletionReportsActualWriteEvenWhenClosedInFlight() async throws {
        let engine=ScriptedNativeEngine();let router=try NativeHostRouter(engine:engine);let request=try staged(router)
        let permission=try #require(router.authorize(requestID:request.id,decision:.perform))
        let result=await router.completeAsync(permission:permission) { _,_,handle in
            let issued = try await handle.prepareEffect(key:"actual")
            #expect(issued.beginEffect())
            router.close()
            await Task.yield()
            return .completed(result:.object(["written":.bool(true)]),summary:"Actual callback confirms save")
        }
        #expect(try JSONValue.parse(result)["outcome"]?.stringValue == "success")
        #expect(try JSONValue.parse(result)["result"]?["written"]?.boolValue == true)
        #expect(router.documentID().isEmpty)
    }
    @Test func stopDuringPreparationCannotMintALateNativePermission() throws {
        let engine=ScriptedNativeEngine();let router=try NativeHostRouter(engine:engine)
        engine.state.withLock { $0.preparationHook = { router.revokeNativePermissions() } }
        let outcome=try router.invoke(operationID:"host.file.pick_import",argumentsJSON:"{}",expectedRevision:7,idempotencyKey:"preparing-at-stop")
        #expect(outcome.contains("host.native_permission_revoked"));#expect(router.pendingRequests.isEmpty)
        engine.state.withLock { $0.preparationHook = nil }
    }
    @Test func stopRevokesQueuedAndRemainingBatchClaimsButKeepsActualCallback() async throws {
        let engine=ScriptedNativeEngine();let router=try NativeHostRouter(engine:engine)
        let late=try staged(router,key:"picker-was-open-at-stop")
        router.revokeNativePermissions()
        #expect(router.authorize(requestID:late.id,decision:.perform) == nil)
        #expect(try router.invoke(operationID:"host.file.pick_import",argumentsJSON:"{}",expectedRevision:7,idempotencyKey:late.operationKey).contains("host.native_permission_revoked"))
        let queued=try staged(router,key:"queued-before-stop")
        let permission=try #require(router.authorize(requestID:queued.id,decision:.perform))
        let result=await router.completeAsync(permission:permission) { _,_,handle in
            router.revokeNativePermissions()
            #expect(!handle.beginEffect())
            return .cancelled
        }
        #expect(Outcome.decode(result).tag == "cancelled")
        let batch=try staged(router,key:"issued-batch")
        let next=try #require(router.authorize(requestID:batch.id,decision:.perform))
        let actual=await router.completeAsync(permission:next) { _,_,handle in
            let issued = try await handle.prepareEffect(key:"actual")
            #expect(issued.beginEffect())
            router.revokeNativePermissions()
            let remaining = try await handle.prepareEffect(key:"remaining")
            #expect(!remaining.beginEffect())
            return .completed(result:.object(["written":.bool(true),"remaining":.bool(false)]),summary:"First issued callback completed; Stop blocked the next batch action")
        }
        #expect(Outcome.decode(actual).tag == "success")
        #expect(try JSONValue.parse(actual)["result"]?["written"]?.boolValue == true)
    }
    @Test func manualEditAndReplacementDuringCallbackDoNotRetargetActualEvidence() async throws {
        for replace in [false,true] {
            let engine=ScriptedNativeEngine();let router=try NativeHostRouter(engine:engine)
            let request=try staged(router);let permission=try #require(router.authorize(requestID:request.id,decision:.perform))
            let result=await router.completeAsync(permission:permission) { original,_,handle in
                #expect(original.documentID == "document-a");#expect(original.revision == 7)
                let issued = try await handle.prepareEffect(key:"actual")
            #expect(issued.beginEffect())
                engine.state.withLock { if replace { $0.document="document-b" };$0.revision=8 }
                return .completed(result:.object(["document_id":.string(original.documentID),"written_revision":.string(String(original.revision))]),summary:"Actual callback identifies the original write")
            }
            let evidence=try JSONValue.parse(result)
            #expect(evidence["result"]?["document_id"]?.stringValue == "document-a")
            #expect(evidence["result"]?["written_revision"]?.stringValue == "7")
            #expect(evidence["revision"] == .integer(replace ? 7 : 8))
            // Completion is authoritative, but its old permission is never a
            // new admission against the changed revision or replacement.
            #expect(Outcome.decode(router.complete(permission:permission) { _,_ in Issue.record("Stale completion was retried");return .cancelled }).tag == "denied")
        }
    }
    @Test func domainAndRegistryFallbackUseAtomicAgentForwarding() throws {
        let engine=ScriptedNativeEngine();let router=try NativeHostRouter(engine:engine)
        _ = try router.invoke(operationID:"layer.tree.list",argumentsJSON:"{}",expectedRevision:7,idempotencyKey:"domain")
        _ = try router.invoke(operationID:"capability.registry.run",argumentsJSON:"{\"id\":\"layer.tree.list\"}",expectedRevision:7,idempotencyKey:"wrapped")
        #expect(engine.state.withLock { $0.direct } == 2)
        router.close()
        #expect(try router.invokeAuthorized(requestJSON:"{}").contains("host.document_closed_or_replaced"))
        #expect(engine.state.withLock { $0.direct } == 2)
    }
    @Test func nativeRevisionWireKeepsUInt64Exact() throws {
        let engine=ScriptedNativeEngine();engine.state.withLock { $0.revision = UInt64.max }
        let router=try NativeHostRouter(engine:engine);_ = try staged(router)
        struct Revision:Decodable { let expected_revision:UInt64 }
        let text=try #require(engine.state.withLock { $0.requests.last })
        #expect(try JSONDecoder().decode(Revision.self,from:Data(text.utf8)).expected_revision == UInt64.max)
    }
    @Test func capturedRunCancellationNeverRoutesToAReplacementEngine() throws {
        let engine = ScriptedNativeEngine()
        let router = try NativeHostRouter(engine: engine)
        let run = try router.bindAgentRun(documentID: "document-a")
        run.stopCommitAdmission()
        engine.state.withLock { $0.document = "document-b" }
        #expect(try run.cancel(jobID: "old-owned-job"))
        #expect(engine.state.withLock { $0.runCancelled } == ["document-a:old-owned-job"])
        #expect(engine.state.withLock { $0.genericCancelled }.isEmpty)
    }

    @Test func aScopedClientCannotSilentlyBorrowALegacyFullBinding() throws {
        let router = try NativeHostRouter(engine: ScriptedNativeEngine())
        #expect(throws: CocoaError.self) {
            _ = try router.bindAgentRun(documentID: "document-a", allowedOperationIDs: ["layer.tree.list"], refuseConstrainedMutations: true)
        }
    }

    @Test func scopedRunStopNeverRevokesAnotherRunsPickerOrChildAuthority() async throws {
        let engine=ScriptedNativeEngine();let router=try NativeHostRouter(engine:engine);let stopped=try router.bindAgentRun(documentID:"document-a");let live=try router.bindAgentRun(documentID:"document-a")
        _ = try stopped.invoke(operationID:"host.file.pick_import",argumentsJSON:"{}",expectedRevision:7,idempotencyKey:"stopped-run")
        _ = try live.invoke(operationID:"host.file.pick_import",argumentsJSON:"{}",expectedRevision:7,idempotencyKey:"live-run")
        let lost=try #require(router.pendingRequests.first(where:{$0.operationKey=="stopped-run"}));let pending=try #require(router.pendingRequests.first(where:{$0.operationKey=="live-run"}));
        stopped.stopCommitAdmission();#expect(router.authorize(requestID:lost.id,decision:.perform)==nil)
        let permission=try #require(router.authorize(requestID:pending.id,decision:.perform));
        let actual=await router.completeAsync(permission:permission) {_,_,handle in let issued=try await handle.prepareEffect(key:"actual");#expect(issued.beginEffect());return .completed(result:.null,summary:"Other run remains admitted") }
        #expect(Outcome.decode(actual).tag=="success");#expect(Outcome.decode(try stopped.invoke(operationID:"layer.tree.list",argumentsJSON:"{}",expectedRevision:7,idempotencyKey:"stopped-child")).tag=="cancelled")
    }
    @Test func scopedStopDuringPreparationCannotPublishALatePickerEntry() throws {
        let engine=ScriptedNativeEngine();let router=try NativeHostRouter(engine:engine);let run=try router.bindAgentRun(documentID:"document-a")
        engine.state.withLock { $0.preparationHook={run.stopCommitAdmission()} }
        let result=try run.invoke(operationID:"host.file.pick_import",argumentsJSON:"{}",expectedRevision:7,idempotencyKey:"late-scoped-picker")
        #expect(result.contains("host.native_permission_revoked"));#expect(router.pendingRequests.isEmpty)
    }

}
