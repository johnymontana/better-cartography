// Better Cartography — proprietary, see app/LICENSE.
// This file is outside the normal test targets. Only the dedicated CI runner includes it.
import AppKit
import MetalKit
import XCTest
@testable import BetterCartography

final class BerlinBuildingsSmoke: XCTestCase {
    @MainActor
    func testBuildingsAddSaveReopen() async throws {
        let env = ProcessInfo.processInfo.environment
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate, NSDocumentController.shared.documents.isEmpty,
              path.hasPrefix("/private/tmp/better-cartography-berlin."),
              env["CARTO_LIVE_BERLIN_1139"] == "overture.buildings@2026-12-16.0",
              env["HOME"] == path + "/home" else {
            return XCTFail("Expected the isolated, explicitly opted-in Berlin smoke host")
        }
        try await BerlinJourney(root: URL(fileURLWithPath: path, isDirectory: true)).run()
    }
}

private struct Failure: Error, CustomStringConvertible {
    let description: String
    init(_ message: String) { description = message }
}

private struct Added: Decodable {
    var layerId: String
    var snapshot: CatalogSourceSnapshot
    var duplicateIds: [String]
}

@MainActor
private struct BerlinJourney {
    let root: URL
    var evidence: URL { root.appending(path: "evidence", directoryHint: .isDirectory) }
    let dataset = "overture.buildings"
    let release = "2026-12-16.0"
    let host = "overturemaps-us-west-2.s3.us-west-2.amazonaws.com"
    let part = "part-00235-c930566e-445d-5080-8e06-4c2cf343453b-c000.zstd.parquet"
    let credit = "© OpenStreetMap contributors, Overture Maps Foundation"
    let area = CatalogGeographicBounds(west: 13.39, south: 52.51, east: 13.40, north: 52.52)

    func run() async throws {
        let manager = NSDocumentController.shared
        let document = MapDocument()
        let type = "com.bettercartography.bcarto.project"
        document.fileType = type
        document.engine.setJobJournalDirectory(path: root.appending(path: "jobs").path)
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        try document.engine.setViewExtent(extent: .init(minX: area.west, minY: area.south,
                                                       maxX: area.east, maxY: area.north))
        document.markDocumentNonUndoableChange()
        manager.addDocument(document)
        defer { if manager.documents.contains(document) { document.close() } }
        document.makeWindowControllers()
        document.showWindows()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 960))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        let identity = document.engine.documentId()
        let before = document.engine.revision()
        document.catalogJobs.attach()
        controller.showCatalog()
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        await catalog.settle()
        catalog.browse(.overture(product: "buildings"))
        await catalog.settle()
        catalog.chooseArea(.typedBounds(bounds: area))
        // The Rust Berlin acceptance probe cuts each footprint to the rectangle.
        // Intersect instead keeps the complete footprint outside the rectangle.
        catalog.clip = true
        catalog.areaRule = .clip
        await catalog.settle()
        let descriptor = try XCTUnwrap(catalog.descriptor, catalog.describeError ?? "Missing Buildings descriptor")
        let plan = try XCTUnwrap(catalog.plan, catalog.planError ?? "Missing Berlin plan")
        guard controller.isCatalogVisible, catalog.selectedDatasetId == dataset,
              descriptor.id == dataset, descriptor.product == "buildings", descriptor.credential == .none,
              descriptor.sourceLocation == "s3://overturemaps-us-west-2/release/\(release)/theme=buildings/type=building/",
              descriptor.release == plan.release, descriptor.network == plan.destination,
              plan.providerId == "overture", plan.datasetId == dataset, plan.credential == .none,
              plan.destination.destinationHost == host, plan.release.id == release, plan.release.pinned,
              plan.area.kind == .typedBounds(bounds: area), plan.area.bounds == area,
              plan.clip, plan.areaRule == .clip, plan.licence.status == .known, plan.licence.name == "ODbL-1.0",
              plan.attribution == credit, plan.licence.attribution == credit,
              document.state.layers.isEmpty, document.engine.revision() == before,
              catalog.canAdd, plan.acquirable, plan.blockers.isEmpty else {
            throw Failure("Refused a plan outside the approved public Buildings request")
        }
        try await Task.sleep(for: .milliseconds(500))
        try capture(window, "berlin-plan")
        guard catalog.plan == plan, catalog.canAdd else { throw Failure("Plan changed before Add") }
        // The mounted action bar invokes this launcher. Make exactly one request for Add.
        let job = try XCTUnwrap(catalog.add(), catalog.addError ?? "Add to Map refused")
        defer { if document.catalogJobs.live?.id == job { document.catalogJobs.cancel() } }
        var capturedLive = false
        let deadline = ContinuousClock.now.advanced(by: .seconds(480))
        while document.catalogJobs.last?.id != job {
            guard ContinuousClock.now < deadline else { throw Failure("Timed out waiting for Add") }
            try await Task.sleep(for: .milliseconds(150))
            if !capturedLive, document.catalogJobs.live?.id == job, document.catalogJobs.live?.state == .running {
                try capture(window, "berlin-running")
                capturedLive = true
            }
        }
        let finished = try XCTUnwrap(document.catalogJobs.last)
        guard finished.operationId == NetworkJobPresentation.operationID, finished.state == .completed else {
            throw Failure("The Buildings job did not complete. \(finished.diagnostic ?? "No diagnostic")")
        }
        let added = try CatalogJSON.decode(Added.self, from: XCTUnwrap(finished.resultJson))
        guard added.duplicateIds.isEmpty, !added.layerId.isEmpty, document.engine.revision() > before else {
            throw Failure("Invalid layer identity, duplicate feature keys or missing Add revision")
        }
        try await wait("Layer list did not refresh after Add") {
            document.state.layers.map(\.id) == [added.layerId]
        }
        let keys = try validate(document, plan: plan, added: added)
        await catalog.settle()
        try await Task.sleep(for: .milliseconds(600))
        guard controller.isCatalogVisible, catalog.selectedDatasetId == dataset else {
            throw Failure("Catalog left Buildings before the completed capture")
        }
        try capture(window, "berlin-added")
        controller.showMap()
        let package = root.appending(path: "Berlin.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: package, ofType: type, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        guard !document.isDocumentEdited else { throw Failure("Save left uncommitted edits") }
        document.close()
        try await wait("Document did not close") { !manager.documents.contains(document) }
        let (opened, alreadyOpen) = try await manager.openDocument(withContentsOf: package, display: true)
        let restored = try XCTUnwrap(opened as? MapDocument)
        defer { if manager.documents.contains(restored) { restored.close() } }
        guard !alreadyOpen, restored !== document, restored.engine.documentId() == identity else {
            throw Failure("Did not reopen the saved document as a fresh instance")
        }
        restored.engine.setJobJournalDirectory(path: root.appending(path: "empty-jobs").path)
        let reopenedKeys = try validate(restored, plan: plan, added: added)
        guard keys == reopenedKeys else { throw Failure("Feature identities changed across save and reopen") }
        try await captureMap(restored)
        let summary = "Verified Berlin Buildings 2026-12-16.0, 387 unique IDs. Same layer, coverage and ODbL credits after reopen. \(credit)"
        let log = try FileHandle(forWritingTo: evidence.appending(path: "smoke.log"))
        defer { try? log.close() }
        try log.seekToEnd()
        try log.write(contentsOf: Data((summary + "\n").utf8))
        print(summary)
    }

    /// Check both the durable receipt and the imported table. Never print row values.
    func validate(_ document: MapDocument, plan: CatalogAcquisitionPlan, added: Added) throws -> Set<String> {
        let id = added.layerId
        guard document.state.layers.map(\.id) == [id], document.state.layers.first?.kind == "vector",
              let source = try document.engine.layerSource(layerId: id) else {
            throw Failure("Missing imported vector layer or saved source")
        }
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: source)
        let snapshot = report.snapshot
        guard report.layerId == id, report.attributionText == credit, report.releaseReview == nil,
              snapshot == added.snapshot, snapshot.planId == plan.planId,
              snapshot.datasetId == dataset, snapshot.providerId == "overture", snapshot.release == plan.release,
              snapshot.credential == .none, snapshot.licence == plan.licence, snapshot.attribution == credit,
              snapshot.requestedArea == plan.area, snapshot.completeness == .complete,
              snapshot.featureKey?.column == "id", snapshot.deliveredCount == 387,
              snapshot.resolvedAssets.count == 1, let asset = snapshot.resolvedAssets.first,
              asset.location == "https://\(host)/release/\(release)/theme=buildings/type=building/\(part)",
              asset.etag == "\"49f34ec290d4ae2d228982a1998b77eb-10\"",
              let box = snapshot.deliveredArea, box.west < box.east, box.south < box.north,
              box.west >= area.west - 1e-8, box.east <= area.east + 1e-8,
              box.south >= area.south - 1e-8, box.north <= area.north + 1e-8 else {
            throw Failure("The Buildings edition, coverage, count, part revision or credit did not match")
        }
        let table = try document.engine.queryTable(layerId: id, query: .init(offset: 0, limit: 400, sort: nil, filter: nil))
        guard table.total == 387, table.rows.count == 387,
              let column = table.columns.firstIndex(where: { $0.name == "id" }) else {
            throw Failure("Expected one complete table of 387 building footprints with GERS IDs")
        }
        var keys: Set<String> = []
        for row in table.rows {
            guard row.cells.indices.contains(column), case let .text(key) = row.cells[column],
                  !key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, keys.insert(key).inserted else {
                throw Failure("Missing or repeated GERS ID")
            }
        }
        return keys
    }

    func wait(_ description: String, timeout: Duration = .seconds(90), until ready: () throws -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: timeout)
        while try !ready() {
            guard ContinuousClock.now < deadline else { throw Failure("Timed out: \(description)") }
            try await Task.sleep(for: .milliseconds(150))
        }
    }

    func find<T: NSView>(_ view: NSView, matching predicate: (T) -> Bool) -> T? {
        if let match = view as? T, predicate(match) { return match }
        for child in view.subviews {
            if let result = find(child, matching: predicate) { return result }
        }
        return nil
    }

    /// Capture only the test's window content. Metal is read separately below.
    func capture(_ window: NSWindow, _ name: String) throws {
        guard window.isVisible else { throw Failure("Invisible window: \(name)") }
        let view = try XCTUnwrap(window.contentView)
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        try write(rep, name)
    }

    func write(_ rep: NSBitmapImageRep, _ name: String) throws {
        let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        let output = evidence.appending(path: "\(name).png")
        try data.write(to: output, options: .withoutOverwriting)
        guard try Data(contentsOf: output).starts(with: [137, 80, 78, 71, 13, 10, 26, 10]) else {
            throw Failure("Invalid capture: \(name).png")
        }
    }

    // AppKit screenshots can omit the Metal surface. Use the normal smoke hook
    // for the actual reopened map, without a screen or desktop recording.
    func captureMap(_ document: MapDocument) async throws {
        let window = try XCTUnwrap(document.windowForSheet)
        window.setContentSize(NSSize(width: 1440, height: 960))
        window.makeKeyAndOrderFront(nil)
        let content = try XCTUnwrap(window.contentView)
        let canvas = try XCTUnwrap(find(content) { (_: MapCanvasView) in true })
        let renderer = try XCTUnwrap(canvas.delegate as? MapCanvasRenderer)
        var captured: Result<Void, Error>?
        renderer.captureSettledTexture = { queue, texture in
            guard captured == nil, !document.engine.lastFrameWasStale() else { return }
            captured = Result { try readback(texture, on: queue, name: "berlin-reopened-metal") }
        }
        defer { renderer.captureSettledTexture = nil }
        try await wait("No settled frame for the reopened Buildings layer") {
            if captured != nil { return true }
            canvas.needsDisplay = true
            return false
        }
        try XCTUnwrap(captured).get()
    }

    func readback(_ texture: any MTLTexture, on queue: any MTLCommandQueue, name: String) throws {
        let w = texture.width, h = texture.height
        guard texture.pixelFormat == .bgra8Unorm, w > 0, h > 0, w <= 8192, h <= 8192 else {
            throw Failure("Unexpected canvas dimensions or format")
        }
        let stride = ((4 * w + 255) / 256) * 256
        let buffer = try XCTUnwrap(queue.device.makeBuffer(length: stride * h, options: .storageModeShared))
        let copy = try XCTUnwrap(queue.makeCommandBuffer())
        let blit = try XCTUnwrap(copy.makeBlitCommandEncoder())
        blit.copy(from: texture, sourceSlice: 0, sourceLevel: 0, sourceOrigin: MTLOrigin(x: 0, y: 0, z: 0),
                  sourceSize: MTLSize(width: w, height: h, depth: 1), to: buffer, destinationOffset: 0,
                  destinationBytesPerRow: stride, destinationBytesPerImage: stride * h)
        blit.endEncoding()
        copy.commit()
        copy.waitUntilCompleted()
        guard copy.status == .completed else { throw Failure("Metal readback failed") }
        let bytes = Data(bytes: buffer.contents(), count: stride * h)
        var colors = Set<UInt8>()
        for y in Swift.stride(from: 0, to: h, by: 8) {
            for x in Swift.stride(from: 0, to: w, by: 8) { colors.insert(bytes[y * stride + x * 4]) }
        }
        guard colors.count > 1 else { throw Failure("Blank or nearly blank Metal canvas") }
        let source = try XCTUnwrap(CGDataProvider(data: bytes as CFData))
        let info = CGBitmapInfo.byteOrder32Little.union(CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue))
        let image = try XCTUnwrap(CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32,
                                          bytesPerRow: stride, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: info,
                                          provider: source, decode: nil, shouldInterpolate: false, intent: .defaultIntent))
        try write(NSBitmapImageRep(cgImage: image), name)
    }
}
