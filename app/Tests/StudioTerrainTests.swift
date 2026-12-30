// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioTerrainTests {
    @Test func preparedUnitsSupersedeEarlierInspectionAtTheSamePath() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        let intake = StudioElevationImport(document: document)
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { intake.invalidate(); document.close(); try? FileManager.default.removeItem(at: directory) }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let folder = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/").standardized
        let file = directory.appending(path: "Elevation.tif")
        try Data(contentsOf: folder.appending(path: "dem-nodata.tif")).write(to: file, options: .atomic)
        intake.source = file.path
        intake.processingCRS = "EPSG:3857"
        intake.resolution = "100"
        await intake.inspect()?.value
        try #require(intake.info?.verticalUnit == .metres)
        try Data(contentsOf: folder.appending(path: "dem-3857-ft.tif")).write(to: file, options: .atomic)
        await intake.prepare()?.value
        try #require(intake.canAdd, "\(intake.error ?? "missing DEM")")
        #expect(intake.info == nil)
        #expect(intake.preparedBands.contains { $0.contains("feet") })
        #expect(document.engine.listLayers().isEmpty)
    }

    @Test func onlyCurrentJobCanPublishAcrossPanels() async throws {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let host = MapWindowController(document: doc)
        let workspace = try #require(host.processingWorkspace)
        defer { workspace.retire() }
        let dem = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        host.showProcessing(.importDEM)
        let intake = workspace.intake
        #expect(!workspace.needsChoice(.contours, sourceID: nil))
        intake.name = "Hill"
        #expect(workspace.needsChoice(.contours, sourceID: nil))
        intake.name = "Terrain"
        intake.processingCRS = "EPSG:3857"
        #expect(workspace.needsChoice(.contours, sourceID: nil))
        intake.source = dem.path
        intake.resolution = "500"
        #expect(!intake.canPrepare)
        await intake.inspect()?.value
        #expect(intake.canPrepare)
        intake.resolution = "inf"
        #expect(!intake.canPrepare)
        intake.resolution = "500"
        intake.unit = "invalid"
        #expect(!intake.canPrepare)
        intake.unit = "detected"
        await intake.prepare()?.value
        try #require(intake.prepared != nil)
        intake.add()
        let id = try #require(doc.state.selectedLayerID)
        let revision = doc.engine.revision()
        host.showProcessing(.contours, sourceID: id)
        let contours = try #require(workspace.terrain)
        contours.draft.interval = "10"
        let first = try #require(contours.start())
        let discarded = try #require(contours.run.jobID)
        contours.draft.interval = "12"
        await first.value
        #expect(!contours.canAdd && contours.run.featureCount == nil)
        #expect(doc.engine.jobRecord(jobId: discarded)?.state == .cancelled)
        contours.draft.interval = "0"
        #expect(contours.start() == nil)
        contours.draft.interval = "10"
        await contours.start()?.value
        let count = try #require(contours.run.featureCount)
        #expect(count > 0 && contours.canAdd && contours.status.contains(count.formatted()))
        workspace.hide()
        #expect(workspace.needsChoice(.classes, sourceID: id))
        workspace.present(.contours, sourceID: id)
        #expect(workspace.terrain === contours && contours.canAdd)
        contours.name = " "
        #expect(!contours.canAdd && !contours.add())
        contours.name = "Contours"
        #expect(doc.engine.revision() == revision)
        #expect(contours.add())
        #expect(!contours.canAdd && !contours.add())
        workspace.select(.classes, sourceID: id)
        let classes = try #require(workspace.terrain)
        classes.draft.boundaries = "0, 30, 10, 90"
        #expect(classes.start() == nil)
        classes.draft.boundaries = "0, 30, 90"
        let pending = try #require(classes.start())
        workspace.stopRecipe()
        await pending.value
        #expect(!classes.canAdd && classes.run.featureCount == nil)
        await classes.start()?.value
        try #require(classes.canAdd)
        classes.draft.boundaries = "0, 10, 90"
        #expect(!classes.canAdd)
        #expect(doc.engine.listLayers().count == 2)
        await classes.start()?.value
        try #require(classes.canAdd)
        workspace.retire()
        #expect(!classes.add())
    }
}
