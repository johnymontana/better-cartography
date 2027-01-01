// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioActivity() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        let owner = sample.controller
        let jobs = doc.studioActivity
        let original = doc.engine.listLayers()
        let revision = doc.engine.revision()

        func waitForJob(_ id: String, ended: Bool = false) async throws -> StudioJob {
            let deadline = ContinuousClock.now.advanced(by: .seconds(60))
            while ContinuousClock.now < deadline {
                if let job = (ended ? jobs.recent : jobs.active).first(where: { $0.id == id }) { return job }
                if !ended, jobs.recent.contains(where: { $0.id == id }) { break }
                try await sample.settle()
            }
            return try XCTUnwrap((ended ? jobs.recent : jobs.active).first(where: { $0.id == id }),
                                 "Unexpected job state: \(String(describing: doc.engine.jobRecord(jobId: id)?.state))")
        }

        owner.showProcessing(.surface)
        try await sample.settle()
        let surface = try XCTUnwrap(owner.processingWorkspace?.surface)
        surface.selectInitialSource()
        surface.contourInterval = "120"
        let preparation = try XCTUnwrap(surface.run())
        let id = try XCTUnwrap(surface.stage.jobID)
        try await sample.resize(800, 500)
        XCTAssertTrue(owner.switchStudio(to: .drawing))
        let task = try await waitForJob(id)
        XCTAssertTrue(owner.switchStudio(to: .proof))
        XCTAssertTrue(jobs.active.contains(where: { $0.id == id }))
        try await sample.settle()
        try await sample.capture("activity-proof")
        owner.showActivity(nil)
        try await sample.settle()
        XCTAssertTrue(owner.activityPopover.isShown)
        try await sample.settle()
        let popover = try XCTUnwrap(owner.activityPopover.contentViewController?.view.window)
        let bitmap = try await StudioWindowCapture.capture(popover)
        try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(
            to: sample.output.appending(path: "studio-activity-detail.png"), options: .withoutOverwriting)
        XCTAssertTrue(jobs.stop(task))
        await preparation.value
        let stopped = try await waitForJob(id, ended: true)
        XCTAssertEqual(stopped.state, .cancelled)
        XCTAssertFalse(jobs.stop(task))
        XCTAssertNil(surface.stage.surfacePreview)
        XCTAssertEqual(doc.engine.listLayers(), original)
        XCTAssertEqual(doc.engine.revision(), revision)
        owner.activityPopover.performClose(nil)
        owner.showProcessing()
        XCTAssertEqual(surface.contourInterval, "120")
        let retry = try XCTUnwrap(surface.run())
        let retryID = try XCTUnwrap(surface.stage.jobID)
        await retry.value
        let ready = try await waitForJob(retryID)
        XCTAssertTrue(jobs.hasPreview(ready))
        XCTAssertFalse(jobs.stop(task))
        XCTAssertTrue(jobs.stop(ready))
        let discarded = try await waitForJob(retryID, ended: true)
        XCTAssertEqual(discarded.state, .cancelled)
        XCTAssertNil(surface.stage.surfacePreview)
        XCTAssertEqual(doc.engine.listLayers(), original)
    }

    @MainActor
    func testStudioAcquisition() async throws {
        // A real acquisition against the committed pack, bound only to IPv4 loopback.
        let script = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../scripts/catalog-fixture-serve.py").standardizedFileURL
        print("Studio acquisition: starting fixture")
        let server = Process()
        let output = Pipe()
        server.executableURL = URL(fileURLWithPath: "/usr/bin/python3")
        server.arguments = ["-u", script.path, "--port", "0", "--rate", "100"]
        server.standardOutput = output
        try server.run()
        defer { if server.isRunning { server.terminate() } }
        var lines = output.fileHandleForReading.bytes.lines.makeAsyncIterator()
        let startupLine = try await lines.next()
        let banner = try XCTUnwrap(startupLine)
        let url = try XCTUnwrap(banner.split(whereSeparator: { $0.isWhitespace }).first { $0.hasPrefix("http://127.0.0.1:") })
        print("Studio acquisition: fixture listening")
        let doc = MapDocument()
        defer { doc.close() }
        let engine = doc.engine
        try engine.setCatalogFixtureBaseUrl(url: String(url))
        try engine.setViewExtent(extent: .init(minX: 10, minY: 50, maxX: 10.1, maxY: 50.08))
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        let owner = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        doc.showWindows()
        let window = try XCTUnwrap(owner.window)
        window.makeKeyAndOrderFront(nil)
        try await Task.sleep(for: .milliseconds(600))
        let jobs = doc.studioActivity
        print("Studio acquisition: planning")
        // Initial layout may fit an empty map to a world extent. Freeze the
        // user's area inside the local pack regardless of window aspect.
        let request = CatalogPlanRequest(datasetId: "fixture.places",
            area: .typedBounds(bounds: .init(west: 10.001, south: 50.001, east: 10.15, north: 50.09)))
        let root = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        func capture(_ surface: NSWindow, _ name: String) async throws {
            try await Task.sleep(for: .milliseconds(420))
            let bitmap = try await StudioWindowCapture.capture(surface)
            try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(
                to: URL(fileURLWithPath: root).appending(path: "studio-\(name).png"), options: .withoutOverwriting)
        }
        let model = try XCTUnwrap(owner.catalogWorkspace?.model)
        owner.showCatalog()
        await model.settle()
        model.chooseArea(request.area)
        model.select(request.datasetId)
        await model.settle()
        let offer = try XCTUnwrap(model.offer(), model.addDisabledReason ?? "No plan")
        model.reviewingTransfer = offer
        try await Task.sleep(for: .milliseconds(650))
        let sheet = try XCTUnwrap(window.attachedSheet)
        try await capture(sheet, "transfer")
        XCTAssertTrue(jobs.active.allSatisfy { !$0.network })
        func wait(_ id: String, live: Bool) async throws -> StudioJob {
            let deadline = ContinuousClock.now.advanced(by: .seconds(30))
            repeat {
                if let job = (live ? jobs.active : jobs.recent).first(where: { $0.id == id }) { return job }
                try await Task.sleep(for: .milliseconds(100))
            } while ContinuousClock.now < deadline
            return try XCTUnwrap((live ? jobs.active : jobs.recent).first(where: { $0.id == id }))
        }
        print("Studio acquisition: starting download")
        let first = try XCTUnwrap(model.confirm(offer), model.addError ?? "Offer expired")
        XCTAssertNil(model.confirm(offer))
        model.reviewingTransfer = nil
        try await Task.sleep(for: .milliseconds(400))
        let transfer = try await wait(first, live: true)
        print("Studio acquisition: transfer visible")
        XCTAssertTrue(transfer.network)
        XCTAssertTrue(owner.switchStudio(to: .drawing))
        let deadline = ContinuousClock.now.advanced(by: .seconds(4))
        // The first checkpoint needs a complete 512-byte range. At
        // 100 bytes/s the Activity capture has time to finish before
        // the first checkpoint. Stop tests the zero-byte restart path.
        while doc.catalogJobs.live?.progress?.total == nil && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(80))
        }
        try await Task.sleep(for: .milliseconds(350))
        let progress = try XCTUnwrap(doc.catalogJobs.live?.progress)
        XCTAssertEqual(progress.stage, "download")
        XCTAssertEqual(progress.total, 1230)
        XCTAssertLessThan(progress.done, 1230)
        XCTAssertEqual(doc.catalogJobs.live?.id, transfer.id)
        owner.showActivity(nil)
        try await Task.sleep(for: .milliseconds(350))
        let popover = try XCTUnwrap(owner.activityPopover.contentViewController?.view.window)
        try await capture(popover, "transfer-progress")
        print("Studio acquisition: stopping in Drawing Board")
        XCTAssertTrue(jobs.stop(transfer))
        let stopped = try await wait(first, live: false)
        print("Studio acquisition: settled", stopped.state)
        XCTAssertEqual(stopped.state, .cancelled)
        XCTAssertTrue(engine.listLayers().isEmpty)
        owner.openActivity(stopped)
        XCTAssertTrue(owner.isCatalogVisible)
        await model.settle()
        XCTAssertEqual(model.plan?.area.bounds, offer.plan.area.bounds)
        XCTAssertEqual(model.plan?.planId, offer.plan.planId)
        XCTAssertEqual(model.displayedTransfer?.id, first)
        XCTAssertEqual(model.plan?.datasetId, request.datasetId)
        // No range was completed. Use the action the paused plan offers,
        // scoped to the cancelled job, instead of issuing a second Add.
        let next = try XCTUnwrap(model.plan)
        let text = try engine.catalogTransferStatus(planId: next.planId)
        let paused = try CatalogJSON.decode(CatalogTransferStatus.self, from: text)
        XCTAssertEqual(paused.attempt?.state, "paused")
        XCTAssertEqual(paused.attempt?.usage.checkpointBytes, 0)
        XCTAssertEqual(paused.restartJob(for: next.planId), first)
        XCTAssertFalse(paused.canResume)
        let retry = try XCTUnwrap(model.restart(paused), model.addError ?? "Start Over unavailable")
        XCTAssertNil(model.restart(paused))
        XCTAssertNotEqual(first, retry)
        let second = try await wait(retry, live: true)
        XCTAssertTrue(owner.switchStudio(to: .proof))
        XCTAssertFalse(jobs.stop(transfer))
        print("Studio acquisition: waiting for retry")
        let result = try await wait(retry, live: false)
        XCTAssertEqual(result.state, .completed)
        XCTAssertFalse(jobs.stop(second))
        XCTAssertEqual(engine.listLayers().count, 1)
        let id = try XCTUnwrap(doc.catalogJobs.transfers[retry]?.layerID)
        XCTAssertEqual(engine.listLayers().first?.id, id)
        let receipt = try XCTUnwrap(engine.layerSource(layerId: id))
        let source = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: receipt)
        XCTAssertEqual(source.snapshot.release, next.release)
        XCTAssertEqual(source.snapshot.licence, next.licence)
        XCTAssertEqual(source.snapshot.planId, next.planId)
        try await Task.sleep(for: .milliseconds(550))
        doc.inspectStudioSource(id)
        XCTAssertEqual(doc.state.selectedLayerID, id)
        XCTAssertEqual(owner.inspector?.selectedTab, .data)
        try await capture(window, "transfer-source")
        XCTAssertTrue(doc.undoManager?.canUndo == true)
        doc.undoManager?.undo()
        XCTAssertTrue(engine.listLayers().isEmpty)
    }
}
