// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Observation
import SwiftUI
import XCTest
@testable import BetterCartography

/// Drive the actual document-owned sheets and Processing workspace. All writes
/// stay in CartoAgentQARoot. Only the test's own views and textures are read.
final class MilestoneSmokeTests: XCTestCase {
    @MainActor func testLocalData() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.localData()
    }

    @MainActor func testWorkbook() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.workbook()
    }

    @MainActor func testJoin() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.join()
    }

    @MainActor func testTracks() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.tracks()
    }

    @MainActor func testFileGDB() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.fileGDB()
    }

    @MainActor func testAlpine() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.alpine()
    }

    @MainActor func testSurvey() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.survey()
    }

    @MainActor func testRepresentations() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.representations()
    }

    @MainActor func testDeliveries() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.deliveries()
    }

    @MainActor func testMeasurement() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.measurement()
    }

    @MainActor func testLabels() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.labels()
    }

    @MainActor func testClassification() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.classification()
    }

    @MainActor func testMagnitude() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.magnitude()
    }

    @MainActor func testPreset() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.preset()
    }

    @MainActor func testBoundaries() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.boundaries()
    }

    @MainActor func testRepair() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.repair()
    }

    @MainActor func testFilter() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.filter()
    }

    @MainActor func testBuffer() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.buffer()
    }

    @MainActor func testLocation() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.location()
    }

    @MainActor func testSample() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.sample()
    }

    @MainActor func testPrepareRaster() async throws {
        let host = try MilestoneHost()
        defer { host.document.close() }
        try await host.prepareRaster()
    }
}

// The local intake and export views are file-private. Read their public
// @Bindable model references from the presented root view. The test fails
// explicitly if the app changes its sheet or model ownership.
@MainActor private protocol MilestoneSheet {
    var modelStorage: Any? { get }
}
extension NSHostingController: MilestoneSheet {
    fileprivate var modelStorage: Any? {
        Mirror(reflecting: rootView).children.first { $0.label == "_model" }?.value
    }
}

@MainActor
final class MilestoneHost {
    let journey: Journey
    private let inputs: URL
    let document: MapDocument
    let controller: MapWindowController
    let window: NSWindow
    let undo: UndoManager

    init() throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { throw CocoaError(.featureUnsupported) }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        journey = Journey(root: root)
        let directory = root.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        inputs = directory
        let doc = MapDocument()
        document = doc
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        let owner = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        controller = owner
        window = try XCTUnwrap(owner.window)
        undo = try XCTUnwrap(doc.undoManager)
        undo.groupsByEvent = false
        NSApp.activate()
        window.setContentSize(NSSize(width: 1300, height: 790))
        doc.showWindows()
        window.makeKeyAndOrderFront(nil)
    }

    func file(_ name: String, _ text: String) throws -> URL {
        let url = inputs.appendingPathComponent(name)
        try Data(text.utf8).write(to: url, options: .withoutOverwriting)
        return url
    }

    func fixture(_ relative: String) throws -> URL {
        let source = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/" + relative).standardized
        let destination = inputs.appendingPathComponent(source.lastPathComponent)
        try FileManager.default.copyItem(at: source, to: destination)
        return destination
    }

    func edit<T>(_ body: () throws -> T) rethrows -> T {
        undo.beginUndoGrouping()
        defer { undo.endUndoGrouping() }
        return try body()
    }

    @discardableResult
    func add(_ url: URL, name: String, raster: Bool = false) throws -> String {
        let changed = edit {
            document.performEngineEdit("Import", changesSchema: true, onError: { XCTFail(String(describing: $0)) }) { engine in
                if raster { _ = try engine.importRaster(path: url.path, name: name) }
                else { _ = try engine.importVector(path: url.path, name: name) }
                return true
            }
        }
        XCTAssertTrue(changed)
        let id = try XCTUnwrap(document.state.layers.first { $0.name == name }?.id)
        document.state.selectedLayerIDs = [id]
        return id
    }

    // Let SwiftUI deliver bindings and onChange callbacks before advancing
    // to the next action. Actual jobs still have explicit completion checks.
    func settle() async throws {
        await Task.yield()
        (window.attachedSheet ?? window).contentView?.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(180))
    }

    func complete(_ pending: Task<Void, Never>?, _ action: String, _ reason: String?,
                  file: StaticString = #filePath, line: UInt = #line) async throws {
        let task = try XCTUnwrap(pending, "\(action) did not start. \(reason ?? "No model diagnostic.")",
                                 file: file, line: line)
        await task.value
    }

    func sheet() async throws -> NSWindow {
        try await journey.wait("Present sheet", timeout: .seconds(20)) { window.attachedSheet?.isVisible == true }
        return try XCTUnwrap(window.attachedSheet)
    }

    func boundModel<T: AnyObject & Observable>(_ type: T.Type) async throws -> T {
        let presented = try await sheet()
        let host = try XCTUnwrap(presented.contentViewController as? any MilestoneSheet)
        let binding = try XCTUnwrap(host.modelStorage as? SwiftUI.Bindable<T>, "Expected \(type) on the presented sheet")
        return binding.wrappedValue
    }

    func closeSheet(alreadyClosing: Bool = false) async throws {
        if !alreadyClosing { window.attachedSheet?.contentViewController?.dismiss(nil) }
        try await journey.wait("Dismiss sheet", timeout: .seconds(20)) { window.attachedSheet == nil }
    }

    func capture(_ name: String, in target: NSWindow? = nil, end: Bool = false) async throws {
        let target = try XCTUnwrap(target ?? window.attachedSheet)
        try await Task.sleep(for: .milliseconds(280))
        let content = try XCTUnwrap(target.contentView)
        content.layoutSubtreeIfNeeded()
        if let scroll = journey.find(content, matching: { (view: NSScrollView) in
            view.bounds.height > 150 && (view.documentView?.bounds.height ?? 0) > view.bounds.height
        }), let view = scroll.documentView {
            let far = max(0, view.bounds.height - scroll.contentView.bounds.height)
            scroll.contentView.scroll(to: NSPoint(x: 0, y: view.isFlipped == end ? far : 0))
            scroll.reflectScrolledClipView(scroll.contentView)
            try await Task.sleep(for: .milliseconds(120))
        }
        try journey.capture(target, name)
        try journey.log("\(name) captured after native review at revision \(document.engine.revision()).")
    }

    func inspect(_ file: URL) async throws -> LocalIntakeModel {
        document.inspectLocalFile(file)
        let model = try await boundModel(LocalIntakeModel.self)
        try await journey.wait("Inspect \(file.lastPathComponent)", timeout: .seconds(30)) {
            !model.request.isLoading && (model.report != nil || model.message != nil)
        }
        _ = try XCTUnwrap(model.report, model.message ?? "No inspection")
        return model
    }

    func publish(_ intake: LocalIntakeModel) async throws {
        try await settle()
        do {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            try await complete(intake.add(), "Import local data", intake.message)
        }
        XCTAssertNil(intake.message)
        try await closeSheet(alreadyClosing: true)
    }

    func localData() async throws {
        let sites = try file("field-stations.csv", "code,x,y\n001,1,1\n002,2,2\n")
        let intake = try await inspect(sites)
        XCTAssertEqual(intake.report?.layers.first?.rows, 2)
        intake.drafts[0].accepted = true
        intake.drafts[0].x = "x"
        intake.drafts[0].y = "y"
        intake.drafts[0].crs = "EPSG:4326"
        try await capture("433-local-data", end: true)
        try await publish(intake)
        let layer = try XCTUnwrap(document.state.selectedLayerID)
        XCTAssertEqual(try document.engine.describeLayer(layerId: layer).rowCount, 2)
        undo.undo()
        XCTAssertTrue(document.engine.listLayers().isEmpty)
        undo.redo()
        document.state.selectedLayerIDs = [layer]
        XCTAssertEqual(try document.engine.describeLayer(layerId: layer).rowCount, 2)
    }

    func workbook() async throws {
        let workbook = try await inspect(fixture("intake/counts.xlsx"))
        let sheet = try XCTUnwrap(workbook.report?.sheet)
        XCTAssertFalse(sheet.columns.isEmpty)
        try await capture("434-workbook")
        try await closeSheet()
    }

    func join() async throws {
        // The join must remain testable even if coordinate import fails.
        let layer = try add(file("join-stations.geojson", #"""
        {"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"code":"001"},"geometry":{"type":"Point","coordinates":[1,1]}},
          {"type":"Feature","properties":{"code":"002"},"geometry":{"type":"Point","coordinates":[2,2]}}
        ]}
        """#), name: "Field stations")
        let names = try file("station-names.csv", "id,label\n001,Alpha\n003,Bravo\n")
        let join = try await inspect(names)
        join.table.header = "1"
        join.table.delimiter = ","
        join.table.range = "A1:B3"
        try await settle()
        await join.inspect().value
        let preview = try XCTUnwrap(join.report?.sheet)
        XCTAssertEqual(preview.columns.first?.samples, ["001", "003"])
        join.drafts[0].accepted = true
        join.join.key = "code"
        join.join.otherKey = "id"
        try await settle()
        try await complete(join.reviewJoin(refresh: false), "Spreadsheet join review", join.message)
        let review = try XCTUnwrap(join.joinResult?.review, join.message ?? "No join")
        XCTAssertEqual(review.diagnostics.matched, 1)
        XCTAssertEqual(review.diagnostics.unmatchedSheet, 1)
        XCTAssertEqual(review.diagnostics.unmatchedLayer, 1)
        try await capture("434-join")
        do {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            try await complete(join.applyJoin(), "Apply spreadsheet join", join.message)
        }
        XCTAssertNil(join.message)
        try await closeSheet(alreadyClosing: true)
        XCTAssertTrue(try document.engine.describeLayer(layerId: layer).columns.contains { $0.name == "sheet_label" })
    }

    func tracks() async throws {
        let tracks = try await inspect(fixture("m5.5/visitor.gpx"))
        let layers = try XCTUnwrap(tracks.report?.layers)
        let track = try XCTUnwrap(layers.firstIndex { $0.name == "Tracks" })
        for i in layers.indices {
            tracks.drafts[i].include = i == track
            tracks.drafts[i].accepted = true
        }
        try await capture("435-tracks")
        try await publish(tracks)
        document.exportGPX(nil)
        let exporter = try await boundModel(GpxExportModel.self)
        try await journey.wait("Load track fields", timeout: .seconds(20)) {
            !exporter.request.isLoading && (exporter.schema != nil || exporter.message != nil)
        }
        try await settle()
        try await complete(exporter.preview(), "GPX preview", exporter.message)
        let trackReview = try XCTUnwrap(exporter.review, exporter.message ?? "No GPX review")
        XCTAssertEqual(trackReview.positions, 5)
        XCTAssertEqual(trackReview.segments, 2)
        XCTAssertEqual(trackReview.timestamps, 5)
        try await capture("435-export", end: true)
        let output = journey.root.appendingPathComponent("reviewed-track.gpx")
        try await complete(exporter.export(to: output), "Publish GPX", exporter.message)
        XCTAssertEqual(exporter.output, output)
        let xml = try String(contentsOf: output, encoding: .utf8)
        XCTAssertEqual(xml.components(separatedBy: "<trkseg>").count, 3)
        try await closeSheet(alreadyClosing: true)
    }

    func fileGDB() async throws {
        let fileGDB = try fixture("intake/survey.gdb.zip")
        let before = try Data(contentsOf: fileGDB)
        let database = try await inspect(fileGDB)
        let report = try XCTUnwrap(database.report)
        XCTAssertEqual(report.layers.count, 4)
        let survey = try XCTUnwrap(report.layers.first { $0.name == "Survey / Sites" })
        XCTAssertEqual(survey.rows, 2)
        XCTAssertNotNil(report.layers.first { $0.name == "Arcs" }?.blocked)
        for i in report.layers.indices { database.drafts[i].include = i == survey.index }
        try await capture("437-filegdb")
        try await closeSheet()
        XCTAssertEqual(try Data(contentsOf: fileGDB), before)
        try journey.log("Verified read-only FileGDB inspection.")
    }
}
