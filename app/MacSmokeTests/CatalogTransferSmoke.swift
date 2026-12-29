// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// Exercise the actual acquisition launcher and job registry. The only
/// server is the test-owned pinned fixture on IPv4 loopback.
final class CatalogTransferSmoke: XCTestCase {
    @MainActor
    func testStopReopenResumeAndPrepareOffline() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let portText = try String(contentsOf: root.appending(path: "fixture-port"), encoding: .utf8)
        let port = try XCTUnwrap(UInt16(portText.trimmingCharacters(in: .whitespacesAndNewlines)))
        let server = "http://127.0.0.1:\(port)"
        let package = root.appending(path: "Transfer.bcarto", directoryHint: .isDirectory)
        let journal = root.appending(path: "transfer-jobs", directoryHint: .isDirectory)
        let manager = NSDocumentController.shared
        let document = MapDocument()
        document.fileType = "com.bettercartography.bcarto.project"
        document.markDocumentNonUndoableChange()
        manager.addDocument(document)
        defer { if manager.documents.contains(document) { document.close() } }
        let provider = try CatalogReplaySmoke.install(in: document)
        document.makeWindowControllers()
        document.showWindows()

        func wait(_ reason: String, until ready: () throws -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(60))
            while try !ready() {
                guard ContinuousClock.now < deadline else {
                    XCTFail(reason)
                    throw CancellationError()
                }
                try await Task.sleep(for: .milliseconds(100))
            }
        }
        func review(_ map: MapDocument) async throws -> CatalogSearchModel {
            let controller = try XCTUnwrap(map.windowControllers.first as? MapWindowController)
            let window = try XCTUnwrap(controller.window)
            window.setContentSize(NSSize(width: 1440, height: 960))
            NSApp.activate()
            window.makeKeyAndOrderFront(nil)
            map.engine.setJobJournalDirectory(path: journal.path)
            try map.engine.setCatalogFixtureBaseUrl(url: server)
            map.catalogJobs.attach()
            let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
            catalog.interpreter = nil
            XCTAssertTrue(controller.showCatalog(query: "fixture"))
            await catalog.settleInterpretation()
            catalog.chooseArea(.typedBounds(bounds: .init(west: 10, south: 50, east: 10.2, north: 50.1)))
            catalog.select("fixture.places")
            await catalog.settle()
            XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "No plan")
            XCTAssertEqual(catalog.plan?.transfer?.checkpointBudget?.bufferBytes, 512)
            return catalog
        }
        func status(_ map: MapDocument, _ id: String) throws -> CatalogTransferStatus {
            try CatalogJSON.decode(CatalogTransferStatus.self, from: map.engine.catalogTransferStatus(planId: id))
        }

        let accessibility = try await CatalogReplaySmoke.review(document, provider: provider, root: root)
        // Explicit new user selection. Never treat the pinned Places control
        // as delivery of the trails or elevation in the Assistant's proposal.
        let catalog = try await review(document)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        await catalog.settle()
        let plan = try XCTUnwrap(catalog.plan)
        try CatalogReplaySmoke.capture(XCTUnwrap(document.windowForSheet), root: root, name: "catalog-add")
        let original = document.engine.revision()
        let first = try XCTUnwrap(catalog.add(), catalog.addError ?? "Add did not start")
        try await wait("No durable first interval") {
            let current = try status(document, plan.planId)
            return document.catalogJobs.live?.id == first && (current.attempt?.usage.checkpointBytes ?? 0) >= 512
        }
        document.catalogJobs.cancel()
        try await wait("Stop did not finish") { document.catalogJobs.last?.id == first }
        XCTAssertEqual(document.catalogJobs.last?.state, .cancelled)
        XCTAssertEqual(document.engine.revision(), original)
        let paused = try status(document, plan.planId)
        XCTAssertTrue(paused.canResume)
        document.close()
        try await wait("Document stayed open") { !manager.documents.contains(document) }

        let (opened, alreadyOpen) = try await manager.openDocument(withContentsOf: package, display: true)
        let restored = try XCTUnwrap(opened as? MapDocument)
        defer { if manager.documents.contains(restored) { restored.close() } }
        XCTAssertFalse(alreadyOpen)
        let resumed = try await review(restored)
        XCTAssertEqual(resumed.plan?.planId, plan.planId)
        let reviewed = try status(restored, plan.planId)
        XCTAssertEqual(reviewed.pausedJob(for: plan.planId), first)
        XCTAssertEqual(reviewed.attempt?.usage.requests, paused.attempt?.usage.requests)
        try await Task.sleep(for: .milliseconds(500))
        try CatalogReplaySmoke.capture(XCTUnwrap(restored.windowForSheet), root: root, name: "catalog-transfer")

        let second = try XCTUnwrap(resumed.resume(reviewed), resumed.addError ?? "Resume did not start")
        XCTAssertNotEqual(first, second)
        try await wait("Resume did not finish") { restored.catalogJobs.last?.id == second }
        let committed = try status(restored, plan.planId)
        let revision = restored.engine.revision()
        let delivery = try XCTUnwrap(committed.verifiedDelivery(plan: plan.planId, job: second,
            role: plan.datasetId, revision: revision, acceptedJobs: []))
        XCTAssertNil(committed.verifiedDelivery(plan: plan.planId, job: first,
            role: plan.datasetId, revision: revision, acceptedJobs: []))
        XCTAssertNil(committed.verifiedDelivery(plan: plan.planId, job: second,
            role: plan.datasetId, revision: revision, acceptedJobs: [second]))
        XCTAssertNil(committed.verifiedDelivery(plan: plan.planId, job: second,
            role: plan.datasetId, revision: revision + 1, acceptedJobs: []))
        XCTAssertEqual(delivery.jobId, second)
        XCTAssertEqual(delivery.providerId, plan.providerId)
        XCTAssertEqual(delivery.snapshotId.count, 64)
        XCTAssertEqual(committed.attempt?.usage.reusedBytes, paused.attempt?.usage.checkpointBytes)
        XCTAssertGreaterThan(committed.attempt?.usage.finalDiskBytes ?? 0, 0)
        let offline = LayerOfflineModel(document: restored, layerID: delivery.layerId)
        offline.attach()
        defer { offline.detach() }
        offline.prepare()
        XCTAssertNil(offline.refusal)
        try await wait("Prepare Offline did not finish") { offline.last != nil }
        XCTAssertEqual(offline.last?.state, .completed)
        let readiness = try CatalogJSON.decode(CatalogOfflineReport.self,
            from: restored.engine.catalogOfflineReadiness(layerId: delivery.layerId))
        XCTAssertTrue(readiness.ready)
        XCTAssertEqual(readiness.layers.map(\.layerId), [delivery.layerId])
        XCTAssertEqual(readiness.layers.first?.sourcePinning, .pinned(files: 1, bytes: 1230))

        let copy = root.appending(path: "Prepared.bcarto", directoryHint: .isDirectory)
        let id = restored.engine.documentId()
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            restored.save(to: copy, ofType: "com.bettercartography.bcarto.project", for: .saveAsOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        XCTAssertNotEqual(restored.engine.documentId(), id)
        XCTAssertNil(try status(restored, plan.planId).attempt)
        restored.close()
        try await wait("Saved copy did not close") { !manager.documents.contains(restored) }
        // Reopen under a fresh journal, with no fixture provider installed.
        let (saved, _) = try await manager.openDocument(withContentsOf: copy, display: true)
        let cold = try XCTUnwrap(saved as? MapDocument)
        defer { cold.close() }
        cold.engine.setJobJournalDirectory(path: root.appending(path: "empty-journal").path)
        let savedReadiness = try CatalogJSON.decode(CatalogOfflineReport.self,
            from: cold.engine.catalogOfflineReadiness(layerId: delivery.layerId))
        XCTAssertTrue(savedReadiness.ready)
        XCTAssertEqual(savedReadiness.layers.map(\.layerId), [delivery.layerId])
        XCTAssertEqual(savedReadiness.layers.first?.sourcePinning, .pinned(files: 1, bytes: 1230))
        let usage = try XCTUnwrap(committed.attempt?.usage)
        let outcome: [String: Any] = [
            "accessibility": accessibility,
            "model": "scripted_sdk", "transfer": delivery.datasetId, "network": "loopback",
            "provider_id": delivery.providerId, "role_id": delivery.roleId, "plan_id": delivery.planId,
            "job_id": delivery.jobId, "layer_id": delivery.layerId, "snapshot_id": delivery.snapshotId,
            "revision": delivery.revision,
            "requests": usage.requests, "observed_body_bytes": usage.observedBodyBytes,
            "observed_wire_bytes": try XCTUnwrap(usage.observedWireBytes),
            "process_peak_bytes": try XCTUnwrap(usage.processPeakBytes),
            "peak_buffer_bytes": usage.peakBufferBytes, "staged_bytes": usage.stagedBytes,
            "final_disk_bytes": try XCTUnwrap(usage.finalDiskBytes), "reused_bytes": usage.reusedBytes,
            "verified_resume": usage.reusedBytes > 0 && usage.reusedBytes == paused.attempt?.usage.checkpointBytes,
            "offline_after_reopen": savedReadiness.ready
        ]
        try JSONSerialization.data(withJSONObject: outcome).write(
            to: root.appending(path: "evidence/catalog-replay-transfer.json"), options: .withoutOverwriting)
        for size: UInt32 in [1000, 10000, 50000] {
            try await CatalogReplaySmoke.measure(cold, root: root, rows: size, submit: false)
        }
        for size: UInt32 in [1000, 10000, 50000] {
            try await CatalogReplaySmoke.measure(cold, root: root, rows: size, submit: true)
        }
    }
}
