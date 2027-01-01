// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CryptoKit
import XCTest
@testable import BetterCartography

extension Journey {
    func pageExportIDs(_ document: MapDocument) -> Set<String> {
        Set(document.engine.jobList().filter { $0.operationId == "export.page.run" }.map(\.id))
    }

    /// Proof PNGs and delivered PDFs share the page export operation. On
    /// reopen the document journal can still list both terminal records.
    @MainActor
    struct DeliveredPage {
        let file: URL
        let bytes: Data
        let modified: Date
        let fileNumber: NSNumber
        let jobIDs: Set<String>

        init(_ document: MapDocument, file: URL, after proofs: Set<String>) throws {
            let exports = document.engine.jobList().filter { $0.operationId == "export.page.run" }
            let added = exports.filter { !proofs.contains($0.id) }
            XCTAssertEqual(added.count, 1, "Expected one PDF job after the page proof")
            let job = try XCTUnwrap(added.first)
            XCTAssertEqual(job.state, .completed)
            XCTAssertNotNil(job.idempotencyKey)
            let destination = file.resolvingSymlinksInPath().path
            XCTAssertTrue(job.outputs.contains {
                $0.published && URL(fileURLWithPath: $0.path).resolvingSymlinksInPath().path == destination
            })
            jobIDs = Set(exports.map(\.id))
            self.file = file
            bytes = try Data(contentsOf: file)
            let attributes = try FileManager.default.attributesOfItem(atPath: file.path)
            modified = try XCTUnwrap(attributes[.modificationDate] as? Date)
            fileNumber = try XCTUnwrap(attributes[.systemFileNumber] as? NSNumber)
        }

        func verifyReopen(_ document: MapDocument) throws {
            let exports = document.engine.jobList().filter { $0.operationId == "export.page.run" }
            XCTAssertTrue(exports.allSatisfy { jobIDs.contains($0.id) && $0.state == .completed },
                          "Reopening may show retained receipts but must not start another export")
            let attributes = try FileManager.default.attributesOfItem(atPath: file.path)
            XCTAssertEqual(attributes[.modificationDate] as? Date, modified)
            XCTAssertEqual(attributes[.systemFileNumber] as? NSNumber, fileNumber)
            XCTAssertEqual(try Data(contentsOf: file), bytes)
        }
    }

    /// Script the model's skill choices only. The installed library, map,
    /// proposal, answers, job, history and PDF checks are real.
    func visitorPDF() async throws {
        let document = try await BundledSampleLoader.makeDocument()
        let engine = document.engine
        defer { if !engine.documentLifecycleControl().isClosed() { document.close() } }
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/visitor", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let reads = ["relief-shading", "relief-shading", "compose-page", "map-furniture",
                     "source-credits", "page-preflight", "page-preflight",
                     "page-export", "page-export", "page-export", "page-preflight", "page-preflight"]
        let script = reads.map { id in
            FakeTurn(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"\#(id)"}"#)])
        }
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script,
            capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "visitor", name: "Scripted visitor", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        XCTAssertTrue(document.installChatPresentationForTesting(chat))
        NSDocumentController.shared.addDocument(document)
        document.makeWindowControllers()
        let window = try XCTUnwrap(document.windowForSheet)
        window.setContentSize(window.backingScaleFactor > 1 ? Self.retinaTerrainSize : NSSize(width: 1320, height: 1260))
        document.showWindows()
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        let relief = try XCTUnwrap(document.state.layers.first { $0.kind == "terrain" }).id
        let towns = try XCTUnwrap(document.state.layers.first { $0.name == "Towns" }).id
        let pin = try XCTUnwrap(engine.labelOverrides(layerId: towns).first { $0.labelOverride.position != nil })
        controller.showInspector(tab: .assistant)
        try await rendered(document, "visitor-start", terrainIDs: [relief])
        let pinnedLabel = try XCTUnwrap(engine.placedLabels().first { $0.layerId == towns && $0.featureId == pin.featureId })
        XCTAssertEqual(pinnedLabel.text, "Colter Bay Village")
        let before = engine.revision()
        let proposal = document.proposalModel
        for discard in [true, false] {
            chat.newConversation()
            chat.composer = "Make this a one-page visitor map with soft relief and easy-to-read towns and rivers. Keep my pinned labels and give me a PDF."
            chat.submitComposer()
            try await wait("Visitor brief") { !chat.busy }
            let plan = try XCTUnwrap(chat.mapBrief?.plan, chat.unavailable ?? "Missing visitor plan")
            chat.startVisitor(plan, document: document)
            let id = try XCTUnwrap(chat.visitor?.id)
            XCTAssertEqual(chat.visitor?.step, .relief)
            chat.nextVisitor(id, document: document)
            try await wait("Visitor relief", timeout: .seconds(240)) { !chat.busy && !proposal.isBusy }
            XCTAssertEqual(engine.revision(), before)
            XCTAssertTrue(proposal.canApply)
            guard case .proposal = chat.visitor?.phase else {
                XCTFail("A comparison must wait for Apply. \(String(describing: chat.visitor?.phase))")
                return
            }
            if discard {
                await proposal.discard()
                guard case .held = chat.visitor?.phase else { XCTFail("Discard did not stop the chain"); return }
                chat.nextVisitor(id, document: document)
                XCTAssertFalse(chat.busy)
                XCTAssertEqual(engine.revision(), before)
            } else {
                await proposal.apply()
                XCTAssertEqual(engine.revision(), before + 1)
            }
        }
        try await rendered(document, "visitor-relief", terrainIDs: [relief])
        let id = try XCTUnwrap(chat.visitor?.id)
        XCTAssertEqual(chat.visitor?.step, .names)
        // Keep the existing reviewed names and the sample's saved pin.
        chat.keepVisitorDesign(id, document: document)

        func advance(_ step: VisitorPageReview.Step, _ confirmation: String) async throws {
            XCTAssertEqual(chat.visitor?.step, step)
            XCTAssertEqual(chat.visitor?.phase, .ready)
            chat.nextVisitor(id, document: document)
            try await wait("Visitor review \(step)") { chat.question != nil || !chat.busy }
            if step == .furniture {
                chat.composer = "Grand Teton National Park"
                chat.submitComposer()
                try await wait("Check visitor furniture") { chat.question != nil || !chat.busy }
            }
            let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Review required")
            AgentQuestionOptions(model: chat, question: question).choose(confirmation)
            try await wait("Confirm \(step)") { !chat.busy }
            let result = try XCTUnwrap(chat.pageResult, chat.rows.last?.text ?? "Missing page result")
            try await wait("Current page \(step)") { result.isCurrent(document) }
            XCTAssertEqual(chat.visitor?.phase, .ready)
        }
        try await advance(.frame, "Set up page")
        let frame = try XCTUnwrap(chat.pageResult)
        try await advance(.furniture, "Add furniture")
        try await advance(.credits, "Add credits")

        // Read the actual proof run. Keep feature IDs, paths and other evidence out of the log.
        func logLabelWarnings(_ pass: String) async throws {
            let result = try XCTUnwrap(chat.pageResult)
            let history = try await backend.history(conversationID: chat.conversationID)
            let event = try XCTUnwrap(history.events.last {
                $0.runID == result.runID && $0.kind == .toolResult && $0.capabilityID == "page.preflight.run"
            })
            let payload = try XCTUnwrap(event.payload)
            let prefix = "Visitor \(pass) proof · revision \(result.revision) · LABEL-01"
            guard !payload.truncated else {
                try log("\(prefix) · counts unavailable because the stored report was truncated.")
                return
            }
            guard case .success(let checked, let report, _) = Outcome.decode(payload.json),
                  checked == result.revision, checked == engine.revision(),
                  report["request"]?["scope"]?["page_id"] == .string(frame.pageID),
                  let findings = report["findings"]?.arrayValue else {
                XCTFail("Missing or stale visitor preflight report")
                return
            }
            let labels = findings.filter { $0["code"] == .string("LABEL-01") }
            if labels.isEmpty { try log("\(prefix) · no label findings.") }
            for finding in labels {
                guard let evidence = finding["evidence"], evidence["reason"] == .string("placement"),
                      case .integer(let clipped)? = evidence["clipped"],
                      case .integer(let unplaced)? = evidence["unplaced"] else {
                    try log("\(prefix) · placement counts unavailable.")
                    continue
                }
                try log("\(prefix) · \(clipped) clipped, \(unplaced) unplaced.")
            }
        }

        let revision = engine.revision()
        chat.nextVisitor(id, document: document)
        try await wait("First proof") { !chat.busy }
        XCTAssertEqual(chat.visitor?.phase, .inspect)
        try await logLabelWarnings("first")
        try await pageProof(document, pageID: frame.pageID, name: "visitor-first-proof")
        chat.confirmVisitorProof(id, document: document)
        let items = try XCTUnwrap(JSONValue.parse(engine.artList(pageId: frame.pageID)).arrayValue)
        let title = try XCTUnwrap(items.first { $0["node"]?["name"] == .string("Map title") }?["node"]?["id"])
        let args = JSONValue.object(["art_id": title, "content": .string("Grand Teton · Visitor guide")])
        // The script can reach the later frame edit in this same AppKit
        // event. Commit the manual title as a separate Undo step.
        let edited = try nativeEdit(document) {
            document.performEngineEdit("Edit visitor title", onError: { XCTFail(String(describing: $0)) }) { engine in
                let raw = try engine.invoke(operationId: "art.text.set", argumentsJson: args.jsonText,
                                            expectedRevision: engine.revision(), idempotencyKey: nil)
                guard case .success = Outcome.decode(raw) else { return false }
                return true
            }
        }
        guard edited else { return XCTFail("Could not revise the visitor title") }
        try await wait("Updated title") { UInt64(document.state.revision) == revision + 1 }
        chat.nextVisitor(id, document: document)
        XCTAssertFalse(chat.busy, "The first proof is stale")
        chat.recheckVisitorTitle(id, document: document)
        try await wait("Revised proof") { !chat.busy }
        XCTAssertEqual(chat.visitor?.phase, .inspect)
        XCTAssertEqual(engine.revision(), revision + 1)
        try await logLabelWarnings("revised")
        chat.confirmVisitorProof(id, document: document)
        let proofs = pageExportIDs(document)
        try await exportPage(document, chat: chat, controller: controller, window: window,
                             frame: frame, continuation: id)
        XCTAssertEqual(chat.visitor?.phase, .delivered("visitor-revised.pdf"))
        let deliveryConversation = try XCTUnwrap(chat.conversationID)
        let file = evidence.appending(path: "visitor-revised.pdf")
        let delivered = try DeliveredPage(document, file: file, after: proofs)
        let digest = SHA256.hash(data: delivered.bytes).map { String(format: "%02x", $0) }.joined()
        try log("Verified visitor-revised.pdf · \(delivered.bytes.count) bytes · SHA-256 \(digest)")
        let current = try XCTUnwrap(engine.labelOverrides(layerId: towns).first { $0.featureId == pin.featureId })
        XCTAssertEqual(current.labelOverride.position?.x, pin.labelOverride.position?.x)
        XCTAssertEqual(current.labelOverride.position?.y, pin.labelOverride.position?.y)
        let jobs = engine.jobList().count
        chat.newConversation()
        chat.nextVisitor(id, document: document)
        XCTAssertNil(chat.visitor)
        XCTAssertFalse(chat.busy)
        XCTAssertEqual(engine.jobList().count, jobs)
        // Denying the exact replacement and interrupting a pending approval
        // are separate paths. Neither may touch the published PDF.
        controller.showInspector(tab: .assistant)
        for stop in [false, true] {
            chat.newConversation()
            chat.composer = VisitorPageReview.Step.pdf.prompt
            chat.submitComposer()
            try await wait("Page replacement destination") { chat.question != nil || !chat.busy }
            let picker = try XCTUnwrap(chat.question?.pageDestination)
            XCTAssertEqual(picker.pageID, frame.pageID)
            XCTAssertEqual(picker.revision, engine.revision())
            chat.acceptPageDestination(file, for: picker)
            try await wait("Pending overwrite") { chat.approval != nil || !chat.busy }
            let approval = try XCTUnwrap(chat.approval)
            XCTAssertEqual(approval.key.runID, picker.runID)
            XCTAssertEqual(approval.operationID, "export.page.run")
            XCTAssertEqual(approval.arguments["path"], .string(file.path))
            XCTAssertEqual(approval.arguments["page_id"], .string(frame.pageID))
            if stop { chat.stop() } else { chat.respond(to: approval, decision: .deny) }
            try await wait(stop ? "Stop before file approval" : "Deny file replacement") { !chat.busy }
            XCTAssertNil(chat.approval)
            XCTAssertEqual(chat.stage, .cancelled)
            XCTAssertEqual(try Data(contentsOf: file), delivered.bytes)
            XCTAssertEqual(engine.jobList().count, jobs)
            XCTAssertEqual(pageExportIDs(document), delivered.jobIDs)
        }
        try log("Scripted visitor PDF · preserved pin, discarded first comparison, revised title, reproofed, denied and stopped separate overwrite attempts.")

        try await verifyVisitorFrameCorrection(document, chat: chat, frame: frame, relief: relief)
        XCTAssertEqual(engine.jobList().count, jobs)
        XCTAssertEqual(pageExportIDs(document), delivered.jobIDs)

        try await reopenVisitorMap(document, frame: frame, conversation: deliveryConversation, delivered: delivered)
        try log("Reopened the editable visitor page and delivery history without a second export or PDF modification.")
    }

    private func verifyVisitorFrameCorrection(_ document: MapDocument, chat: AgentChatModel,
                                              frame: AgentPageResult, relief: String) async throws {
        let engine = document.engine
        let undo = try XCTUnwrap(document.undoManager)
        let revision = engine.revision()
        let original = try engine.artFrameGet(artId: frame.frameID)
        let mapCRS = engine.crs()
        XCTAssertEqual(LayoutFrameRecord.decode(original)?.crs, mapCRS)

        func proof(at expected: UInt64) async throws -> String {
            try await wait("Current visitor frame") { UInt64(document.state.revision) == expected }
            chat.newConversation()
            chat.composer = VisitorPageReview.Step.proof.prompt
            chat.submitComposer()
            try await wait("Visitor frame proof") { !chat.busy }
            let result = try XCTUnwrap(chat.pageResult, chat.rows.last?.text ?? "Missing page proof")
            XCTAssertEqual(result.pageID, frame.pageID)
            XCTAssertEqual(result.preflight?.profile, "proof")
            XCTAssertEqual(result.revision, expected)
            XCTAssertEqual(engine.revision(), expected)
            return try XCTUnwrap(chat.rows.last { $0.runID == result.runID && $0.kind == .status }?.text)
        }

        // Seed an incompatible frame on the temporary sample only. Undo is
        // the native correction and must restore the exact delivered view.
        let changed = try nativeEdit(document) {
            document.performEngineEdit("Change visitor frame CRS", onError: { XCTFail(String(describing: $0)) }) {
                try $0.artFrameSet(artId: frame.frameID, patchJson: #"{"crs":"EPSG:4326"}"#)
            }
        }
        guard changed else { return XCTFail("Could not change the visitor frame CRS") }
        XCTAssertEqual(engine.crs(), mapCRS)
        XCTAssertEqual(try LayoutFrameRecord.decode(engine.artFrameGet(artId: frame.frameID))?.crs, "EPSG:4326")
        let omitted = try await proof(at: revision + 1)
        XCTAssertTrue(omitted.contains("Terrain \(relief) omitted in frame \(frame.frameID)"))
        XCTAssertEqual(undo.groupingLevel, 0)
        XCTAssertTrue(undo.canUndo)
        undo.undo()
        guard engine.revision() == revision + 2 else {
            return XCTFail("Undo must restore only the frame. Expected revision \(revision + 2), got \(engine.revision()).")
        }
        let restored = try await proof(at: revision + 2)
        XCTAssertEqual(try engine.artFrameGet(artId: frame.frameID), original)
        XCTAssertFalse(restored.contains("omitted in frame"))
        XCTAssertTrue(restored.contains("Terrain \(relief) · Settings valid."))
        try log("Visitor proof flagged omitted relief. Undo restored the original frame and a fresh proof checked the terrain settings.")
    }

    private func reopenVisitorMap(_ document: MapDocument, frame: AgentPageResult, conversation: UUID,
                                  delivered: DeliveredPage) async throws {
        let package = root.appending(path: "Visitor.bcarto", directoryHint: .isDirectory)
        let identity = document.engine.documentId()
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let manager = NSDocumentController.shared
        document.close()
        try await wait("Close the visitor map") { !manager.documents.contains { $0 === document } }
        // Read the saved page and its original conversation without starting
        // another canvas render or requesting a new model response.
        let (opened, alreadyOpen) = try await manager.openDocument(withContentsOf: package, display: false)
        let reopened = try XCTUnwrap(opened as? MapDocument)
        defer { reopened.close() }
        XCTAssertFalse(alreadyOpen)
        XCTAssertTrue(reopened !== document)
        XCTAssertEqual(reopened.engine.documentId(), identity)
        let items = try XCTUnwrap(JSONValue.parse(reopened.engine.artList(pageId: frame.pageID)).arrayValue)
        XCTAssertTrue(items.contains { $0["node"]?["id"] == .string(frame.frameID) })
        XCTAssertTrue(items.contains { $0["node"]?["kind"]?["content"] == .string("Grand Teton · Visitor guide") })

        let history = reopened.chatModel
        history.reload(conversationID: conversation)
        try await wait("Read visitor delivery history") { !history.loadingHistory }
        XCTAssertEqual(history.conversationID, conversation)
        XCTAssertTrue(history.rows.contains { $0.kind == .verified && $0.text.hasPrefix("export.page.run:") })
        XCTAssertFalse(history.busy)
        XCTAssertNil(history.visitor)
        XCTAssertNil(history.approval)
        XCTAssertNil(history.question)
        try delivered.verifyReopen(reopened)
    }
}
