// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Testing

@MainActor
struct NativeDocumentHistoryTests {
    private func fixture() throws -> (MapDocument, LayerSummary, URL) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let source = directory.appendingPathComponent("line.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#.write(to: source, atomically: true, encoding: .utf8)
        let document = MapDocument()
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        document.importFile(at: source)
        manager.endUndoGrouping()
        return (document, try #require(document.engine.listLayers().first), directory)
    }

    private func opacity(_ document: MapDocument, layer: String) throws -> Float {
        try #require(document.engine.listLayers().first(where: { $0.id == layer })?.opacity)
    }

    private func agentOpacity(_ document: MapDocument, layer: String, opacity: Double, key: String) throws -> Outcome {
        let engine = document.engine
        let control = try engine.beginAgentRunScoped(documentId: engine.documentId(),
            allowedOperationIds: ["layer.opacity.set"], refuseConstrainedMutations: true)
        defer { control.stop() }
        let arguments = JSONValue.object(["layer_id": .string(layer), "opacity": .number(opacity)])
        return Outcome.decode(try engine.invokeAgentControlled(control: control, operationId: "layer.opacity.set",
            argumentsJson: arguments.jsonText, expectedRevision: engine.revision(), idempotencyKey: key))
    }

    private func manualOpacity(_ document: MapDocument, layer: String, opacity: Double) throws {
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping()
        #expect(document.performEngineEdit("Native opacity") { try $0.setLayerOpacity(id: layer, opacity: Float(opacity)) })
        manager.endUndoGrouping()
    }

    @Test func studioHistorySeparatesWhoChangedWhichLayerFromTheTranscript() throws {
        let (document, layer, directory) = try fixture()
        let other = MapDocument()
        defer { document.close(); other.close(); try? FileManager.default.removeItem(at: directory) }
        let manager = try #require(document.undoManager)
        try manualOpacity(document, layer: layer.id, opacity: 0.9)
        #expect(try agentOpacity(document, layer: layer.id, opacity: 0.4, key: "studio-opacity").tag == "success")
        document.consumeNativeHistory()
        let history = document.inspectorHistory
        let applied = try #require(history.rows.last)
        #expect(applied.actor == "Assistant" && applied.action == "Applied")
        // A direct controlled capability is not a tagged transaction.
        // The operation must be the receipt label, never an inferred ID.
        #expect(applied.operationID == nil && applied.label == "Change opacity")
        #expect(applied.targets.map(\.name) == [layer.name])
        #expect(applied.targets.first?.id == layer.id)
        #expect(history.rows.dropLast().last?.actor == "You")
        #expect(other.inspectorHistory.rows.isEmpty)
        manager.undo()
        document.consumeNativeHistory()
        #expect(history.rows.last?.action == "Undid")
        #expect(history.rows.last?.actor == "You")
        #expect(history.rows.last?.targets.map(\.id) == applied.targets.map(\.id))
        manager.redo()
        document.consumeNativeHistory()
        #expect(history.rows.last?.action == "Redid")
        #expect(history.rows.last?.revision == document.engine.revision())
        history.reset()
        #expect(history.rows.isEmpty && manager.canUndo)
    }

    @Test func studioHistoryFreezesOnlyTheMatchingReleaseAndName() throws {
        let (doc, layer, directory) = try fixture()
        defer { doc.close(); try? FileManager.default.removeItem(at: directory) }
        func snapshot(_ name: String, _ release: String) -> LayerSummary {
            var row = layer
            row.name = name
            row.source = LayerSourceSummary(providerId: "usgs", providerName: "USGS", datasetId: "hydro",
                releaseId: release, retrievedOn: "2026-01-01", feedExpiresAt: nil,
                attribution: nil, completeness: "complete")
            return row
        }
        let before = snapshot("River", "A")
        let after = snapshot("Rivers", "B")
        let receipt = NativeHistoryReceipt(documentId: "map", incarnationId: "session", sequence: 1,
            revision: 7, origin: .manual, kind: .apply, label: "Refresh layer", operationId: nil,
            document: [], layers: [.init(id: layer.id, revision: 7, facets: [.data])],
            stackChange: .added, stepId: nil, undoDepth: 1, redoDepth: 0, integrityFailure: false)
        let history = MapHistoryPresentation()
        history.append(receipt, layers: [before])
        history.resolve(revision: 6, layers: [before])
        #expect(history.rows.first?.targets.first?.source == nil)
        history.resolve(revision: 7, layers: [after])
        history.resolve(revision: 8, layers: [before])
        let retained = try #require(history.rows.first?.targets.first)
        #expect(retained.name == "Rivers" && retained.source == "USGS · B")
        history.reset()
        history.append(receipt, layers: [])
        history.resolve(revision: 7, layers: [after])
        history.resolve(revision: 8, layers: [before])
        #expect(history.rows.first?.targets.first == retained)
        history.reset()
        history.append(receipt, layers: [before])
        history.resolve(revision: 8, layers: [after])
        #expect(history.rows.first?.targets.first?.source == nil)
    }

    @Test func studioHistoryBoundsSessionAndNeverMislabelsMissingTargets() throws {
        let history = MapHistoryPresentation()
        for sequence in 1...201 {
            let receipt = NativeHistoryReceipt(documentId: "first", incarnationId: "session",
                sequence: UInt64(sequence), revision: UInt64(sequence), origin: .cli, kind: .apply,
                label: "Change style", operationId: nil, document: [],
                layers: [.init(id: "gone", revision: 7, facets: [.style])], stackChange: .added,
                stepId: nil, undoDepth: 0, redoDepth: 0, integrityFailure: false)
            history.append(receipt, layers: [])
            history.append(receipt, layers: [])
        }
        #expect(history.rows.count == 200 && history.rows.first?.revision == 2)
        #expect(history.rows.last?.actor == "CLI")
        #expect(history.rows.last?.targets.first?.name == "Unavailable layer")
        #expect(history.rows.last?.operationID == nil)
    }

    @Test func nativeAgentNativeEditsHaveThreeChronologicalUndoUnitsAndActualDirtyState() throws {
        let (document, layer, directory) = try fixture()
        let other = MapDocument()
        defer { document.close(); other.close(); try? FileManager.default.removeItem(at: directory) }
        try manualOpacity(document, layer: layer.id, opacity: 0.9)
        #expect(try agentOpacity(document, layer: layer.id, opacity: 0.4, key: "agent-middle").tag == "success")
        // Native begin drains actual prior agent receipts before opening a group.
        try manualOpacity(document, layer: layer.id, opacity: 0.7)
        let manager = try #require(document.undoManager)
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 0.4)
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 0.9)
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 1)
        manager.redo()
        #expect(try opacity(document, layer: layer.id) == 0.9)
        manager.redo()
        #expect(try opacity(document, layer: layer.id) == 0.4)
        manager.redo()
        #expect(try opacity(document, layer: layer.id) == 0.7)
        #expect(document.isDocumentEdited)
        #expect(other.engine.listLayers().isEmpty)
        #expect(!other.isDocumentEdited)
    }

    @Test func consecutiveAgentReceiptsKeepSeparateUndoUnitsWithinOneAppKitEvent() throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = true
        // Do not yield to AppKit between commits. A single tool sequence
        // can publish multiple results before the next user event.
        for (value, key) in [(0.8, "first-opacity"), (0.4, "second-opacity")] {
            let result = try agentOpacity(document, layer: layer.id, opacity: value, key: key)
            #expect(result.tag == "success")
            document.consumeNativeHistory()
            #expect(manager.groupingLevel == 0)
            #expect(manager.groupsByEvent)
        }
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 0.8)
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 1)
        manager.redo()
        #expect(try opacity(document, layer: layer.id) == 0.8)
        manager.redo()
        #expect(try opacity(document, layer: layer.id) == 0.4)
    }

    @Test func immediateUndoAndRedoAdoptAnActualBackgroundAgentCommitBeforeChoosingATarget() throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try manualOpacity(document, layer: layer.id, opacity: 0.9)
        let engine = document.engine
        let manager = try #require(document.undoManager)
        func background(_ opacity: Double, key: String) throws {
            let control = try engine.beginAgentRunScoped(documentId: engine.documentId(),
                allowedOperationIds: ["layer.opacity.set"], refuseConstrainedMutations: true)
            defer { _ = control.stop() }
            let revision = engine.revision()
            let arguments = JSONValue.object(["layer_id": .string(layer.id), "opacity": .number(opacity)]).jsonText
            let completion = DispatchSemaphore(value: 0)
            let result = NativeBackgroundAgentResult()
            DispatchQueue.global(qos: .userInitiated).async {
                defer { completion.signal() }
                result.store(Result { try engine.invokeAgentControlled(control: control,
                    operationId: "layer.opacity.set", argumentsJson: arguments,
                    expectedRevision: revision, idempotencyKey: key) })
            }
            #expect(completion.wait(timeout: .now() + 5) == .success)
            #expect(Outcome.decode(try result.get()).tag == "success")
        }
        // Deliberately keep MainActor occupied until the real worker returns:
        // no queued UI consume can run before either native Undo/Redo call.
        try background(0.4, key: "background-before-immediate-undo")
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 0.9)
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 1)
        manager.redo()
        #expect(try opacity(document, layer: layer.id) == 0.9)
        try background(0.2, key: "background-invalidates-immediate-redo")
        let revision = engine.revision()
        manager.redo()
        #expect(engine.revision() == revision)
        #expect(try opacity(document, layer: layer.id) == 0.2)
        #expect(!manager.canRedo)
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 0.9)
    }

    @Test func callerOwnedGroupSurvivesSaveAsAndRefusesARevisedAgentUntilActualGroupEnd() throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping()
        #expect(document.performEngineEdit("Grouped native opacity") { try $0.setLayerOpacity(id: layer.id, opacity: 0.8) })
        let captured = document.engine.documentLifecycleControl()
        let oldAdmission = try captured.beginNativeEdit()
        let copy = try document.engine.preparePackageWrite().withNewDocumentIdentity()
        let path = directory.appendingPathComponent("copy.bcarto")
        try DocumentPackageIO.write(contents: copy, to: path, original: nil)
        #expect(document.engine.adoptDocumentIdentity(contents: copy))
        let adopted = document.engine.documentLifecycleControl()
        #expect(captured.incarnationId() != adopted.incarnationId())
        #expect(captured.sharesHistoryWith(other: adopted))
        #expect(manager.groupingLevel == 1)
        let before = document.engine.revision()
        #expect(try agentOpacity(document, layer: layer.id, opacity: 0.2, key: "during-saved-group").tag == "failed")
        #expect(document.engine.revision() == before)
        #expect(try opacity(document, layer: layer.id) == 0.8)
        // The old command authority never migrates with ordering ownership.
        #expect(oldAdmission.takePriorReceipts().allSatisfy { $0.incarnationId == captured.incarnationId() })
        oldAdmission.finish()
        manager.endUndoGrouping()
        #expect(try agentOpacity(document, layer: layer.id, opacity: 0.2, key: "after-saved-group").tag == "success")
        document.consumeNativeHistory()
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 0.8)
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 1)
    }

    @Test func pendingAgentReceiptMigratesOnlyAcrossActualRetainedHistory() throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        #expect(try agentOpacity(document, layer: layer.id, opacity: 0.3, key: "pending-before-save-as").tag == "success")
        // No await/explicit native consume occurs before actual identity adoption.
        let old = document.engine.documentLifecycleControl()
        let copy = try document.engine.preparePackageWrite().withNewDocumentIdentity()
        let path = directory.appendingPathComponent("pending-copy.bcarto")
        try DocumentPackageIO.write(contents: copy, to: path, original: nil)
        #expect(document.engine.adoptDocumentIdentity(contents: copy))
        #expect(old.sharesHistoryWith(other: document.engine.documentLifecycleControl()))
        document.consumeNativeHistory()
        let manager = try #require(document.undoManager)
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 1)
        manager.redo()
        #expect(try opacity(document, layer: layer.id) == 0.3)
        #expect(document.isDocumentEdited)
    }

    @Test func aReadInsideAnOpenCallerGroupKeepsFreshAgentPublicationExcludedUntilEnd() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let location = directory.appendingPathComponent("original.bcarto")
        try DocumentPackageIO.write(contents: document.engine.preparePackageWrite(), to: location, original: nil)
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping()
        #expect(document.performEngineEdit("Old grouped opacity") { try $0.setLayerOpacity(id: layer.id, opacity: 0.8) })
        let previous = document.engine.documentLifecycleControl()
        try document.read(from: location, ofType: "com.bettercartography.bcarto.project")
        let current = document.engine.documentLifecycleControl()
        #expect(!previous.sharesHistoryWith(other: current))
        #expect(manager.groupingLevel == 1)
        let revision = document.engine.revision()
        #expect(try agentOpacity(document, layer: layer.id, opacity: 0.2, key: "during-read-group").tag == "failed")
        #expect(document.engine.revision() == revision)
        #expect(try opacity(document, layer: layer.id) == 1)
        #expect(!document.isDocumentEdited)
        manager.endUndoGrouping()
        #expect(try agentOpacity(document, layer: layer.id, opacity: 0.2, key: "after-read-group").tag == "success")
        document.consumeNativeHistory()
        // The read's queued MainActor cleanup must remove only old-History
        // targets, never this newly registered current-History agent unit.
        for _ in 0..<10 { await Task.yield() }
        #expect(manager.canUndo)
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 1)
    }

    @Test func readCleanupFollowsRetainedHistorySaveAsWithoutLeavingOldNativeActions() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let original = directory.appendingPathComponent("before-read.bcarto")
        try DocumentPackageIO.write(contents: document.engine.preparePackageWrite(), to: original, original: nil)
        try document.read(from: original, ofType: "com.bettercartography.bcarto.project")
        let readHistory = document.engine.documentLifecycleControl()
        #expect(try agentOpacity(document, layer: layer.id, opacity: 0.3, key: "after-read-before-copy").tag == "success")
        let copy = try document.engine.preparePackageWrite().withNewDocumentIdentity()
        try DocumentPackageIO.write(contents: copy, to: directory.appendingPathComponent("read-copy.bcarto"), original: nil)
        #expect(document.engine.adoptDocumentIdentity(contents: copy))
        #expect(readHistory.isClosed())
        #expect(readHistory.sharesHistoryWith(other: document.engine.documentLifecycleControl()))
        document.consumeNativeHistory()
        for _ in 0..<10 { await Task.yield() }
        let manager = try #require(document.undoManager)
        #expect(manager.canUndo)
        manager.undo()
        #expect(try opacity(document, layer: layer.id) == 1)
        #expect(!document.engine.canUndo())
        #expect(!manager.canUndo, "The old pre-read import must not survive queued cleanup")
        manager.redo()
        #expect(try opacity(document, layer: layer.id) == 0.3)
    }

    @Test func immediateNextPreparationWaitsForTheActualAgentRevisionBeforeContextFlush() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        document.state.selectedLayerIDs = [layer.id]
        #expect(try agentOpacity(document, layer: layer.id, opacity: 0.5, key: "before-next-preparation").tag == "success")
        #expect(UInt64(document.state.revision) < document.engine.revision(), "no MainActor delivery has run yet")
        try await document.synchronizeAgentContext()
        let context = try JSONDecoder().decode(HostContextPayload.self,
            from: Data(try #require(document.engine.hostContextJson()).utf8))
        #expect(context.revision == document.engine.revision())
        #expect(context.selectedLayerIDs == [layer.id])
        #expect(UInt64(document.state.revision) == document.engine.revision())
    }

    @Test func anActualReadInterposedAfterReceiptIdentityCheckCannotDirtyTheReplacement() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let location = directory.appendingPathComponent("before-receipt.bcarto")
        try DocumentPackageIO.write(contents: document.engine.preparePackageWrite(), to: location, original: nil)
        let gate = NativeHistoryAdoptionGate()
        let mirror = NativeDocumentHistory(beforeModelMutation: { gate.pauseOnce() })
        mirror.attach(document)
        document.engine.setNativeHistoryObserver(observer: mirror)
        let engine = document.engine
        let control = try engine.beginAgentRun(documentId: engine.documentId())
        let revision = engine.revision()
        let worker = Task.detached {
            try engine.invokeAgentControlled(control: control, operationId: "layer.opacity.set",
                argumentsJson: JSONValue.object(["layer_id": .string(layer.id), "opacity": .number(0.4)]).jsonText,
                expectedRevision: revision, idempotencyKey: "delayed-native-receipt")
        }
        await gate.waitUntilEntered()
        // Native observer delivery is outside Session. An actual same-UUID read
        // can replace its model incarnation while that old receipt is paused.
        try document.read(from: location, ofType: "com.bettercartography.bcarto.project")
        #expect(!document.isDocumentEdited)
        gate.release()
        #expect(Outcome.decode(try await worker.value).tag == "success")
        await Task.yield()
        mirror.consume()
        #expect(try opacity(document, layer: layer.id) == 1)
        #expect(!document.isDocumentEdited)
        #expect(!document.hasUnautosavedChanges)
        #expect(document.undoManager?.canUndo == false)
    }

    @Test func staleLedgerIncarnationCannotDirtyAnActuallyReadDocument() {
        let document = MapDocument()
        defer { document.close() }
        let original = document.captureDocumentModelIncarnation()
        document.documentModelDidRead()
        #expect(document.recordNativeModelCommand(incarnation: original) == nil)
        document.recordNativeIntegrityChange(incarnation: original)
        #expect(!document.isDocumentEdited)
        #expect(!document.hasUnautosavedChanges)
    }
}

private final class NativeHistoryAdoptionGate: @unchecked Sendable {
    private let condition = NSCondition()
    private let entered = AsyncStream<Void>.makeStream()
    private var paused = false
    private var released = false
    func pauseOnce() {
        condition.lock()
        defer { condition.unlock() }
        guard !paused else { return }
        paused = true
        entered.continuation.yield()
        while !released { condition.wait() }
    }
    func waitUntilEntered() async {
        var iterator = entered.stream.makeAsyncIterator()
        _ = await iterator.next()
    }
    func release() { condition.lock(); released = true; condition.broadcast(); condition.unlock() }
}

private final class NativeBackgroundAgentResult: @unchecked Sendable {
    private let lock = NSLock()
    private var result: Result<String, any Error>?
    func store(_ result: Result<String, any Error>) { lock.withLock { self.result = result } }
    func get() throws -> String { try lock.withLock { try #require(result).get() } }
}
