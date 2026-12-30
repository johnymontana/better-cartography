// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

struct MapExportAdapterTests {
    private func result(_ state: MapExportCommitState, cancelled: Bool = false) -> MapExportResult {
        MapExportResult(state: state, files: ["/tmp/export.tif"], diagnostic: "writer detail",
            recoveryDirectory: state == .recoveryRequired ? "/tmp/recovery" : nil,
            cancelled: cancelled, warnings: ["job warning"], width: 1181, height: 591, dpi: 300,
            extent: ViewExtent(minX: 0, minY: 0, maxX: 400, maxY: 200), terrainColorBits: 8)
    }

    @Test func publicationOutcomeOverridesLateCancelAndKeepsRecoveryVisible() {
        guard case let .committed(files, warnings) = ExportOutcome(result(.committed, cancelled: true)) else {
            Issue.record("Committed output was relabeled as cancelled")
            return
        }
        #expect(files == [URL(fileURLWithPath: "/tmp/export.tif")])
        #expect(warnings == ["job warning", "writer detail"])
        guard case let .recovery(message, affected, directory) = ExportOutcome(result(.recoveryRequired, cancelled: true)) else {
            Issue.record("Recovery was relabeled as clean cancellation")
            return
        }
        #expect(message.contains("writer detail"))
        #expect(!message.contains("nothing was written"))
        #expect(affected == files)
        #expect(directory == URL(fileURLWithPath: "/tmp/recovery"))
    }

    @MainActor
    @Test func deliveryScaleUsesPhysicalPointsAndStatesFormatLoss() throws {
        let engine = Engine()
        try engine.setViewExtent(extent: .init(minX: 0, minY: 0, maxX: 400, maxY: 200))
        let runner = ExportRunner(engine: engine, documentName: "Route", directory: nil,
                                  canvasSize: CGSize(width: 600, height: 300), preflight: {})
        runner.select(format: .svg)
        runner.options = ExportOptions.defaults(for: .svg, canvasSize: CGSize(width: 600, height: 300))
        #expect(runner.scaleUnit == "CSS px")
        #expect(runner.canvasSVGSize == "600 × 300 px")
        runner.options.svgUnit = .pt
        #expect(runner.scaleUnit == "pt")
        #expect(runner.canvasSVGSize == "600 × 300 pt")
        runner.options.svgUnit = .mm
        #expect(runner.canvasSVGSize.hasSuffix(" mm"))
        runner.options.svgUnit = .px
        runner.options.requirePhysicalSvg(canvasSize: CGSize(width: 600, height: 300))
        #expect(runner.scaleUnit == "pt")
        runner.options.customWidthMm = 100
        runner.options.customHeightMm = 50
        for dpi in [150.0, 600.0] {
            runner.options.dpi = dpi
            let layout = try #require(runner.layout)
            let scale = try #require(runner.unitsPerPageUnit)
            #expect(abs(scale - 400 / layout.pageWidthPoints) < 1e-9)
            #expect(runner.outputBounds == layout.extent)
        }
        runner.options.outlineText = true
        #expect(runner.fidelity.contains("outlines"))
        runner.options.outlineText = false
        #expect(runner.fidelity.contains("fonts"))
        #expect(runner.fidelity.contains("embedded"))
        runner.options.linkImages = true
        #expect(runner.fidelity.contains("linked images"))
        #expect(!runner.fidelity.contains("embedded"))
        runner.select(format: .png)
        #expect(runner.fidelity.contains("pixels"))
        runner.terrainLayerID = "terrain"
        #expect(!runner.scopeSummary.contains("displacement"))
        #expect(runner.fidelity.contains("Relief"))
    }

    @MainActor
    @Test func committedChangesDuringSaveOrPreparationRefuseDelivery() throws {
        let engine = Engine()
        let size = CGSize(width: 200, height: 100)
        let path = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString + ".png")
        let prior = Data("existing".utf8)
        try prior.write(to: path)
        defer { try? FileManager.default.removeItem(at: path) }
        let runner = ExportRunner(engine: engine, documentName: "Saved", directory: nil, canvasSize: size) {
            _ = try engine.setCrs(crs: "EPSG:4326")
        }
        let reviewed = runner.mapRevision
        runner.destinationChosen(path)
        guard case .editing(let message) = runner.phase else {
            Issue.record("A changed document was exported under the reviewed revision")
            return
        }
        #expect(message?.contains("reopen Export") == true)
        #expect(runner.mapRevision == reviewed)
        #expect(throws: (any Error).self) {
            try ExportRunner.checkReview(engine, revision: reviewed)
        }
        #expect(try Data(contentsOf: path) == prior)
    }
    @Test func physicalSvgUsesSharedLayoutAndKeepsFootprintAcrossDpi() throws {
        var options = ExportOptions.defaults(for: .svg, canvasSize: CGSize(width: 800, height: 400))
        options.requirePhysicalSvg(canvasSize: CGSize(width: 800, height: 400))
        options.customWidthMm = 100
        options.customHeightMm = 50
        let requested = ViewExtent(minX: 2_600_000.125, minY: 1_100_000.375,
                                   maxX: 2_600_400.125, maxY: 1_100_200.375)
        for (dpi, width, height) in [(150.0, UInt32(591), UInt32(295)), (300.0, 1181, 591), (600.0, 2362, 1181)] {
            options.dpi = dpi
            let layout = try mapExportLayout(size: options.engineSize, extent: requested)
            #expect(layout.width == width && layout.height == height)
            #expect(layout.extent == requested)
            #expect(abs(layout.pageWidthPoints - 100 * 72 / 25.4) < 1e-12)
            #expect(options.problem == nil)
        }
        options.dpi = .nan
        #expect(options.problem != nil)
        let old = try JSONDecoder().decode(ExportOptions.self, from: Data(#"{"format":"svg","svgPrecision":3}"#.utf8))
        #expect(!old.svgPhysicalPage && old.svgPrecision == 3)
    }

    @MainActor
    @Test func invalidDraftStopsAtCaptureBoundaryWithoutTouchingExistingOutput() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let output = directory.appendingPathComponent("existing.png")
        let old = Data("prior output".utf8)
        try old.write(to: output)
        var preflightCount = 0
        let runner = ExportRunner(engine: Engine(), documentName: "Map", directory: nil,
                                  canvasSize: CGSize(width: 20, height: 10)) {
            preflightCount += 1
            throw EngineError.Failed(message: "The pending terrain value is invalid")
        }
        runner.run(to: output)
        #expect(preflightCount == 1)
        #expect(!runner.isRunning)
        guard case let .editing(message) = runner.phase else {
            Issue.record("Invalid draft started a worker")
            return
        }
        #expect(message == "The pending terrain value is invalid")
        #expect(try Data(contentsOf: output) == old)
        #expect(try FileManager.default.contentsOfDirectory(atPath: directory.path) == ["existing.png"])
    }
    @Test func dpiPickerDoesNotConvertNonfiniteOrOversizedDraftsToIntegers() {
        for value in [Double.infinity, -.infinity, .nan, 0, -1] {
            #expect(ExportOptions.dpiChoices(including: value) == ExportOptions.dpiPresets)
            #expect(!ExportOptions.dpiLabel(value).isEmpty)
        }
        for value in [1e30, Double.greatestFiniteMagnitude] {
            #expect(ExportOptions.dpiChoices(including: value).contains(value))
            #expect(ExportOptions.dpiLabel(value).count < 40)
        }
        #expect(ExportOptions.dpiLabel(300.25) == "300.25 dpi")
        #expect(ExportOptions.dpiChoices(including: 300).filter { $0 == 300 }.count == 1)
    }

    @MainActor
    @Test func dismissedExportRejectsLateDestinationWhileSavePanelCancelAllowsRetry() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let output = directory.appendingPathComponent("existing.png")
        let original = Data("prior output".utf8)
        try original.write(to: output)
        var preflights = 0
        // Refuse immediately after preflight so the retry assertion cannot
        // leave an unobserved asynchronous worker in this hostless test.
        let runner = ExportRunner(engine: Engine(), documentName: "Map", directory: nil,
                                  canvasSize: CGSize(width: 20, height: 10)) {
            preflights += 1
            throw EngineError.Failed(message: "preflight reached")
        }
        runner.destinationChosen(nil)
        #expect(preflights == 0)
        runner.destinationChosen(output)
        #expect(preflights == 1, "Cancelling the save panel must allow another destination attempt")
        runner.dismissed()
        runner.destinationChosen(output)
        runner.run(to: output)
        runner.exportAgain()
        runner.destinationChosen(output)
        #expect(preflights == 1, "Late destination callback must not restart a dismissed export")
        #expect(!runner.isRunning)
        #expect(try Data(contentsOf: output) == original)
        #expect(try FileManager.default.contentsOfDirectory(atPath: directory.path) == ["existing.png"])
    }

    @MainActor
    @Test func currentViewRefreshesPreviewAndCaptureWhileCustomRefusesChangedProjection() throws {
        let engine = Engine()
        let runner = ExportRunner(engine: engine, documentName: "Map", directory: nil,
                                  canvasSize: CGSize(width: 200, height: 100), preflight: {})
        runner.options = ExportOptions.defaults(for: .svg, canvasSize: CGSize(width: 200, height: 100))
        runner.options.requirePhysicalSvg(canvasSize: CGSize(width: 200, height: 100))
        let fresh = ViewExtent(minX: 10, minY: 20, maxX: 110, maxY: 70)
        try engine.setViewExtent(extent: fresh)
        let coordinates = try runner.coordinatesForCapture()
        #expect(runner.viewExtent == fresh && coordinates.extent == fresh)
        let expected = try mapExportLayout(size: runner.options.engineSize, extent: fresh)
        #expect(runner.layout?.extent == expected.extent)
        #expect(runner.layout?.pixelWidthMapUnits == expected.pixelWidthMapUnits)
        #expect(runner.layout?.pixelHeightMapUnits == expected.pixelHeightMapUnits)
        // A background mutation between metadata refresh and locked capture
        // must refuse, even though Swift itself performed no await.
        try engine.setViewExtent(extent: ViewExtent(minX: 0, minY: 0, maxX: 1, maxY: 1))
        #expect(throws: (any Error).self) {
            try engine.captureMapSvgExportWithContext(size: runner.options.engineSize,
                options: runner.options.svgExportOptions(extent: coordinates.extent), terrainLayer: nil,
                control: MapExportControl(), context: coordinates.context, mode: coordinates.mode)
        }
        runner.extentMode = .custom
        runner.customExtent = fresh
        _ = try engine.setCrs(crs: "EPSG:4326")
        do {
            _ = try runner.coordinatesForCapture()
            Issue.record("Custom coordinates were interpreted in a changed CRS")
        } catch { #expect(ExportRunner.message(of: error).contains("reopen Export")) }
    }

    @MainActor
    @Test func delayedWorkerMessagesCannotReplaceANewerExportOrADismissedSheet() throws {
        let runner = ExportRunner(engine: Engine(), documentName: "Map", directory: nil,
                                  canvasSize: CGSize(width: 20, height: 10), preflight: {})
        let (oldID, oldRelay) = try #require(runner.beginOperation(status: "First") { _, _ in "old progress" })
        // Capture messages now, deliver them only after another operation has
        // started. This exercises actor delivery order without a sleep/race.
        let delayedProgress = { runner.showProgress(done: 9, total: 10, status: "old progress", id: oldID) }
        let delayedPrepared = { runner.prepared(id: oldID) }
        let delayedFailure = { runner.finish(.failure(EngineError.Failed(message: "old failure")), id: oldID) }
        let delayedResult = { runner.finishMap(.recovery(message: "old recovery", files: [], directory: nil), id: oldID) }
        runner.cancel()
        #expect(oldRelay.isCancelled)
        runner.finishMap(.uncommitted(message: "Cancelled"), id: oldID)
        let (newID, newRelay) = try #require(runner.beginOperation(status: "Second") { _, _ in "new progress" })
        #expect(newID != oldID)
        runner.prepared(id: newID)
        runner.showProgress(done: 1, total: 4, status: "new progress", id: newID)
        delayedProgress()
        delayedPrepared()
        delayedFailure()
        delayedResult()
        guard case let .running(status, fraction, cancellable) = runner.phase else {
            Issue.record("An old callback replaced the new export")
            return
        }
        #expect(status == "new progress" && fraction == 0.25 && cancellable)
        #expect(!newRelay.isCancelled)
        // Old completion must not clear the new run's cancellation owner.
        runner.cancel()
        #expect(newRelay.isCancelled)
        let output = URL(fileURLWithPath: "/tmp/new-export.png")
        runner.finishMap(.committed(files: [output], warnings: []), id: newID)
        delayedFailure()
        guard case let .finished(files, _) = runner.phase else {
            Issue.record("Late cancellation or stale error replaced a committed result")
            return
        }
        #expect(files == [output])
        runner.exportAgain()
        let (lastID, lastRelay) = try #require(runner.beginOperation(status: "Last") { _, _ in "last progress" })
        runner.dismissed()
        #expect(lastRelay.isCancelled)
        runner.showProgress(done: 1, total: 2, status: "late", id: lastID)
        runner.prepared(id: lastID)
        runner.finishMap(.committed(files: [output], warnings: []), id: lastID)
        runner.finish(.failure(EngineError.Failed(message: "late")), id: lastID)
        guard case let .running(dismissedStatus, dismissedFraction, _) = runner.phase else {
            Issue.record("Dismissed sheet accepted a worker result")
            return
        }
        #expect(dismissedStatus == "Last" && dismissedFraction == nil)
        #expect(runner.beginOperation(status: "Must not restart") { _, _ in "" }?.0 == nil)
    }

}
