// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    private func inlet(_ name: String) async throws -> StudioSample {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        addTeardownBlock { @MainActor in doc.close() }
        let path = output.appending(path: "\(name).geojson")
        let data = #"""
        {"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[
          {"type":"Feature","properties":{"name":"Marsh"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[170,40],[200,150],[350,190],[250,260],[210,440],[0,420],[0,0]]]}},
          {"type":"Feature","properties":{"name":"Cape"},"geometry":{"type":"Polygon","coordinates":[[[630,20],[710,0],[750,330],[850,390],[680,465],[490,370],[520,295],[660,230],[630,20]]]}}
        ]}
        """#
        try Data(data.utf8).write(to: path)
        XCTAssertTrue(doc.performEngineEdit("Import", changesSchema: true, onError: { XCTFail(String(describing: $0)) }) { engine in
            _ = try engine.importVector(path: path.path, name: "Inlet")
            _ = try engine.setCrs(crs: "EPSG:3857")
            try engine.setViewExtent(extent: ViewExtent(minX: -120, minY: -125, maxX: 970, maxY: 570))
            return true
        })
        let id = try XCTUnwrap(doc.state.layers.first?.id)
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        return StudioSample(document: doc, window: window, controller: host, rivers: id, output: output)
    }

    @MainActor
    func testStudioFrames() async throws {
        let ui = try await inlet("Inlet")
        let doc = ui.document
        let output = ui.output
        let host = ui.controller
        try await ui.resize(1320, 854)
        let layout = try XCTUnwrap(host.layoutWorkspace?.model)
        host.showLayout()
        let page = try XCTUnwrap(layout.addPage(.a4, landscape: true))
        let main = try XCTUnwrap(layout.addMapFrame())
        let detail = try XCTUnwrap(layout.addMapFrame())
        XCTAssertTrue(layout.setFrameBox(detail, .init(origin: [570, 352], size: [225, 180]), actionName: "Move Detail"))
        let other = try XCTUnwrap(layout.frameRecord(detail))
        layout.selectItems([main])
        XCTAssertTrue(layout.setFrameBox(main, .init(origin: [50, 90], size: [460, 380]), actionName: "Move Frame"))
        XCTAssertTrue(layout.setFrame(main, .init(center: [400, 210], scaleDenominator: 6_000, clip: true),
                                      actionName: "Frame View"))
        let start = try XCTUnwrap(layout.frameRecord(main))
        layout.fitPage()
        try await ui.settle()
        try await ui.capture("frames")
        XCTAssertTrue(host.switchStudio(to: .drawing))
        try await ui.resize(800, 500)
        if host.overlay != nil { host.dismissOverlay() }
        try await ui.settle()
        let geometry = try XCTUnwrap(layout.pageGeometry)
        XCTAssertTrue(layout.chooseTool(.rect))
        XCTAssertTrue(layout.toggleFrameContents())
        XCTAssertEqual(layout.tool, .select)
        try await ui.settle()
        XCTAssertEqual(layout.pageGeometry, geometry)
        layout.canvasMouseDown(at: geometry.viewPoint(CGPoint(x: 190, y: 200)), shift: false)
        layout.canvasMouseDragged(to: geometry.viewPoint(CGPoint(x: 208, y: 207)), shift: false)
        layout.canvasMouseUp()
        XCTAssertTrue(layout.canvasDelete())
        XCTAssertEqual(layout.pageItems.count, 2)
        XCTAssertTrue(layout.commitContentsScale(main, text: "1 : 7 500"))
        try await ui.settle()
        try await ui.capture("frame-contents")
        XCTAssertTrue(layout.cancelFrameContents())
        let moved = try XCTUnwrap(layout.frameRecord(main))
        XCTAssertNotEqual(moved.center, start.center)
        XCTAssertEqual(moved.transform, start.transform)
        XCTAssertEqual(moved.scaleDenominator, 7500)
        let angle = Double.pi / 18
        let turn = [cos(angle), sin(angle), -sin(angle), cos(angle)]
        XCTAssertTrue(layout.setFrameBox(main, .init(origin: [90, 55], linear: turn), actionName: "Rotate Frame"))
        XCTAssertTrue(layout.commitFrameRotation(main, text: "-12"))
        let grid = try layout.gridDraft(frameID: main, rows: [], row: nil, projected: false)
        XCTAssertTrue(layout.applyGridDraft(grid))
        let rows = try layout.gridRows(for: main)
        var projected = try layout.gridDraft(frameID: main, rows: rows, row: nil, projected: true)
        projected.gridCRS = "EPSG:3857"
        XCTAssertTrue(layout.applyGridDraft(projected))
        XCTAssertEqual(try layout.gridRows(for: main).first?.labels?.format, "decimal_degrees")
        let locator = try XCTUnwrap(layout.addLocatorFrame())
        let overview = try XCTUnwrap(layout.frameRecord(locator))
        XCTAssertTrue(layout.setIndicators(overview, [.init(of: main)]))
        XCTAssertEqual(layout.frameRecord(detail), other)
        layout.selectItems([main])
        try await ui.resize(1280, 850)
        layout.fitPage()
        try await ui.settle()
        try await ui.capture("frame-locator")
        XCTAssertTrue(layout.enterFrameContents(main))
        try await ui.settle()
        try await ui.capture("frame-turn")
        XCTAssertTrue(layout.cancelFrameContents())
        let saved = output.appending(path: "Inlet.bcarto")
        try doc.engine.savePackage(path: saved.path)
        let back = MapDocument()
        defer { back.close() }
        try back.read(from: saved, ofType: "com.bettercartography.bcarto.project")
        back.state.refresh(from: back.engine)
        let reopened = LayoutWorkspaceModel(document: back)
        reopened.isShown = true
        XCTAssertEqual(reopened.selectedPage?.id, page.id)
        for key in [main, detail, locator] {
            XCTAssertEqual(reopened.frameRecord(key), layout.frameRecord(key))
        }
        XCTAssertEqual(try reopened.gridRows(for: main).count, 2)
        func export(_ document: MapDocument, _ name: String) async throws -> Data {
            let runner = PageExportRunner(engine: document.engine, documentName: "Inlet", directory: nil, preflight: {})
            runner.choices.pages = "1"
            runner.choices.format = .png
            runner.choices.dpi = 96
            let url = output.appending(path: name + ".png")
            runner.run(to: url)
            for _ in 0..<600 where runner.isRunning { try await Task.sleep(for: .milliseconds(50)) }
            guard case .finished = runner.phase else {
                XCTFail("Page export did not finish \(runner.phase)")
                return Data()
            }
            return try Data(contentsOf: url)
        }
        let before = try await export(doc, "before")
        let after = try await export(back, "after")
        XCTAssertGreaterThan(before.count, 1000)
        XCTAssertTrue(before == after, "The exported map must be identical on reopen")
    }
}

extension StudioSmokeTests {
    @MainActor
    func testStudioFurniture() async throws {
        let ui = try await inlet("Channel")
        let doc = ui.document
        let host = ui.controller
        let manager = try XCTUnwrap(doc.undoManager)
        try await ui.resize(1340, 890)
        let model = try XCTUnwrap(host.layoutWorkspace?.model)
        host.showLayout()
        _ = try XCTUnwrap(model.addPage(.a4, landscape: true))
        let main = try XCTUnwrap(model.addMapFrame())
        let detail = try XCTUnwrap(model.addMapFrame())
        XCTAssertTrue(model.setFrameBox(detail, .init(origin: [582, 160], size: [220, 176]), actionName: "Inset"))
        XCTAssertTrue(model.setFrameBox(main, .init(origin: [38, 46], size: [498, 354]), actionName: "Main"))
        XCTAssertTrue(model.setFrame(main, .init(center: [400, 210], scaleDenominator: 6_000), actionName: "Scale"))
        model.fitPage()
        func add(_ type: PageFurniture) throws -> String {
            try XCTUnwrap(model.addFurniture(type, to: model.furnitureTargets.first { $0.id == main }))
        }
        var rules = try doc.engine.styleRules(layerId: ui.rivers)
        var second = try XCTUnwrap(rules.rules.first)
        rules.rules[0].name = "West"
        rules.rules[0].filter = "name = 'Marsh'"
        second.name = "East"
        second.filter = "name = 'Cape'"
        rules.rules.append(second)
        func updateClasses() {
            XCTAssertTrue(doc.performEngineEdit("Classify") { engine in
                try engine.setStyleRules(layerId: ui.rivers, rules: rules)
            })
        }
        updateClasses()
        let legend = try add(.legend)
        func entries() throws -> LayoutLegendEntries {
            try JSONDecoder().decode(LayoutLegendEntries.self, from: Data(doc.engine.pageLegendOverrides(artId: legend).utf8))
        }
        let original = try entries()
        let west = try XCTUnwrap(original.entries.first { $0.source_label == "West" })
        XCTAssertTrue(model.editLegend(legend, revision: original.revision,
            action: ["op": "set", "entry_id": west.id.object, "label": "Wetlands"], name: "Rename Entry"))
        let arrow = try add(.northArrow)
        XCTAssertTrue(try model.patchFurniture(model.readFurniture(arrow), key: "style", value: "split"))
        let bar = try add(.scaleBar)
        let initial = try model.readFurniture(bar)
        XCTAssertTrue(model.patchFurniture(initial, key: "units", value: "imperial"))
        try await ui.settle()
        try await ui.capture("scale")
        XCTAssertTrue(model.setFrame(main, .init(scaleDenominator: 8_000), actionName: "Change Scale"))
        XCTAssertTrue(model.commitFrameRotation(main, text: "15"))
        model.selectItems([arrow])
        try await ui.settle()
        XCTAssertEqual(try model.readFurniture(arrow).data.node.kind.style, "split")
        XCTAssertNotEqual(try model.readFurniture(arrow).data.pageNorth, 0)
        try await ui.capture("north")
        model.selectItems([legend])
        rules.rules[0].name = "Marshes"
        updateClasses()
        XCTAssertTrue(try entries().entries.contains { $0.label == "Wetlands" && $0.source_label == "Marshes" })
        try await ui.settle()
        try await ui.capture("legend")
        // XCTest runs this sequence in one event. Give each action the
        // same separate Undo group as two user-initiated menu commands.
        while manager.groupingLevel > 0 { manager.endUndoGrouping() }
        manager.groupsByEvent = false
        defer { manager.groupsByEvent = true }
        manager.beginUndoGrouping()
        rules.rules.removeFirst()
        updateClasses()
        manager.endUndoGrouping()
        try await ui.settle()
        let orphaned = try entries()
        let key = try XCTUnwrap(orphaned.orphans.first { $0.value.label == "Wetlands" }?.key)
        let east = try XCTUnwrap(orphaned.entries.first { $0.source_label == "East" })
        try await ui.capture("orphan")
        try doc.engine.savePackage(path: ui.output.appending(path: "Channel.bcarto").path)
        manager.beginUndoGrouping()
        XCTAssertTrue(model.editLegend(legend, revision: orphaned.revision, action: [
            "op": "reconcile", "override_id": key, "entry_id": east.id.object
        ], name: "Reconcile Legend Entry"))
        manager.endUndoGrouping()
        XCTAssertTrue(try entries().orphans.isEmpty)
        try await ui.settle()
        XCTAssertEqual(manager.undoActionName, "Reconcile Legend Entry")
        manager.undo()
        XCTAssertEqual(try entries().orphans[key]?.label, "Wetlands")
        manager.undo()
        XCTAssertTrue(try entries().entries.contains { $0.label == "Wetlands" })
    }
}
