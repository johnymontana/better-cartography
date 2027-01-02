// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import PDFKit
import XCTest
@testable import BetterCartography

extension Journey {
    @MainActor private final class PendingPageEdit {
        var edit: (() throws -> Void)?

        func apply() throws {
            let action = edit
            edit = nil
            try action?()
        }
    }

    enum HikingSample: String {
        case fictional = "hiking"
        case westShore = "jenny"

        var area: String { self == .westShore ? "Jenny Lake west shore" : "Fictional Valley" }
        var projection: String { self == .westShore ? "EPSG:26912" : "EPSG:26914" }
        var segments: Int64 { self == .westShore ? 11 : 2 }
        var vectorPrefix: String { self == .westShore ? "testdata/hiking/" : "evals/skills/data/hiking-" }
        var elevation: String {
            self == .westShore ? "testdata/hiking/elevation.tif" : "testdata/catalog-fixtures/raster/dem-4269-1as.tif"
        }
        var indexMetres: Int { self == .westShore ? 2200 : 1600 }
        var scale: Double { self == .westShore ? 9000 : 2800 }

        // Label positions use the original layer CRS. Keep the two GNIS names
        // south of their points and clear of the overlook and canyon trails.
        var pins: [(filter: String, x: Double, y: Double)] {
            switch self {
            case .fictional: [("site_id = 'P1'", -99.99932, 40.49596)]
            case .westShore:
                [("gnis_id = '1597141'", -110.7563242, 43.76608),
                 ("gnis_id = '1598649'", -110.7514691, 43.76634)]
            }
        }

        var furniture: [(Int, String, Int)] {
            switch self {
            case .fictional:
                [(46, area, 24), (68, "Practice walk   /   1:2,800   /   Contours 20 m", 11),
                 (776, "Trails, landmarks and sample DEM by Better Cartography, CC0", 10),
                 (797, "Synthetic exercise only. Do not use for navigation.", 10)]
            case .westShore:
                [(46, area, 24), (68, "Grand Teton National Park, Wyoming   /   1:9,000   /   Contours 20 m", 11),
                 (761, "Trails from the National Park Service via USGS The National Map, March 2026.", 10),
                 (777, "Names from USGS GNIS. Elevation from USGS 3DEP, NAVD88 metres.", 10),
                 (797, "Access and conditions unverified. Do not use for navigation.", 10)]
            }
        }

        var requiredText: [String] {
            switch self {
            case .fictional: ["fictionalvalley", "trailhead", "lookout", "fork", "cc0", "1:2,800"]
            case .westShore: ["jennylakewestshore", "hiddenfalls", "inspirationpoint", "cascadecanyon",
                              "nationalparkservice", "usgsthenationalmap", "usgsgnis", "usgs3dep", "navd88",
                              "1:9,000", "accessandconditionsunverified"]
            }
        }
    }

    /// The scripted SDK chooses tools. Native imports, terrain jobs, map and
    /// print artwork, file approval, PDF readback and reopening are real.
    func hikingPage(_ sample: HikingSample) async throws {
        let slug = sample.rawValue
        let document = MapDocument()
        let manager = NSDocumentController.shared
        defer { if manager.documents.contains(document) { document.close() } }
        let engine = document.engine
        try nativeEdit(document) {
            _ = try engine.setCrs(crs: "EPSG:4326")
            switch sample {
            case .fictional:
                try engine.setViewExtent(extent: .init(minX: -100, minY: 40.49555, maxX: -99.99555, maxY: 40.5))
            case .westShore:
                try engine.setViewExtent(extent: .init(minX: -110.76333, minY: 43.75667, maxX: -110.73667, maxY: 43.77667))
            }
            document.registerEngineUndo(actionName: "Set hiking map view")
        }
        document.state.refresh(from: engine)
        let prompt = "Make a hiking map for this valley with trails, landmarks, contour lines and a key. I want a printable page."
        var script: [FakeTurn] = []
        func call(_ name: String, _ json: String = "{}") {
            script.append(.init(steps: [.toolCall(name: name, argumentsJSON: json)]))
        }
        func read(_ skill: String) { call("read_skill", #"{"id":"\#(skill)"}"#) }
        func inspect(_ skill: String, operation: String = "layer.tree.list") {
            read(skill)
            call("switch_phase", #"{"phase":"document_data","reason":"\#(operation)"}"#)
            call(operation.replacingOccurrences(of: ".", with: "_"))
            call("finish", #"{"summary":"Review the inspected inputs in the app.","outcome":"done"}"#)
        }
        read("catalog-plans")
        call("catalog_proposal_get", #"{"text":"Get trails and elevation for this map","area":"map_extent"}"#)
        inspect("local-intake")
        inspect("local-intake")
        inspect("projection-selection", operation: "projection.crs.get")
        inspect("terrain-intake")
        inspect("contours")
        read("style-labels")
        call("layer_tree_list")
        call("layer_style_get", #"{"layer_id":"trail"}"#)
        call("layer_style_get", #"{"layer_id":"site"}"#)
        call("agent_proposal_begin")
        read("compose-page")
        // The edit during export preparation must stop before a model turn.
        if sample == .fictional { read("page-preflight") }
        read("page-preflight")
        read("page-export")
        read("page-preflight")
        read("page-export")
        inspect("projection-selection", operation: "projection.crs.get")

        let resolver: FakeToolArgumentsResolver = { operation, json in
            guard ["layer_style_get", "agent_proposal_begin"].contains(operation) else { return json }
            let layers = engine.listLayers().filter { $0.kind == "vector" }
            guard let line = try layers.first(where: {
                try engine.describeLayer(layerId: $0.id).geometryType == "LINESTRING" &&
                    engine.terrainVectorLineage(layerId: $0.id) == nil
            }), let site = try layers.first(where: {
                try engine.describeLayer(layerId: $0.id).geometryType == "POINT"
            }) else { throw CocoaError(.fileReadCorruptFile) }
            if operation == "layer_style_get" {
                let layer = json.contains("trail") ? line.id : site.id
                return #"{"layer_id":"\#(layer)"}"#
            }
            return ##"""
            {"title":"Walk and landmarks","rationale":"A dark 2.2 pt trail over fine contours, with point names taken from the source field. Review readability at trim.","base_revision":\##(engine.revision()),"steps":[
              {"operation":"layer.style.set_patch","arguments":{"layer_id":"\##(line.id)","patch":[
                 {"op":"replace","path":"/rules/0/symbol/layers","value":[{"type":"stroke","color":"#73364c","width":2.2}]}]}},
              {"operation":"layer.style.set_patch","arguments":{"layer_id":"\##(site.id)","patch":[
                 {"op":"replace","path":"/rules/0/symbol/layers","value":[
                   {"type":"marker","size":8,"shape":"circle","fill":"#113c51","stroke":{"color":"#ffffff","width":1}},
                   {"type":"label","text":{"sql":"name"},"size":11,"color":"#113c51","halo":{"color":"#ffffff","width":1}}]}]}}
            ]}
            """##
        }
        let change = PendingPageEdit()
        let (chat, window) = try await prepareReview(document, goal: prompt, script: script,
                                                    onPrepare: { try change.apply() }, resolve: resolver)
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        var request = try XCTUnwrap(chat.mapBrief?.request, chat.unavailable ?? chat.activity)
        XCTAssertEqual(request.purpose, "Trail map")
        XCTAssertFalse(try XCTUnwrap(chat.mapBrief).hikingReady)
        request.audience = "Cartography students"
        request.area = sample.area + " • current view"
        request.medium = "A4 · PDF"
        request.orientation = "Portrait"
        chat.updateBrief(request)
        try await wait("Audience and area correction") { !chat.busy }
        try await Task.sleep(for: .milliseconds(300))
        try capture(window, "\(slug)-brief")
        chat.startHike(try XCTUnwrap(chat.mapBrief), document: document)
        let guide = try XCTUnwrap(chat.hike)
        func run(_ action: AgentHikingGuide.Action) async throws {
            try await wait("Ready for \(action.rawValue)") { !guide.reading && chat.canResume }
            await chat.hikingStep(action, guide: guide, document: document)
            try await wait(action.rawValue) { !chat.busy || chat.question != nil }
            XCTAssertNil(guide.message)
        }
        func confirm(_ role: AgentHikingGuide.Role, _ id: String) async throws {
            document.state.selectedLayerIDs = [id]
            try await wait("Review \(role)") { !guide.reading }
            await guide.check(role, document: document, chat: chat)
            XCTAssertEqual(guide.inputs[role]?.id, id, guide.message ?? "\(role) missing")
        }

        try await run(.catalog)
        let review = try XCTUnwrap(chat.workflow, chat.unavailable ?? chat.activity)
        XCTAssertEqual(review.data?.missing, [.trails, .elevation])
        let card = document.catalogPlanProposal
        try await wait("Overture source terms") { card.descriptions["overture.transportation"] != nil }
        try capture(window, "\(slug)-sources")
        XCTAssertTrue(controller.openCatalogPlan(card))
        await catalog.settleInterpretation()
        await catalog.settle()
        XCTAssertNotNil(catalog.plan)
        XCTAssertFalse(engine.jobList().contains { $0.operationId == "catalog.acquisition.run" })
        controller.showInspector(tab: .assistant)
        chat.dismissWorkflow(review.id)
        XCTAssertTrue(chat.hike === guide)
        XCTAssertNil(chat.workflow)
        XCTAssertTrue(engine.listLayers().isEmpty)
        let destination = evidence.appending(path: "\(slug).pdf")
        XCTAssertFalse(FileManager.default.fileExists(atPath: destination.path))

        let repo = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../..").standardized
        func local(_ file: String, count: Int64) async throws -> String {
            try await run(.local)
            let card = try XCTUnwrap(chat.importReview)
            if file == "trails" {
                let broken = root.appending(path: "Broken.geojson")
                try Data(#"{"type":"FeatureCollection","features":["#.utf8).write(to: broken)
                let refused = try XCTUnwrap(card.present(broken, document: document, chat: chat))
                try await wait("Reject partial trail file") { refused.message != nil && !refused.request.isLoading }
                XCTAssertNil(refused.report)
                XCTAssertTrue(engine.listLayers().isEmpty)
                XCTAssertTrue(guide.inputs.isEmpty)
                XCTAssertFalse(FileManager.default.fileExists(atPath: destination.path))
                refused.host?.dismiss(nil)
                try await wait("Close failed intake") { window.attachedSheet == nil }
            }
            let source = repo.appending(path: "\(sample.vectorPrefix)\(file).geojson")
            let model = try XCTUnwrap(card.present(source, document: document, chat: chat))
            try await wait("Inspect \(file)") { model.report != nil && !model.request.isLoading }
            let draft = try XCTUnwrap(model.drafts.first)
            XCTAssertEqual(draft.layer.rows, UInt64(count))
            draft.include = true
            draft.accepted = true
            try await nativeAsyncEdit(document) {
                let publication = try XCTUnwrap(model.add())
                await publication.value
            }
            XCTAssertNil(model.message)
            try await wait("Read \(file)") { !card.layers.isEmpty && window.attachedSheet == nil }
            let id = try XCTUnwrap(card.layers.first?.id)
            XCTAssertEqual(try engine.describeLayer(layerId: id).rowCount, count)
            return id
        }
        let trail = try await local("trails", count: sample.segments)
        let sites = try await local("landmarks", count: 3)
        try await run(.projection)
        let projection = try XCTUnwrap(chat.projectionReview)
        let beforeCheck = engine.revision()
        await projection.check(document: document, chat: chat, analysis: true)
        XCTAssertEqual(engine.revision(), beforeCheck)
        XCTAssertNil(projection.choice)
        let measurement = try XCTUnwrap(projection.message, "No measurement check")
        switch sample {
        case .fictional:
            XCTAssertTrue(measurement.contains("scale error"), measurement)
        case .westShore:
            // The WGS 84 trails and NAD83 landmarks need separate measurement checks.
            XCTAssertEqual(measurement, "Select one source CRS in Measurements and check its full extent.")
        }
        try nativeEdit(document) {
            XCTAssertTrue(document.performEngineEdit("Choose UTM") { try $0.setCrs(crs: sample.projection) })
        }
        XCTAssertEqual(engine.crs(), sample.projection)
        let trailCRS = try engine.describeLayer(layerId: trail).crs
        let siteCRS = try engine.describeLayer(layerId: sites).crs
        XCTAssertEqual(trailCRS, "EPSG:4326")
        XCTAssertEqual(siteCRS, sample == .westShore ? "EPSG:4269" : "EPSG:4326")
        try log("\(slug) projection: trails \(trailCRS), landmarks \(siteCRS), display \(engine.crs()). \(measurement)")

        // The west shore's translucent relief needs an extra surface. Bound
        // the 2× drawable before import, keeping the full extent and Final render.
        if sample == .westShore && window.backingScaleFactor > 1 {
            var frame = window.frame
            frame.size = NSSize(width: MapShellLayout.inspectorCollapseWidth,
                                height: MapShellLayout.minimumWindowHeight)
            window.setFrame(frame, display: true)
        }
        try await run(.terrain)
        let source = repo.appending(path: sample.elevation)
        let intake = try XCTUnwrap(chat.importReview)
        let dem = try XCTUnwrap(intake.presentTerrain(source, document: document, chat: chat))
        try await wait("DEM ready") { dem.inspection != nil || dem.problem != nil }
        if sample == .westShore {
            // The TIFF has no height unit tag. Use the checked 3DEP metadata.
            dem.unit = "metres"
            await dem.inspect()?.value
            let grid = try XCTUnwrap(dem.inspection?.info, dem.problem ?? "Missing 3DEP inspection")
            XCTAssertEqual(grid.width, 96)
            XCTAssertEqual(grid.height, 72)
            XCTAssertEqual(grid.verticalUnit, .metres)
            XCTAssertTrue(grid.horizontalCrs?.contains("4269") == true)
        }
        dem.processingCRS = sample.projection
        dem.resolution = "30"
        dem.confirmed = true
        await dem.prepare()?.value
        XCTAssertNotNil(dem.prepared, dem.problem ?? "Missing grid")
        try await nativeAsyncEdit(document) {
            let publication = try XCTUnwrap(dem.add(), dem.problem ?? "Cannot add elevation")
            await publication.value
        }
        try await wait("Verify prepared DEM") { !intake.layers.isEmpty && window.attachedSheet == nil }
        let elevation = try XCTUnwrap(intake.layers.first?.id)
        let bounds = try XCTUnwrap(engine.dataExtent())
        try nativeEdit(document) {
            if sample == .westShore {
                XCTAssertTrue(document.performEngineEdit("Lighten relief beneath the trail") {
                    try $0.setLayerOpacity(id: elevation, opacity: 0.42)
                })
            }
            if bounds != engine.viewExtent() {
                XCTAssertTrue(document.performEngineEdit("Fit hiking inputs", onError: { XCTFail(String(describing: $0)) }) {
                    try $0.setViewExtent(extent: bounds)
                    return true
                })
            }
        }
        try await confirm(.elevation, elevation)
        guide.interval = "20"
        try await run(.contours)
        let contour = try XCTUnwrap(chat.contourReview)
        await contour.prepare(document: document, chat: chat)
        try nativeEdit(document) {
            XCTAssertTrue(contour.add(document: document, chat: chat), contour.message ?? "No contours")
        }
        let lines = try XCTUnwrap(contour.resultID)
        let index = try engine.queryTable(layerId: lines, query: .init(offset: 0, limit: 1, sort: nil,
            filter: "is_index AND elevation_m = \(sample.indexMetres)"))
        XCTAssertGreaterThan(index.total, 0)
        // Give the intermediate lines at least one pixel at the 144 dpi
        // proof resolution. Preserve the index filter and both key entries.
        try nativeEdit(document) {
            XCTAssertTrue(document.performEngineEdit("Set print contour weights") { engine in
                try engine.setStyle(layerId: lines, json: ##"""
                {"rules":[
                  {"name":"Index contours","filter":"is_index","symbol":{"layers":[{"type":"stroke","color":"#795d45","width":0.9}]}},
                  {"name":"Intermediate contours","filter":"NOT is_index","symbol":{"layers":[{"type":"stroke","color":"#94765c","width":0.5}]}}
                ]}
                """##)
            })
            for id in [trail, sites] {
                let end = engine.listLayers().filter { $0.parentId == nil }.count
                _ = document.performEngineEdit("Place above contours") { try $0.moveLayer(id: id, parentId: nil, index: UInt32(end - 1)) }
            }
        }
        // The design proposal must keep every pin and its original point.
        let pins = try sample.pins.map { anchor in
            let point = try engine.queryTable(layerId: sites, query: .init(offset: 0, limit: 2, sort: nil, filter: anchor.filter))
            XCTAssertEqual(point.total, 1)
            return (id: try XCTUnwrap(point.rows.first).featureId, x: anchor.x, y: anchor.y)
        }
        try nativeEdit(document) {
            for pin in pins {
                XCTAssertTrue(document.performEngineEdit("Move landmark label below its point") { engine in
                    try engine.setLabelOverride(layerId: sites, featureId: pin.id, labelOverride:
                        .init(position: .init(x: pin.x, y: pin.y), rotationDeg: nil, hidden: false, text: nil))
                })
            }
        }
        try await confirm(.elevation, elevation)
        try await confirm(.contours, lines)
        try await confirm(.trails, trail)
        try await confirm(.sites, sites)
        // The layer checks can finish while relief is still rendering. Do
        // not start both proposal previews on top of that first render.
        try await wait("Final hiking relief before design") {
            try engine.terrainRenderStatus().contains {
                $0.layerId == elevation && $0.stage == .ready && $0.displayedQuality == .final
                    && !$0.compatibleFallback
            } && !engine.lastFrameWasStale()
        }
        try await run(.design)
        let proposal = document.proposalModel
        try await wait("Trail and landmark comparison") { !proposal.isBusy }
        let comparison = try XCTUnwrap(proposal.canApply ? proposal.record : nil,
                                       proposal.message ?? chat.rows.last?.text ?? "Missing style review")
        XCTAssertEqual(comparison.targets, [trail, sites])
        XCTAssertTrue(chat.hike === guide)
        XCTAssertNil(chat.workflow, "The hiking design must not also offer a separate PNG workflow")
        try capture(window, "\(slug)-design")
        try await nativeAsyncEdit(document) { await proposal.apply() }
        XCTAssertTrue(chat.hike === guide)
        XCTAssertNil(chat.workflow)
        try await confirm(.trails, trail)
        try await confirm(.sites, sites)
        let independent = guide.inputs[.contours]
        try nativeEdit(document) {
            XCTAssertTrue(document.performEngineEdit("Edit the trail") { engine in
                switch sample {
                case .fictional:
                    try engine.setColumn(layerId: trail, name: "name", expr: "CASE WHEN trail_id = 'T1' THEN 'High path' ELSE name END")
                case .westShore:
                    // Invalidate the presentation without altering NPS geometry or names.
                    _ = try engine.setLayerOpacity(id: trail, opacity: 0.95)
                }
                return true
            })
        }
        try await wait("Recheck trail") { !guide.reading }
        await guide.check(document: document, chat: chat)
        XCTAssertNil(guide.inputs[.trails])
        XCTAssertNotNil(guide.inputs[.sites])
        XCTAssertEqual(guide.inputs[.contours], independent)
        XCTAssertFalse(guide.complete)
        try await confirm(.trails, trail)
        // The last input check selected just the trail. Finish its applied
        // style review and request a layout of the whole map.
        try await wait("Finish hiking design review") { !proposal.isBusy && chat.canChangeIncludesSelection }
        proposal.hideCard()
        let includeSelection = chat.includesSelection
        chat.includesSelection = false
        try document.flushPendingDocumentEdits()
        try await document.synchronizeAgentContext(attachSelection: false)
        try await rendered(document, "\(slug)-map", terrainIDs: [elevation])

        // The engine refuses agent page commits during a native Undo group.
        // The synthetic clicks above can otherwise share one AppKit event.
        let undo = try XCTUnwrap(document.undoManager)
        XCTAssertEqual(undo.groupingLevel, 0)
        let layoutRevision = engine.revision()
        try await run(.layout)
        let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing page review")
        XCTAssertEqual(question.options, ["Set up page", "Cancel"])
        XCTAssertTrue(question.question.contains("210 × 297 mm"))
        XCTAssertEqual(engine.revision(), layoutRevision)
        XCTAssertEqual(undo.groupingLevel, 0, "A native Undo group would block page setup")
        AgentQuestionOptions(model: chat, question: question).choose("Set up page")
        try await wait("Approve hiking page") { !chat.busy }
        let status = chat.unavailable ?? chat.rows.last?.text ?? chat.activity
        try log("Hiking page setup \(chat.stage), revision \(layoutRevision) → \(engine.revision()). \(status)")
        let operation = chat.rows.last {
            $0.kind == .verified && ($0.text.hasPrefix("page.tree.add:") || $0.text.hasPrefix("art.frame.add:"))
        }
        let frame = try XCTUnwrap(chat.pageResult, status + " " + (operation?.text ?? "No page edit observed"))
        XCTAssertEqual(frame.revision, layoutRevision + 2, "Expected a new page and a new frame")
        chat.includesSelection = includeSelection
        try await wait("Open hiking layout") { frame.isCurrent(document) }
        frame.open(document)
        let layout = try XCTUnwrap(controller.layoutWorkspace?.model)
        try await wait("Selected hiking frame") { layout.selectedFrameItem?.id == frame.frameID }
        let delivered = try await hikingProof(document, guide: guide, chat: chat, frame: frame, controller: controller,
                                              window: window, destination: destination, sample: sample, change: change)
        // A fresh composer request in the same conversation is independent,
        // even when it asks for precisely the same advice as a guide button.
        XCTAssertTrue(chat.hike === guide)
        let revision = engine.revision()
        chat.composer = "Which projection fits this map?"
        chat.submitComposer()
        try await wait("Independent projection advice") { !chat.busy }
        XCTAssertNotNil(chat.projectionReview)
        XCTAssertEqual(chat.conversationID, guide.origin.conversationID)
        XCTAssertNil(chat.hike)
        await chat.hikingStep(.local, guide: guide, document: document)
        XCTAssertFalse(chat.busy)
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(pageExportIDs(document), delivered.jobIDs)
        let file = root.appending(path: "\(slug).bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: file, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        document.close()
        let (opened, existing) = try await manager.openDocument(withContentsOf: file, display: true)
        let copy = try XCTUnwrap(opened as? MapDocument)
        defer { copy.close() }
        XCTAssertFalse(existing)
        XCTAssertEqual(try copy.engine.describeLayer(layerId: trail).rowCount, sample.segments)
        let overrides = try copy.engine.labelOverrides(layerId: sites)
        for pin in pins {
            let position = try XCTUnwrap(overrides.first { $0.featureId == pin.id }?.labelOverride.position)
            XCTAssertEqual(position.x, pin.x, accuracy: 1e-8)
            XCTAssertEqual(position.y, pin.y, accuracy: 1e-8)
        }
        if sample == .westShore {
            XCTAssertEqual(try XCTUnwrap(copy.engine.listLayers().first { $0.id == elevation }).opacity, 0.42, accuracy: 0.001)
        }
        XCTAssertEqual(try copy.engine.terrainVectorLineage(layerId: lines)?.sourceLayerId, elevation)
        let items = try XCTUnwrap(JSONValue.parse(copy.engine.artList(pageId: frame.pageID)).arrayValue)
        XCTAssertTrue(items.contains { $0["node"]?["kind"]?["type"] == .string("legend") })
        try delivered.verifyReopen(copy)
        try log("Declined live acquisition. Verified local trail, landmarks, DEM, edited trail review, print proof, explicit PDF approval and reopened editable page.")
    }

    private func hikingProof(_ document: MapDocument, guide: AgentHikingGuide, chat: AgentChatModel,
                             frame: AgentPageResult, controller: MapWindowController,
                             window: NSWindow, destination: URL, sample: HikingSample,
                             change: PendingPageEdit) async throws -> DeliveredPage {
        let slug = sample.rawValue
        let engine = document.engine
        let layout = try XCTUnwrap(controller.layoutWorkspace?.model)
        // Manual page edits reserve space for the linked key and source lines.
        try nativeEdit(document) {
            XCTAssertTrue(layout.setFrameBox(frame.frameID, .init(origin: [62, 84], size: [470, 565]), actionName: "Make room for key"))
            XCTAssertTrue(layout.setFrame(frame.frameID, .scale(sample.scale), actionName: "Review print scale"))
            for (y, title, size) in sample.furniture {
                XCTAssertTrue(document.performEngineEdit("Add map text") { engine in
                    _ = try engine.artAddText(pageId: frame.pageID,
                        specJson: #"{"at_pt":[62,\#(y)],"content":"\#(title)","font":{"family":"Helvetica","size_pt":\#(size)}}"#)
                    return true
                })
            }
            XCTAssertTrue(document.performEngineEdit("Link legend to walking map") { engine in
                _ = try engine.pageLegendAdd(pageId: frame.pageID, specJson:
                    #"{"name":"Key","frame":"\#(frame.frameID)","columns":2,"at_pt":[62,666],"heading":"Walking map key","entries_policy":"visible_in_frame"}"#)
                return true
            })
        }
        let key = try XCTUnwrap(layout.pageItems.first { $0.kind == .legend })
        let rows = try XCTUnwrap(JSONValue.parse(engine.pageLegendGet(artId: key.id))["entries"]?.arrayValue)
        try nativeEdit(document) {
            for (role, label) in [(AgentHikingGuide.Role.trails, "Trail"), (.sites, "Landmark")] {
                let source = try XCTUnwrap(guide.inputs[role]?.id)
                let id = try XCTUnwrap(rows.first { $0["id"]?["layer_id"] == .string(source) }?["id"])
                let settings = try JSONSerialization.jsonObject(with: Data(id.jsonText.utf8))
                XCTAssertTrue(layout.editLegend(key.id, revision: engine.revision(),
                    action: ["op": "set", "entry_id": settings, "label": label], name: "Name \(label) swatch"))
            }
        }
        let legend = try JSONValue.parse(engine.pageLegendGet(artId: key.id))
        XCTAssertEqual(legend["overflow"], .array([]))
        let entries = try XCTUnwrap(legend["entries"]?.arrayValue)
        // Words such as "trail" also occur in the title and credits. Verify
        // the exact swatch, source and caption independently of PDF text.
        let swatches: [(AgentHikingGuide.Role, String, String)] = [
            (.trails, "Trail", "line"), (.sites, "Landmark", "marker"),
            (.contours, "Index contours", "line"), (.contours, "Intermediate contours", "line")
        ]
        for (role, label, kind) in swatches {
            let source = try XCTUnwrap(guide.inputs[role]?.id)
            let matches = entries.filter {
                $0["id"]?["layer_id"] == .string(source) && $0["label"] == .string(label)
            }
            XCTAssertEqual(matches.count, 1, label)
            XCTAssertEqual(matches.first?["sample_kind"], .string(kind), label)
        }
        layout.selectItems([frame.frameID])
        let beforeProof = pageExportIDs(document)
        try await pageProof(document, pageID: frame.pageID, name: "\(slug)-proof")
        let proofs = pageExportIDs(document)
        XCTAssertEqual(proofs.subtracting(beforeProof).count, 1, "The proof PNG is itself a page export")
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "\(slug)-layout")
        controller.showInspector(tab: .assistant)
        enum Attempt { case editDuringPreparation, cancel, deliver }
        let attempts: [Attempt] = sample == .fictional ? [.editDuringPreparation, .cancel, .deliver] : [.cancel, .deliver]
        defer { change.edit = nil }
        for attempt in attempts {
            try await wait("Ready for proof") { !guide.reading && chat.canResume }
            await chat.hikingStep(.proof, guide: guide, document: document)
            try await wait("Inspect hiking proof") { !chat.busy }
            let proof = try XCTUnwrap(chat.pageResult, guide.message ?? chat.rows.last?.text ?? "Missing proof")
            XCTAssertEqual(proof.preflight?.profile, "proof")
            XCTAssertEqual(proof.pageID, frame.pageID)
            try await wait("Ready for destination") { !guide.reading && chat.canResume }
            guide.proofRun = proof.runID
            if attempt == .editDuringPreparation {
                // Rename the page after the guide checked it but before the
                // backend captures Layout. Keep the printed artwork identical.
                change.edit = {
                    try self.nativeEdit(document) {
                        XCTAssertTrue(layout.apply(.rename("Fictional Valley"), to: frame.pageID, actionName: "Rename Page"))
                    }
                }
            }
            await chat.hikingStep(.pdf, guide: guide, document: document)
            try await wait("Hiking PDF destination") { chat.question != nil || !chat.busy }
            if attempt == .editDuringPreparation {
                XCTAssertNil(change.edit)
                XCTAssertGreaterThan(engine.revision(), proof.revision)
                XCTAssertNil(guide.proofRun)
                XCTAssertNil(chat.question)
                XCTAssertNil(chat.approval)
                XCTAssertFalse(FileManager.default.fileExists(atPath: destination.path))
                XCTAssertEqual(pageExportIDs(document), proofs, "An edited proof cannot start a PDF job")
                continue
            }
            let picker = try XCTUnwrap(chat.question?.pageDestination, guide.message ?? chat.rows.last?.text ?? "No destination")
            XCTAssertEqual(picker.pageID, frame.pageID)
            if attempt == .cancel {
                chat.stop()
                try await wait("Stopped before hiking export") { !chat.busy }
                XCTAssertFalse(FileManager.default.fileExists(atPath: destination.path))
                XCTAssertEqual(pageExportIDs(document), proofs, "Stopping before the picker must add no PDF job")
                continue
            }
            chat.acceptPageDestination(destination, for: picker)
            try await wait("Exact hiking PDF approval") { chat.approval != nil || !chat.busy }
            let approval = try XCTUnwrap(chat.approval)
            XCTAssertEqual(approval.operationID, "export.page.run")
            XCTAssertEqual(approval.arguments["path"], .string(destination.path))
            XCTAssertEqual(approval.arguments["page_id"], .string(frame.pageID))
            XCTAssertFalse(FileManager.default.fileExists(atPath: destination.path))
            XCTAssertEqual(pageExportIDs(document), proofs, "The PDF must wait for approval")
            chat.allow()
            try await wait("Write approved hiking page", timeout: .seconds(300)) { !chat.busy }
            XCTAssertEqual(chat.stage, .completed, chat.rows.last?.text ?? chat.activity)
            XCTAssertEqual(engine.jobList().filter { $0.idempotencyKey == approval.key.description }.count, 1)
        }
        let pdf = try XCTUnwrap(PDFDocument(url: destination))
        XCTAssertEqual(pdf.pageCount, 1)
        let page = try XCTUnwrap(pdf.page(at: 0))
        XCTAssertEqual(page.bounds(for: .mediaBox).width, 595.276, accuracy: 0.02)
        XCTAssertEqual(page.bounds(for: .mediaBox).height, 841.890, accuracy: 0.02)
        let text = try XCTUnwrap(page.string).lowercased().filter { !$0.isWhitespace }
        for phrase in sample.requiredText + ["walkingmapkey", "trail", "landmark", "indexcontours",
                                             "intermediatecontours", "contours20m", "donotusefornavigation"] {
            XCTAssertTrue(text.contains(phrase), phrase)
        }
        let image = page.thumbnail(of: NSSize(width: 1191, height: 1684), for: .mediaBox)
        let bitmap = try XCTUnwrap(NSBitmapImageRep(data: XCTUnwrap(image.tiffRepresentation)))
        try write(bitmap, "\(slug)-pdf-readback")
        return try DeliveredPage(document, file: destination, after: proofs)
    }
}
