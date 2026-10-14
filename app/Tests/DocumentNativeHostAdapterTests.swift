// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Testing

@MainActor
struct DocumentNativeHostAdapterTests {
    private let type = "com.bettercartography.bcarto.project"
    private func directory() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at:dir,withIntermediateDirectories:true)
        return dir
    }
    private func staged(_ adapter: DocumentNativeHostAdapter, operation: String, arguments: JSONValue = .object([:]), key: String) throws -> NativeHostRequest {
        var text=try adapter.router.invoke(operationID:operation,argumentsJSON:arguments.jsonText,expectedRevision:adapter.router.currentRevision(),idempotencyKey:key)
        if case .needsApproval(let approval,_,_) = Outcome.decode(text) {
            try adapter.router.approve(approvalID:approval)
            struct Request:Encodable {let operation_id:String;let arguments:JSONValue;let expected_revision:UInt64;let idempotency_key:String;let approval_id:String}
            let request=Request(operation_id:operation,arguments:arguments,expected_revision:adapter.router.currentRevision(),idempotency_key:key,approval_id:approval)
            text=try adapter.router.invokeAuthorized(requestJSON:String(decoding:try JSONEncoder().encode(request),as:UTF8.self))
        }
        #expect(Outcome.decode(text).tag == "needs_input")
        return try #require(adapter.router.pendingRequests.first(where:{$0.operationKey==key}))
    }
    @Test func nativeWriterUsesExactBindingAndOwnsItThroughCompletion() throws {
        let engine=Engine();let original=engine.documentId();let revision=engine.revision()
        let binding=NativeDocumentSaveBinding(documentID:original,revision:revision,operation:.saveOperation)
        let ownership=NativeDocumentSaveOwnership()
        #expect(ownership.begin(binding));#expect(!ownership.begin(nil));#expect(!ownership.begin(binding));#expect(!ownership.beginReplacement())
        #expect(try ownership.binding(for:.saveOperation)?.documentID == original)
        #expect(throws:CocoaError.self) { _ = try ownership.binding(for:.autosaveElsewhereOperation) }
        let identities=DocumentIdentitySaves()
        let snapshot=try identities.contents(for:.saveOperation,engine:engine,nativeBinding:binding)
        try engine.newProject(name:"Same revision replacement")
        #expect(engine.revision() == revision);#expect(engine.documentId() != original)
        #expect(throws:EngineError.self) { _ = try identities.contents(for:.saveOperation,engine:engine,nativeBinding:binding) }
        #expect(snapshot.documentId() == original);#expect(snapshot.revision() == revision)
        ownership.finish(native:true);#expect(ownership.begin(nil));#expect(!ownership.begin(binding))
        ownership.finish(native:false);#expect(ownership.beginReplacement());#expect(!ownership.begin(binding));#expect(!ownership.begin(nil))
        ownership.finishReplacement();#expect(ownership.begin(binding));ownership.finish(native:true)
    }
    @Test func nativePickerImportTargetsTheExplicitDocumentWithDuplicateNames() async throws {
        let dir=try directory();defer {try? FileManager.default.removeItem(at:dir)}
        let source=dir.appendingPathComponent("square.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"same"},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#.write(to:source,atomically:true,encoding:.utf8)
        let first=MapDocument();let second=MapDocument();defer{first.close();second.close()}
        try first.engine.newProject(name:"Same map");try second.engine.newProject(name:"Same map")
        let adapter=try first.nativeAgentHost();let target=first.engine.documentId()
        let request=try staged(adapter,operation:"host.file.pick_import",key:"native-import")
        let permission=try #require(adapter.router.authorize(requestID:request.id,decision:.files([source])))
        let text=await adapter.complete(permission:permission)
        #expect(Outcome.decode(text).tag == "success")
        #expect(first.engine.listLayers().count==1);#expect(second.engine.listLayers().isEmpty)
        #expect(first.engine.documentId()==target)
        #expect(first.isDocumentEdited);#expect(first.engine.canUndo())
        let replay=try adapter.router.invoke(operationID:"host.file.pick_import",argumentsJSON:"{}",expectedRevision:request.revision,idempotencyKey:request.operationKey)
        #expect(replay==text);#expect(first.engine.listLayers().count==1)
    }
    @Test func actualSaveAndSaveAsReturnWrittenReceiptsAndPreserveOtherDocuments() async throws {
        let dir=try directory();defer {try? FileManager.default.removeItem(at:dir)}
        let first=MapDocument();let second=MapDocument();defer{first.close();second.close()}
        try first.engine.newProject(name:"Same map");try second.engine.newProject(name:"Same map")
        let other=second.engine.documentId();let initial=first.engine.documentId();let adapter=try first.nativeAgentHost()
        let request=try staged(adapter,operation:"host.document.save",key:"native-save")
        let location=dir.appendingPathComponent("first.bcarto")
        let permission=try #require(adapter.router.authorize(requestID:request.id,decision:.destination(location)))
        let result=try JSONValue.parse(await adapter.complete(permission:permission))
        #expect(result["outcome"]?.stringValue=="success");#expect(result["result"]?["document_id"]?.stringValue==initial)
        #expect(result["result"]?["written_revision"]?.stringValue==String(request.revision))
        let opened=Engine();try opened.openPackage(path:location.path);#expect(opened.documentId()==initial)
        let copy=dir.appendingPathComponent("copy.bcarto")
        let copyRequest=try staged(adapter,operation:"host.document.save_as",key:"native-save-as")
        let copyPermission=try #require(adapter.router.authorize(requestID:copyRequest.id,decision:.destination(copy)))
        let copyResult=try JSONValue.parse(await adapter.complete(permission:copyPermission))
        #expect(copyResult["outcome"]?.stringValue=="success")
        let copied=Engine();try copied.openPackage(path:copy.path)
        #expect(copied.documentId() != initial);#expect(copied.documentId()==first.engine.documentId())
        #expect(copyResult["result"]?["document_id"]?.stringValue==copied.documentId())
        #expect(second.engine.documentId()==other);#expect(second.fileURL==nil)
        let refreshed=try first.nativeAgentHost();#expect(refreshed.router.boundDocumentID==first.engine.documentId())
        #expect(refreshed.router !== adapter.router)
    }
    @Test func stalePermissionCancelledPickerAndDestinationMismatchPublishNothing() async throws {
        let dir=try directory();defer {try? FileManager.default.removeItem(at:dir)}
        let document=MapDocument();defer{document.close()};let adapter=try document.nativeAgentHost()
        let request=try staged(adapter,operation:"host.document.save",key:"stale-save")
        let staleDestination=dir.appendingPathComponent("stale.bcarto")
        let permission=try #require(adapter.router.authorize(requestID:request.id,decision:.destination(staleDestination)))
        _ = try document.engine.setCrs(crs:"EPSG:4326")
        #expect(Outcome.decode(await adapter.complete(permission:permission)).tag == "stale_revision")
        #expect(!FileManager.default.fileExists(atPath:staleDestination.path))
        let cancelled=try staged(adapter,operation:"host.document.save",key:"cancelled-save")
        let cancel=try #require(adapter.router.authorize(requestID:cancelled.id,decision:.cancel))
        #expect(Outcome.decode(await adapter.complete(permission:cancel)).tag == "cancelled")
        let exact=dir.appendingPathComponent("exact.bcarto");let wrong=dir.appendingPathComponent("wrong.bcarto")
        let mismatch=try staged(adapter,operation:"document.package.save",arguments:.object(["path":.string(exact.path)]),key:"mismatched-save")
        let wrongPermission=try #require(adapter.router.authorize(requestID:mismatch.id,decision:.destination(wrong)))
        #expect(Outcome.decode(await adapter.complete(permission:wrongPermission)).tag == "denied")
        #expect(!FileManager.default.fileExists(atPath:wrong.path));#expect(!FileManager.default.fileExists(atPath:exact.path))
    }
    @Test func closeAndReplacementInvalidateTheOldExplicitNativeHost() async throws {
        let document=MapDocument();let adapter=try document.nativeAgentHost()
        let request=try staged(adapter,operation:"host.document.save",key:"closed-save")
        let permission=try #require(adapter.router.authorize(requestID:request.id,decision:.destination(URL(fileURLWithPath:"/tmp/should-not-write-native-closed.bcarto"))))
        document.close()
        #expect(Outcome.decode(await adapter.complete(permission:permission)).tag == "denied")
        #expect(throws:CocoaError.self) { _ = try document.nativeAgentHost() }
        let second=MapDocument();defer{second.close()};let original=try second.nativeAgentHost()
        try second.engine.newProject(name:"Replacement")
        let next=try second.nativeAgentHost()
        #expect(next.router !== original.router);#expect(original.router.documentID().isEmpty)
    }
}
