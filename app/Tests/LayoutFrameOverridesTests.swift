// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

/// Frame overrides and the locator frame in the Layout workspace (#859):
/// each Frame Overrides toggle is one named engine undo step, Add Locator
/// Frame is one, overrides survive save and reopen, and the map view and
/// shared layers never move.
@MainActor @Suite(.serialized)
struct LayoutFrameOverridesTests {
    private let type = "com.bettercartography.bcarto.project"

    private func defaults(_ name: String) throws -> UserDefaults {
        try #require(UserDefaults(suiteName: "859-\(name)-\(UUID().uuidString)"))
    }

    private func extent(_ e: ViewExtent) -> [Double] { [e.minX, e.minY, e.maxX, e.maxY] }

    /// A document with labelled points ("Peak") and a polygon layer
    /// imported through the engine (synthetic data, D-3), an A4 page and a
    /// map frame: (document, model, frame id).
    private func document(_ directory: URL, name: String) throws -> (MapDocument, LayoutWorkspaceModel, String) {
        let peaks = directory.appendingPathComponent("peaks.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"Alpha"},
        "geometry":{"type":"Point","coordinates":[0.5,0.5]}}]}
        """#.utf8).write(to: peaks)
        let lakes = directory.appendingPathComponent("lakes.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}
        """#.utf8).write(to: lakes)
        let document = MapDocument()
        // Explicit undo groups from the start, one per user step, as the
        // run loop makes them in the app; the layers come in as edits too.
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        let imported = document.performEngineEdit("Import") { engine in
            let peak = try engine.importVector(path: peaks.path, name: "Peak")
            _ = try engine.setStyle(layerId: peak.id, json: #"""
            {"rules":[{"name":"p","symbol":{"layers":[{"type":"marker","shape":"circle","size":4,"fill":"#333333"},
            {"type":"label","text":{"sql":"name"},"size":9}]}}]}
            """#)
            _ = try engine.importVector(path: lakes.path, name: "Lake")
            return true
        }
        manager.endUndoGrouping()
        #expect(imported)
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults(name))
        manager.beginUndoGrouping()
        let page = model.addPage(.a4, landscape: false)
        manager.endUndoGrouping()
        _ = try #require(page)
        manager.beginUndoGrouping()
        let frame = model.addMapFrame()
        manager.endUndoGrouping()
        return (document, model, try #require(frame))
    }

    private func row(_ model: LayoutWorkspaceModel, _ frame: String, _ name: String) throws -> LayoutFrameOverrideRow {
        try #require(model.frameOverrides(frame)?.layers.first { $0.name == name })
    }

    @Test func deliveryChecksRespectFrameGroupsAndSiblings() throws {
        func row(_ id: String, _ kind: String, _ depth: Int, shown: Bool = true) -> String {
            #"{"layer_id":"\#(id)","name":"Layer","kind":"\#(kind)","depth":\#(depth),"labels_available":false,"shared_visible":true,"frame_visible":\#(shown),"frame_labels":false,"overridden":false}"#
        }
        func visible(_ rows: [String], excluding: Set<String> = []) throws -> Set<String>? {
            let json = #"{"name":"Map","layers":[\#(rows.joined(separator: ","))]}"#
            let frame = try #require(LayoutFrameOverrides.decode(json))
            return frame.visibleLayerIDs(inRange: Set(frame.layers.map(\.id)).subtracting(excluding))
        }
        let group = row("land", "group", 0)
        let nested = row("relief", "group", 1)
        let dem = row("dem", "terrain", 2)
        let trails = row("trails", "vector", 0)
        let hidden = row("land", "group", 0, shown: false)
        let hiddenRelief = row("relief", "group", 1, shown: false)
        let sites = row("sites", "vector", 1)
        let ids = try visible([group, nested, dem, sites, trails])
        #expect(ids == Set(["land", "relief", "dem", "sites", "trails"]))
        let withoutLand = try visible([hidden, nested, dem, sites, trails])
        #expect(withoutLand == Set(["trails"]))
        let withoutRelief = try visible([group, hiddenRelief, dem, sites, trails])
        #expect(withoutRelief == Set(["land", "sites", "trails"]))
        let outOfRange = try visible([group, nested, dem, sites, trails], excluding: ["relief"])
        #expect(outOfRange == Set(["land", "sites", "trails"]))
        #expect(try visible([group, dem]) == nil)
        #expect(try visible([trails, sites]) == nil)
        #expect(try visible([trails, trails]) == nil)
    }

    @Test func deliveryChecksSavedPinsOnRequiredLayersEvenWithoutBriefReminders() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let (document, model, frame) = try document(directory, name: "delivery-pins")
        defer { document.close() }
        let manager = try #require(document.undoManager)
        let pageID = try #require(model.selectedPageID)
        let peak = try row(model, frame, "Peak")
        let lake = try row(model, frame, "Lake")
        let feature = try #require(document.engine.queryTable(layerId: peak.id,
            query: TableQuery(offset: 0, limit: 1, sort: nil, filter: nil)).rows.first).featureId
        func ready(_ layers: Set<String>, reminders: Set<String> = []) throws -> Bool {
            try LayoutFrameOverrides.deliveryFrame(frame, pageID: pageID, engine: document.engine,
                                                   requiring: layers, labels: reminders) != nil
        }
        func step(_ body: () -> Void) { manager.beginUndoGrouping(); body(); manager.endUndoGrouping() }
        func pin(hidden: Bool) {
            step {
                #expect(document.performEngineEdit("Pin Peak") { engine in
                    try engine.setLabelOverride(layerId: peak.id, featureId: feature,
                        labelOverride: .init(position: .init(x: 0.5, y: 0.5), rotationDeg: nil, hidden: hidden, text: nil))
                })
            }
        }
        step { #expect(model.setFrameOverride(frame, layer: peak, labels: false)) }
        #expect(try ready([peak.id]))
        #expect(try !ready([peak.id], reminders: [peak.id]))
        pin(hidden: true)
        #expect(try ready([peak.id]))
        pin(hidden: false)
        #expect(try !ready([peak.id]))
        step { #expect(model.setFrameOverride(frame, layer: peak, visible: false)) }
        #expect(try ready([lake.id]))
        step { #expect(model.setFrameOverride(frame, layer: peak, visible: true, labels: true)) }
        #expect(try ready([peak.id, lake.id]))
    }

    @Test func patchesAndActionNamesAreTheEngines() {
        #expect(LayoutFrameOverridePatch(visible: false).jsonText == #"{"visible":false}"#)
        #expect(LayoutFrameOverridePatch(labels: true).jsonText == #"{"labels":true}"#)
        #expect(LayoutFrameOverridePatch().jsonText == nil)
        #expect(LayoutFrameOverridePatch.actionName(layer: "Peak", visible: false, labels: nil) == "Hide Peak in Frame")
        #expect(LayoutFrameOverridePatch.actionName(layer: "Peak", visible: nil, labels: true) == "Show Peak Labels in Frame")
    }

    /// The Layout menu offers Add Locator Frame after Add Map Frame.
    @Test func theLayoutMenuOffersAddLocatorFrame() throws {
        _ = NSApplication.shared // the Window menu registers with NSApp
        let menu = MainMenu.build()
        let layout = try #require(menu.items.first { $0.submenu?.title == "Layout" }?.submenu)
        let titles = layout.items.map(\.title)
        #expect(titles.prefix(2) == ["Add Map Frame", "Add Locator Frame"])
        #expect(layout.items[1].action == #selector(MapWindowController.addLocatorFrame(_:)))
    }

    @Test func eachToggleIsOneUndoStepAndTheLocatorIsOneSavedAndReopened() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let (document, model, main) = try document(directory, name: "engine")
        defer { document.close() }
        let manager = try #require(document.undoManager)
        func step(_ body: () -> Void) { manager.beginUndoGrouping(); body(); manager.endUndoGrouping() }
        let view = extent(document.engine.viewExtent())
        let layers = document.engine.listLayers()

        // The main frame lists both layers, nothing overridden.
        let rows = try #require(model.frameOverrides(main)?.layers)
        #expect(rows.map(\.name).sorted() == ["Lake", "Peak"])
        #expect(rows.allSatisfy { !$0.overridden && $0.frameVisible })
        #expect(try row(model, main, "Peak").labelsAvailable)
        #expect(try !row(model, main, "Lake").labelsAvailable)

        // Add Locator Frame: one step, the locator selected, Peak hidden
        // and its labels off in it.
        #expect(model.canAddLocatorFrame)
        let revision = document.engine.revision()
        var added: String?
        step { added = model.addLocatorFrame() }
        let locator = try #require(added)
        #expect(document.engine.revision() == revision + 1)
        #expect(manager.undoActionName == "Add Locator Frame")
        #expect(document.state.selectedArtIDs == [locator])
        #expect(model.selectedFrameItem?.id == locator)
        let peak = try row(model, locator, "Peak")
        #expect(peak.overridden && !peak.frameVisible && !peak.frameLabels)
        let pageID = try #require(model.selectedPageID)
        let ready = try LayoutFrameOverrides.deliveryFrame(main, pageID: pageID, engine: document.engine,
                                                          requiring: [peak.id], labels: [peak.id])
        let hidden = try LayoutFrameOverrides.deliveryFrame(locator, pageID: pageID, engine: document.engine,
                                                           requiring: [peak.id], labels: [peak.id])
        #expect(ready != nil)
        #expect(hidden == nil)
        #expect(try !row(model, locator, "Lake").overridden)
        #expect(model.frameRecord(locator)?.scaleDenominator == 10 * (model.frameRecord(main)?.scaleDenominator ?? 0))
        // One undo removes it; redo brings it back.
        let items = { (try? document.engine.artList(pageId: nil)).map(LayoutArtItem.decodeList)?.count }
        #expect(items() == 2)
        manager.undo(); document.consumeNativeHistory()
        #expect(items() == 1)
        #expect(manager.redoActionName == "Add Locator Frame")
        manager.redo(); document.consumeNativeHistory()
        #expect(items() == 2)
        // Undo and redo are commits too: count the toggles from here.
        let base = document.engine.revision()

        // Each toggle in the locator is one named step.
        var peakRow = try row(model, locator, "Peak")
        step { #expect(model.setFrameOverride(locator, layer: peakRow, visible: true)) }
        #expect(manager.undoActionName == "Show Peak in Frame")
        #expect(document.engine.revision() == base + 1)
        #expect(try row(model, locator, "Peak").frameVisible)
        #expect(try !row(model, locator, "Peak").frameLabels, "the other field is kept")
        peakRow = try row(model, locator, "Peak")
        step { #expect(model.setFrameOverride(locator, layer: peakRow, labels: true)) }
        #expect(manager.undoActionName == "Show Peak Labels in Frame")
        #expect(try !row(model, locator, "Peak").overridden, "back to the shared layers")
        let lakeRow = try row(model, locator, "Lake")
        step { #expect(model.setFrameOverride(locator, layer: lakeRow, visible: false)) }
        #expect(manager.undoActionName == "Hide Lake in Frame")
        #expect(try !row(model, locator, "Lake").frameVisible)
        #expect(document.engine.revision() == base + 3)
        // The same value again is no step.
        #expect(model.setFrameOverride(locator, layer: try row(model, locator, "Lake"), visible: false))
        #expect(document.engine.revision() == base + 3)
        // Undo and redo, one toggle at a time.
        manager.undo(); document.consumeNativeHistory()
        #expect(try row(model, locator, "Lake").frameVisible)
        manager.redo(); document.consumeNativeHistory()
        #expect(try !row(model, locator, "Lake").frameVisible)

        // With the locator selected, a second locator is still of the main
        // frame (ten times its scale, not the locator's); undone at once.
        var second: String?
        step { second = model.addLocatorFrame() }
        let secondID = try #require(second)
        #expect(model.frameRecord(secondID)?.scaleDenominator == model.frameRecord(locator)?.scaleDenominator)
        manager.undo(); document.consumeNativeHistory()
        #expect(items() == 2)

        // The main frame, the shared layers and the map view never moved.
        #expect(model.frameOverrides(main)?.layers.allSatisfy { !$0.overridden } == true)
        #expect(document.engine.listLayers().map(\.visible) == layers.map(\.visible))
        #expect(extent(document.engine.viewExtent()) == view)

        // Save and reopen: the overrides are kept.
        let package = directory.appendingPathComponent("overrides.bcarto")
        document.fileType = type
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: package, ofType: type, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: package, ofType: type)
        let back = LayoutWorkspaceModel(document: reopened, defaults: try defaults("reopen"))
        reopened.changed()
        #expect(try !row(back, locator, "Lake").frameVisible)
        #expect(try row(back, locator, "Lake").overridden)
        #expect(try !row(back, main, "Lake").overridden)
        #expect(extent(reopened.engine.viewExtent()) == view)
    }

    @Test func withoutAFrameThereIsNoLocatorAndALockedFrameRefuses() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let empty = MapDocument()
        defer { empty.close() }
        let bare = LayoutWorkspaceModel(document: empty, defaults: try defaults("bare"))
        _ = try #require(bare.addPage(.a4, landscape: false))
        #expect(!bare.canAddLocatorFrame)
        #expect(bare.addLocatorFrame() == nil)

        let (document, model, main) = try document(directory, name: "locked")
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping()
        #expect(document.performEngineEdit("Lock") { try $0.artSetLocked(artId: main, locked: true) })
        manager.endUndoGrouping()
        let revision = document.engine.revision()
        #expect(!model.setFrameOverride(main, layer: try row(model, main, "Lake"), visible: false))
        #expect(model.errorMessage?.isEmpty == false)
        #expect(document.engine.revision() == revision)
    }
}
