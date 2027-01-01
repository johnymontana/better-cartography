// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import XCTest
@testable import BetterCartography

/// Exercise the actual acquisition launcher and job registry. The only
/// server is the test-owned pinned fixture on IPv4 loopback.
final class CatalogTransferSmoke: XCTestCase {
    // Only for comparison across the two hosted XCTest processes. The app
    // must reconstruct its own plan and load its own journal after launch.
    private struct PausedTransfer: Codable {
        let processID: Int32
        let documentID: String
        let planID: String
        let jobID: String
        let transfer: CatalogTransferPlan
        let requests: UInt64
        let observedBytes: UInt64
        let reservedBytes: UInt64
        let checkpointBytes: UInt64
        let accessibility: Data
    }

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

        let handoff = root.appending(path: "transfer-paused.json")
        let phase = try String(contentsOf: root.appending(path: "transfer-phase"), encoding: .utf8)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let processID = ProcessInfo.processInfo.processIdentifier
        if phase == "stop" {
            let document = MapDocument()
            document.fileType = "com.bettercartography.bcarto.project"
            document.markDocumentNonUndoableChange()
            manager.addDocument(document)
            defer { if manager.documents.contains(document) { document.close() } }
            let provider = try CatalogReplaySmoke.install(in: document)
            document.makeWindowControllers()
            document.showWindows()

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
            let window = try XCTUnwrap(document.windowForSheet)
            try CatalogReplaySmoke.capture(window, root: root, name: "catalog-add")
            let original = document.engine.revision()
            // Follow Review Add and the one-use confirmation in Studio. Presenting
            // the terms must never start the transfer.
            XCTAssertNil(window.attachedSheet)
            let offer = try XCTUnwrap(catalog.offer(), catalog.addDisabledReason ?? "No transfer offer")
            catalog.reviewingTransfer = offer
            try await wait("Review Transfer did not appear") {
                catalog.reviewingTransfer?.id == offer.id && window.attachedSheet?.isVisible == true
            }
            let consentSheet = try XCTUnwrap(window.attachedSheet)
            try CatalogReplaySmoke.capture(consentSheet, root: root, name: "catalog-add-review")
            XCTAssertTrue(catalog.isCurrent(offer))
            XCTAssertEqual(offer.plan, plan)
            XCTAssertEqual(offer.plan.datasetId, "fixture.places")
            XCTAssertEqual(offer.plan.destination.destinationHost, "127.0.0.1:\(port)")
            XCTAssertFalse(offer.plan.destination.canRevealArea)
            XCTAssertEqual(offer.plan.licence.name, "CC0-1.0")
            XCTAssertEqual(offer.consent, "Add authorizes this transfer only.")
            XCTAssertEqual(document.engine.revision(), original)
            XCTAssertTrue(document.engine.jobList().isEmpty)
            let first = try XCTUnwrap(catalog.confirm(offer), catalog.addError ?? "Add did not start")
            XCTAssertNil(catalog.confirm(offer), "A transfer offer cannot be accepted twice")
            XCTAssertEqual(document.engine.jobList().map(\.id), [first])
            catalog.reviewingTransfer = nil
            try await wait("No durable first interval") {
                let current = try status(document, plan.planId)
                return document.catalogJobs.live?.id == first && (current.attempt?.usage.checkpointBytes ?? 0) >= 512
            }
            document.catalogJobs.cancel(id: first)
            try await wait("Stop did not finish") { document.catalogJobs.last?.id == first }
            try await wait("Review Transfer did not close") { window.attachedSheet == nil }
            XCTAssertEqual(document.catalogJobs.last?.state, .cancelled)
            XCTAssertEqual(document.engine.revision(), original)
            let paused = try status(document, plan.planId)
            let usage = try XCTUnwrap(paused.attempt?.usage)
            guard paused.pausedJob(for: plan.planId) == first,
                  usage.checkpointBytes >= 512, usage.checkpointBytes < 1230 else {
                return XCTFail("Expected a partially downloaded, resumable job")
            }
            let record = PausedTransfer(
                processID: processID, documentID: document.engine.documentId(),
                planID: plan.planId, jobID: first, transfer: try XCTUnwrap(plan.transfer),
                requests: usage.requests, observedBytes: usage.observedBodyBytes,
                reservedBytes: usage.reservedBodyBytes, checkpointBytes: usage.checkpointBytes,
                accessibility: try JSONSerialization.data(withJSONObject: accessibility))
            document.close()
            try await wait("Document stayed open") { !manager.documents.contains(document) }
            try JSONEncoder().encode(record).write(to: handoff, options: .withoutOverwriting)
            return
        }

        guard phase == "resume" else { return XCTFail("Unknown transfer smoke phase") }
        let paused = try JSONDecoder().decode(PausedTransfer.self, from: Data(contentsOf: handoff))
        guard paused.processID != processID else { return XCTFail("The app did not relaunch") }
        let accessibility = try JSONSerialization.jsonObject(with: paused.accessibility)
        let first = paused.jobID
        let (opened, alreadyOpen) = try await manager.openDocument(withContentsOf: package, display: true)
        let restored = try XCTUnwrap(opened as? MapDocument)
        defer { if manager.documents.contains(restored) { restored.close() } }
        guard !alreadyOpen, restored.engine.documentId() == paused.documentID else {
            return XCTFail("Expected a fresh open of the original document")
        }
        let resumed = try await review(restored)
        let plan = try XCTUnwrap(resumed.plan)
        let reviewed = try status(restored, plan.planId)
        guard plan.planId == paused.planID, plan.datasetId == "fixture.places",
              plan.transfer == paused.transfer, reviewed.pausedJob(for: plan.planId) == first,
              let usageBeforeResume = reviewed.attempt?.usage,
              usageBeforeResume.requests == paused.requests,
              usageBeforeResume.observedBodyBytes == paused.observedBytes,
              usageBeforeResume.reservedBodyBytes == paused.reservedBytes,
              usageBeforeResume.checkpointBytes == paused.checkpointBytes else {
            return XCTFail("The plan, budget, job or checkpoint changed across relaunch")
        }
        try await Task.sleep(for: .milliseconds(500))
        try CatalogReplaySmoke.capture(XCTUnwrap(restored.windowForSheet), root: root, name: "catalog-transfer")

        let second = try XCTUnwrap(resumed.resume(reviewed), resumed.addError ?? "Resume did not start")
        XCTAssertNotEqual(first, second)
        try await wait("Resume did not finish") { restored.catalogJobs.last?.id == second }
        let committed = try status(restored, plan.planId)
        let transferRevision = restored.engine.revision()
        let delivery = try XCTUnwrap(committed.verifiedDelivery(plan: plan.planId, job: second,
            role: plan.datasetId, revision: transferRevision, acceptedJobs: []))
        XCTAssertNil(committed.verifiedDelivery(plan: plan.planId, job: first,
            role: plan.datasetId, revision: transferRevision, acceptedJobs: []))
        XCTAssertNil(committed.verifiedDelivery(plan: plan.planId, job: second,
            role: plan.datasetId, revision: transferRevision, acceptedJobs: [second]))
        XCTAssertNil(committed.verifiedDelivery(plan: plan.planId, job: second,
            role: plan.datasetId, revision: transferRevision + 1, acceptedJobs: []))
        XCTAssertEqual(delivery.jobId, second)
        XCTAssertEqual(delivery.providerId, plan.providerId)
        XCTAssertEqual(delivery.snapshotId.count, 64)
        XCTAssertEqual(committed.attempt?.usage.reusedBytes, paused.checkpointBytes)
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
        let transferReport: [String: Any] = [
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
            "verified_resume": usage.reusedBytes > 0 && usage.reusedBytes == paused.checkpointBytes,
            "offline_after_reopen": savedReadiness.ready
        ]
        try JSONSerialization.data(withJSONObject: transferReport).write(
            to: root.appending(path: "evidence/catalog-replay-transfer.json"), options: .withoutOverwriting)
        for size: UInt32 in [1000, 10000, 50000] {
            try await CatalogReplaySmoke.measure(cold, root: root, rows: size, submit: false)
        }
        for size: UInt32 in [1000, 10000, 50000] {
            try await CatalogReplaySmoke.measure(cold, root: root, rows: size, submit: true)
        }

        // The original provider baseline has crossed Save As and two opens.
        try await reviewRefresh(cold, layer: delivery.layerId, port: port, root: root)
        try Data("ok".utf8).write(to: root.appending(path: "transfer-resumed"), options: .withoutOverwriting)
    }

    @MainActor
    private func reviewRefresh(_ cold: MapDocument, layer: String, port: UInt16, root: URL) async throws {
        // Only this engine now sees the separately pinned provider correction.
        try cold.engine.installRefreshSmokePlaces(port: port)
        let undo = try XCTUnwrap(cold.undoManager)
        let groupsByEvent = undo.groupsByEvent
        undo.groupsByEvent = false
        defer { undo.groupsByEvent = groupsByEvent }
        func edit(_ action: () -> Bool) -> Bool {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            return action()
        }
        guard edit({
            cold.performEngineEdit("Edit place name", onError: { XCTFail(String(describing: $0)) }) { engine in
                try engine.setColumn(layerId: layer, name: "name", expr: "CASE WHEN id = 'D' THEN 'Dunmore Edited' ELSE name END")
                return true
            }
        }) else { return XCTFail("The local name edit failed") }
        func checkPlace(population: Int) throws {
            let filter = "id = 'D' AND name = 'Dunmore Edited' AND population = \(population)"
            let page = try cold.engine.queryTable(layerId: layer, query: .init(offset: 0, limit: 1, sort: nil, filter: filter))
            XCTAssertEqual(page.total, 1)
        }
        try checkPlace(population: 80)
        let revision = cold.engine.revision()
        let source = try XCTUnwrap(cold.engine.layerSource(layerId: layer))
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: source)
        XCTAssertEqual(report.snapshot.resolvedAssets.first?.sha256,
                       "7125621074155f409f89ee25497e119d31516300a8a7fefee0d1a37bb4c695d8")
        let model = StudioRefreshReview(document: cold, report: report)
        await model.inspect()
        guard case .request(let info) = model.phase, info.hasBaseline, model.canCompare else {
            return XCTFail("The reopened Places baseline was unavailable")
        }
        await model.compare()
        guard case .ready(let comparison) = model.phase else {
            return XCTFail("Studio could not compare the provider revision")
        }
        let staged = try XCTUnwrap(cold.engine.catalogRefreshPreviewStaged())
        XCTAssertEqual(try CatalogJSON.decode(CatalogRefreshPreview.self, from: staged), comparison)
        let analysis = try XCTUnwrap(comparison.analysis)
        XCTAssertEqual(comparison.edits.candidates, ["D"])
        XCTAssertEqual(analysis.conflictCount, 1)
        XCTAssertEqual(analysis.conflicts, [.init(key: "D", column: "name", base: "Dunmore",
                                                live: "Dunmore Edited", candidate: "Dunmore Hill")])
        XCTAssertTrue(analysis.fields.contains { $0.column == "population" && $0.local == 0 && $0.upstream == 1 })
        XCTAssertNil(analysis.approval(choices: [:], acknowledged: true))

        let sheet = NSWindow(contentViewController: NSHostingController(rootView: LayerRefreshSheet(model: model)))
        let parent = try XCTUnwrap(cold.windowForSheet)
        parent.beginSheet(sheet, completionHandler: nil)
        var dismissed = false
        defer { if !dismissed { parent.endSheet(sheet) } }
        try await Task.sleep(for: .milliseconds(900))
        XCTAssertTrue(sheet.isVisible)
        // Acknowledging the warnings cannot resolve a missing field choice.
        model.reviewed = true
        XCTAssertFalse(model.canApply)
        XCTAssertFalse(model.apply())
        var request = CatalogRefreshApplyRequest(refreshId: comparison.refreshId, edits: "keep_mine", mapping: nil)
        XCTAssertThrowsError(try cold.engine.catalogRefreshApply(requestJson: CatalogJSON.encodeText(request)))
        request.review = .init(reviewId: analysis.reviewId, decisions: [])
        XCTAssertThrowsError(try cold.engine.catalogRefreshApply(requestJson: CatalogJSON.encodeText(request)))
        XCTAssertEqual(cold.engine.revision(), revision)
        XCTAssertEqual(try cold.engine.catalogRefreshPreviewStaged(), staged)
        try checkPlace(population: 80)
        try await captureConflict(sheet, root: root)

        model.choices[0] = "keep_mine"
        XCTAssertFalse(model.reviewed)
        XCTAssertFalse(model.canApply)
        model.reviewed = true
        XCTAssertTrue(model.canApply)
        guard edit({ model.apply() }) else { return XCTFail("The reviewed refresh failed") }
        parent.endSheet(sheet)
        dismissed = true
        XCTAssertEqual(cold.engine.revision(), revision + 1)
        XCTAssertNil(try cold.engine.catalogRefreshPreviewStaged())
        try checkPlace(population: 92)
        let updated = try XCTUnwrap(cold.engine.layerSource(layerId: layer))
        let delivery = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: updated)
        XCTAssertEqual(delivery.snapshot.resolvedAssets.first?.sha256,
                       "df654143314cacc3bb2bcc2e85d7cdc7e70fe9cc01bba42bbc866624e0f58588")
        let receipt = try XCTUnwrap(cold.engine.catalogRefreshHistory(layerId: layer))
        let history = try CatalogJSON.decode(CatalogRefreshHistory.self, from: receipt)
        XCTAssertEqual(history.counts, comparison.counts)
        XCTAssertEqual(history.decisions, [.init(key: "D", column: "name", choice: "keep_mine")])
        XCTAssertTrue(history.records.contains { $0.key == "D" && $0.previousGeometry != nil && $0.currentGeometry != nil })
        XCTAssertEqual(undo.undoActionName, LayerRefreshText.undoName(comparison))
        undo.undo()
        XCTAssertEqual(try cold.engine.layerSource(layerId: layer), source)
        XCTAssertNil(try cold.engine.catalogRefreshHistory(layerId: layer))
        try checkPlace(population: 80)
        XCTAssertTrue(undo.canRedo)
        undo.redo()
        XCTAssertEqual(try cold.engine.layerSource(layerId: layer), updated)
        XCTAssertEqual(try cold.engine.catalogRefreshHistory(layerId: layer), receipt)
        try checkPlace(population: 92)
    }

    @MainActor
    private func captureConflict(_ sheet: NSWindow, root: URL) async throws {
        // The shipping Studio sheet opens on identity totals. Scroll the
        // actual comparison to the segmented choice and its three values.
        func descendant<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
            if let match = view as? T { return match }
            for child in view.subviews {
                if let match = descendant(type, in: child) { return match }
            }
            return nil
        }
        let panel = try XCTUnwrap(sheet.contentView)
        panel.layoutSubtreeIfNeeded()
        XCTAssertGreaterThan(panel.bounds.height, 400)
        let scroll = try XCTUnwrap(descendant(NSScrollView.self, in: panel))
        let content = try XCTUnwrap(scroll.documentView)
        let picker = descendant(NSSegmentedControl.self, in: content)
        // Some macOS versions draw the SwiftUI picker without an AppKit
        // control. In this fixed-size sheet one page minus a short overlap
        // brings Resolve fields into view.
        let initial = scroll.documentVisibleRect
        let page = initial.height
        XCTAssertGreaterThan(page, 180)
        let distance = picker.map { control in
            let frame = content.convert(control.bounds, from: control)
            let top = content.isFlipped ? frame.midY : content.bounds.maxY - frame.midY
            return top - page * 0.68
        } ?? page * 0.8
        let y = content.isFlipped ? distance : content.bounds.maxY - page - distance
        scroll.contentView.scroll(to: NSPoint(x: 0, y: y))
        scroll.reflectScrolledClipView(scroll.contentView)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertGreaterThan(abs(scroll.documentVisibleRect.minY - initial.minY), page * 0.25)
        if let picker { XCTAssertFalse(picker.visibleRect.isEmpty) }
        try CatalogReplaySmoke.capture(sheet, root: root, name: "catalog-refresh")
    }
}
