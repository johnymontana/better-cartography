// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import CartoAgent
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioTrail() async throws {
        let screenshots = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let output = try fixtureDirectory(in: screenshots)
        let doc = MapDocument()
        var closed = false
        defer { if !closed { doc.close() } }
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: "", output: screenshots)
        try await ui.resize(1340, 850)
        let m = try XCTUnwrap(host.layoutWorkspace?.model)

        let engine = doc.engine
        let workspace = try XCTUnwrap(host.processingWorkspace)
        let dem = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let local = output.appending(path: "Elevation.tif")
        try FileManager.default.copyItem(at: dem, to: local)
        try engine.savePackage(path: output.appending(path: "Blank.bcarto").path)

        let undo = try XCTUnwrap(doc.undoManager)
        undo.groupsByEvent = false
        defer {
            if undo.groupingLevel > 0 { undo.endUndoGrouping() }
            undo.groupsByEvent = true
        }

        doc.importTerrain(nil)
        let intake = workspace.intake
        intake.source = local.path
        intake.processingCRS = "EPSG:3857"
        intake.resolution = "100"
        intake.mapScale = "100000"
        intake.name = "Highlands"
        await intake.inspect()?.value
        await intake.prepare()?.value
        XCTAssertTrue(intake.canAdd, intake.error ?? intake.problem ?? "Expected a prepared DEM")
        try await ui.settle()
        workspace.onReview?()
        try await ui.capture("trail-grid")
        undo.beginUndoGrouping()
        intake.add()
        undo.endUndoGrouping()
        try await ui.settle()
        let source = try XCTUnwrap(doc.state.selectedLayerID)
        undo.beginUndoGrouping()
        host.zoomToFit(nil)
        undo.endUndoGrouping()
        try await ui.settle()
        try engine.savePackage(path: output.appending(path: "Highlands.bcarto").path)
        doc.generateContours(nil)
        let contours = try XCTUnwrap(workspace.terrain)
        contours.draft.interval = "10"

        let revision = engine.revision()
        let cancelled = try XCTUnwrap(contours.start())
        contours.run.discard()
        await cancelled.value
        XCTAssertFalse(contours.canAdd)
        XCTAssertEqual(engine.revision(), revision)
        await contours.start()?.value
        XCTAssertTrue(contours.canAdd)
        contours.run.discard()
        XCTAssertFalse(contours.canAdd)
        XCTAssertEqual(engine.revision(), revision)
        await contours.start()?.value
        let count = try XCTUnwrap(contours.run.featureCount)
        XCTAssertGreaterThan(count, 0)
        XCTAssertTrue(workspace.terrainStatus.contains(count.formatted()))
        XCTAssertTrue(contours.canAdd)
        XCTAssertEqual(engine.listLayers().count, 1)
        try await ui.settle()
        workspace.onReview?()
        try await ui.capture("trail-contours")
        undo.beginUndoGrouping()
        XCTAssertTrue(contours.add())
        undo.endUndoGrouping()
        workspace.onClose?()
        try await ui.capture("trail-added")
        XCTAssertEqual(engine.listLayers().count, 2)

        let contoursID = try XCTUnwrap(engine.listLayers().first { $0.id != source }?.id)
        XCTAssertEqual(try engine.contourSourceInfo(layerId: contoursID).interval, 10)
        undo.groupsByEvent = true
        let route = output.appending(path: "Route.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"Lookout","gpx_id":"trk:1"},
        "geometry":{"type":"LineString","coordinates":[[10.015,50.075],[10.065,50.075]]}}]}
        """#.utf8).write(to: route)
        XCTAssertTrue(doc.performEngineEdit("Route", changesSchema: true) { engine in
            _ = try engine.importVector(path: route.path, name: "High Route")
            return true
        })

        let initial = try XCTUnwrap(engine.listLayers().first { $0.name == "High Route" })
        doc.state.selectedLayerIDs = [initial.id]
        try await ui.settle()
        let layer = try await editTrail(ui, original: initial.id)
        doc.state.selectedLayerIDs = [layer.id]

        // Distinguish the surveyed route from its editable extension in both frames.
        XCTAssertTrue(doc.performEngineEdit("Trail ink", changesSchema: false) { engine in
            try engine.setSimpleStyle(layerId: layer.id, style: .init(
                fill: nil, stroke: .init(r: 12, g: 97, b: 111, a: 255), strokeWidth: 3))
        })
        let dataExport = DataExportModel(document: doc)
        await dataExport.load().value
        dataExport.draft.format = "geojson"
        XCTAssertEqual(dataExport.draft.layers.map(\.id), [layer.id])
        await dataExport.preview()?.value
        let out = output.appending(path: "Trail.geojson")
        _ = try XCTUnwrap(dataExport.review, dataExport.message ?? "Missing geographic export preview")
        XCTAssertNil(dataExport.export(to: out, replace: false))
        dataExport.accepted = true
        await dataExport.export(to: out, replace: false)?.value
        await dataExport.publication?.value
        guard dataExport.output == out else { return XCTFail(dataExport.message ?? "Missing publication") }
        let geo = try JSONValue.parse(String(contentsOf: out, encoding: .utf8))
        let points = try XCTUnwrap(geo["features"]?.arrayValue?.first?["geometry"]?["coordinates"]?.arrayValue)
        XCTAssertEqual(points.count, 3)
        XCTAssertEqual(try XCTUnwrap(points.last?.arrayValue?.first?.doubleValue), 10.074, accuracy: 0.00001)
        XCTAssertEqual(try XCTUnwrap(points.last?.arrayValue?.last?.doubleValue), 50.075, accuracy: 0.00001)
        let copy = MapDocument()
        defer { copy.close() }
        let reimport = try copy.engine.importVector(path: out.path, name: "Reopened")
        let rows = try copy.engine.queryTable(layerId: reimport.id, query: .init(offset: 0, limit: 2, sort: nil, filter: "code = 'Lookout'"))
        XCTAssertEqual(rows.total, 1)
        try await ui.settle()
        // The profile samples the source raster, not its shaded display.
        XCTAssertTrue(doc.performEngineEdit("Profile source", changesSchema: true) { engine in
            let raw = try engine.importRaster(path: local.path, name: "Survey")
            try engine.setLayerVisibility(id: raw.id, visible: false)
            return true
        })
        let survey = try XCTUnwrap(engine.listLayers().first { $0.name == "Survey" })
        doc.state.selectedLayerIDs = [layer.id]
        host.showLayout()
        let page = try XCTUnwrap(m.addPage(.a4, landscape: true))
        m.fitPage()
        m.unit = .points
        _ = try doc.engine.zoomToAll()
        let first = try XCTUnwrap(m.addMapFrame())
        let second = try XCTUnwrap(m.addMapFrame())
        let centre = [1_117_647.688, 6_459_274.665]
        for (id, x) in [(first, 36.0), (second, 441.0)] {
            XCTAssertTrue(m.setFrameBox(id, .init(origin: [x, 348], size: [364, 216]), actionName: "Position"))
            XCTAssertTrue(m.setFrame(id, .init(center: centre, scaleDenominator: 60_000, clip: true), actionName: "Set extent"))
        }
        m.setSelection([second])
        try await ui.settle()
        try doc.engine.savePackage(path: output.appending(path: "Lookout.bcarto").path)
        let original = try doc.engine.artFrameGet(artId: first)
        let freeze = try FreezeArtworkModel(layer: layer, layout: m)
        XCTAssertEqual(freeze.options.frame, second)
        freeze.options.hideOriginal = true
        await freeze.prepare()
        XCTAssertTrue(freeze.canApply, freeze.errorMessage ?? "No freeze review")
        XCTAssertTrue(freeze.apply())
        XCTAssertEqual(try doc.engine.artFrameGet(artId: first), original)
        try await ui.settle()
        try await ui.capture("trail-frozen")
        let profile = RouteProfileModel(layout: m, pageID: page.id)
        profile.request.source.route = layer.id
        profile.request.source.dem = survey.id
        profile.request.source.keyColumn = "code"
        profile.request.source.key = "Lookout"
        profile.request.source.missingUnit = "metres"
        profile.request.chart.units = "imperial"
        await profile.preview()
        XCTAssertTrue(profile.canApply, profile.errorMessage ?? "Profile was not ready")
        let sample = try XCTUnwrap(profile.review)
        XCTAssertEqual(sample.positions.count, sample.report.metrics.positions)
        // The three vertices span 0.059° of longitude at 50.075° N.
        XCTAssertEqual(sample.report.metrics.lengthM, 4_224, accuracy: 30)
        XCTAssertTrue(profile.apply())
        let profileID = try XCTUnwrap(m.selection.items.first?.id)
        try await ui.settle()
        try await ui.capture("trail-profile")

        try await placeTrailMarks(ui, page: page.id, layout: m)
        try await placeTrailImage(ui, page: page.id, layout: m, output: output)
        let nodes = try engine.artList(pageId: page.id)
        let items = LayoutArtItem.decodeList(nodes)
        XCTAssertTrue(items.contains { $0.groupMask?.kind == "luminance" })
        try await ui.capture("trail-plate")
        XCTAssertTrue(host.switchStudio(to: .proof))
        let session = try XCTUnwrap(host.studio.review)
        session.printReview = true
        for _ in 0..<160 where session.printCapture == nil { try await ui.settle() }
        XCTAssertEqual(session.printCapture?.key.revision, engine.revision())
        let content = try XCTUnwrap(window.contentView)
        for _ in 0..<40 where StudioSample.printedPanes(content) != 2 { try await ui.settle() }
        XCTAssertEqual(StudioSample.printedPanes(content), 2, "Both proof panes must actually draw the relief")
        try await ui.capture("trail-print")
        session.plates.overprint = true
        try await ui.settle()
        for _ in 0..<80 where StudioSample.printedPanes(content) != 2 { try await ui.settle() }
        XCTAssertTrue(session.plates.enabled)
        XCTAssertEqual(StudioSample.printedPanes(content), 2, "Plate detail and document must share resolution")
        session.endPrintReview()
        XCTAssertTrue(host.switchStudio(to: .workbench))
        let type = "com.bettercartography.bcarto.project"
        let file = output.appending(path: "Trail.bcarto")
        try await withCheckedThrowingContinuation { (c: CheckedContinuation<Void, Error>) in
            doc.save(to: file, ofType: type, for: .saveOperation) { error in
                if let error { c.resume(throwing: error) } else { c.resume() }
            }
        }
        let originalID = engine.documentId()
        doc.close()
        closed = true
        // Remove only our temporary inputs. The project must stand alone.
        for input in [local, route, output.appending(path: "Channel.png")] {
            try FileManager.default.moveItem(at: input, to: input.appendingPathExtension("moved"))
        }
        let opened = MapDocument()
        defer { opened.close() }
        do { try opened.read(from: file, ofType: type) }
        catch { return XCTFail("Offline open failed. \(String(reflecting: error))") }
        let back = opened.engine
        XCTAssertEqual(back.documentId(), originalID)
        XCTAssertEqual(try back.artList(pageId: page.id), nodes)
        XCTAssertEqual(try back.contourSourceInfo(layerId: contoursID).interval, 10)
        let retained = try CatalogJSON.decode(RouteProfileModel.Saved.self,
            from: back.describeRouteProfile(artId: profileID))
        XCTAssertEqual(retained.request.chart.units, "imperial")
        XCTAssertEqual(retained.request.source.route, layer.id)
        XCTAssertEqual(retained.request.source.key, "Lookout")
        XCTAssertEqual(retained.request.source.dem, survey.id)
        XCTAssertEqual(try back.artFrameGet(artId: first), original)
        XCTAssertTrue(try LinkedImageInventory.read(back).links.isEmpty)
        let svg = output.appending(path: "Trail.svg")
        do {
            _ = try await Task.detached(priority: .userInitiated) {
                let job = try back.preparePageExport(pageId: page.id, svg: true, dpi: 144, includeBleed: false, svgUnit: .mm)
                return try job.run(path: svg.path, listener: nil)
            }.value
        } catch {
            return XCTFail("Offline artwork export failed. \(String(reflecting: error))")
        }
        let drawing = try String(contentsOf: svg, encoding: .utf8)
        XCTAssertTrue(drawing.contains("<svg"))
        XCTAssertTrue(drawing.prefix(800).contains(#"width="297mm" height="210mm""#))
        // One embedded relief per frame plus the portable channel image.
        XCTAssertEqual(drawing.components(separatedBy: "<image ").count - 1, 3)
        XCTAssertTrue(drawing.contains(#"data-name="Frozen artwork" transform="matrix(1 0 0 1 441 348)""#))
        XCTAssertTrue(drawing.contains(#"data-name="Beacon" transform="matrix(1 0 0 1 550 240)""#))
        XCTAssertTrue(drawing.contains(#"data-name="Beacon" transform="matrix(1 0 0 1 562 252)""#))
        XCTAssertEqual(drawing.components(separatedBy: ##"stroke="#0c616f" stroke-width="3""##).count - 1, 2)
        XCTAssertFalse(drawing.contains("file://"))
        XCTAssertFalse(drawing.contains(screenshots.path))
    }

    @MainActor
    private func editTrail(_ ui: StudioSample, original: String) async throws -> LayerSummary {
        let doc = ui.document
        XCTAssertTrue(ui.controller.switchStudio(to: .drawing))
        try await ui.settle()
        doc.showGeographicFeatures(nil)
        try await ui.settle()
        let sheet = try XCTUnwrap(ui.window.attachedSheet)
        let panel = try XCTUnwrap(sheet.contentViewController as? NSHostingController<GeographicEditInspector>)
        let edit = panel.rootView.model
        func ready() async throws {
            for _ in 0..<60 where edit.request.isLoading { try await ui.settle() }
            XCTAssertFalse(edit.request.isLoading)
        }
        try await ready()
        edit.draft.key = "code"
        edit.draft.name = "High Route · Survey"
        await edit.preview()?.value
        XCTAssertTrue(edit.apply(), edit.message ?? "No copy")
        try await ready()
        XCTAssertNotEqual(edit.layerID, original)
        XCTAssertTrue(edit.beginExtension())
        edit.draft.x = "10.074"
        edit.draft.y = "50.075"
        await edit.preview()?.value
        XCTAssertTrue(edit.apply(), edit.message ?? "No extension")
        try await ready()
        XCTAssertEqual(edit.selected?.geometry.vertices.count, 3)
        let layer = try XCTUnwrap(doc.engine.listLayers().first { $0.id == edit.layerID })
        edit.cancel()
        try await ui.settle()
        XCTAssertTrue(ui.controller.switchStudio(to: .workbench))
        return layer
    }

    @MainActor
    private func placeTrailMarks(_ ui: StudioSample, page: String, layout m: LayoutWorkspaceModel) async throws {
        let doc = ui.document
        let source = ##"{"name":"Beacon","at_pt":[460,230],"size_pt":[36,36],"fill":"#326675"}"##
        var beacon = ""
        XCTAssertTrue(doc.performEngineEdit("Place Beacon") { engine in
            let json = try engine.artAddRect(pageId: page, specJson: source)
            beacon = try JSONDecoder().decode(LayoutArtItem.self, from: Data(json.utf8)).id
            return true
        })
        try await ui.settle()
        m.selectItems([beacon])
        let blank = try XCTUnwrap(m.artworkLibrary())
        XCTAssertTrue(m.applyLibraryEdit(["type": "new_symbol", "name": "Beacon", "art_ids": [beacon]], "New Symbol", snapshot: blank))
        let library = try XCTUnwrap(m.artworkLibrary())
        let definition = try XCTUnwrap(library.symbols.first)
        XCTAssertTrue(m.placeSymbol(library.drag(definition), on: page, at: CGPoint(x: 550, y: 240)))
        let second = try XCTUnwrap(m.selection.items.first)
        try await ui.settle()

        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let task = try XCTUnwrap(m.copyArtwork(cut: false, to: board))
        let copied = await task.value
        XCTAssertTrue(copied)
        XCTAssertTrue(m.pasteArtwork(inPlace: false, from: board))
        let pasted = try XCTUnwrap(m.selection.items.first?.id)
        XCTAssertNotEqual(pasted, second.id)
        var mask = ""
        XCTAssertTrue(doc.performEngineEdit("Add mask") { engine in
            let json = try engine.artAddRect(pageId: page, specJson: ##"{"name":"Shade","at_pt":[535,218],"size_pt":[36,64],"fill":"#999999"}"##)
            mask = try JSONDecoder().decode(LayoutArtItem.self, from: Data(json.utf8)).id
            return true
        })
        m.selectItems([second.id, pasted, mask])
        XCTAssertTrue(m.groupSelection())
        let scope = try XCTUnwrap(m.pathScope)
        XCTAssertTrue(m.applyPathAction(.mask(mask, kind: "luminance", invert: true, clip: false), scope: scope))
        try await ui.settle()
        let scopeAfter = try XCTUnwrap(m.pathScope)
        let applied = try XCTUnwrap(scopeAfter.items.first?.groupMask)
        XCTAssertEqual(applied.by, mask)
        XCTAssertEqual(applied.invert, true)
        XCTAssertEqual(applied.clip, false)
        XCTAssertEqual(Set(scopeAfter.children.map(\.id)), Set([second.id, pasted, mask]))
        try await ui.capture("trail-mask")
    }

    @MainActor
    private func placeTrailImage(_ ui: StudioSample, page: String, layout m: LayoutWorkspaceModel, output: URL) async throws {
        let doc = ui.document
        let linked = try studioSurface("Channel.png", true, in: output)
        let store = LinkedImageGrantStore(directory: output.appending(path: "SampleGrants"))
        doc.linkedImages.stop()
        doc.linkedImages = LinkedImageCoordinator(document: doc, store: store)
        let grant = try LinkedImageGrant(url: linked, portability: "permitted", documentID: doc.engine.documentId())
        let token = try store.register(grant)
        let data = try Data(contentsOf: linked)
        var item = ""
        XCTAssertTrue(doc.performScopedEngineEdit("Place Linked Image") { engine, admission in
            let record = try engine.artAddLinkedImage(admission: admission, documentId: engine.documentId(),
                expectedRevision: engine.revision(), pageId: page, specJson: #"{"path":"","at_pt":[620,36],"width_pt":180}"#,
                bookmark: token, sourceName: "Channel.png", bytes: data, portability: "permitted")
            item = try JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8)).id
            return true
        })
        try await ui.settle()
        m.selectItems([item])
        let ready = try await doc.linkedImages.refresh(force: true)
        XCTAssertEqual(ready.links.first?.hasReadableCopyPermission, true)

        let link = try XCTUnwrap(ready.links.first)
        XCTAssertTrue(doc.performScopedEngineEdit("Embed Image") { engine, admission in
            _ = try engine.assetLinkEmbed(admission: admission, documentId: ready.documentId, instance: ready.instance,
                                          expectedRevision: ready.revision, bookmark: link.bookmark)
            return true
        })
        let inventory = try await doc.linkedImages.refresh(force: true)
        XCTAssertTrue(inventory.links.isEmpty)
        try await ui.settle()
    }
}
