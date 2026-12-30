// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Synchronization
import Testing

/// A real FFI export is paused at its actual first strip, while its physical
/// lease and private staging directory still belong to the original worker.
private final class NativeOwnerExportBarrier: ExportListener, Sendable {
    private let entered = Mutex(false)
    private let release = DispatchSemaphore(value: 0)
    var reached: Bool { entered.withLock { $0 } }
    func progress(done: UInt32, total: UInt32) -> Bool {
        if done == 1 {
            entered.withLock { $0 = true }
            return release.wait(timeout: .now() + 30) == .success
        }
        return true
    }
    func cancelRequested() -> Bool { false }
    func resume() { release.signal() }
}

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

    /// Inspect the actual controller hierarchy independently of receipt encoding.
    private func views(_ document: MapDocument) throws -> (NSSplitViewItem, NSSplitViewItem, MapCanvasViewController) {
        let window = try #require(document.windowControllers.first?.window)
        let container = try #require(window.contentViewController as? MapShellContainer)
        let shell = container.split
        // #52 wraps the map's center in MapCenterController (map | catalog).
        let center = try #require(shell.splitViewItems[1].viewController as? MapCenterController)
        let content = try #require(center.map as? NSSplitViewController)
        // The HUD sits beside the one live map inside the canvas surface.
        let surface = content.splitViewItems[0].viewController
        let canvases = surface.children.compactMap { $0 as? MapCanvasViewController }
        let canvas = try #require(canvases.first)
        #expect(canvases.count == 1)
        #expect(canvas.view.isDescendant(of: surface.view))
        return (shell.splitViewItems[0], content.splitViewItems[1], canvas)
    }

    private func shellPresentation(_ controller: MapWindowController) -> (Bool, Bool, MapShellOverlay?, MapInspectorTab?) {
        (controller.shellPreferences.sidebarRequested, controller.shellPreferences.inspectorRequested,
         controller.overlay, controller.inspector?.selectedTab)
    }

    @Test func actualViewReceiptsFollowTargetStateAndReplayDoesNotToggleAgain() async throws {
        let first = MapDocument(), second = MapDocument()
        defer { first.close(); second.close() }
        try first.engine.newProject(name: "Same map")
        try second.engine.newProject(name: "Same map")
        first.makeWindowControllers(); second.makeWindowControllers()
        let (_, table, canvas) = try views(first)
        let (otherSidebar, otherTable, otherCanvas) = try views(second)
        let controller = try #require(first.windowControllers.first as? MapWindowController)
        let otherController = try #require(second.windowControllers.first as? MapWindowController)
        let otherPresentation = shellPresentation(otherController)
        let otherInitial = (otherCanvas.labelsMode, otherSidebar.isCollapsed, otherTable.isCollapsed)
        let project = try first.engine.projectJson(), otherProject = try second.engine.projectJson()
        let revision = first.engine.revision(), undo = first.engine.canUndo()
        let adapter = try first.nativeAgentHost(), wrongAdapter = try second.nativeAgentHost()
        let cases: [(String, String, String, () -> Bool)] = [
            ("host.view.toggle_labels_tool", "labels_tool", "active", { canvas.labelsMode }),
            ("host.view.toggle_layers_sidebar", "layers_sidebar", "visible", { controller.isLayersVisible }),
            ("host.view.toggle_attribute_table", "attribute_table", "visible", { !table.isCollapsed }),
        ]
        for (operation, view, field, observed) in cases {
            let initial = observed()
            for attempt in 0..<2 {
                let before = observed()
                let beforePresentation = shellPresentation(controller)
                let request = try staged(adapter, operation: operation, key: "view-\(view)-\(attempt)")
                let permission = try #require(adapter.router.authorize(requestID: request.id, decision: .perform))
                #expect(Outcome.decode(await wrongAdapter.complete(permission: permission)).tag == "denied")
                #expect(observed() == before, "A foreign router cannot consume or act on this permission")
                #expect(shellPresentation(controller) == beforePresentation)
                #expect(shellPresentation(otherController) == otherPresentation)
                let actual = await adapter.complete(permission: permission)
                let receipt = try JSONValue.parse(actual)
                #expect(receipt["outcome"] == .string("success"))
                #expect(observed() != before)
                #expect(receipt["result"] == .object(["view": .string(view), field: .bool(observed())]))
                let settledPresentation = shellPresentation(controller)
                let replay = try adapter.router.invoke(operationID: operation, argumentsJSON: "{}",
                    expectedRevision: request.revision, idempotencyKey: request.operationKey)
                #expect(replay == actual)
                #expect(shellPresentation(controller) == settledPresentation)
                #expect(shellPresentation(otherController) == otherPresentation)
                #expect(observed() != before, "The duplicate key returns the receipt without a second toggle")
                #expect(otherCanvas.labelsMode == otherInitial.0 && otherSidebar.isCollapsed == otherInitial.1
                        && otherTable.isCollapsed == otherInitial.2)
            }
            #expect(observed() == initial)
        }
        #expect(try first.engine.projectJson() == project)
        #expect(try second.engine.projectJson() == otherProject)
        #expect(first.engine.revision() == revision && first.engine.canUndo() == undo)
    }

    @Test(arguments: ["host.view.toggle_labels_tool", "host.view.toggle_layers_sidebar", "host.view.toggle_attribute_table"])
    func staleClosedAndReplacedViewTargetsNeverAct(operation: String) async throws {
        for invalidation in ["stop", "closed", "same-uuid", "different-uuid", "revision"] {
            let document = MapDocument()
            defer { document.close() }
            document.makeWindowControllers()
            let (sidebar, table, canvas) = try views(document)
            let initial = (canvas.labelsMode, sidebar.isCollapsed, table.isCollapsed)
            let controller = try #require(document.windowControllers.first as? MapWindowController)
            let initialPresentation = shellPresentation(controller)
            let adapter = try document.nativeAgentHost()
            let request = try staged(adapter, operation: operation, key: "view-\(invalidation)")
            let permission = try #require(adapter.router.authorize(requestID: request.id, decision: .perform))
            switch invalidation {
            case "stop": adapter.router.revokeNativePermissions()
            case "closed": document.close()
            case "same-uuid": try document.engine.loadProjectJson(json: document.engine.projectJson())
            case "different-uuid": try document.engine.newProject(name: "Replacement")
            default: _ = try document.engine.setCrs(crs: "EPSG:4326")
            }
            let result = Outcome.decode(await adapter.complete(permission: permission))
            #expect(result.tag == "denied" || result.tag == "stale_revision")
            #expect(canvas.labelsMode == initial.0 && sidebar.isCollapsed == initial.1 && table.isCollapsed == initial.2)
            #expect(shellPresentation(controller) == initialPresentation)
        }
    }

    @Test func missingTargetViewReturnsFailureWithoutAStateReceipt() async throws {
        let document = MapDocument()
        defer { document.close() }
        let adapter = try document.nativeAgentHost()
        for operation in ["host.view.toggle_labels_tool", "host.view.toggle_layers_sidebar", "host.view.toggle_attribute_table"] {
            let request = try staged(adapter, operation: operation, key: "absent-\(operation)")
            let permission = try #require(adapter.router.authorize(requestID: request.id, decision: .perform))
            let result = try JSONValue.parse(await adapter.complete(permission: permission))
            #expect(result["outcome"] == .string("failed"))
            #expect(result["result"] == nil)
        }
    }

    @Test func closeWithRunningExportRetiresItsOwnerWithoutTouchingTheOtherMap() async throws {
        let dir = try directory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let source = dir.appending(path: "river.geojson")
        try Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#.utf8).write(to: source)
        let owner = MapDocument(), other = MapDocument()
        let lifetime = owner.engine.documentLifecycleControl()
        defer { if !lifetime.isClosed() { owner.close() }; other.close() }
        _ = try owner.engine.importVector(path: source.path, name: "River")
        owner.engine.setJobJournalDirectory(path: dir.appending(path: "Jobs").path)
        let original = try other.engine.projectJson()
        let chat = owner.chatModel
        let barrier = NativeOwnerExportBarrier()
        let target = dir.appending(path: "export.png")
        let job = try owner.engine.prepareRasterExport(options: RasterExportOptions(
            format: .png, size: .pixels(width: 64, height: 2048, dpi: 72), bits: 8,
            background: nil, worldFile: false, extent: nil))
        let worker = Task.detached { () -> Bool in
            do { _ = try job.run(path: target.path, listener: barrier); return true }
            catch { return false }
        }
        defer { barrier.resume() }
        for _ in 0..<500 where !barrier.reached { try await Task.sleep(for: .milliseconds(10)) }
        try #require(barrier.reached)
        let live = try #require(owner.engine.jobList().first { $0.kind == .export && $0.state == .running })
        owner.close()
        #expect(lifetime.isClosed() && !chat.canSend)
        barrier.resume()
        let published = await worker.value
        let state = owner.engine.jobRecord(jobId: live.id)?.state
        #expect(published == FileManager.default.fileExists(atPath: target.path))
        #expect(published ? state == .completed : state == .cancelled || state == .failed)
        #expect(try other.engine.projectJson() == original)
        #expect(!other.isDocumentEdited && !other.engine.canUndo())
    }

    @Test func actualNativeAdapterCancelsRealFFIExportAndRetainsPhysicalTruth() async throws {
        let dir = try directory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let source = dir.appendingPathComponent("square.geojson")
        try Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#.utf8).write(to: source)
        let owner = MapDocument(), reader = MapDocument(), wrong = MapDocument()
        defer { owner.close(); reader.close(); wrong.close() }
        _ = try owner.engine.importVector(path: source.path, name: "Square")
        let journal = dir.appendingPathComponent("Jobs").path
        owner.engine.setJobJournalDirectory(path: journal)
        try reader.engine.loadProjectJson(json: owner.engine.projectJson())
        reader.engine.setJobJournalDirectory(path: journal)
        let original = try reader.engine.projectJson(), revision = reader.engine.revision()
        let undo = reader.engine.canUndo()
        let barrier = NativeOwnerExportBarrier()
        let target = dir.appendingPathComponent("output.png")
        let previous = Data("previous destination generation".utf8)
        try previous.write(to: target)
        let job = try owner.engine.prepareRasterExport(options: RasterExportOptions(
            format: .png, size: .pixels(width: 64, height: 2048, dpi: 72), bits: 8,
            background: nil, worldFile: false, extent: nil))
        let worker = Task.detached { () -> Bool in
            do { _ = try job.run(path: target.path, listener: barrier); return true }
            catch { return false }
        }
        defer { barrier.resume() }
        for _ in 0..<500 {
            if barrier.reached { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(barrier.reached, "actual first strip is held, without blocking MainActor")
        let live = try #require(owner.engine.jobList().first { $0.kind == .export && $0.state == .running })
        let adapter = try reader.nativeAgentHost(), foreign = try wrong.nativeAgentHost()
        let request = try staged(adapter, operation: "job.owner.cancel",
            arguments: .object(["job_id": .string(live.id)]), key: "native-real-export")
        let permission = try #require(adapter.router.authorize(requestID: request.id, decision: .perform))
        #expect(Outcome.decode(await foreign.complete(permission: permission)).tag == "denied")
        #expect(owner.engine.jobRecord(jobId: live.id)?.state == .running)
        let actual = await adapter.complete(permission: permission)
        let receipt = try JSONValue.parse(actual)
        #expect(receipt["outcome"] == .string("success"))
        #expect(receipt["result"]?["acknowledged"] == .bool(true))
        #expect(receipt["result"]?["state"] == .string("cancelling"))
        #expect(receipt["result"]?["physical_completion"] == .string("pending"))
        #expect(receipt["result"]?["target"]?["document_id"] == .string(owner.engine.documentId()))
        #expect(owner.engine.jobRecord(jobId: live.id)?.state == .cancelling)
        #expect(try Data(contentsOf: target) == previous)
        let replay = try adapter.router.invoke(operationID: request.operationID,
            argumentsJSON: request.arguments.jsonText, expectedRevision: request.revision,
            idempotencyKey: request.operationKey)
        #expect(replay == actual, "same key retains actual receipt without another cancellation")
        barrier.resume()
        #expect(await worker.value == false)
        #expect(owner.engine.jobRecord(jobId: live.id)?.state == .cancelled)
        #expect(try Data(contentsOf: target) == previous)
        #expect(try !FileManager.default.contentsOfDirectory(atPath: dir.path).contains { $0.hasPrefix(".carto-export-") })
        let terminal = try staged(adapter, operation: "job.owner.cancel",
            arguments: .object(["job_id": .string(live.id)]), key: "native-real-settled")
        let terminalPermission = try #require(adapter.router.authorize(requestID: terminal.id, decision: .perform))
        let settled = try JSONValue.parse(await adapter.complete(permission: terminalPermission))
        #expect(settled["result"]?["acknowledged"] == .bool(false))
        #expect(settled["result"]?["state"] == .string("cancelled"))
        #expect(settled["result"]?["physical_completion"] == .string("settled"))
        #expect(try reader.engine.projectJson() == original)
        #expect(reader.engine.revision() == revision && reader.engine.canUndo() == undo)
    }
}
