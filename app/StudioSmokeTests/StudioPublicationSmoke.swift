// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// A single real document through all three rooms. The deterministic run
    /// never installs a model or fabricates an assistant answer.
    @MainActor
    func testStudioPublication() async throws {
        let ui = try await StudioSample.open()
        let doc = ui.document
        var closed = false
        defer { if !closed { doc.close() } }
        let host = ui.controller, engine = doc.engine, layer = ui.rivers
        let history = try XCTUnwrap(doc.undoManager)
        let canvas = try XCTUnwrap(host.canvas)
        let model = try XCTUnwrap(canvas.table)
        let map = try XCTUnwrap(canvas.view as? MapCanvasView)
        func wait(_ step: String, _ ready: () -> Bool) async throws {
            let end = ContinuousClock.now + .seconds(120)
            while !ready() {
                guard ContinuousClock.now < end else { XCTFail(step); throw StudioSample.Failure.terrainDidNotSettle }
                try await ui.settle()
            }
        }
        // Each programmatic edit represents a distinct AppKit event.
        func event<T>(_ body: () throws -> T) rethrows -> T {
            history.beginUndoGrouping()
            defer { history.endUndoGrouping() }
            return try body()
        }
        try await ui.resize(1320, 880)
        let original = try engine.styleRules(layerId: layer)
        guard case let .stroke(stroke) = original.rules.first?.layers.first else { return XCTFail("Expected Rivers stroke") }
        XCTAssertEqual(stroke.width, .constant(0.8))
        host.showStyle(nil)
        host.toggleAttributeTable(nil)
        try await wait("All reaches") { !model.loading && model.total == 24 }
        model.filterText = "name = 'Snake River'"
        model.validateFilter(apply: true)
        try await wait("Two named reaches") { doc.state.tableSummary?.sharedName == "Snake River" && model.total == 2 }
        let id = try XCTUnwrap(model.rows.last?.id)
        model.selection = [id]
        try await wait("Shared identity") { doc.state.tableSummary?.confirmedIDs == [id] }
        func attributes(_ view: NSView) -> NSTableView? {
            if let table = view as? NSTableView, table.accessibilityLabel() == "Attributes" { return table }
            for child in view.subviews { if let table = attributes(child) { return table } }
            return nil
        }
        let table = try XCTUnwrap(attributes(try XCTUnwrap(ui.window.contentView)))
        let column = try XCTUnwrap(model.columns.first { $0.name.lowercased() == "huc8" }?.name)
        table.sortDescriptors = [NSSortDescriptor(key: column, ascending: false)]
        try await wait("Rebound after sort") { model.sortOrder.first?.spec.descending == true && !model.loading && canvas.canZoomToSelection }
        XCTAssertEqual(table.selectedRow, model.rows.firstIndex(where: { $0.id == id }))
        XCTAssertEqual(model.hostSelection, [id])
        func prepare(_ rules: StyleRules) async -> StrokeWidthReview {
            let review = StrokeWidthReview(document: doc, layerID: layer, layerName: "Rivers", style: rules,
                                           rule: 0, pass: 0, width: stroke.width)
            review.input.width = "1.2"
            review.input.name = "Snake River"
            review.input.scope = .name
            await review.check()
            return review
        }
        let wrong = await prepare(original)
        wrong.input.scope = .selection
        XCTAssertFalse(wrong.apply(), "Changing the target invalidates the two-reach review")
        await wrong.check()
        XCTAssertEqual(wrong.preview?.matched, 1)
        try await ui.capture("publication-scope")
        host.toggleAttributeTable(nil)
        XCTAssertTrue(host.switchStudio(to: .drawing))
        canvas.board.choose(.labels)
        let editor = try XCTUnwrap(canvas.board.labels.editor)
        try await wait("Current town") { editor.registration() != nil && engine.placedLabels().contains { $0.text == "Moose" } }
        let town = try XCTUnwrap(engine.placedLabels().first { $0.text == "Moose" })
        let start = CGPoint(x: town.quad.reduce(0.0) { $0 + Double($1.x) } / 4, y: town.quad.reduce(0.0) { $0 + Double($1.y) } / 4)
        let end = CGPoint(x: start.x + 58, y: start.y - 54)
        history.groupsByEvent = false
        defer { history.groupsByEvent = true }
        map.onLabelMouseDown?(start, 1)
        map.onLabelMouseDragged?(end, false)
        event { map.onLabelMouseUp?(end, false) }
        XCTAssertEqual(history.undoActionName, "Move Label")
        let placed = try engine.labelOverrides(layerId: town.layerId)
        XCTAssertTrue(placed.contains { $0.featureId == town.featureId && $0.labelOverride.position != nil })
        try await ui.settle()
        try await ui.capture("publication-placement")
        XCTAssertTrue(host.switchStudio(to: .workbench))
        doc.state.selectedLayerIDs = [layer]
        try await ui.settle()
        if FileManager.default.fileExists(atPath: ui.output.appending(path: "RunInstalledLocal").path) {
            try await installedPublication(ui)
            return
        }
        let ask = host.composerPresentation
        host.askAssistant(nil)
        try await wait("Unavailable on a clean profile") { ask.profile != nil && ask.profile != .checking }
        XCTAssertFalse(try XCTUnwrap(ask.profile).available)
        XCTAssertFalse(ask.allowsRequest(doc.chatModel))
        host.cancelOperation(nil)
        let parked = await prepare(original)
        XCTAssertEqual(parked.preview?.matched, 2, parked.error ?? "")
        XCTAssertEqual(try engine.styleRules(layerId: layer), original)
        XCTAssertTrue(parked.park())
        let draft = try XCTUnwrap(doc.state.parkedWidth)
        XCTAssertFalse(parked.canPark)
        let other = MapDocument()
        XCTAssertNil(draft.resume(in: other, current: original, name: "Rivers"))
        other.close()
        try await ui.settle()
        try await ui.capture("publication-parked")
        var ink = original, blue = stroke
        blue.color = .constant(.init(r: 26, g: 102, b: 147, a: 255))
        ink.rules[0].layers[0] = .stroke(stroke: blue)
        XCTAssertNotEqual(ink, original)
        event { XCTAssertTrue(doc.performEngineEdit("River Ink") { try $0.setStyleRules(layerId: layer, rules: ink) }) }
        let recolored = engine.revision()
        XCTAssertNil(parked.preview)
        XCTAssertFalse(parked.apply())
        XCTAssertEqual(engine.revision(), recolored)
        var conflict = ink, wider = blue
        wider.width = .constant(1.25)
        conflict.rules[0].layers[0] = .stroke(stroke: wider)
        XCTAssertNil(draft.resume(in: doc, current: conflict, name: "Rivers"))
        let fresh = try XCTUnwrap(draft.resume(in: doc, current: ink, name: "Rivers"))
        XCTAssertNil(fresh.preview)
        await fresh.check()
        let plan = try XCTUnwrap(fresh.preview, fresh.error ?? "")
        XCTAssertEqual(plan.matched, 2)
        XCTAssertEqual(plan.total, 24)
        event { XCTAssertTrue(fresh.apply()) }
        XCTAssertNil(doc.state.parkedWidth)
        var expected = ink
        blue.width = .sql(plan.expression)
        expected.rules[0].layers[0] = .stroke(stroke: blue)
        XCTAssertEqual(try engine.styleRules(layerId: layer), expected)
        XCTAssertEqual(history.undoActionName, "Change Scoped Stroke Width")
        history.undo()
        try await wait("Undo width alone") { (try? engine.styleRules(layerId: layer)) == ink }
        XCTAssertEqual(try engine.labelOverrides(layerId: town.layerId), placed)
        host.showLayout()
        let layout = try XCTUnwrap(host.layoutWorkspace?.model)
        let page = try event { try XCTUnwrap(layout.addPage(.a4, landscape: false)) }
        let frame = try event { try XCTUnwrap(layout.addMapFrame()) }
        event {
            XCTAssertTrue(layout.setFrameBox(frame, .init(origin: [36, 105], size: [520, 670]), actionName: "Position Frame"))
        }
        var titleID: String?
        event {
            XCTAssertTrue(doc.performEngineEdit("Add title") { e in
                let title = try e.artAddText(pageId: page.id, specJson: #"{"at_pt":[36,60],"name":"Heading","content":"Snake River","font":{"family":"Georgia","size_pt":18}}"#)
                titleID = try JSONValue.parse(title)["node"]?["id"]?.stringValue
                return titleID != nil
            })
        }
        let title = try XCTUnwrap(titleID)
        history.groupsByEvent = true
        layout.selectItems([title])
        try await wait("Title selected") { layout.selectedText?.id == title }
        let target = try XCTUnwrap(ProofTitleTarget(model: layout, pageID: page.id))
        let preview = layout.titlePreview
        XCTAssertTrue(host.switchStudio(to: .proof))
        let proof = try XCTUnwrap(host.studio.review)
        proof.comparing = true
        await preview.compareTitle(target, pair: ProofTitlePair())
        preview.selectedVariant = "B"
        try await wait("Title B") { preview.canApply }
        try await ui.capture("publication-title")
        await preview.apply(review: try XCTUnwrap(preview.review))
        XCTAssertEqual(preview.record?.chosenVariant, "B")
        proof.comparing = false
        let artwork = try engine.artList(pageId: page.id)
        let items = try JSONValue.parse(artwork).arrayValue ?? []
        XCTAssertEqual(items.first { $0["node"]?["id"]?.stringValue == title }?["node"]?["kind"]?["font"]?["size_pt"]?.doubleValue, 32)
        proof.printReview = true
        proof.showPreflight = true
        try await wait("Preflight") { proof.check?.report != nil }
        try await ui.capture("publication-preflight")
        host.exportMap(nil)
        try await wait("Export") { ui.window.attachedSheet != nil }
        let sheet = try XCTUnwrap(ui.window.attachedSheet?.contentViewController as? NSHostingController<PageExportSheet>)
        let runner = sheet.rootView.runner
        runner.editCopy(try XCTUnwrap(proof.check?.report).settings.preset)
        runner.choices.pdfx = false
        try await wait("PDF ready") { runner.canExport }
        let url = ui.output.appending(path: "Snake.pdf")
        await runner.destinationChosen(url, admission: try XCTUnwrap(runner.destinationAdmission))
        try await wait("Write PDF") { !runner.isRunning }
        guard case .finished = runner.phase else { return XCTFail("Delivery failed: \(runner.phase)") }
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path + ".manifest.json"))
        let pdf = try XCTUnwrap(CGPDFDocument(url as CFURL))
        XCTAssertEqual(pdf.numberOfPages, 1)
        let printed = try XCTUnwrap(pdf.page(at: 1))
        let media = printed.getBoxRect(.mediaBox)
        XCTAssertGreaterThanOrEqual(media.width, 594)
        XCTAssertGreaterThanOrEqual(media.height, 841)
        let context = try XCTUnwrap(CGContext(data: nil, width: 600, height: 850, bitsPerComponent: 8, bytesPerRow: 2400,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(CGColor(gray: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 600, height: 850))
        context.concatenate(printed.getDrawingTransform(.mediaBox, rect: CGRect(x: 0, y: 0, width: 600, height: 850), rotate: 0, preserveAspectRatio: true))
        context.drawPDFPage(printed)
        let rgba = try XCTUnwrap(context.data).assumingMemoryBound(to: UInt8.self)
        let marks = stride(from: 0, to: 600 * 850 * 4, by: 4).filter { rgba[$0] < 225 || rgba[$0 + 1] < 225 || rgba[$0 + 2] < 225 }
        XCTAssertGreaterThan(marks.filter { $0 / 2400 < 100 }.count, 50, "Printed title")
        XCTAssertGreaterThan(marks.filter { $0 / 2400 > 125 }.count, 1000, "Printed map")
        runner.done()
        try await wait("Return") { ui.window.attachedSheet == nil }
        let file = ui.output.appending(path: "Snake.bcarto")
        let type = "com.bettercartography.bcarto.project"
        try await withCheckedThrowingContinuation { (c: CheckedContinuation<Void, Error>) in
            doc.save(to: file, ofType: type, for: .saveOperation) { error in
                if let error { c.resume(throwing: error) } else { c.resume() }
            }
        }
        doc.close()
        closed = true
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: file, ofType: type)
        XCTAssertEqual(try reopened.engine.styleRules(layerId: layer), ink)
        XCTAssertEqual(try reopened.engine.labelOverrides(layerId: town.layerId), placed)
        XCTAssertEqual(try reopened.engine.artList(pageId: page.id), artwork)
        XCTAssertTrue(try reopened.engine.projectJson().contains(frame))
    }

    /// Opt in only in a fresh QA store, with the built-in model. Never
    /// approve a tool request. Safe refusal is distinct from model success.
    @MainActor
    private func installedPublication(_ ui: StudioSample) async throws {
        let doc = ui.document
        let provider = SystemModelProvider()
        let available = await provider.availability()
        print("Studio local provider", provider.identity, available)
        guard available == .available else { return XCTFail("On-device model unavailable") }
        let manager = try AgentResources.modelManagement()
        let profile = try await manager.setProfile(id: ModelProfile.systemID)
        XCTAssertEqual(profile.text, ModelProfile.system)
        let chat = doc.chatModel
        let before = try doc.engine.projectJson()
        let deadline = ContinuousClock.now + .seconds(240)
        while chat.loadingHistory && ContinuousClock.now < deadline { try await ui.settle() }
        XCTAssertFalse(chat.loadingHistory)
        ui.controller.showAssistant(nil)
        chat.includesSelection = false
        chat.composer = "Inspect Rivers in this map. Propose a preview only for the two reaches named Snake River, changing stroke width from 0.8 to 1.2 pt. Preserve all other strokes, colors and labels. If you cannot preview just the named reaches, explain that limit. Do not apply edits."
        XCTAssertTrue(chat.canSend)
        chat.send()
        var denied = false
        while chat.busy && ContinuousClock.now < deadline {
            if chat.approval != nil { chat.deny(); denied = true }
            else if chat.question != nil || chat.nativeInput != nil { chat.stop() }
            try await ui.settle()
        }
        if chat.busy { chat.stop(); return XCTFail("Local request exceeded deadline") }
        let proposal = doc.proposalModel
        print("Studio installed run", profile.id, chat.modelName, chat.stage, chat.activity, chat.unavailable ?? "", "denied", denied, "proposal", proposal.hasProposal)
        for row in chat.rows.suffix(8) { print("Studio local evidence", row.kind.rawValue, row.text.prefix(360)) }
        try await ui.capture("publication-local")
        XCTAssertEqual(try doc.engine.projectJson(), before)
        if proposal.hasProposal { await proposal.discard() }
        XCTAssertEqual(try doc.engine.projectJson(), before)
        XCTAssertTrue(chat.rows.contains { $0.kind == .generated || $0.kind == .verified },
                      "No local output. Do not credit the manual journey as a model result.")
    }
}
