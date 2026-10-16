// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import UniformTypeIdentifiers

struct NativeDocumentSaveReceipt: Sendable {
    let documentID: String
    let revision: UInt64
    let path: String
}

/// A native adapter belongs to one actual document. It never looks up the key
/// window, front document or responder chain to find a model call's target.
@MainActor
final class DocumentNativeHostAdapter {
    private weak var document: MapDocument?
    let router: NativeHostRouter
    private let historyAdapter: HistoryHostAdapter
    private var closed = false

    convenience init(document: MapDocument) throws {
        self.init(document: document, router: try NativeHostRouter(engine: document.engine,
            modelAdapter: ModelHostAdapter(management: AgentResources.modelManagement()),
            historyService: document.conversationSession.service))
    }
    /// The router may be prepared on a worker before this UI adapter is adopted.
    init(document: MapDocument, router: NativeHostRouter) {
        self.document = document
        self.router = router
        historyAdapter = HistoryHostAdapter(documentID: router.boundDocumentID, service: document.conversationSession.service)
    }
    func close() { closed = true; router.close() }

    /// Called by the native client after it displays the pending tool question.
    /// Pickers/unsaved decisions happen before #329 admits any external effect.
    func permission(requestID: UUID) -> NativeHostPermission? {
        guard let request = router.pendingRequests.first(where: { $0.id == requestID }),
              let document, current(document, request) else { return nil }
        let decision: NativeHostDecision
        switch request.operationID {
        case "agent.history.export", "agent.diagnostics.export":
            let panel = NSSavePanel()
            panel.title = request.operationID == "agent.history.export" ? "Export Conversation History" : "Export Conversation Diagnostics"
            if let path = request.arguments["path"]?.stringValue {
                let destination = URL(fileURLWithPath: path)
                panel.directoryURL = destination.deletingLastPathComponent()
                panel.nameFieldStringValue = destination.lastPathComponent
            }
            decision = panel.runModal() == .OK ? panel.url.map(NativeHostDecision.destination) ?? .cancel : .cancel
        case "host.file.pick_import", "host.file.pick_symbol", "host.document.open":
            let panel = NSOpenPanel()
            panel.title = request.operationID == "host.document.open" ? "Open Map" : request.operationID == "host.file.pick_symbol" ? "Import Symbol" : "Import Data"
            panel.allowsMultipleSelection = request.operationID != "host.document.open"
            panel.canChooseDirectories = request.operationID == "host.document.open"
            if request.operationID == "host.document.open" { panel.allowedContentTypes = [.bcartoProject] }
            if request.operationID == "host.file.pick_symbol" { panel.allowedContentTypes = [.svg, .png] }
            decision = panel.runModal() == .OK ? .files(panel.urls) : .cancel
        case "host.document.save", "host.document.save_as", "document.package.save":
            let proposed = request.arguments["path"]?.stringValue.map { URL(fileURLWithPath: $0) }
            if request.operationID != "host.document.save_as", let destination = proposed ?? document.fileURL {
                decision = confirm("Save “\(document.displayName ?? "Map")” to \(destination.path)?", button: "Save") ? .destination(destination) : .cancel
            } else {
                decision = saveDestination(document).map(NativeHostDecision.destination) ?? .cancel
            }
        case "host.document.close":
            if document.isDocumentEdited {
                let alert = NSAlert(); alert.messageText = "Save changes to “\(document.displayName ?? "Map")” before closing?"
                alert.addButton(withTitle: "Save"); alert.addButton(withTitle: "Discard and Close"); alert.addButton(withTitle: "Cancel")
                switch alert.runModal() {
                case .alertFirstButtonReturn: decision = (document.fileURL ?? saveDestination(document)).map(NativeHostDecision.saveThenClose) ?? .cancel
                case .alertSecondButtonReturn: decision = .discardUnsavedWork
                default: decision = .cancel
                }
            } else { decision = .perform }
        case "host.document.revert":
            guard let saved = document.fileURL else { return nil }
            decision = confirm("Reload “\(document.displayName ?? "Map")” from \(saved.path) and discard its unsaved edits?", button: "Revert") ? .revertFrom(saved) : .cancel
        case "document.package.open", "document.project.open_blank":
            let destination = request.arguments["path"]?.stringValue ?? request.arguments["package_path"]?.stringValue
            let detail = destination.map { " Destination: \($0)." } ?? ""
            decision = confirm("Replace “\(document.displayName ?? "Map")” and discard its unsaved edits?\(detail)", button: "Replace") ? .discardUnsavedWork : .cancel
        case "job.owner.cancel":
            guard let jobID = request.arguments["job_id"]?.stringValue else { return nil }
            decision = confirm("Ask job \(jobID) to stop for “\(document.displayName ?? "Map")”? Files already written will remain.", button: "Request Stop") ? .perform : .cancel
        default:
            decision = confirm("Allow \(request.operationID) for “\(document.displayName ?? "Map")”?", button: "Continue") ? .perform : .cancel
        }
        guard current(document, request) else { return nil }
        return router.authorize(requestID: request.id, decision: decision)
    }

    /// #329 admits this call with its immutable run/document/key, then awaits the
    /// actual callback. Closing/Stop revokes later admissions but cannot erase an
    /// already issued NSDocument write's completion.
    func complete(permission: NativeHostPermission) async -> String {
        await router.completeAsync(permission: permission) { [weak self] request, decision, handle in
            guard let self else { return .denied(reason: "host.document_closed") }
            return await self.perform(request: request, decision: decision, handle: handle)
        }
    }

    private func current(_ document: MapDocument, _ request: NativeHostRequest) -> Bool {
        !closed && document.engine.documentId() == request.documentID && document.engine.revision() == request.revision
    }
    private func perform(request: NativeHostRequest, decision: NativeHostDecision, handle: NativeHostEffectHandle) async -> NativeHostResult {
        guard let document, current(document, request) else { return .denied(reason: "host.document_closed_or_changed") }
        // No editor preflight may silently commit a new revision after admission.
        if document.pendingEdits.hasPendingEdits || document.terrainEdits.hasPendingEdits {
            return .denied(reason: "host.finish_pending_edits_first")
        }
        let replacing = ["host.document.revert","document.package.open","document.project.open_blank"].contains(request.operationID)
        if replacing, !document.beginNativeDocumentReplacement() { return .denied(reason:"host.native_save_in_flight") }
        defer { if replacing { document.finishNativeDocumentReplacement() } }
        do {
            let issuance: NativeHostEffectHandle?
            if ["host.file.pick_import", "host.file.pick_symbol"].contains(request.operationID) { issuance = nil }
            else { issuance = try await handle.prepareEffect(key: "primary") }
            switch request.operationID {
            case "job.owner.cancel":
                guard decision == .perform, let issuance else { return .denied(reason: "host.cancellation_decision_required") }
                // Target preparation, final one-use claim and native transport
                // run off MainActor/Session. The callback retains actual facts
                // after issuance, including unknown acknowledgement/settlement.
                return .engineOutcome(await issuance.cancelOwnerJob())
            case "agent.history.export", "agent.diagnostics.export":
                guard case .destination(let destination) = decision, let issuance else {
                    return .denied(reason: "host.destination_decision_required")
                }
                let history = historyAdapter
                return try await Task.detached {
                    try history.completeExport(request: request, destination: destination,
                        admitPublication: { issuance.beginEffect() })
                }.value
            case "host.document.open_blank":
                guard issuance?.beginEffect() == true else { return .cancelled }
                let created = try NSDocumentController.shared.makeUntitledDocument(ofType: "com.bettercartography.bcarto.project")
                NSDocumentController.shared.addDocument(created)
                created.makeWindowControllers(); created.showWindows()
                guard let map = created as? MapDocument else { return .failed(message: "The native controller created an unsupported document type") }
                return .completed(result: .object(["document_id":.string(map.engine.documentId())]), summary: "Opened a new map window")
            case "host.document.open":
                guard case .files(let files) = decision, files.count == 1, let file = files.first else { return .denied(reason: "host.file_decision_required") }
                guard issuance?.beginEffect() == true else { return .cancelled }
                return await withCheckedContinuation { continuation in
                    NSDocumentController.shared.openDocument(withContentsOf: file, display: true) { opened, alreadyOpen, error in
                        if let error { continuation.resume(returning: .failed(message: error.localizedDescription)) }
                        else if let map = opened as? MapDocument {
                            continuation.resume(returning: .completed(result: .object(["document_id":.string(map.engine.documentId()),"already_open":.bool(alreadyOpen)]), summary: "Opened selected map package"))
                        } else { continuation.resume(returning: .failed(message: "The native controller returned no map document")) }
                    }
                }
            case "host.document.save", "host.document.save_as", "document.package.save":
                guard case .destination(let destination) = decision else { return .denied(reason: "host.destination_decision_required") }
                if let exact = request.arguments["path"]?.stringValue, exact != destination.path { return .denied(reason: "host.destination_mismatch") }
                let operation: NSDocument.SaveOperationType = request.operationID == "host.document.save_as" ? .saveAsOperation : .saveOperation
                let saveIssue: NativeHostEffectHandle
                switch try await handle.prepareSaveEffect(key:"save",destination:destination.path) {
                case .existingOutcome(let text): return .engineOutcome(text)
                case .prepared(let prepared): saveIssue=prepared
                }
                guard saveIssue.beginEffect() else { return .engineOutcome(await saveIssue.finishSave(result:nil,diagnostic:"Stop or a changed target prevented native save issuance")) }
                return await save(document, request:request, destination: destination, operation: operation, issuance:saveIssue)
            case "host.document.close":
                if case .saveThenClose(let destination) = decision {
                    let saveIssue: NativeHostEffectHandle
                    switch try await handle.prepareSaveEffect(key:"save",destination:destination.path) {
                    case .existingOutcome(let text): return .engineOutcome(text)
                    case .prepared(let prepared): saveIssue=prepared
                    }
                    guard saveIssue.beginEffect() else { return .engineOutcome(await saveIssue.finishSave(result:nil,diagnostic:"Stop prevented native save issuance")) }
                    let saved = await save(document, request:request, destination: destination, operation: document.fileURL == nil ? .saveAsOperation : .saveOperation, issuance:saveIssue)
                    guard case .completed(let receipt, _) = saved else { return saved }
                    if document.isDocumentEdited || receipt["document_id"]?.stringValue != document.engine.documentId() || receipt["written_revision"]?.stringValue != String(document.engine.revision()) {
                        return .completed(result: .object(["saved":.bool(true),"closed":.bool(false),"path":.string(destination.path)]), summary: "Saved package; newer unsaved edits kept the document open")
                    }
                } else if document.isDocumentEdited && decision != .discardUnsavedWork {
                    return .denied(reason: "host.unsaved_decision_required")
                }
                guard !hasLiveJobs(document) else { return .denied(reason: "host.jobs_not_quiescent") }
                let closeIssue = try? await handle.prepareEffect(key: "close")
                guard closeIssue?.beginEffect() == true else { return .completed(result:.object(["closed":.bool(false)]),summary:"Stop kept the target document open; any completed save remains written") }
                let lifecycle=document.engine.documentLifecycleControl()
                guard closeIssue?.closeDocument(control:lifecycle) == true else {return .completed(result:.object(["closed":.bool(false)]),summary:"Changed native target stayed open; any completed save remains written")}
                document.close(using:lifecycle)
                return .completed(result: .object(["closed":.bool(true)]), summary: "Closed the target map document")
            case "host.document.revert":
                guard case .revertFrom(let file) = decision, document.fileURL == file else { return .denied(reason: "host.saved_package_and_discard_decision_required") }
                guard let issuance, issuance.beginEffect() else { return .cancelled }
                let text = try await issuance.applyDocumentEffect(path: file.path)
                guard case .success = Outcome.decode(text) else { return .engineOutcome(text) }
                document.conversationSession.documentOpened(documentID:document.engine.documentId(),revision:document.engine.revision(),packagePath:file.path)
                document.documentModelDidRead();document.discardPendingDocumentEdits();document.undoManager?.removeAllActions();document.changed()
                document.updateChangeCount(.changeCleared)
                return .engineOutcome(text)
            case "document.package.open":
                guard decision == .discardUnsavedWork, let path = request.arguments["path"]?.stringValue, path.hasPrefix("/") else { return .denied(reason: "host.package_decision_required") }
                let file = URL(fileURLWithPath:path)
                guard let issuance, issuance.beginEffect() else { return .cancelled }
                let text = try await issuance.applyDocumentEffect()
                guard case .success = Outcome.decode(text) else { return .engineOutcome(text) }
                document.conversationSession.documentOpened(documentID:document.engine.documentId(),revision:document.engine.revision(),packagePath:path)
                document.documentModelDidRead()
                document.discardPendingDocumentEdits(); document.fileURL = file; document.undoManager?.removeAllActions(); document.changed()
                return .engineOutcome(text)
            case "document.project.open_blank":
                guard decision == .discardUnsavedWork else { return .denied(reason: "host.unsaved_decision_required") }
                guard let issuance else { return .cancelled }
                guard issuance.beginEffect() else {
                    if request.arguments["package_path"]?.stringValue != nil { return .engineOutcome(await issuance.finishSave(result:nil,diagnostic:"Stop prevented initial package issuance")) }
                    return .cancelled
                }
                let text = try await issuance.applyDocumentEffect()
                switch Outcome.decode(text) {
                case .success(_, let result, let summary):
                    document.discardPendingDocumentEdits();document.undoManager?.removeAllActions()
                    document.fileURL = request.arguments["package_path"]?.stringValue.map { URL(fileURLWithPath:$0) }
                    document.documentModelDidRead();document.changed()
                    if document.fileURL == nil { document.markDocumentNonUndoableChange() }
                    return .completed(result:result,summary:summary)
                default: return .engineOutcome(text)
                }
            case "host.file.pick_import", "host.file.pick_symbol":
                guard case .files(let files) = decision else { return .denied(reason: "host.file_decision_required") }
                var results:[JSONValue] = [];var expected=request.revision
                for (index,file) in files.enumerated() {
                    let operation = request.operationID == "host.file.pick_symbol" ? "asset.file.import" : "data.file.import"
                    let arguments=JSONValue.object(["path":.string(file.path)]).jsonText
                    let key="\(request.operationKey):file:\(index)"
                    var text=try await handle.invokeChild(operationID:operation,argumentsJSON:arguments,expectedRevision:expected,idempotencyKey:key)
                    if case .needsApproval(let approval,_,_) = Outcome.decode(text) {
                        // The concrete file was selected by the actual native
                        // user, so approve precisely this native-built child.
                        do {
                        try await handle.approveChild(approvalID:approval)
                        struct Approved:Encodable { let operation_id:String;let arguments:JSONValue;let expected_revision:UInt64;let idempotency_key:String;let approval_id:String }
                        let approved=Approved(operation_id:operation,arguments:.object(["path":.string(file.path)]),expected_revision:expected,idempotency_key:key,approval_id:approval)
                        text=try await handle.invokeAuthorizedChild(requestJSON:String(decoding:try JSONEncoder().encode(approved),as:UTF8.self))
                        await handle.revokeChild(approvalID:approval)
                        } catch {
                            await handle.revokeChild(approvalID:approval)
                            results.append(.object(["outcome":.string("failed"),"message":.string(error.localizedDescription)]))
                            return .completed(result:.object(["outcomes":.array(results),"complete":.bool(false)]),summary:"The native child did not complete; earlier actual imports remain recorded")
                        }
                    }
                    results.append(try JSONValue.parse(text))
                    guard case .success(let revision,let childResult,_) = Outcome.decode(text) else {
                        return .completed(result:.object(["outcomes":.array(results),"complete":.bool(false)]),summary:"Import stopped at an actual non-success outcome; earlier imported files remain")
                    }
                    if operation == "data.file.import", childResult["existing"]?.boolValue == true,
                       let layer = childResult["layer_id"]?.stringValue,
                       !document.engine.listLayers().contains(where: { $0.id == layer }) {
                        return .completed(result:.object(["outcomes":.array(results),"complete":.bool(false)]),summary:"The recorded import no longer has a layer in this document; no file was imported again")
                    }
                    if operation == "asset.file.import" { document.markDocumentNonUndoableChange() }
                    expected=revision
                    document.changed()
                }
                return .completed(result:.object(["outcomes":.array(results),"complete":.bool(true)]),summary:"Imported the selected files")
            case "host.clipboard.set_svg":
                let size=document.state.canvasSize
                let options=SvgOptions(precision:2,unit:.px,illustrator:false,linkPrefix:nil,outlineText:false,extent:nil)
                let rendered=try await Task.detached { [engine=document.engine] in
                    try engine.renderSvg(width:UInt32(max(1,size.width.rounded())),height:UInt32(max(1,size.height.rounded())),options:options).svg
                }.value
                guard current(document, request) else { return .denied(reason:"host.document_closed_or_changed") }
                let copyIssue = try await handle.prepareEffect(key: "clipboard")
                guard copyIssue.beginEffect() else { return .cancelled }
                let svg=ExportOptions.pasteboardSvg(rendered);let board=NSPasteboard.general
                board.clearContents()
                let image=board.setData(Data(svg.utf8),forType:NSPasteboard.PasteboardType(UTType.svg.identifier));let text=board.setString(svg,forType:.string)
                return image && text ? .completed(result:.object(["copied":.bool(true)]),summary:"Copied target view as SVG") : .failed(message:"The pasteboard refused the SVG data")
            case "host.view.toggle_labels_tool", "host.view.toggle_layers_sidebar", "host.view.toggle_attribute_table":
                guard issuance?.beginEffect() == true else { return .cancelled }
                guard let controller=document.windowControllers.compactMap({$0 as? MapWindowController}).first,
                      let receipt=controller.performNativeViewAction(request.operationID) else { return .failed(message:"The target document has no corresponding native view") }
                return .completed(result:receipt.result,summary:receipt.summary)
            case "host.projection_picker.open":
                guard document.windowForSheet?.contentViewController != nil else { return .failed(message:"The target document has no projection picker presenter") }
                guard issuance?.beginEffect() == true else { return .cancelled }
                document.chooseProjection(nil)
                return .completed(result:.object(["opened":.bool(true)]),summary:"Opened projection picker for target map")
            case "host.selection.set":
                let layers = request.arguments["layer_ids"]?.arrayValue.map { Set($0.compactMap(\.stringValue)) } ?? document.state.selectedLayerIDs
                let featureIDs = request.arguments["feature_ids"]?.arrayValue.map { Set($0.compactMap { value -> Int64? in if case .integer(let id)=value { return id };return nil }) } ?? document.state.selectedFeatureIDs
                let featureLayer = request.arguments["feature_ids"] != nil ? layers.sorted().first : document.state.selectedFeatureLayerID.flatMap { layers.contains($0) ? $0 : nil }
                let existing = HostContextSync.payload(state:document.state,engine:document.engine)
                let payload = HostContextPayload(documentID:request.documentID,revision:request.revision,selectedLayerIDs:layers.sorted(),selectedFeatureIDs:featureLayer.map { layer in featureIDs.sorted().map { .init(layerID:layer,featureID:$0) } } ?? [],selectedLabelIDs:existing.selectedLabelIDs,viewExtent:existing.viewExtent,canvasSize:existing.canvasSize)
                guard let issuance, issuance.beginEffect() else { return .cancelled }
                let text = try await issuance.setHostContext(json:payload.json())
                guard case .success = Outcome.decode(text) else { return .engineOutcome(text) }
                guard current(document,request) else { return .denied(reason:"host.document_closed_or_changed") }
                document.state.selectedLayerIDs=layers;document.state.selectedFeatureIDs=featureLayer == nil ? [] : featureIDs;document.state.selectedFeatureLayerID=featureLayer
                return .engineOutcome(text)
            default: return .denied(reason:"host.native_adapter_unavailable")
            }
        } catch { return .failed(message:error.localizedDescription) }
    }

    private func hasLiveJobs(_ document: MapDocument) -> Bool {
        document.engine.jobList().contains { [.queued,.running,.cancelling].contains($0.state) }
    }
    private func save(_ document: MapDocument, request: NativeHostRequest, destination: URL, operation: NSDocument.SaveOperationType, issuance:NativeHostEffectHandle?) async -> NativeHostResult {
        guard let issuance else { return .denied(reason:"host.native_writer_proof_required") }
        let actual:NativeHostResult = await withCheckedContinuation { continuation in
            document.saveWithReceipt(to:destination,ofType:"com.bettercartography.bcarto.project",for:operation,nativeBinding:.init(documentID:request.documentID,revision:request.revision,operation:operation,prepareIssued:{ try issuance.preparePackageWrite() })) { receipt, error in
                if let error { continuation.resume(returning:.failed(message:error.localizedDescription)) }
                else if let receipt {
                    struct Saved: Encodable { let path: String; let saved = true; let document_id: String; let written_revision: String }
                    let saved = Saved(path: receipt.path, document_id: receipt.documentID, written_revision: String(receipt.revision))
                    do {
                        let value = try JSONValue.parse(String(decoding: try JSONEncoder().encode(saved), as: UTF8.self))
                        continuation.resume(returning:.completed(result:value,summary:"Saved the target package through NSDocument"))
                    } catch { continuation.resume(returning:.failed(message:"The save completed but its written receipt could not be encoded")) }
                } else { continuation.resume(returning:.failed(message:"The native save callback has no written document receipt; do not retry blindly")) }
            }
        }
        switch actual {
        case .completed(let result,_):
            let evidence = await issuance.finishSave(result:result,diagnostic:nil)
            guard case .success = Outcome.decode(evidence) else { return .engineOutcome(evidence) }
            return actual
        case .failed(let message): return .engineOutcome(await issuance.finishSave(result:nil,diagnostic:message))
        case .denied(let reason): return .engineOutcome(await issuance.finishSave(result:nil,diagnostic:reason))
        case .cancelled: return .engineOutcome(await issuance.finishSave(result:nil,diagnostic:"Native callback reported cancellation after issuance"))
        case .engineOutcome(let text): return .engineOutcome(await issuance.finishSave(result:nil,diagnostic:text))
        }
    }
    private func saveDestination(_ document: MapDocument) -> URL? {
        let panel=NSSavePanel();panel.allowedContentTypes=[.bcartoProject];panel.nameFieldStringValue=document.displayName ?? "Map.bcarto"
        return panel.runModal() == .OK ? panel.url : nil
    }
    private func confirm(_ text:String,button:String) -> Bool {
        let alert=NSAlert();alert.messageText=text;alert.addButton(withTitle:button);alert.addButton(withTitle:"Cancel")
        return alert.runModal() == .alertFirstButtonReturn
    }
}
