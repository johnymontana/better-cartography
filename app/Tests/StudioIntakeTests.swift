// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioIntakeTests {
    private var directory: URL {
        URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../testdata/intake").standardized
    }

    @Test func deliveryAndReviewDependOnTheInput() {
        for name in ["layers.gpkg", "counts.xlsx", "sites.tsv", "survey.gdb", "sites.zip", "trails.kml", "sites.parquet"] {
            #expect(MapDocument.requiresImportReview(directory.appending(path: name)))
        }
        #expect(!MapDocument.requiresImportReview(directory.appending(path: "places.geojson")))
        #expect(!MapDocument.requiresImportReview(directory.appending(path: "elevation.tif")))
        #expect(StudioLocalInput.route([directory.appending(path: "places.geojson")], inspect: false) == .direct)
        #expect(StudioLocalInput.route([directory.appending(path: "places.geojson")], inspect: true) == .inspect)
        #expect(StudioLocalInput.route([directory.appending(path: "layers.gpkg")], inspect: false) == .inspect)
        #expect(StudioLocalInput.route([directory.appending(path: "layers.gpkg"), directory.appending(path: "counts.xlsx")], inspect: false) == .oneAtATime)
    }

    @Test func privateDropRejectsMixedAndNonFileContents() throws {
        let file = directory.appending(path: "layers.gpkg")
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        #expect(pasteboard.writeObjects([file as NSURL]))
        let files = StudioLocalInput.files(on: pasteboard)
        #expect(files.map(\.path) == [file.path])
        #expect(StudioLocalInput.route(files, inspect: true) == .inspect)
        pasteboard.clearContents()
        #expect(pasteboard.writeObjects([file as NSURL, "text" as NSString]))
        #expect(StudioLocalInput.files(on: pasteboard).isEmpty)
        let network = try #require(URL(string: "https://example.invalid/data.gpkg"))
        #expect(StudioLocalInput.route([network], inspect: true) == .unavailable)
        #expect(StudioLocalInput.route([directory], inspect: false) == .unavailable)
        #expect(StudioLocalInput.route([file, network], inspect: false) == .unavailable)
        #expect(StudioLocalInput.invalidFile(in: [file, directory]) == directory)
        #expect(StudioLocalInput.invalidFile(in: [file, network]) == network)
    }

    @Test func staleAndInvalidSourcesLeaveTheMapUnchanged() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let package = FileManager.default.temporaryDirectory.appending(path: "\(UUID()).gpkg")
        defer { try? FileManager.default.removeItem(at: package) }
        try FileManager.default.copyItem(at: directory.appending(path: "layers.gpkg"), to: package)
        let model = LocalIntakeModel(document: doc, path: package)
        let revision = doc.engine.revision()
        await model.inspect().value
        #expect(model.drafts.count == 2)
        for draft in model.drafts {
            draft.include = true
            draft.accepted = true
        }
        try Data("invalid".utf8).write(to: package)
        let attempt = try #require(model.add())
        await attempt.value
        #expect(model.message != nil)
        await model.inspect().value
        #expect(model.message != nil && !model.canImport)
        #expect(doc.state.layers.isEmpty && doc.engine.revision() == revision)
    }

    @Test func chooseOnePackageLayerCancelReinspectAndUndo() async throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let model = LocalIntakeModel(document: document, path: directory.appending(path: "layers.gpkg"))
        let revision = document.engine.revision()
        await model.inspect().value
        let report = try #require(model.report)
        #expect(report.layers.count == 2)
        #expect(model.choices(report).layers.isEmpty && !model.canImport)
        let chosen = try #require(model.drafts.first { $0.layer.geometry != nil })
        chosen.include = true
        model.request.cancel()
        #expect(document.engine.revision() == revision && !manager.canUndo)
        await model.inspect().value
        #expect(model.drafts.allSatisfy { !$0.include })
        let next = try #require(model.drafts.first { $0.layer.geometry != nil })
        next.include = true
        next.accepted = true
        #expect(model.canImport)
        manager.beginUndoGrouping()
        await model.add()?.value
        manager.endUndoGrouping()
        #expect(model.message == nil && document.state.layers.count == 1)
        #expect(document.state.layers.first?.name == next.layer.name)
        manager.undo()
        #expect(document.state.layers.isEmpty)
    }

    @Test func vectorPackageNeverBecomesALinkedRaster() async throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LocalIntakeModel(document: document, path: directory.appending(path: "layers.gpkg"))
        await model.inspect().value
        #expect(!model.canCheckRaster && model.inspectRaster() == nil)
        #expect(model.linkRaster() == nil && document.state.layers.isEmpty)
        let failed = LocalIntakeModel(document: document, path: directory.appending(path: "missing.gpkg"))
        await failed.inspect().value
        #expect(failed.canCheckRaster)
        await failed.inspectRaster()?.value
        #expect(failed.message != nil && failed.raster == nil && failed.linkRaster() == nil)
        #expect(document.state.layers.isEmpty)
    }

    @Test func worksheetErrorCanRecoverNamesAndTheMatchingDraft() async throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LocalIntakeModel(document: document, path: directory.appending(path: "counts.xlsx"))
        model.table.worksheet = "Two headings"
        model.table.header = "2"
        model.table.range = "B2:C5"
        await model.inspect().value
        #expect(model.message != nil && !model.canImport)
        #expect(model.worksheets.contains("Corrections"))
        model.table.worksheet = "Corrections"
        await model.inspect().value
        let draft = try #require(model.drafts.first)
        draft.policies[0] = ""
        model.table.worksheet = "Two headings"
        await model.inspect().value
        #expect(model.message != nil && model.add() == nil)
        model.table.worksheet = "Corrections"
        await model.inspect().value
        #expect(model.drafts.first?.policies.first == "")
    }

    @Test func worksheetSelectionInvalidatesTheOldPreviewAndCommitsOnce() async throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let model = LocalIntakeModel(document: document, path: directory.appending(path: "counts.xlsx"))
        await model.inspect().value
        #expect(model.worksheets.contains("Corrections"))
        #expect(!model.canImport)
        await model.inspect().value
        #expect(!model.canImport)
        model.table.worksheet = "Corrections"
        model.table.header = "2"
        #expect(!model.canImport && model.add() == nil)
        await model.inspect().value
        let sheet = try #require(model.report?.sheet)
        #expect(sheet.options.worksheet == "Corrections")
        let row = try #require(model.drafts.first)
        #expect(row.include && row.layer.rows == 3)
        #expect(!model.canImport)
        row.accepted = true
        #expect(model.canImport)
        manager.beginUndoGrouping()
        await model.add()?.value
        manager.endUndoGrouping()
        #expect(model.message == nil && document.state.layers.count == 1)
        manager.undo()
        #expect(document.state.layers.isEmpty)
    }
}
