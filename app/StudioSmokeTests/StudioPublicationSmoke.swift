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
        func wait(_ step: String, timeout: Int = 120, _ ready: () -> Bool) async throws {
            let end = ContinuousClock.now + .seconds(timeout)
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
        let snake = Set(model.rows.map(\.id))
        XCTAssertEqual(snake.count, 2)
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
        let installed = FileManager.default.fileExists(atPath: ui.output.appending(path: "RunInstalledLocal").path)
        if installed {
            try await prepareInstalledProfile(in: ui.output)
        } else {
            let ask = host.composerPresentation
            host.askAssistant(nil)
            try await wait("Unavailable on a clean profile") { ask.profile != nil && ask.profile != .checking }
            XCTAssertFalse(try XCTUnwrap(ask.profile).available)
            XCTAssertFalse(ask.allowsRequest(doc.chatModel))
            host.cancelOperation(nil)
        }
        let parked = await prepare(original)
        XCTAssertEqual(parked.preview?.matched, 2, parked.error ?? "")
        XCTAssertEqual(try engine.styleRules(layerId: layer), original)
        XCTAssertTrue(parked.park())
        let draft = try XCTUnwrap(doc.state.parkedWidth)
        XCTAssertFalse(parked.canPark)
        XCTAssertFalse(parked.apply(), "A parked sheet cannot commit a hidden review")
        let offered = installed ? try await installedPublication(ui, expression: draft.expression, refresh: false) : false
        if offered { doc.proposalModel.hideCard() }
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
        if offered {
            let proposal = doc.proposalModel
            proposal.showCard()
            try await wait("Stale width") { !proposal.isBusy && proposal.isOutOfDate }
            XCTAssertFalse(proposal.canApply)
            await proposal.discard()
            XCTAssertEqual(try engine.styleRules(layerId: layer), ink)
            XCTAssertEqual(doc.state.parkedWidth?.id, draft.id)
        }
        let fresh = try XCTUnwrap(draft.resume(in: doc, current: ink, name: "Rivers"))
        XCTAssertNil(fresh.preview)
        await fresh.check()
        let plan = try XCTUnwrap(fresh.preview, fresh.error ?? "")
        XCTAssertEqual(plan.matched, 2)
        XCTAssertEqual(plan.total, 24)
        let assisted = offered ? try await installedPublication(ui, expression: plan.expression, refresh: true) : false
        if assisted {
            let proposal = doc.proposalModel
            await proposal.apply(review: try XCTUnwrap(proposal.review))
        } else {
            event { XCTAssertTrue(fresh.apply()) }
        }
        XCTAssertNil(doc.state.parkedWidth)
        var expected = ink
        blue.width = .sql(plan.expression)
        expected.rules[0].layers[0] = .stroke(stroke: blue)
        XCTAssertEqual(try engine.styleRules(layerId: layer), expected)
        guard case let .stroke(actual) = try engine.styleRules(layerId: layer).rules.first?.layers.first,
              case let .sql(expression) = actual.width else { return XCTFail("No scoped width") }
        // Evaluate the committed expression over every row. A preview count
        // cannot prove which two features actually changed.
        func ids(_ filter: String?) throws -> Set<Int64> {
            let page = try engine.queryTable(layerId: layer, query: .init(offset: 0, limit: 25, sort: nil, filter: filter))
            XCTAssertEqual(page.total, Int64(page.rows.count))
            return Set(page.rows.map(\.featureId))
        }
        let all = try ids(nil)
        XCTAssertEqual(all.count, 24)
        XCTAssertEqual(try ids("(\(expression)) = 1.2"), snake)
        XCTAssertEqual(try ids("(\(expression)) = 0.8"), all.subtracting(snake))
        if !assisted { XCTAssertEqual(history.undoActionName, "Change Scoped Stroke Width") }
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
        try await ui.settle()
        await preview.compareTitle(target, pair: ProofTitlePair())
        guard preview.canApply else {
            return XCTFail("Title preview unavailable: \(preview.message ?? "no error") · \(preview.presentation) · pending \(doc.hasRegisteredDrafts)")
        }
        preview.selectedVariant = "B"
        try await ui.settle()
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
        try await wait("Prepared proof with terrain", timeout: 360) {
            proof.printCapture?.key.revision == engine.revision()
        }
        try await ui.settle()
        let content = try XCTUnwrap(ui.window.contentView)
        try await wait("Both print panes") { StudioSample.printedPanes(content) == 2 }
        try await ui.capture("publication-preflight")
        host.exportMap(nil)
        try await wait("Export") { ui.window.attachedSheet != nil }
        let sheet = try XCTUnwrap(ui.window.attachedSheet?.contentViewController as? NSHostingController<PageExportSheet>)
        let runner = sheet.rootView.runner
        runner.editCopy(try XCTUnwrap(proof.check?.report).settings.preset)
        runner.choices.pdfx = false
        try await wait("Updated PDF review") {
            runner.review.report != nil && !runner.review.loading &&
                runner.review.key == runner.review.current(runner.choices)
        }
        let delivery = try XCTUnwrap(runner.review.report)
        let key = try XCTUnwrap(runner.review.key)
        for (index, finding) in delivery.preflight.findings.enumerated()
            where finding.severity == "warning" && !delivery.isAccepted(index) {
            print("Studio sample warning", finding.code, finding.message)
            XCTAssertFalse(runner.canExport)
            runner.review.accept(index, at: key)
            XCTAssertTrue(runner.review.report?.isAccepted(index) == true, runner.review.error ?? "")
        }
        guard runner.canExport else { return XCTFail(runner.review.report?.gate ?? "Missing export admission") }
        let url = ui.output.appending(path: "Snake.pdf")
        await runner.destinationChosen(url, admission: try XCTUnwrap(runner.destinationAdmission))
        try await wait("Write PDF", timeout: 360) { !runner.isRunning }
        guard case .finished = runner.phase else { return XCTFail("Delivery failed: \(runner.phase)") }
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path + ".manifest.json"))
        let pdf = try XCTUnwrap(CGPDFDocument(url as CFURL))
        XCTAssertEqual(pdf.numberOfPages, 1)
        let printed = try XCTUnwrap(pdf.page(at: 1))
        let media = printed.getBoxRect(.mediaBox)
        XCTAssertGreaterThanOrEqual(media.width, 594)
        XCTAssertGreaterThanOrEqual(media.height, 841)
        let context = try XCTUnwrap(CGContext(data: nil, width: 600, height: 850, bitsPerComponent: 8, bytesPerRow: 2400,
            space: try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB)), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(CGColor(gray: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 600, height: 850))
        context.concatenate(printed.getDrawingTransform(.mediaBox, rect: CGRect(x: 0, y: 0, width: 600, height: 850), rotate: 0, preserveAspectRatio: true))
        context.drawPDFPage(printed)
        let rgba = try XCTUnwrap(context.data).assumingMemoryBound(to: UInt8.self)
        let marks = stride(from: 0, to: 600 * 850 * 4, by: 4).filter { rgba[$0] < 225 || rgba[$0 + 1] < 225 || rgba[$0 + 2] < 225 }
        // Verify B’s Lake fill and the new river ink in different regions.
        // Allow a small conversion tolerance for the display profile.
        func near(_ p: Int, _ red: Int, _ green: Int, _ blue: Int) -> Bool {
            abs(Int(rgba[p]) - red) < 10 && abs(Int(rgba[p + 1]) - green) < 10 && abs(Int(rgba[p + 2]) - blue) < 10
        }
        let titlePixels = marks.filter { $0 / 2400 < 100 && near($0, 21, 91, 113) }
        let riverPixels = marks.filter { $0 / 2400 > 125 && near($0, 26, 102, 147) }
        XCTAssertGreaterThan(titlePixels.count, 50, "Printed Lake title B")
        XCTAssertGreaterThan(riverPixels.count, 10, "Printed river ink")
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
        if installed {
            print("Studio installed publication", assisted ? "verified scoped proposal" : "manual recovery only")
            XCTAssertTrue(assisted, "No verified on-device proposal. Manual publication is separate evidence.")
        }
    }

    /// Use the profile chosen in Models, including its verified install records.
    /// Never change the real store or share it with a running test host.
    @MainActor
    private func prepareInstalledProfile(in root: URL) async throws {
        let source = LocalModelStore(), destination = AgentResources.modelStore
        // DebugAgentQARoot canonicalizes the private directory. Foundation
        // may spell the same directory as /tmp or /private/tmp.
        let qaRoot = root.resolvingSymlinksInPath().standardizedFileURL
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              destination.rootDirectory == qaRoot.appending(path: "Models", directoryHint: .isDirectory),
              destination.rootDirectory != source.rootDirectory.resolvingSymlinksInPath() else {
            throw StudioSample.Failure.requiresIsolatedHost
        }
        let selected = try XCTUnwrap(ProfileStore(url: source.profileURL).load(), "Choose a local profile in Models first")
        let profile = try XCTUnwrap(ModelCatalog.shipped().profiles.first {
            $0.id == selected.id && $0.text == selected.text && $0.vision == selected.vision
        }, "The selected models do not match the shipped profile")
        let references = profile.references.map(\.reference).filter { $0.kind == .mlx }
        for repo in Set(references.map(\.repo)) {
            let copy = destination.repoDirectory(repo: repo)
            try FileManager.default.copyItem(at: source.repoDirectory(repo: repo), to: copy)
            addTeardownBlock { try FileManager.default.removeItem(at: copy) }
        }
        let manager = try AgentResources.modelManagement()
        try await manager.setProfile(id: profile.id)
    }

    /// Never approve a tool request. Safe refusal is distinct from model success.
    @MainActor
    private func installedPublication(_ ui: StudioSample, expression: String, refresh: Bool) async throws -> Bool {
        let doc = ui.document
        let manager = try AgentResources.modelManagement()
        let profile = try await manager.checkSelectedProfile()
        let chat = doc.chatModel
        let before = try doc.engine.projectJson()
        let deadline = ContinuousClock.now + .seconds(240)
        while chat.loadingHistory && ContinuousClock.now < deadline { try await ui.settle() }
        XCTAssertFalse(chat.loadingHistory)
        ui.controller.showAssistant(nil)
        chat.includesSelection = false
        chat.composer = "Use the current revision \(doc.engine.revision()) and layer id \(ui.rivers). The exact reviewed width expression is \(expression). Inspect Rivers in this map. Propose a preview only for the two reaches named Snake River, changing stroke width from 0.8 to 1.2 pt. Preserve all other strokes, colors and labels. If you cannot preview just the named reaches, explain that limit. Do not apply edits."
        XCTAssertTrue(chat.canSend)
        chat.send()
        var denied = false
        while chat.busy && ContinuousClock.now < deadline {
            if chat.approval != nil { chat.deny(); denied = true }
            else if chat.question != nil || chat.nativeInput != nil { chat.stop() }
            try await ui.settle()
        }
        if chat.busy { chat.stop(); XCTFail("Local request exceeded deadline"); return false }
        let proposal = doc.proposalModel
        print("Studio installed run", profile.id, chat.modelName, chat.stage, chat.activity, chat.unavailable ?? "", "denied", denied, "proposal", proposal.hasProposal)
        for row in chat.rows.suffix(8) { print("Studio local evidence", row.kind.rawValue, row.text.prefix(360)) }
        while proposal.isBusy && ContinuousClock.now < deadline { try await ui.settle() }
        try await ui.capture(refresh ? "publication-refresh" : "publication-local")
        XCTAssertEqual(try doc.engine.projectJson(), before)
        let current = try JSONValue.parse(doc.engine.getStyle(layerId: ui.rivers))
        // Only accept a single step with the exact current target, engine
        // predicate and no changes to ink, labels, scale bounds or other rules.
        func matches() -> Bool {
            guard let record = proposal.record, record.documentID == doc.engine.documentId(),
                  record.allSteps.count == 1, let step = record.steps.first, step.layerID == ui.rivers,
                  step.before == current, var style = current.objectValue, var rules = style["rules"]?.arrayValue,
                  rules.count == 1, var rule = rules.first?.objectValue, var symbol = rule["symbol"]?.objectValue,
                  var layers = symbol["layers"]?.arrayValue, var stroke = layers.first?.objectValue,
                  stroke["type"]?.stringValue == "stroke" else { return false }
            stroke["width"] = .object(["sql": .string(expression)])
            layers[0] = .object(stroke)
            symbol["layers"] = .array(layers)
            rule["symbol"] = .object(symbol)
            rules[0] = .object(rule)
            style["rules"] = .array(rules)
            return step.after == .object(style)
        }
        // An unavailable terrain comparison and an incorrect proposal can
        // coexist. Check the actual step independently of preview readiness.
        let scoped = matches()
        print("Studio width review", refresh ? "refresh" : "initial", "scope and style match", scoped,
              "can apply", proposal.canApply, "denied", denied, "stage", chat.stage)
        if !denied, chat.stage == .completed, scoped, proposal.canApply { return true }
        if let message = proposal.message { print("Studio comparison unavailable", message.prefix(240)) }
        if proposal.hasProposal { await proposal.discard() }
        XCTAssertEqual(try doc.engine.projectJson(), before)
        return false
    }
}
