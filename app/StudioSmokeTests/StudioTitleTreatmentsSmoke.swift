// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioTitleTreatments() async throws { try await exerciseTitleTreatments(detail: false) }

    @MainActor
    func testStudioTitleDetail() async throws { try await exerciseTitleTreatments(detail: true) }

    @MainActor
    private func exerciseTitleTreatments(detail: Bool) async throws {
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
        let inputs = try fixtureDirectory(in: output)
        let source = inputs.appending(path: "Watershed.geojson")
        try #"{"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[{"type":"Feature","properties":{"name":"North"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[310,60],[420,0],[595,40],[570,355],[420,260],[290,435],[190,362],[0,420],[0,0]]]}},{"type":"Feature","properties":{"name":"South"},"geometry":{"type":"Polygon","coordinates":[[[160,532],[380,440],[445,540],[595,425],[570,685],[290,735],[0,674],[0,460],[160,532]]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        XCTAssertTrue(doc.performEngineEdit("Import", changesSchema: true) { engine in
            let river = try engine.importVector(path: source.path, name: "Watershed")
            _ = try engine.setCrs(crs: "EPSG:3857")
            _ = try engine.setSimpleStyle(layerId: river.id, style: .init(
                fill: .init(r: 198, g: 223, b: 214, a: 255), stroke: .init(r: 42, g: 119, b: 120, a: 255), strokeWidth: 1.5))
            return true
        })
        if detail {
            let channel = inputs.appending(path: "Channel.geojson")
            try #"{"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[{"type":"Feature","properties":{"name":"Marsh Creek"},"geometry":{"type":"LineString","coordinates":[[18,410],[95,396],[164,365],[220,378],[251,392],[296,386],[322,365],[355,360],[388,371],[469,364],[580,321]]}}]}"#
                .write(to: channel, atomically: true, encoding: .utf8)
            XCTAssertTrue(doc.performEngineEdit("Add channel", changesSchema: true) { engine in
                let river = try engine.importVector(path: channel.path, name: "Marsh Creek")
                _ = try engine.setSimpleStyle(layerId: river.id, style: .init(
                    fill: nil, stroke: .init(r: 17, g: 98, b: 156, a: 255), strokeWidth: 1.25))
                return true
            })
        }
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
        if detail {
            _ = try text(#"{"at_pt":[235,429],"name":"River label","content":"Marsh Creek","font":{"family":"Georgia","size_pt":11}}"#)
        }
        let title = try text(#"{"at_pt":[36,91],"name":"Heading","content":"Harbor Inlet","font":{"family":"Georgia","size_pt":18}}"#)
        let note = try text(#"{"at_pt":[36,44],"name":"Folio","content":"WATERSHED    /    FIELD SERIES     01","font":{"family":"Helvetica","size_pt":11}}"#)
        let subtitle = try text(#"{"at_pt":[36,121],"name":"Subtitle","content":"A study of the tidal channels and coastal marsh.","font":{"family":"Georgia","size_pt":14}}"#)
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
        try await ui.capture(detail ? "detail-manual" : "title-manual")
        await preview.compareTitle(target, pair: pair)
        XCTAssertTrue(preview.canApply, preview.message ?? "No comparison")
        preview.selectedVariant = "B"
        try await ui.settle()
        if detail {
            let operation = try XCTUnwrap(preview.record?.operationID)
            proof.detail = true
            XCTAssertFalse(proof.candidateVisible(operation, "B"))
            try await wait { proof.candidateVisible(operation, "B") }
            let wide = try XCTUnwrap(proof.displayedDetail?.crop)
            try await ui.capture("detail-pair")
            try await ui.resize(800, 500)
            try await wait { proof.candidateVisible(operation, "B") && proof.displayedDetail?.crop != wide }
            let compact = try XCTUnwrap(proof.displayedDetail?.crop)
            try await ui.capture("detail-flip")
            preview.selectedVariant = "A"
            XCTAssertFalse(proof.candidateVisible(operation, "A"))
            try await wait { proof.candidateVisible(operation, "A") }
            XCTAssertEqual(proof.displayedDetail?.crop, compact)
            try await ui.capture("detail-flip-a")
            for _ in 0..<3 {
                proof.choose(nil)
                proof.choose(page.id)
                proof.comparing = true
                proof.detail = true
                await Task.yield()
            }
            try await wait { proof.candidateVisible(operation, "A") }
            await preview.discard()
            XCTAssertEqual(engine.revision(), revision)
            XCTAssertEqual(try engine.artList(pageId: page.id), original)
            return
        }
        try await ui.capture("title-pair")
        host.cancelOperation(nil)
        XCTAssertFalse(proof.comparing)
        XCTAssertTrue(preview.hasProposal)
        XCTAssertEqual(engine.revision(), revision)
        proof.comparing = true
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
        groups.groupsByEvent = false
        groups.beginUndoGrouping()
        let request: JSONValue = .object([
            "operation_id": .string("agent.constraint.add"),
            "arguments": .object(["record": .object([
                "id": .string(""), "kind": .string("pin_artwork"), "text": .string("Keep the subtitle"),
                "value": .array([.string(subtitle)]), "scope": .object([
                    "document_id": .string(engine.documentId()), "layer_ids": .array([]),
                    "region": .null, "stale_layer_ids": .array([]),
                ]),
                "provenance": .object([
                    "source": .string("user_explicit"), "event_id": .integer(9),
                    "stated_at_revision": .integer(Int64(engine.revision())),
                ]),
                "lifetime": .object(["kind": .string("document"), "expires_at_revision": .null]), "active": .bool(true),
            ])]),
            "expected_revision": .integer(Int64(engine.revision())), "idempotency_key": .string("fixture-user-event-9"),
        ])
        let receipt = try JSONValue.parse(engine.authorizeUserConstraintRequest(requestJson: request.jsonText, userEventId: 9))
        var authorized = try XCTUnwrap(request.objectValue)
        authorized["approval_id"] = try XCTUnwrap(receipt["approval_id"])
        XCTAssertEqual(Outcome.decode(try engine.invokeRequest(requestJson: JSONValue.object(authorized).jsonText)).tag, "success")
        doc.consumeNativeHistory()
        doc.changed()
        groups.endUndoGrouping()
        groups.groupsByEvent = true
        try await ui.settle()
        func constraints() throws -> JSONValue {
            let raw = try engine.invoke(operationId: "agent.constraint.list", argumentsJson: "{}",
                                        expectedRevision: nil, idempotencyKey: nil)
            guard case .success(_, let active, _) = Outcome.decode(raw) else {
                XCTFail(raw)
                throw CocoaError(.fileReadCorruptFile)
            }
            return active
        }
        let pins = try constraints()
        XCTAssertTrue(pins.arrayValue?.contains {
            $0["active"] == .bool(true) && $0["kind"] == .string("pin_artwork")
                && $0["value"] == .array([.string(subtitle)])
        } == true)
        var protected = try XCTUnwrap(JSONValue.parse(engine.projectJson()).objectValue)
        let current = try XCTUnwrap(ProofTitleTarget(model: model, pageID: page.id))
        let args = pair.request(for: current, operation: UUID().uuidString.lowercased())
        let control = try engine.beginAgentRunScoped(documentId: engine.documentId(),
            allowedOperationIds: ["agent.proposal.begin", "art.text.set", "art.node.set"],
            refuseConstrainedMutations: false)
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
        await agent.apply(review: agent.review)
        XCTAssertEqual(agent.record?.chosenVariant, "B")
        XCTAssertEqual(engine.revision(), current.revision + 1)
        XCTAssertEqual(groups.groupingLevel, 0)
        groups.undo()
        try await ui.settle()
        // Apply and Undo are separate revisions. Everything else must
        // exactly match the document before the agent's Apply.
        XCTAssertEqual(engine.revision(), current.revision + 2)
        protected["revision"] = .integer(Int64(current.revision + 2))
        XCTAssertEqual(try JSONValue.parse(engine.projectJson()), .object(protected))
        XCTAssertEqual(try constraints(), pins)
        XCTAssertEqual(try engine.artList(pageId: page.id), original)
    }
}
