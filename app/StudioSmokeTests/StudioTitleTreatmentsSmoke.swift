// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioTitleTreatments() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        defer { doc.close() }
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: "", output: output)
        try await ui.resize(1280, 780)
        host.showLayout()
        let groups = try XCTUnwrap(doc.undoManager)
        XCTAssertEqual(groups.groupingLevel, 0)
        groups.groupsByEvent = false
        groups.beginUndoGrouping()
        let model = try XCTUnwrap(host.layoutWorkspace?.model)
        let source = output.appending(path: "Watershed.geojson")
        try #"{"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[{"type":"Feature","properties":{"name":"North"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[310,60],[420,0],[595,40],[570,355],[420,260],[290,435],[190,362],[0,420],[0,0]]]}},{"type":"Feature","properties":{"name":"South"},"geometry":{"type":"Polygon","coordinates":[[[160,532],[380,440],[445,540],[595,425],[570,685],[290,735],[0,674],[0,460],[160,532]]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        XCTAssertTrue(doc.performEngineEdit("Import", changesSchema: true) { engine in
            let river = try engine.importVector(path: source.path, name: "Watershed")
            _ = try engine.setCrs(crs: "EPSG:3857")
            _ = try engine.setSimpleStyle(layerId: river.id, style: .init(
                fill: .init(r: 198, g: 223, b: 214, a: 255), stroke: .init(r: 42, g: 119, b: 120, a: 255), strokeWidth: 1.5))
            return true
        })
        let page = try XCTUnwrap(model.addPage(.a4, landscape: false))
        let frame = try XCTUnwrap(model.addMapFrame())
        XCTAssertTrue(model.setFrameBox(frame, .init(origin: [36, 145], size: [520, 619]), actionName: "Move Frame"))
        XCTAssertTrue(model.setFrame(frame, .init(center: [305, 365], scaleDenominator: 3600, clip: true),
                                     actionName: "Frame View"))
        func text(_ json: String) throws -> String {
            var id: String?
            XCTAssertTrue(doc.performEngineEdit("Add Text") { engine in
                id = try JSONValue.parse(engine.artAddText(pageId: page.id, specJson: json))["node"]?["id"]?.stringValue
                return id != nil
            })
            return try XCTUnwrap(id)
        }
        let title = try text(#"{"at_pt":[36,91],"name":"Heading","content":"Harbor Inlet","font":{"family":"Georgia","size_pt":18}}"#)
        let note = try text(#"{"at_pt":[36,44],"name":"Folio","content":"WATERSHED    /    FIELD SERIES     01","font":{"family":"Helvetica","size_pt":11}}"#)
        _ = try text(#"{"at_pt":[36,121],"name":"Subtitle","content":"A study of the tidal channels and coastal marsh.","font":{"family":"Georgia","size_pt":14}}"#)
        XCTAssertTrue(doc.performEngineEdit("Lock Folio") { try $0.artSetLocked(artId: note, locked: true) })
        groups.endUndoGrouping()
        groups.groupsByEvent = true
        model.selectItems([title])
        try await ui.settle()
        let engine = doc.engine
        let revision = engine.revision()
        let original = try engine.artList(pageId: page.id)
        let preview = model.titlePreview
        let target = try XCTUnwrap(ProofTitleTarget(model: model, pageID: page.id))
        let pair = ProofTitlePair()
        func wait(_ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(30)
            while !ready(), ContinuousClock.now < deadline { try await ui.settle() }
            guard ready() else { throw CocoaError(.userCancelled) }
        }
        XCTAssertTrue(host.switchStudio(to: .proof))
        let proof = try XCTUnwrap(host.studio.review)
        proof.comparing = true
        try await ui.settle()
        try await ui.capture("title-manual")
        await preview.compareTitle(target, pair: pair)
        XCTAssertTrue(preview.canApply, preview.message ?? "No comparison")
        preview.selectedVariant = "B"
        try await ui.settle()
        try await ui.capture("title-pair")
        try await ui.resize(800, 500)
        try await ui.capture("title-single")
        try await ui.resize(1280, 780)
        let chosen = try XCTUnwrap(preview.review)
        await preview.apply(review: chosen)
        await preview.apply(review: chosen)
        XCTAssertEqual(preview.record?.chosenVariant, "B")
        XCTAssertEqual(engine.revision(), revision + 1)
        let items = try JSONValue.parse(engine.artList(pageId: page.id)).arrayValue ?? []
        let heading = items.first { $0["node"]?["id"]?.stringValue == title }
        XCTAssertEqual(heading?["node"]?["kind"]?["font"]?["size_pt"]?.doubleValue, 32)
        XCTAssertEqual(items.first { $0["node"]?["id"]?.stringValue == note }?["node"]?["locked"], .bool(true))
        try await ui.settle()
        try await ui.capture("title-applied")
        XCTAssertEqual(groups.groupingLevel, 0)
        groups.undo()
        try await ui.settle()
        XCTAssertEqual(try engine.artList(pageId: page.id), original)
        preview.invalidate()
        // Deterministic local tool invocation on the same document. No
        // access to a user's profile and no remote provider.
        model.selectItems([title])
        let current = try XCTUnwrap(ProofTitleTarget(model: model, pageID: page.id))
        let args = pair.request(for: current, operation: UUID().uuidString.lowercased())
        let control = try engine.beginAgentRunScoped(documentId: engine.documentId(),
            allowedOperationIds: ["agent.proposal.begin", "art.text.set", "art.node.set"],
            refuseConstrainedMutations: true)
        defer { _ = control.stop() }
        let result = try engine.invokeAgentControlled(control: control, operationId: "agent.proposal.begin",
            argumentsJson: args.jsonText, expectedRevision: current.revision, idempotencyKey: nil)
        let outcome = Outcome.decode(result)
        XCTAssertEqual(outcome.tag, "success", result)
        let agent = doc.proposalModel
        agent.accept(AgentToolCompletion(key: .init(runID: UUID(), index: 1), operationID: "agent.proposal.begin",
                                         arguments: args, expectedRevision: current.revision, outcome: outcome),
                     expectedIncarnation: current.owner)
        try await wait { !agent.isBusy }
        XCTAssertTrue(agent.canApply && agent.comparesVariants, agent.message ?? "No comparison")
        XCTAssertEqual(agent.record?.belongs(to: page, in: model), true)
        agent.selectedVariant = "B"
        try await ui.settle()
        try await ui.capture("title-authorized")
        await agent.discard()
        XCTAssertEqual(try engine.artList(pageId: page.id), original)
    }
}
