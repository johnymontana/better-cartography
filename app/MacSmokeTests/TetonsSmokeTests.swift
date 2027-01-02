// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import MetalKit
import PDFKit
import SwiftUI
import Synchronization
import XCTest
@testable import BetterCartography

/// An application-hosted test. No external process gets permission to inspect
/// the screen, send keystrokes or manipulate somebody else's document.
final class TetonsSmokeTests: XCTestCase {
    @MainActor
    func testOpenStreetMapAdd() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let journey = Journey(root: root)
        try await journey.addOSMTrails(file: root.appending(path: "border-v1.osm.pbf"), pinnedRegion: false)
        let region = root.appending(path: "liechtenstein-260101.osm.pbf")
        if FileManager.default.fileExists(atPath: region.path) {
            try await journey.addOSMTrails(file: region, pinnedRegion: true)
        }
    }

    @MainActor
    func testWelcomeToExport() async throws {
        // Only the app-hosted test sees the generated application's type declarations.
        let types = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "UTExportedTypeDeclarations") as? [[String: Any]])
        for identifier in ["com.bettercartography.layout-page", "com.bettercartography.layout-symbol"] {
            let type = try XCTUnwrap(types.first { $0["UTTypeIdentifier"] as? String == identifier }, identifier)
            let parents = try XCTUnwrap(type["UTTypeConformsTo"] as? [String], identifier)
            XCTAssertTrue(parents.contains("public.data"), identifier)
        }
        try await exercise("Welcome and export") { try await $0.run() }
    }

    // Each group owns its documents. Run serially, in any order, with a
    // separate XCTest time allowance and the same private evidence folder.
    @MainActor
    func testCatalogCoverage() async throws {
        try await exercise("Catalog coverage") { try await $0.reviewCatalogCoverage() }
    }

    @MainActor
    func testWorkflowReliefAndLayout() async throws {
        try await exercise("Relief and layout") { try await $0.reviewReliefAndLayout() }
    }

    @MainActor
    func testWorkflowMapDesign() async throws {
        try await exercise("Map design") { try await $0.reviewMapDesign() }
    }

    @MainActor
    func testWorkflowPageTypography() async throws {
        try await exercise("Page typography") {
            try await $0.pageTypography()
            try await $0.comparePressColors()
        }
    }

    @MainActor
    func testWorkflowColorKeys() async throws {
        try await exercise("Color keys") {
            try await $0.colorKeys()
            // Close the palette document before starting the comparison's own history.
            try await $0.compareDistrictMaps()
        }
    }

    @MainActor
    func testWorkflowColorProof() async throws {
        try await exercise("Color proof") {
            try await $0.colorProof()
            try await $0.mapDescription()
        }
    }

    @MainActor
    func testWorkflowMapSymbols() async throws {
        try await exercise("Map symbols") {
            try await $0.mapSymbols()
            try await $0.quietBasemap()
        }
    }

    @MainActor
    func testWorkflowNamePlacement() async throws {
        try await exercise("Name placement") { try await $0.namePlacement() }
    }

    @MainActor
    func testWorkflowVisitorPage() async throws {
        try await exercise("Page setup and delivery") { journey in
            try await journey.visitorPage()
            try await journey.orientationPage()
        }
    }

    @MainActor
    func testWorkflowRefreshClip() async throws {
        try await exercise("Derived refresh") { try await $0.refreshClip() }
    }

    @MainActor
    func testWorkflowCheckOffline() async throws {
        try await exercise("Offline review") {
            try await $0.checkOffline()
            try await $0.compareDeliveredSources()
        }
    }

    @MainActor
    func testWorkflowMeasureFeatures() async throws {
        try await exercise("Measurements") { try await $0.measureFeatures() }
    }

    @MainActor
    func testWorkflowCheckFeatures() async throws {
        try await exercise("Geometry and estimate checks") {
            try await $0.checkFeatures()
            try await $0.checkSurveyEstimates()
        }
    }

    @MainActor
    func testWorkflowOverlayFeatures() async throws {
        try await exercise("Overlay") { try await $0.overlayFeatures() }
    }

    @MainActor
    func testWorkflowAggregateFeatures() async throws {
        try await exercise("Aggregation") { try await $0.aggregateFeatures() }
    }

    @MainActor
    func testWorkflowBufferFeatures() async throws {
        try await exercise("Distance buffers") { try await $0.bufferFeatures() }
    }

    @MainActor
    func testWorkflowRelateFeatures() async throws {
        try await exercise("Spatial joins") { try await $0.relateFeatures() }
    }

    @MainActor
    func testWorkflowIntakeAndDelivery() async throws {
        try await exercise("Intake and delivery") { try await $0.reviewInputsAndDelivery() }
    }

    @MainActor
    func testDistrictClassification() async throws {
        try await exercise("District classification") {
            try await $0.districtClassification()
            try await $0.legendReview()
        }
    }

    @MainActor
    func testProportionalCircles() async throws {
        try await exercise("Proportional circles") { try await $0.visitorCircles() }
    }

    @MainActor
    func testVisitorDelivery() async throws {
        try await exercise("Visitor PDF") { try await $0.visitorPDF() }
    }

    @MainActor
    func testDistrictDelivery() async throws {
        try await exercise("District PNG") { try await $0.vacancyMap() }
    }

    @MainActor
    func testHikingDelivery() async throws {
        try await exercise("Hiking PDF") { try await $0.hikingPage(.fictional) }
    }

    @MainActor
    func testJennyLakeDelivery() async throws {
        try await exercise("Jenny Lake PDF") { try await $0.hikingPage(.westShore) }
    }

    @MainActor
    private func exercise(_ name: String, _ body: @MainActor (Journey) async throws -> Void) async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { throw Failure("Expected the isolated smoke app") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let journey = Journey(root: URL(fileURLWithPath: path, isDirectory: true))
        let start = ContinuousClock.now
        NSApp.activate()
        try journey.log("Starting \(name)")
        do {
            try await body(journey)
            try journey.log("Completed \(name) in \(ContinuousClock.now - start)")
        } catch {
            try journey.log("Failed \(name): \(error)")
            throw error
        }
    }
}

private struct Failure: Error, CustomStringConvertible {
    let description: String
    init(_ message: String) { description = message }
}

@MainActor
struct Journey {
    let root: URL
    var evidence: URL { root.appending(path: "evidence", directoryHint: .isDirectory) }

    /// Keep an asynchronous native edit and its history receipt together.
    /// A scripted test can perform several unrelated edits in one AppKit event.
    func nativeAsyncEdit<T>(_ document: MapDocument, _ edit: @MainActor () async throws -> T) async throws -> T {
        let undo = try XCTUnwrap(document.undoManager)
        XCTAssertEqual(undo.groupingLevel, 0, "A previous edit still owns Undo")
        let previous = undo.groupsByEvent
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        defer {
            document.consumeNativeHistory()
            undo.endUndoGrouping()
            undo.groupsByEvent = previous
        }
        return try await edit()
    }

    func log(_ message: String) throws {
        print("Tetons smoke: \(message)")
        let output = try FileHandle(forWritingTo: evidence.appending(path: "smoke.log"))
        defer { try? output.close() }
        try output.seekToEnd()
        try output.write(contentsOf: Data("\(Date()) \(message)\n".utf8))
    }

    func wait(_ description: String, timeout: Duration = .seconds(90), until ready: () throws -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: timeout)
        while try !ready() {
            guard ContinuousClock.now < deadline else { throw Failure("Timed out: \(description)") }
            try await Task.sleep(for: .milliseconds(150))
        }
    }

    /// Validation names the File command for the active document and workspace.
    /// Check the expected route through the menu before inspecting the sheet.
    func openFileExport(_ expected: MapWindowController.FileExportRoute, in window: NSWindow) async throws {
        try await focusForMenu(window)
        try menu("File", expected == .map ? "Export Map…" : "Export Pages…")
    }

    func menu(_ menu: String, _ title: String) throws {
        let submenu = try XCTUnwrap(NSApp.mainMenu?.item(withTitle: menu)?.submenu)
        submenu.update()
        let item = try XCTUnwrap(submenu.item(withTitle: title))
        let action = try XCTUnwrap(item.action)
        guard item.isEnabled, NSApp.sendAction(action, to: item.target, from: item) else {
            throw Failure("Menu action unavailable: \(menu) → \(title), enabled \(item.isEnabled), "
                + "active \(NSApp.isActive), document key \(NSApp.keyWindow?.windowController is MapWindowController)")
        }
    }

    func find<T: NSView>(_ view: NSView, matching predicate: (T) -> Bool) -> T? {
        if let match = view as? T, predicate(match) { return match }
        for child in view.subviews {
            if let result = find(child, matching: predicate) { return result }
        }
        return nil
    }

    /// Inspect the mounted control and its clipped frame inside this
    /// window. No screen access or system-wide AX authorization is needed.
    func hasHealthButton(in host: NSView, window: NSWindow) -> Bool {
        guard let button: NSButton = find(host, matching: {
            $0.identifier?.rawValue == "CatalogRegistry.chooseFile"
        }) else { return false }
        return button.window === window && button.isEnabled && !button.isHiddenOrHasHiddenAncestor
            && button.title == "Check for Updates…" && button.action != nil && button.target != nil
            && button.accessibilityLabel() == button.title
            && button.visibleRect.width >= 60 && button.visibleRect.height >= 12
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

    /// Exercise the real offline page and bridge with the same extracts as
    /// the session and CLI. Refuse to write outside this isolated QA root.
    func offlinePlaces(_ catalog: CatalogSearchModel, window: NSWindow) async throws {
        guard ProcessInfo.processInfo.environment["CARTO_CONFIG_DIR"] == root.appending(path: "source-test").path else {
            throw Failure("Expected the smoke-only place library")
        }
        let revision = catalog.document.engine.revision()
        let initialArea = catalog.areaKind
        let initialDataset = catalog.selectedDatasetId
        let inputs = root.appending(path: "gazetteer")
        let places = catalog.places
        catalog.browse(.placeNames)
        try await wait("Place names did not mount") { places.page != nil && !places.busy }
        XCTAssertTrue(catalog.visibleHits.isEmpty)
        let selected: [CatalogPlacesModel.Input] = [
            .init(url: inputs.appending(path: "gnis.txt"), format: .gnis, edition: "2026-11-02"),
            .init(url: inputs.appending(path: "geonames.txt"), format: .geonames, edition: "2026-11-02"),
            .init(url: inputs.appending(path: "aliases.txt"), format: .aliases, edition: "2026-11-02")
        ]
        places.files = selected
        await places.prepare()
        XCTAssertNil(places.error)
        XCTAssertEqual(places.page?.sources.count, 3)
        func findPlace(_ text: String) async throws -> CatalogPlacePage.Hit {
            places.text = text
            await places.search()
            return try XCTUnwrap(places.page?.hits.first, places.error ?? "No local match for \(text)")
        }
        let first = try await findPlace("Springfield")
        XCTAssertEqual(places.page?.hits.map(\.id), ["gnis:1001", "gnis:1002"])
        XCTAssertEqual(first.candidate.jurisdiction, "US · Illinois · River")
        let accent = try await findPlace("Munchen")
        XCTAssertEqual(accent.title, "München")
        let chinese = try await findPlace("慕尼黑")
        XCTAssertEqual(chinese.matched.script, "Han")
        XCTAssertEqual(chinese.matched.language, "zh")
        let historical = try await findPlace("Monachium")
        XCTAssertEqual(historical.matched.status, "historical")
        places.select(historical)
        places.label = "Field notes"
        await places.saveLabel()
        XCTAssertEqual(places.selected?.manualLabel, "Field notes")
        let saved = places.page?.version
        places.files = selected + [.init(url: inputs.appending(path: "aliases.txt"), format: .aliases, edition: "2026-11-02")]
        await places.prepare()
        XCTAssertNotNil(places.error)
        XCTAssertEqual(places.page?.version, saved)
        let preserved = try await findPlace("Monachium")
        XCTAssertEqual(preserved.matched.status, "historical")
        XCTAssertEqual(preserved.manualLabel, "Field notes")
        places.files = [.init(url: inputs.appending(path: "refused.txt"), format: .gnis, edition: "2026-11-02")]
        await places.prepare()
        XCTAssertNotNil(places.error)
        XCTAssertEqual(places.page?.version, saved)
        let next = inputs.appending(path: "aliases.txt")
        let changed = try String(contentsOf: next, encoding: .utf8).replacingOccurrences(of: "Monachium", with: "Monachia")
        try changed.write(to: next, atomically: true, encoding: .utf8)
        places.files = selected
        await places.prepare()
        XCTAssertNil(places.error)
        XCTAssertEqual(places.page?.total, 0)
        let refreshed = try await findPlace("Monachia")
        XCTAssertEqual(refreshed.manualLabel, "Field notes")
        XCTAssertEqual(refreshed.id, historical.id)
        XCTAssertEqual(refreshed.credit, historical.credit)
        let result = try await findPlace("慕尼黑")
        places.select(result)
        XCTAssertEqual(places.page?.total, 1)
        guard case let .place(name, provider, bounds) = result.reviewArea else {
            throw Failure("Missing local search bounds")
        }
        XCTAssertEqual(provider, "geonames")
        XCTAssertTrue(name.contains(result.id))
        XCTAssertFalse(name.contains("Field notes"))
        XCTAssertTrue(bounds.west <= result.longitude && result.longitude <= bounds.east)
        XCTAssertTrue(bounds.south <= result.latitude && result.latitude <= bounds.north)
        XCTAssertEqual(catalog.areaKind, initialArea)
        try await Task.sleep(for: .milliseconds(450))
        try capture(window, "catalog-places")
        await places.chooseArea(in: catalog)
        await catalog.settle()
        XCTAssertEqual(catalog.areaKind, result.reviewArea)
        XCTAssertEqual(catalog.selectedDatasetId, initialDataset)
        XCTAssertEqual(catalog.document.engine.revision(), revision)
        catalog.chooseArea(initialArea)
        await catalog.settle()
        try log("Verified original, alternate and historical place names, ambiguous matches, refusal and label retention.")
    }

    /// Exercise Show More's model action separately from the mounted 50-row search.
    /// The bundled Natural Earth collection fits one production page on this branch.
    private func verifyOfflineCatalogPaging(_ document: MapDocument) async throws {
        let engine = document.engine
        let revision = engine.revision()
        func catalogJobs() -> Set<String> {
            Set(engine.jobList().filter { $0.operationId?.hasPrefix("catalog.") == true }.map(\.id))
        }
        let jobs = catalogJobs()
        let paged = CatalogSearchModel(document: document, client: engine,
                                       launcher: EngineCatalogAcquisitionLauncher(engine: engine), pageSize: 2)
        // Compare the small pages with the independent bundled index in engine order.
        paged.loadIndex()
        paged.browse(.naturalEarth)
        await paged.settle()
        let expected = paged.index.filter { CatalogCollection.naturalEarth.contains($0) }.map(\.datasetId)
        XCTAssertGreaterThanOrEqual(expected.count, 4)
        let first = try XCTUnwrap(paged.page, paged.searchError ?? "Missing first Natural Earth page")
        let cursor = try XCTUnwrap(first.nextCursor)
        let selected = try XCTUnwrap(paged.selectedDatasetId)
        let plan = try XCTUnwrap(paged.plan, paged.planError ?? "Missing selected Natural Earth plan")
        XCTAssertEqual(Int(first.total), expected.count)
        XCTAssertEqual(paged.visibleHits.map(\.datasetId), Array(expected.prefix(2)))
        XCTAssertEqual(selected, expected.first)
        XCTAssertEqual(plan.datasetId, selected)
        XCTAssertTrue(paged.canLoadNextPage)

        paged.nextPage()
        await paged.settle()
        XCTAssertNil(paged.searchError)
        XCTAssertEqual(paged.visibleHits.map(\.datasetId), Array(expected.prefix(4)))
        XCTAssertEqual(paged.page?.total, first.total)
        XCTAssertNotEqual(paged.page?.nextCursor, cursor)
        XCTAssertEqual(paged.selectedDatasetId, selected)
        XCTAssertEqual(paged.plan, plan)
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(catalogJobs(), jobs)
        try log("Checked two offline Natural Earth pages in a separate two-row search model.")
    }

    /// Compare three elevation sources from the displayed results. An
    /// estimated tile count alone cannot establish coverage.
    private func compareElevation(_ sample: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        let first = try XCTUnwrap(catalog.visibleHits.first)
        let beforeSearch = sample.engine.revision()
        let compare = try XCTUnwrap(controller.catalogWorkspace?.compare)
        let area = try XCTUnwrap(catalog.plan?.area)
        let original = try sample.engine.projectJson()
        func catalogJobs() -> Set<String> {
            Set(sample.engine.jobList().filter { $0.operationId?.hasPrefix("catalog.") == true }.map(\.id))
        }
        let jobs = catalogJobs()
        let ids = ["usgs.3dep-1m", "copernicus.glo-30", "aws.terrain-tiles"]
        XCTAssertTrue(compare.selection.isEmpty)
        defer {
            if compare.isPresented { compare.isPresented = false }
            if !compare.selection.isEmpty { compare.clear() }
        }
        for id in ids {
            let hit = try XCTUnwrap(catalog.visibleHits.first { $0.datasetId == id }, "Missing 1 m DEM result: \(id)")
            let global = hit.datasetId == "aws.terrain-tiles"
            XCTAssertEqual(hit.coverageMatch, global ? "contains" : "unknown", hit.datasetId)
            let spoken = CatalogResultRow(hit: hit).accessibilityValueText
            XCTAssertTrue(spoken.contains(global ? "Footprint contains requested area" : "Footprint unknown"), spoken)
            catalog.select(hit.datasetId)
            await catalog.settle()
            let selected = try XCTUnwrap(catalog.selectedDatasetId)
            XCTAssertEqual(selected, hit.datasetId)
            XCTAssertEqual(catalog.descriptor?.id, selected)
            XCTAssertTrue(compare.add(selected))
        }
        XCTAssertEqual(compare.selection, ids)
        XCTAssertTrue(compare.canCompare)
        XCTAssertFalse(compare.canAddMore)
        compare.compare(area: catalog.areaKind)
        await compare.settle()
        let result = try XCTUnwrap(compare.comparison, compare.error ?? "Missing comparison")
        XCTAssertEqual(result.area, area)
        XCTAssertEqual(result.entries.map(\.datasetId), ids)
        let rows = CatalogCompareView.rows(result)
        XCTAssertTrue(rows.allSatisfy { $0.values.count == 3 })
        let native = try XCTUnwrap(rows.first { $0.title == "Native resolution" })
        XCTAssertEqual(Array(native.values.prefix(2)), ["1 m", "30 m"])
        XCTAssertTrue(native.values.last?.hasPrefix("Unknown · no single native resolution") == true)
        let observed = try XCTUnwrap(rows.first { $0.title == "Observed" })
        XCTAssertEqual(observed.values, Array(repeating: "Unknown · not in the bundled descriptor", count: 3))
        try await wait("Compare three elevation sources") { compare.isPresented && window.attachedSheet?.isVisible == true }
        let sheet = try XCTUnwrap(window.attachedSheet)
        sheet.setContentSize(NSSize(width: 980, height: 740))
        try await Task.sleep(for: .milliseconds(500))
        try capture(sheet, "catalog-compare")
        compare.isPresented = false
        try await wait("Close source comparison") { window.attachedSheet == nil }
        compare.clear()
        XCTAssertTrue(compare.selection.isEmpty)
        XCTAssertNil(compare.comparison)
        catalog.select(first.datasetId)
        await catalog.settle()
        XCTAssertEqual(catalog.plan?.datasetId, first.datasetId)
        XCTAssertEqual(try sample.engine.projectJson(), original)
        XCTAssertEqual(sample.engine.revision(), beforeSearch)
        XCTAssertEqual(catalogJobs(), jobs)
    }

    /// Exercise the stores actually used by the hosted app. Identical account
    /// IDs must not let service references and provider credentials collide.
    private func inspectConnections(_ sample: MapDocument, _ window: NSWindow) async throws {
        let profile = CatalogConnectionProfile(profileId: "qa-account", providerProfile: "fixture",
                                                destinationHost: "127.0.0.1:9")
        let targets: CatalogSmokeStore = CatalogServiceTarget.store
        let connections = CatalogConnections.shared
        await connections.primeOnce(engine: sample.engine)
        XCTAssertTrue(connections.profiles.isEmpty)
        try targets.save(profile, secret: "http://127.0.0.1:9")
        defer { try? targets.remove(profileId: profile.profileId) }
        try connections.connect(providerProfile: profile.providerProfile, profileId: profile.profileId,
                                destinationHost: profile.destinationHost, secret: "synthetic-local-fixture",
                                engine: sample.engine)
        defer { try? connections.disconnect(profileId: profile.profileId, engine: sample.engine) }
        XCTAssertEqual(connections.profiles, [profile])
        XCTAssertTrue(try targets.secret(profileId: profile.profileId) == "http://127.0.0.1:9")
        try targets.remove(profileId: profile.profileId)
        try connections.test(profile, engine: sample.engine)
        let root = CatalogConnectionsSheet(engine: sample.engine, plan: nil, connections: connections)
        let sheet = NSWindow(contentViewController: NSHostingController(rootView: root))
        window.beginSheet(sheet, completionHandler: nil)
        try await wait("Connections sheet was not displayed") { sheet.isVisible }
        try await Task.sleep(for: .milliseconds(250))
        try capture(sheet, "catalog-connections")
        window.endSheet(sheet)
        try await wait("Connections sheet did not close") { window.attachedSheet == nil }
    }

    /// The same Add Source draft as the sidebar, backed by a loopback
    /// service. Never touch the Mac account's real saved references.
    func inspectSource(_ sample: MapDocument, model: CatalogSearchModel, window: NSWindow) async throws {
        let config = try XCTUnwrap(ProcessInfo.processInfo.environment["CARTO_CONFIG_DIR"])
        guard URL(fileURLWithPath: config).standardizedFileURL.path == root.appending(path: "source-test").standardizedFileURL.path else {
            throw Failure("Add Source needs the isolated smoke configuration")
        }
        let address = try String(contentsOf: root.appending(path: "ogc-address"), encoding: .utf8)
        guard let port = URLComponents(string: address)?.port, (1...65535).contains(port),
              address == "http://127.0.0.1:\(port)/ogc" else { throw Failure("Expected loopback address") }
        let engine = sample.engine
        let before = engine.revision()
        let empty = try await CatalogLibraryPage.read(engine: engine, scope: "user")
        XCTAssertTrue(empty.items.isEmpty)
        let review = model.sourceReview
        for shouldSave in [false, true] {
            model.sourceCandidate = address
            model.addingSource = true
            try await wait("Add Source handoff") { window.attachedSheet != nil && review.url == address }
            XCTAssertNil(review.report)
            review.inspect(engine: engine)
            try await wait("Service listing") { review.control == nil }
            let listing = try XCTUnwrap(review.report, review.error ?? "No report")
            XCTAssertEqual(listing.uninspected.count, 40)
            XCTAssertTrue(listing.description.datasets.isEmpty)
            let name = try XCTUnwrap(listing.uninspected.dropFirst(30).first?.name)
            XCTAssertEqual(name, "stations-31")
            review.query = name
            review.inspect(engine: engine, collection: name)
            try await wait("Sample the selected collection") { review.control == nil }
            let record = try XCTUnwrap(review.report?.description.datasets.first, review.error ?? "No dataset")
            review.selected = [record.id]
            XCTAssertThrowsError(try engine.catalogDescribe(datasetId: record.id))
            // The loopback service can finish before the opening animation.
            // Exercise Cancel and Save from the same visible review state.
            let sheet = try XCTUnwrap(window.attachedSheet)
            try await wait("Visible Add Source review") { sheet.isVisible && sheet.sheetParent === window }
            try await Task.sleep(for: .milliseconds(500))
            try capture(sheet, shouldSave ? "catalog-intake" : "catalog-intake-cancel")
            if shouldSave {
                let inspection = try XCTUnwrap(review.receipt)
                XCTAssertTrue(try engine.catalogAcceptInspection(inspection: inspection, datasetIds: [record.id],
                                                                scope: empty.scope, version: empty.version))
            }
            model.addingSource = false
            XCTAssertNil(review.receipt)
            XCTAssertNil(review.report)
            XCTAssertTrue(review.url.isEmpty && review.selected.isEmpty)
            try await wait("Detach Add Source sheet") { window.attachedSheet == nil }
            try log(shouldSave ? "Saved selected source and cleared the inspection." : "Cancelled Add Source and cleared the inspection.")
            let after = try await CatalogLibraryPage.read(engine: engine, scope: "user")
            XCTAssertEqual(after.items.compactMap(\.datasetId), shouldSave ? [record.id] : [])
            XCTAssertEqual(engine.revision(), before)
            if shouldSave {
                try await reviewSavedFeatures(model, window: window, collection: name, expectedID: record.id)
                XCTAssertEqual(engine.revision(), before)
            }
        }
    }

    /// Follow My Sources → Review Plan from the persisted row, after the
    /// inspection sheet and its receipt are gone. Saving grants no licence.
    private func reviewSavedFeatures(_ model: CatalogSearchModel, window: NSWindow,
                                     collection: String, expectedID: String) async throws {
        let engine = model.document.engine
        let previousArea = model.areaKind
        let layers = engine.listLayers().map(\.id)
        func jobs() -> Set<String> {
            Set(engine.jobList().filter { $0.operationId?.hasPrefix("catalog.") == true }.map(\.id))
        }
        let priorJobs = jobs()
        window.setContentSize(NSSize(width: 1440, height: 960))
        model.browse(.mySources)
        await model.settle()
        XCTAssertNil(model.selectedDatasetId)
        XCTAssertTrue(model.visibleHits.isEmpty)
        let saved = try await CatalogLibraryPage.read(engine: engine, scope: "user", text: collection)
        XCTAssertEqual(saved.total, 1)
        let item = try XCTUnwrap(saved.items.first)
        let id = try XCTUnwrap(item.datasetId)
        guard item.enabled, item.described, id == expectedID else { throw Failure("Missing saved service plan") }
        XCTAssertEqual(item.dependencies, 0)
        XCTAssertNil(item.offlineDraw)
        // The visible library loads its own page after a debounce. The
        // direct read above can finish before SwiftUI mounts the row.
        let deadline = ContinuousClock.now.advanced(by: .seconds(15))
        let host = try XCTUnwrap(window.contentView)
        while true {
            let review = try await CatalogReplayAccessibility.control("Review Plan", role: .button,
                                                                       host: host, in: window)
            if review.element != nil { break }
            // Some runners omit SwiftUI buttons from the window AX tree.
            // This isolated library contains exactly one saved source.
            if let list: NSTableView = find(host, matching: {
                $0.numberOfRows == 1 && !$0.isHiddenOrHasHiddenAncestor && !$0.visibleRect.isEmpty
            }) {
                try log("Saved row mounted in the table (\(list.numberOfRows) row). \(review.detail)")
                break
            }
            guard ContinuousClock.now < deadline else { throw Failure("Saved plan did not appear. \(review.detail)") }
        }
        try capture(window, "catalog-saved-service")

        let bounds = CatalogGeographicBounds(west: 10, south: 50, east: 10.1, north: 50.08)
        model.chooseArea(.typedBounds(bounds: bounds))
        model.reviewSavedSource(id)
        await model.settle()
        XCTAssertEqual(model.visibleHits.map(\.datasetId), [id])
        XCTAssertEqual(model.selectedDatasetId, id)
        let descriptor = try XCTUnwrap(model.descriptor, model.describeError ?? "Missing saved collection")
        XCTAssertEqual(descriptor.id, id)
        XCTAssertEqual(descriptor.service?.collection, collection)
        XCTAssertEqual(descriptor.geometry, .points)
        XCTAssertEqual(descriptor.featureKey?.column, "feature_id")
        let plan = try XCTUnwrap(model.plan, model.planError ?? "Missing saved feature plan")
        XCTAssertEqual(plan.datasetId, id)
        XCTAssertEqual(plan.release, descriptor.release)
        XCTAssertEqual(plan.providerId, "ogc-features")
        XCTAssertEqual(plan.area.bounds, bounds)
        XCTAssertEqual(plan.result, "clipped_working_copy")
        XCTAssertNil(plan.ogcImagery)
        guard model.canRecordServiceLicence, !plan.acquirable, !model.canAdd else {
            throw Failure("Saved features must still require a licence review")
        }
        XCTAssertNil(model.add())
        try await Task.sleep(for: .milliseconds(500))
        try capture(window, "catalog-saved-feature-plan")
        XCTAssertEqual(jobs(), priorJobs)
        XCTAssertEqual(engine.listLayers().map(\.id), layers)
        model.select(nil)
        model.chooseArea(previousArea)
        await model.settle()
    }

    /// Use a separate document for each reviewed file so a previous selection
    /// or a layer already in the Tetons sample cannot satisfy the assertions.
    func addOSMTrails(file: URL, pinnedRegion: Bool) async throws {
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        let engine = document.engine
        _ = try engine.setCrs(crs: "EPSG:4326")
        try engine.setViewExtent(extent: .init(minX: 9.50, minY: 47.10, maxX: 9.55, maxY: 47.15))
        engine.setJobJournalDirectory(path: root.appending(path: pinnedRegion ? "osm-pinned-jobs" : "osm-jobs").path)
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        document.showWindows()
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        // The initial display can constrain the window to the runner's screen.
        // Keep both the regional consent and the acquisition plan visible.
        window.setContentSize(NSSize(width: 1440, height: 960))
        XCTAssertGreaterThanOrEqual(window.frame.width, MapShellLayout.inspectorCollapseWidth)
        document.catalogJobs.attach()
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        controller.showCatalog()
        guard controller.isCatalogVisible else { throw Failure("Catalog did not open") }
        await catalog.settle()
        let original = engine.revision()

        // Regional planning is offline. The host never starts a download.
        catalog.browse(.openStreetMap)
        await catalog.settle()
        let trails = "osm.liechtenstein-trails"
        XCTAssertTrue(catalog.visibleHits.contains { $0.datasetId == trails })
        catalog.select(trails)
        catalog.chooseArea(.typedBounds(bounds: .init(west: 9.50, south: 47.10, east: 9.55, north: 47.15)))
        await catalog.settle()
        let regional = try XCTUnwrap(catalog.plan)
        XCTAssertEqual(regional.datasetId, trails)
        let regionalBytes = try XCTUnwrap(regional.estimates.downloadBytes.value)
        XCTAssertEqual(regionalBytes, 3_255_783)
        XCTAssertTrue(regional.acquirable)
        XCTAssertFalse(catalog.canAdd)
        XCTAssertEqual(engine.revision(), original)
        let regionDigest = try XCTUnwrap(catalog.descriptor?.pinnedAssets.first?.sha256)
        XCTAssertNil(document.catalogJobs.live)
        XCTAssertNil(document.catalogJobs.last)
        if !pinnedRegion {
            try await Task.sleep(for: .milliseconds(550))
            try capture(window, "catalog-osm")
        }
        catalog.confirmedOSMPlan = regional.planId
        XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "Regional consent was not accepted")
        catalog.select(nil)
        XCTAssertNil(catalog.confirmedOSMPlan)

        // Exercise the file chooser's host calls, including refusal without
        // consent. A local copy of the annual file must match the selected pin.
        let path = file.path
        XCTAssertThrowsError(try engine.catalogOsmFiles(paths: [path], preset: "trails", confirmOdbl: false))
        XCTAssertThrowsError(try engine.catalogDescribe(datasetId: "osm-local.trails"))
        let text = try await Task.detached {
            try engine.catalogOsmFiles(paths: [path], preset: "trails", confirmOdbl: true)
        }.value
        let descriptor = try CatalogJSON.decode(CatalogDatasetDescriptor.self, from: text)
        let digest = pinnedRegion ? regionDigest : "5eb7afe994caa0ab5716d25659810dc7d9e17a69e1b63d2712e539c728537b50"
        guard descriptor.id == "osm-local.trails", descriptor.pinnedAssets.count == 1,
              let asset = descriptor.pinnedAssets.first, asset.sha256 == digest,
              asset.bytes == (pinnedRegion ? regionalBytes : 374) else {
            throw Failure("The selected PBF does not match the reviewed size and digest")
        }
        catalog.select(descriptor.id)
        await catalog.settle()
        let plan = try XCTUnwrap(catalog.plan, catalog.planError ?? "No local trail plan")
        guard plan.providerId == "osm-local", plan.datasetId == descriptor.id, plan.clip,
              plan.area.bounds == regional.area.bounds, plan.release == descriptor.release,
              plan.estimates.downloadBytes.value == 0, plan.estimates.requests.value == 0,
              catalog.confirmedOSMPlan == nil, catalog.canAdd else {
            throw Failure(catalog.addDisabledReason ?? "Expected a reviewed offline trail plan")
        }
        let printing: CatalogUseDecision = pinnedRegion ? .conditional : .unknown
        XCTAssertEqual(plan.rights?.printing, printing)
        XCTAssertEqual(plan.rights?.embedding, .unknown)
        XCTAssertEqual(plan.rights?.redistribution, .unknown)
        XCTAssertEqual(engine.revision(), original)
        XCTAssertTrue(engine.listLayers().isEmpty)
        let reviewedJSON = try XCTUnwrap(catalog.planJSON)
        let job = try XCTUnwrap(catalog.add(), catalog.addError ?? "Local Add did not start")
        try await wait("Local OSM Add did not finish") { document.catalogJobs.last?.id == job }
        let finished = try XCTUnwrap(document.catalogJobs.last)
        guard finished.state == .completed else { throw Failure(finished.diagnostic ?? "Local Add failed") }
        let stages = plan.stages.map(\.rawValue)
        let receipt = try XCTUnwrap(document.catalogJobs.presentation(for: finished, stages: stages))
        XCTAssertEqual(receipt.sourceLabel, "Local files")
        XCTAssertEqual(receipt.title, plan.layerName)
        XCTAssertEqual(receipt.detail, "Added to the map")
        XCTAssertTrue(receipt.liveStages.isEmpty)
        XCTAssertFalse(receipt.canCancel)
        // A journal replay has only the engine record, without the live launch.
        let restored = CatalogJobModel(document: document)
        restored.observe(finished)
        XCTAssertEqual(restored.presentation(for: finished, stages: stages), receipt)
        XCTAssertGreaterThan(engine.revision(), original)
        let layers = engine.listLayers()
        XCTAssertEqual(layers.count, 1)
        let layer = try XCTUnwrap(layers.first)
        XCTAssertEqual(layer.kind, "vector")
        XCTAssertFalse(layer.locked)
        try await wait("Added trail layer did not appear in the document") {
            document.state.layers.map(\.id) == [layer.id]
        }
        let rows = try engine.describeLayer(layerId: layer.id).rowCount
        XCTAssertGreaterThan(rows, 0)
        let source = try XCTUnwrap(engine.layerSource(layerId: layer.id))
        let record = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: source)
        XCTAssertEqual(record.snapshot.planId, plan.planId)
        XCTAssertEqual(record.snapshot.datasetId, descriptor.id)
        XCTAssertEqual(record.snapshot.deliveredCount, UInt64(exactly: rows))
        XCTAssertEqual(record.snapshot.resolvedAssets, [asset])
        XCTAssertTrue(record.attributionText?.contains("OpenStreetMap contributors") == true)
        XCTAssertEqual(record.rights?.printing, printing)
        XCTAssertEqual(record.rights?.embedding, .unknown)
        XCTAssertEqual(record.rights?.redistribution, .unknown)
        for json in [text, reviewedJSON, source] {
            XCTAssertFalse(json.contains(file.lastPathComponent) || json.contains("never.invalid"))
        }
        if !pinnedRegion {
            XCTAssertEqual(rows, 2)
            XCTAssertTrue(record.snapshot.deliveredDetail?.contains("1 incomplete") == true)
        }
        await catalog.settle()
        try await Task.sleep(for: .milliseconds(550))
        XCTAssertTrue(controller.isCatalogVisible)
        XCTAssertEqual(catalog.plan?.datasetId, descriptor.id)
        try capture(window, pinnedRegion ? "catalog-osm-pinned-add" : "catalog-osm-add")
        try log("Verified local OSM Add for \(rows) trail rows and digest \(digest).")
    }

    /// The smoke-only bridge routes the sheet's Search Online action to the
    /// loopback CKAN fixture. Check the actual wire requests independently
    /// of the displayed area. A stale cache fallback must fail this replay.
    private func inspectDirectoryOnline(_ model: CatalogSearchModel, window: NSWindow) async throws {
        let review = model.directory
        let engine = model.document.engine
        let logURL = root.appending(path: "directory-requests")
        func requests() throws -> [String] {
            try String(contentsOf: logURL, encoding: .utf8).split(separator: "\n").map(String.init)
        }
        let view = try XCTUnwrap(review.area, review.areaMessage ?? "No Tetons view")
        let coarse = CatalogGeographicBounds(west: floor(view.west), south: floor(view.south),
                                              east: ceil(view.east), north: ceil(view.north))
        XCTAssertNotEqual(view, coarse)
        let box = [coarse.west, coarse.south, coarse.east, coarse.north]
            .map { String(Int($0)) }.joined(separator: "%2C")
        let terms = "/data/api/3/action/package_search?q=Tetons+places&rows=12&start=0"
        let expected = [terms, terms + "&ext_bbox=" + box]

        review.terms = "Tetons places"
        review.portals = [.canada]
        XCTAssertFalse(review.useArea)
        XCTAssertNil(review.query.bounds)
        review.search(engine)
        try await wait("Check local Tetons matches first") { review.control == nil }
        XCTAssertNil(review.error)
        XCTAssertEqual(review.pages.map(\.state), ["empty"])
        XCTAssertTrue(try requests().isEmpty)

        review.search(engine, contact: true)
        try await wait("Search the fixture without disclosing an area") { review.control == nil }
        XCTAssertEqual(try requests(), [terms])
        XCTAssertEqual(review.pages.map(\.state), ["fresh"])
        XCTAssertEqual(review.pages.first?.records.first?.publisherId, "tetons-places-all")
        review.useArea = true
        XCTAssertEqual(review.query.bounds, coarse)
        XCTAssertTrue(review.pages.isEmpty && review.online.isEmpty)
        XCTAssertEqual(try requests(), [terms])
        review.search(engine, contact: true)
        try await wait("Search the fixture with the reviewed coarse area") { review.control == nil }
        XCTAssertEqual(try requests(), expected)
        XCTAssertEqual(review.online, [.canada])
        XCTAssertEqual(review.pages.map(\.state), ["fresh"])
        let page = try XCTUnwrap(review.pages.first, review.error ?? "Missing CKAN result")
        XCTAssertEqual(page.host, PublicPortal.canada.host)
        XCTAssertEqual(page.records.map(\.publisherId), ["tetons-places-area"])
        let record = try XCTUnwrap(page.records.first)
        XCTAssertFalse(record.stale)
        XCTAssertEqual(record.terms, "Synthetic CC0")
        let item = try XCTUnwrap(record.distributions.first)
        XCTAssertEqual(item.kind, "file")
        XCTAssertEqual(item.format, "GeoJSON")
        XCTAssertEqual(item.hosts, ["files.example.invalid"])
        XCTAssertFalse(item.saved)
        review.selected = item.id
        review.save(engine, distribution: item)
        try await wait("Save the inspected area result") { !review.saving }
        XCTAssertNil(review.error)
        XCTAssertEqual(review.pages.first?.records.first?.distributions.first?.saved, true)
        try await Task.sleep(for: .milliseconds(450))
        try capture(XCTUnwrap(window.attachedSheet), "catalog-directory-online")
        review.search(engine, saved: true)
        try await wait("Reopen the saved area result offline") { review.control == nil }
        let saved = try XCTUnwrap(review.pages.first?.records.first?.distributions.first)
        XCTAssertEqual(saved.id, item.id)
        XCTAssertTrue(saved.saved)
        review.selected = saved.id
        review.save(engine, distribution: saved)
        try await wait("Remove the saved area result") { !review.saving && review.control == nil }
        XCTAssertNil(review.error)
        XCTAssertTrue(review.pages.allSatisfy { $0.records.isEmpty })
        XCTAssertEqual(try requests(), expected)
        try log("Verified two loopback CKAN requests, first without bounds, then with \(box). Saving stayed offline.")
    }

    /// Exercise the isolated cache and loopback fixtures through the visible sheet.
    func inspectDirectory(_ sample: MapDocument, model: CatalogSearchModel, window: NSWindow) async throws {
        let config = try XCTUnwrap(ProcessInfo.processInfo.environment["CARTO_CONFIG_DIR"])
        guard URL(fileURLWithPath: config).standardizedFileURL.path == root.appending(path: "source-test").standardizedFileURL.path else {
            throw Failure("Public catalogs require the isolated smoke configuration")
        }
        let engine = sample.engine
        let before = engine.revision()
        let review = model.directory
        model.openDirectory(terms: "trails")
        try await wait("Open cached public catalogs") { window.attachedSheet != nil && review.control == nil }
        XCTAssertTrue(review.online.isEmpty)
        XCTAssertEqual(review.pages.map(\.portal), [.canada, .arcgis, .earthSearch])
        XCTAssertEqual(review.pages.map { $0.records.count }, [1, 1, 0])
        let arcgis = try XCTUnwrap(review.pages.first(where: { $0.portal == .arcgis })?.records.first)
        let record = try XCTUnwrap(review.pages.first?.records.first, review.error ?? "Missing cached record")
        let item = try XCTUnwrap(record.distributions.first)
        XCTAssertEqual(item.format, "MapServer")
        XCTAssertFalse(item.saved)
        review.selected = item.id
        try await Task.sleep(for: .milliseconds(500))
        try capture(try XCTUnwrap(window.attachedSheet), "catalog-directory")
        review.save(engine, distribution: item)
        try await wait("Save public reference") { !review.saving }
        XCTAssertNil(review.error)
        review.search(engine, saved: true)
        try await wait("Read saved public reference") { review.control == nil }
        let saved = try XCTUnwrap(review.pages.first?.records.first?.distributions.first)
        XCTAssertTrue(saved.saved)
        XCTAssertEqual(saved.id, item.id)
        review.selected = saved.id
        review.save(engine, distribution: saved)
        try await wait("Remove public reference") { !review.saving && review.control == nil }
        XCTAssertTrue(review.pages.allSatisfy { $0.records.isEmpty })
        XCTAssertNil(review.error)
        try await inspectDirectoryOnline(model, window: window)
        XCTAssertEqual(engine.revision(), before)
        model.showingDirectory = false
        try await wait("Close public catalogs") { window.attachedSheet == nil }

        let address = try String(contentsOf: root.appending(path: "ogc-address"), encoding: .utf8)
        let base = try XCTUnwrap(URL(string: address)?.deletingLastPathComponent())
        guard base.host == "127.0.0.1" else { throw Failure("Expected the isolated ArcGIS service") }
        let layer = base.appending(path: "trails/MapServer/0").absoluteString
        XCTAssertThrowsError(try engine.catalogDescribeService(url: layer + "?token=secret")) { error in
            XCTAssertFalse(CatalogText.message(error).contains("secret"))
        }
        let text = try await Task.detached { try engine.catalogDescribeService(url: layer) }.value
        let draft = CatalogArcGISReview(record: arcgis, host: "127.0.0.1")
        draft.report = try CatalogJSON.decode(CatalogArcGISReport.self, from: text)
        let dataset = try XCTUnwrap(draft.report?.datasets.first)
        let endpoint = dataset.service
        XCTAssertEqual(endpoint.arcgis.layerId, 0)
        XCTAssertEqual(endpoint.arcgis.server, "MapServer")
        XCTAssertEqual(endpoint.arcgis.objectId, "OBJECTID")
        XCTAssertEqual(endpoint.arcgis.globalId, "GLOBALID")
        XCTAssertEqual(endpoint.arcgis.wkid, 4326)
        XCTAssertEqual(endpoint.numberMatched, 3)
        XCTAssertEqual(endpoint.pageSize, 2)
        let access = try engine.catalogArcgisAccess(terms: "USFS trails")
        XCTAssertTrue(access.contains(dataset.id))
        XCTAssertFalse(access.contains("127.0.0.1"))
        let body = CatalogArcGISSheet(engine: engine, review: draft) { _ in XCTFail("Unexpected Add handoff") }
        let sheet = NSWindow(contentViewController: NSHostingController(rootView: body))
        window.beginSheet(sheet, completionHandler: nil)
        try await wait("Review feature access") { sheet.isVisible }
        try await Task.sleep(for: .milliseconds(400))
        try capture(sheet, "catalog-arcgis")
        window.endSheet(sheet)
        try await wait("Dismiss feature review") { window.attachedSheet == nil }

        // Follow the same handoff as the online sheet. Only the explicit
        // host review can clear the licence blocker on the local plan.
        model.servicesDescribed(kind: "arcgis", selected: dataset.id)
        await model.settle()
        XCTAssertEqual(model.visibleHits.map(\.datasetId), [dataset.id])
        let plan = try XCTUnwrap(model.plan, model.planError ?? "Missing ArcGIS plan")
        XCTAssertEqual(plan.datasetId, dataset.id)
        XCTAssertTrue(model.canRecordServiceLicence)
        XCTAssertFalse(model.canAdd)
        XCTAssertNil(model.add())
        let stale = CatalogPublicationReview(releaseId: plan.release.id + "-old", printing: true)
        let refusal = await model.recordServiceLicence(name: "Fixture terms", attribution: "Synthetic trails", url: nil,
                                                        publication: stale, expectedDataset: dataset.id)
        XCTAssertNotNil(refusal)
        XCTAssertFalse(model.canAdd)
        XCTAssertEqual(model.plan?.planId, plan.planId)
        let reviewTerms = CatalogPublicationReview(releaseId: plan.release.id, printing: true)
        let error = await model.recordServiceLicence(name: "Fixture terms", attribution: "Synthetic trails", url: nil,
                                                      publication: reviewTerms, expectedDataset: dataset.id)
        XCTAssertNil(error)
        await model.settle()
        XCTAssertEqual(model.plan?.datasetId, dataset.id)
        XCTAssertEqual(model.plan?.licence.publication, reviewTerms)
        XCTAssertTrue(model.canAdd, model.addDisabledReason ?? "Expected a reviewed feature plan")
        XCTAssertEqual(engine.revision(), before)
    }

    func inspectFeeds(_ sample: MapDocument, model: CatalogSearchModel, window: NSWindow) async throws {
        // Called immediately after inspectDirectory verified the isolated
        // configuration. Never authorize an online request.
        let engine = sample.engine
        let prior = engine.revision()
        let review = model.directory
        model.addingSource = true
        try await wait("Open Add Source before Public directories") { window.attachedSheet != nil }
        model.choosePublicDirectories()
        try await wait("Open Public directories") {
            model.showingDirectory && review.browsingFeeds && window.attachedSheet != nil
        }
        XCTAssertTrue(review.portals.isEmpty)
        XCTAssertNil(review.control)
        review.terms = "trails"
        for (portal, expected, format, captureName) in [
            (PublicPortal.ogcRecords, "trails-nl", "GeoJSON", "catalog-records"),
            (PublicPortal.dcat, "greenways", "CSV", "catalog-dcat")
        ] {
            review.portals = [portal]
            review.search(engine)
            try await wait("Review cached feed") { review.control == nil }
            let page = try XCTUnwrap(review.pages.first, review.error ?? "Missing feed")
            XCTAssertTrue(review.online.isEmpty)
            XCTAssertEqual(page.records.count, 1)
            let record = try XCTUnwrap(page.records.first)
            XCTAssertEqual(record.publisherId, expected)
            XCTAssertEqual(record.languages?.count, 2)
            XCTAssertTrue(record.distributions.contains { $0.kind == "service" })
            let choice = try XCTUnwrap(record.distributions.first)
            XCTAssertEqual(choice.format, format)
            XCTAssertEqual(choice.kind, "file")
            XCTAssertEqual(choice.access, "external_review")
            XCTAssertFalse(choice.saved)
            review.selected = choice.id
            try await Task.sleep(for: .milliseconds(450))
            try capture(XCTUnwrap(window.attachedSheet), captureName)
            review.save(engine, distribution: choice)
            try await wait("Save selected source") { !review.saving }
            XCTAssertNil(review.error)
            review.search(engine, saved: true)
            try await wait("Reopen saved distribution") { review.control == nil }
            let saved = try XCTUnwrap(review.pages.first?.records.first)
            XCTAssertEqual(saved.id, record.id)
            XCTAssertEqual(saved.distributions.map(\.id), [choice.id])
        }
        XCTAssertEqual(engine.revision(), prior)
        model.showingDirectory = false
        try await wait("Close Public directories") { window.attachedSheet == nil }
    }

    func reviewCatalogCoverage() async throws {
        // Open the sample in Catalog before displaying its window. Keep the
        // workspace mounted and finish each area's read-only preview before
        // changing the area. Concurrent map and proof renders share a budget.
        let sample = try await BundledSampleLoader.makeDocument()
        defer { sample.close() }
        NSDocumentController.shared.addDocument(sample)
        sample.makeWindowControllers()
        let window = try XCTUnwrap(sample.windowForSheet)
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        controller.showCatalog()
        XCTAssertTrue(controller.isCatalogVisible)
        sample.showWindows()
        window.makeKeyAndOrderFront(nil)
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        let details = try XCTUnwrap(controller.catalogWorkspace?.center.view)
        // AppKit constrains the first presentation to the display. Size
        // the mounted window so Catalog can show Results and Details
        // together. Below 840 pt its compact Results tab clips Details.
        try await wait("Mount the Catalog workspace") { window.isVisible && details.window === window }
        let panels = controller.shellPreferences
        let width = max(1440, panels.sidebarWidth + panels.inspectorWidth + 900)
        window.setContentSize(NSSize(width: width, height: 960))
        await catalog.settle()
        let catalogFrame = window.frame
        let coverage = try XCTUnwrap(controller.catalogWorkspace?.preview)
        @MainActor func settleCoverage() async {
            // The detail view can be hidden while the selection changes.
            // Request the current area before awaiting its actual PNG.
            coverage.update(for: catalog.areaKind)
            await coverage.settle()
        }
        do {
            // Inspect a real bundled product with no live provider contact.
            let beforeRegistry = sample.engine.revision()
            let product = "overture.buildings"
            catalog.select(product)
            try await wait("Catalog source details") { catalog.descriptor?.id == product && catalog.plan?.datasetId == product }
            await settleCoverage()
            let health = try CatalogRegistryReview.decode(sample.engine.catalogRegistryStatus(datasetId: product))
            XCTAssertEqual(health.active.identity.product, product)
            XCTAssertEqual(sample.engine.revision(), beforeRegistry)
            do {
                try await wait("Source Health did not expose Check for Updates", timeout: .seconds(30)) {
                    window.contentView?.layoutSubtreeIfNeeded()
                    return details.bounds.width >= 840 && hasHealthButton(in: details, window: window)
                }
            } catch {
                try log("Catalog center width \(details.bounds.width) pt, window width \(window.frame.width) pt.")
                try capture(window, "catalog-health-failure")
                throw error
            }
            try capture(window, "catalog-health")

            // US ADM1 plans stay offline. A capture exercises the native sheet,
            // source selection and Add gating without authorizing a download.
            catalog.browse(.administrativeBoundaries)
            await catalog.settle()
            let comparison = try XCTUnwrap(controller.catalogWorkspace?.compare)
            comparison.compareUSStates(area: catalog.areaKind)
            await comparison.settle()
            let report = try XCTUnwrap(comparison.comparison)
            let columns = report.entries
            XCTAssertEqual(columns.map(\.datasetId), CatalogBoundaryEdition.editions)
            XCTAssertEqual(columns.map(\.acquirable), [true, true, false])
            XCTAssertEqual(columns.first?.boundary?.year, 2018)
            let rights = try XCTUnwrap(CatalogCompareView.rows(report).first { $0.title == "Commercial use" })
            let refusal = try XCTUnwrap(rights.values.last)
            XCTAssertTrue(refusal.contains("permission") && refusal.contains("gbOpen"))
            try await wait("Boundary comparison sheet") { window.attachedSheet?.isVisible == true }
            let sheet = try XCTUnwrap(window.attachedSheet)
            sheet.setContentSize(NSSize(width: 1080, height: 720))
            try await Task.sleep(for: .milliseconds(350))
            let width = try XCTUnwrap(sheet.contentView).bounds.width
            XCTAssertFalse(CatalogCompareView.Columns(sheetWidth: width, sources: columns.count).scrollHorizontally)
            try capture(sheet, "catalog-boundaries")
            comparison.isPresented = false
            try await wait("Boundary comparison did not close") { window.attachedSheet == nil }
            // Dismissing a sheet can constrain its parent to the runner display.
            window.setContentSize(NSSize(width: 1440, height: 960))
            comparison.clear()
            catalog.select(CatalogBoundaryEdition.simplified)
            await catalog.settle()
            XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "Expected the reviewed gbOpen plan")
            XCTAssertEqual(catalog.descriptor?.boundary?.geometry, .simplified)
            XCTAssertEqual(sample.engine.revision(), beforeRegistry)
            try await Task.sleep(for: .milliseconds(300))
            try capture(window, "catalog-gbopen")
            catalog.browse(.suggested)
            await catalog.settle()
        }

        do {
            // Catalog reads bundled metadata only. Review an old Buildings request
            // without starting a network job or changing the sample document.
            let prior = sample.engine.revision()
            let candidate = try CatalogJSON.decode(CatalogProposalValue.self, from: sample.engine.catalogPropose(
                requestJson: #"{"text":"Get buildings from 2026-09-23.1 here","area":{"kind":"typed_bounds","bounds":{"west":13.39,"south":52.51,"east":13.40,"north":52.52}}}"#))
            let buildings = try XCTUnwrap(candidate.candidates.first)
            let review = try XCTUnwrap(buildings.releaseReview)
            CatalogPlanProposal.apply(candidate, to: catalog)
            try await wait("Overture replacement plan") {
                catalog.plan?.planId == buildings.planId && catalog.plan?.release.id == review.replacement
            }
            guard catalog.plan?.acquirable == true, sample.engine.revision() == prior else {
                throw Failure("The replacement plan was unavailable or changed the map")
            }
            await settleCoverage()
            try await Task.sleep(for: .milliseconds(500))
            try capture(window, "catalog-overture")
            // Restore the Tetons extent before searching for independent DEM coverage.
            catalog.select(nil)
            catalog.chooseArea(.mapExtent)
            await catalog.settle()
            await settleCoverage()
        }

        do {
            // #1140, board 04. The mounted workspace interprets without a model.
            catalog.interpreter = nil
            let beforeSearch = sample.engine.revision()
            XCTAssertTrue(controller.showCatalog(query: "1 m DEM"))
            await catalog.settleInterpretation()
            let first = try XCTUnwrap(catalog.visibleHits.first)
            XCTAssertEqual(first.datasetId, "usgs.3dep-1m")
            XCTAssertEqual(first.listing, "supported")
            catalog.select(first.datasetId)
            await catalog.settle()
            XCTAssertEqual(catalog.plan?.datasetId, first.datasetId)
            XCTAssertEqual(catalog.plan?.area.kind, .mapExtent)
            XCTAssertEqual(catalog.plan?.acquirable, false)
            XCTAssertFalse(catalog.canAdd)
            XCTAssertTrue(catalog.addDisabledReason?.contains("Find surveys") == true)
            XCTAssertEqual(sample.engine.revision(), beforeSearch)
            await settleCoverage()
            try await wait("Catalog coverage map", timeout: .seconds(300)) { coverage.image != nil || coverage.error != nil }
            XCTAssertNil(coverage.error)
            let image = try XCTUnwrap(coverage.image)
            XCTAssertTrue(image.representations.contains { $0.pixelsWide == 960 && $0.pixelsHigh == 500 })
            try await Task.sleep(for: .milliseconds(250))
            try capture(window, "catalog-search")
            try await verifyOfflineCatalogPaging(sample)
            try await compareElevation(sample, controller: controller, window: window)
            // Returning from place lookup pins the selected dataset, so
            // compare all three results before leaving the DEM search.
            try await offlinePlaces(catalog, window: window)
            // FIRMS review only. This smoke host has no MAP_KEY and starts no live request.
            XCTAssertTrue(controller.showCatalog(query: "FIRMS"))
            await catalog.settleInterpretation()
            let beforeFirms = catalog.areaKind
            catalog.chooseArea(.typedBounds(bounds: .init(west: -110.9, south: 43.5, east: -110.5, north: 43.9)))
            await catalog.settle()
            XCTAssertFalse(catalog.showsSuggestedRecipe)
            let today = try XCTUnwrap(catalog.visibleHits.prefix(2).first { $0.datasetId == CatalogFirmsReport.day })
            let threeDays = try XCTUnwrap(catalog.visibleHits.prefix(2).first { $0.datasetId == CatalogFirmsReport.threeDays })
            catalog.select(today.datasetId)
            await catalog.settle()
            let dayPlan = try XCTUnwrap(catalog.plan)
            XCTAssertEqual(dayPlan.datasetId, today.datasetId)
            XCTAssertEqual(dayPlan.destination.destinationHost, CatalogFirmsReport.host)
            XCTAssertTrue(dayPlan.blockers.contains(.credentialMissing(providerProfile: "firms")))
            catalog.reviewAlternative(threeDays.datasetId)
            await catalog.settle()
            XCTAssertEqual(catalog.selectedDatasetId, threeDays.datasetId)
            XCTAssertEqual(catalog.plan?.datasetId, threeDays.datasetId)
            XCTAssertNotEqual(catalog.plan?.planId, dayPlan.planId)
            XCTAssertEqual(catalog.plan?.acquirable, false)
            XCTAssertEqual(sample.engine.revision(), beforeSearch)
            try await Task.sleep(for: .milliseconds(500))
            try capture(window, "catalog-firms")
            catalog.chooseArea(beforeFirms)
            await catalog.settle()
            try await inspectSource(sample, model: catalog, window: window)
            catalog.showingOutdoors = true
            try await wait("Compare outdoor publishers") {
                window.attachedSheet != nil && catalog.outdoors.report != nil && catalog.outdoors.control == nil
            }
            let listings = try XCTUnwrap(catalog.outdoors.report?.listings)
            XCTAssertEqual(listings.map(\.source), ["usfs", "blm", "pad_us"])
            XCTAssertTrue(listings.allSatisfy { $0.status == .unchecked && $0.reviewID == nil })
            try await Task.sleep(for: .milliseconds(400))
            try capture(try XCTUnwrap(window.attachedSheet), "catalog-outdoors")
            catalog.showingOutdoors = false
            try await wait("Close outdoor comparison") { window.attachedSheet == nil }

            try await inspectDirectory(sample, model: catalog, window: window)
            try await inspectFeeds(sample, model: catalog, window: window)

            // The first Collection 1 review must be usable without an account
            // or a public request. The network path has separate fixture tests.
            XCTAssertTrue(controller.showCatalog(query: "Sentinel-2 Collection 1"))
            await catalog.settleInterpretation()
            let c1 = "stac.sentinel-2-c1-l2a-a7f9cdcd"
            XCTAssertTrue(catalog.visibleHits.contains { $0.datasetId == c1 })
            catalog.select(c1)
            await catalog.settle()
            // The full sample exceeds the pixel cap. Use the small Tetons area
            // from CatalogStacTests so only scene selection blocks this plan.
            catalog.chooseArea(.typedBounds(bounds: .init(west: -110.85, south: 43.70, east: -110.75, north: 43.80)))
            let c1Dates = "2026-07-01T00:00:00Z/2026-07-31T23:59:59Z"
            catalog.setSceneDates(c1Dates)
            await catalog.settle()
            let c1Plan = try XCTUnwrap(catalog.plan, catalog.planError ?? "Missing Collection 1 plan")
            XCTAssertEqual(c1Plan.datasetId, c1)
            XCTAssertEqual(c1Plan.serviceOptions?.imagery?.datetime, c1Dates)
            XCTAssertEqual(c1Plan.blockers, [.scenesNotChosen])
            XCTAssertEqual(CatalogImagerySection.scenesText(catalog.imagery, plan: c1Plan), "Choose in Find Scenes")
            XCTAssertNil(catalog.sceneSearch)
            XCTAssertNil(catalog.sceneRead)
            XCTAssertFalse(catalog.canAdd)
            XCTAssertEqual(catalog.descriptor?.title, "Sentinel-2 Collection 1 Level-2A")
            XCTAssertEqual(sample.engine.revision(), beforeSearch)
            try await Task.sleep(for: .milliseconds(500))
            try capture(window, "catalog-sentinel-c1")

            XCTAssertTrue(controller.showCatalog(query: "Landsat"))
            await catalog.settleInterpretation()
            XCTAssertTrue(catalog.visibleHits.contains { $0.datasetId == CatalogStac.landsatID })
            catalog.select(CatalogStac.landsatID)
            await catalog.settle()
            let landsatDates = "2026-06-01T00:00:00Z/2026-08-31T23:59:59Z"
            catalog.setSceneDates(landsatDates)
            await catalog.settle()
            let reviewed = try XCTUnwrap(catalog.plan)
            XCTAssertEqual(reviewed.datasetId, CatalogStac.landsatID)
            XCTAssertEqual(reviewed.serviceOptions?.imagery?.datetime, landsatDates)
            XCTAssertEqual(reviewed.destination.destinationHost, "usgs-landsat.s3.us-west-2.amazonaws.com")
            XCTAssertTrue(reviewed.blockers.contains(.scenesNotChosen))
            XCTAssertNil(catalog.sceneSearch)
            XCTAssertNil(catalog.sceneRead)
            XCTAssertFalse(catalog.canAdd)
            XCTAssertNil(catalog.add())
            XCTAssertEqual(sample.engine.revision(), beforeSearch)
            try await Task.sleep(for: .milliseconds(500))
            try capture(window, "catalog-landsat")
            try await reviewRecordedLandsat(in: window)

            // Board 14. Review the cached production seam without sending a request.
            catalog.browse(.elevation)
            await catalog.settle()
            XCTAssertTrue(catalog.visibleHits.contains { $0.datasetId == CatalogSwissSurvey.dataset })
            catalog.select(CatalogSwissSurvey.dataset)
            catalog.chooseArea(CatalogSwissSurvey.matterhorn)
            await catalog.settle()
            catalog.chooseSurvey(.init(year: 2024, spacing: "2"))
            await catalog.settle()
            XCTAssertEqual(catalog.plan?.serviceOptions?.survey?.tiles.count, 2)
            XCTAssertEqual(catalog.plan?.serviceOptions?.survey?.choice.spacing, "2")
            XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "No approved plan")
            XCTAssertEqual(sample.engine.revision(), beforeSearch)
            try await Task.sleep(for: .milliseconds(500))
            try capture(window, "catalog-swissalti3d")

            // A text search respects the previous board's manual collection.
            catalog.browse(.landCover)
            await catalog.settle()
            XCTAssertTrue(controller.showCatalog(query: "WorldCover"))
            await catalog.settleInterpretation()
            let landCover = "worldcover.map-2021-v200"
            XCTAssertTrue(catalog.visibleHits.contains { $0.datasetId == landCover })
            catalog.reviewAlternative(landCover)
            await catalog.settle()
            XCTAssertEqual(catalog.descriptor?.id, landCover)
            XCTAssertEqual(catalog.plan?.datasetId, landCover)
            XCTAssertEqual(catalog.plan?.transfer?.unit, "cog_window")
            XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "Missing WorldCover plan")
            XCTAssertEqual(sample.engine.revision(), beforeSearch)
            await settleCoverage()
            try await Task.sleep(for: .milliseconds(500))
            try capture(window, "catalog-worldcover")
        }

        do {
            let prior = sample.engine.revision()
            // Restore space after the preceding sheets without revealing the map.
            window.setContentSize(NSSize(width: 1440, height: 960))
            // Review the real publisher metadata. This test authorizes no downloads.
            let comparison = try XCTUnwrap(controller.catalogWorkspace?.compare)
            catalog.chooseArea(.typedBounds(bounds: .init(west: -110.85, south: 43.65, east: -110.70, north: 43.8)))
            catalog.browse(.hydrosheds)
            await catalog.settle()
            catalog.chooseHydro(.na, level: "12")
            await catalog.settle()
            XCTAssertEqual(catalog.plan?.datasetId, "hydrosheds.rivers-na")
            XCTAssertEqual(catalog.visibleHits.map(\.datasetId), catalog.hydroIDs)
            XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "HydroRIVERS is not ready")
            XCTAssertTrue(catalog.canCompareHydro)
            await settleCoverage()
            try await Task.sleep(for: .milliseconds(400))
            try capture(window, "catalog-hydrosheds")
            catalog.compareHydro(using: comparison)
            await comparison.settle()
            XCTAssertEqual(comparison.comparison?.entries.map(\.datasetId), catalog.hydroIDs)
            try await wait("HydroSHEDS comparison did not open") { window.attachedSheet?.isVisible == true }
            try await Task.sleep(for: .milliseconds(400))
            try capture(XCTUnwrap(window.attachedSheet), "catalog-hydro-compare")
            comparison.isPresented = false
            try await wait("HydroSHEDS comparison did not dismiss") { window.attachedSheet == nil }
            comparison.clear()
            XCTAssertEqual(sample.engine.revision(), prior)
            catalog.select(nil)
            catalog.chooseArea(.mapExtent)
            catalog.browse(.suggested)
            await catalog.settle()
            await settleCoverage()
            window.setFrame(catalogFrame, display: true)
            controller.showMap()
            XCTAssertFalse(controller.isCatalogVisible)
        }

        try await inspectConnections(sample, window)
    }

    /// Keep scripted agent edits in independent Undo units. The map diagnostics
    /// and hidden-town fixtures still need automatic grouping for manual edits.
    private func withAgentUndo(_ sample: MapDocument, _ action: @MainActor () async throws -> Void) async throws {
        let undo = try XCTUnwrap(sample.undoManager)
        try await wait("Previous event group to finish") { undo.groupingLevel == 0 }
        let automatic = undo.groupsByEvent
        undo.groupsByEvent = false
        defer { undo.groupsByEvent = automatic }
        try await action()
    }

    func run() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate, NSDocumentController.shared.documents.isEmpty else {
            throw Failure("Expected a clean, isolated application host")
        }
        guard CanvasGPU.queue != nil else { throw Failure("No Metal device or command queue") }
        try log("Application launched. Opening the bundled sample.")
        try menu("Window", "Welcome")
        let welcome = try XCTUnwrap(NSApp.windows.first { $0.windowController is WelcomeWindowController })
        try capture(welcome, "welcome")
        // Exercise the actual default action without depending on whether
        // SwiftUI implements the control as an NSButton subview.
        let key = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: welcome.windowNumber,
            context: nil, characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36))
        guard welcome.performKeyEquivalent(with: key) else { throw Failure("Welcome did not accept Return") }
        let manager = NSDocumentController.shared
        try await wait("Open Sample did not display the Tetons map") {
            manager.documents.count == 1 && manager.documents.first?.windowForSheet?.isVisible == true
        }
        let sample = try XCTUnwrap(manager.documents.first as? MapDocument)
        defer { if manager.documents.contains(sample) { sample.close() } }
        guard sample.fileURL == nil, sample.isDocumentEdited,
              Set(sample.state.layers.map(\.name)) == Set(["Relief", "Lakes", "Rivers", "Towns"]) else {
            throw Failure("Sample was not a fresh Tetons document")
        }
        let identity = sample.engine.documentId()
        let relief = try XCTUnwrap(sample.state.layers.first { $0.kind == "terrain" && $0.name == "Relief" })
        let lakes = try XCTUnwrap(sample.state.layers.first { $0.name == "Lakes" && $0.kind == "vector" })
        let window = try XCTUnwrap(sample.windowForSheet)
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        // Observe the same live renderer both before leaving Workbench and
        // after returning. A stale or missing drawable on return fails here.
        try await rendered(sample, "studio-before", terrainIDs: [relief.id])
        try await studioRoundTrip(sample, controller: controller, window: window)
        try await rendered(sample, "sample", terrainIDs: [relief.id])

        // Run and Add are the bound actions of the visible surface recipe.
        sample.state.selectedLayerIDs = [relief.id]
        try await focusForMenu(window)
        try menu("View", "Geoprocessing")
        let workspace = try XCTUnwrap(controller.processingWorkspace)
        let model = workspace.surface
        try await wait("Build Terrain Surface did not mount") {
            controller.isProcessingVisible && workspace.recipe == .surface && model.sourceID == relief.id
        }
        model.contourInterval = "100"
        let revision = sample.engine.revision()
        guard model.run() != nil else { throw Failure("Could not start the surface recipe") }
        try await wait("Generating contours") { model.stage.featureCount != nil || model.stage.message != nil }
        guard let count = model.stage.featureCount, count > 0, model.stage.surfacePreview != nil,
              sample.engine.revision() == revision else {
            throw Failure(model.stage.message ?? "No contour preview, or Run changed the document")
        }
        try capture(window, "contours")
        model.add()
        let group = try XCTUnwrap(sample.state.selectedLayerID)
        let derived = try XCTUnwrap(sample.state.layers.first { $0.parentId == group && $0.kind == "terrain" })
        let contours = try XCTUnwrap(sample.state.layers.first { $0.parentId == group && $0.kind == "vector" })
        guard try sample.engine.contourSourceInfo(layerId: contours.id).interval == 100 else {
            throw Failure("Wrong contour interval")
        }
        try log("Added \(count) contour features at 100 m.")
        try menu("View", "Geoprocessing")
        guard !controller.isProcessingVisible else { throw Failure("Could not return to the map") }

        // The inspector's edit path, without synthesizing a slider gesture.
        sample.state.selectedLayerIDs = [lakes.id]
        guard sample.performEngineEdit("Change Opacity", onError: { XCTFail(String(describing: $0)) }, {
            try $0.setLayerOpacity(id: lakes.id, opacity: 0.5)
        }) else { throw Failure("The Lakes opacity edit failed") }
        // Save two project references without opening the account library,
        // contacting a provider, or modifying any imported layer.
        let beforeSavingSources = sample.state.layers.map(\.id)
        let sources = try await CatalogLibraryPage.read(engine: sample.engine, scope: "project")
        let selected = ["overture.buildings", "overture.places"]
        try await CatalogSourceEdit(operation: "save", datasetIds: selected).apply(to: sample, page: sources)
        XCTAssertEqual(sample.state.layers.map(\.id), beforeSavingSources)
        let url = root.appending(path: "Smoketest.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            sample.save(to: url, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        guard !sample.isDocumentEdited else { throw Failure("Save left uncommitted edits") }
        sample.close()
        try await wait("Closing the original map") { manager.documents.isEmpty }
        // #76 opens a fresh untitled copy. After the first save, the actual
        // package must be reachable through Welcome without a second file picker.
        try menu("Window", "Welcome")
        let recent = try XCTUnwrap(welcome.windowController as? WelcomeWindowController)
        try await wait("Saved sample did not appear in Welcome") {
            recent.model.refreshRecents()
            return recent.model.recentMaps.contains { $0.standardizedFileURL.path == url.standardizedFileURL.path }
        }
        let entry = try XCTUnwrap(recent.model.recentMaps.first { $0.standardizedFileURL.path == url.standardizedFileURL.path })
        let request = try XCTUnwrap(recent.model.openRecent(entry))
        await request.value
        XCTAssertNil(recent.model.problem)
        XCTAssertFalse(welcome.isVisible)
        XCTAssertEqual(manager.documents.count, 1)
        let reopened = try XCTUnwrap(manager.documents.first as? MapDocument)
        defer { reopened.close() }
        guard reopened.fileURL?.standardizedFileURL.path == url.standardizedFileURL.path,
              reopened !== sample, reopened.engine.documentId() == identity,
              reopened.state.layers.contains(where: { $0.id == lakes.id && $0.opacity == 0.5 }),
              reopened.state.layers.contains(where: { $0.id == contours.id && $0.parentId == group }),
              try reopened.engine.terrainSurfaceRecipe(layerId: group)?.contourIntervalM == 100 else {
            throw Failure("Saved document identity, contours or Lakes opacity did not survive reopen")
        }
        try log("Reopened a new document instance with the recipe and Lakes opacity at 50%.")
        let saved = try await CatalogLibraryPage.read(engine: reopened.engine, scope: "project")
        XCTAssertEqual(Set(saved.items.compactMap(\.datasetId)), Set(selected))
        XCTAssertTrue(saved.items.allSatisfy { $0.dependencies == 0 })
        let savedWindow = try XCTUnwrap(reopened.windowForSheet)
        let savedController = try XCTUnwrap(savedWindow.windowController as? MapWindowController)
        // Leave room for the sidebar, detail and plan in the capture.
        let libraryFrame = savedWindow.frame
        savedController.showCatalog()
        savedWindow.setContentSize(NSSize(width: 1440, height: 960))
        let libraryModel = try XCTUnwrap(savedController.catalogWorkspace?.model)
        libraryModel.browse(.projectFolder)
        try await wait("Project library did not mount") {
            savedController.isCatalogVisible && libraryModel.collection == .projectFolder
        }
        try await Task.sleep(for: .milliseconds(700))
        try capture(savedWindow, "catalog-library")
        // The default physical SVG follows the drawable in pixels. On Retina
        // dock the table as well as the two side panels so both Final surfaces
        // and the export worker fit the shared terrain budget.
        let dockTable = savedWindow.backingScaleFactor > 1
        var mapFrame = libraryFrame
        if dockTable {
            mapFrame.size = NSSize(width: MapShellLayout.inspectorCollapseWidth,
                                   height: MapShellLayout.minimumWindowHeight)
        }
        savedWindow.setFrame(mapFrame, display: true)
        savedController.showMap()
        func toggleTable(expect visible: Bool) throws {
            guard case .attributeTable(let actual)? = savedController.performNativeViewAction("host.view.toggle_attribute_table"),
                  actual == visible else { throw Failure("Could not toggle the reopened map’s attribute table") }
            savedWindow.contentView?.layoutSubtreeIfNeeded()
        }
        if dockTable { try toggleTable(expect: true) }
        // The library resize schedules a new terrain preview. Wait for that
        // final frame at the export viewport size before allocating the export tiles.
        try await rendered(reopened, "reopened", terrainIDs: [relief.id, derived.id])
        // Export while the two Final surfaces still match this viewport.
        // Opening the brief resizes the canvas and starts new terrain requests.
        try await export(reopened)
        try log("Verified PNG and SVG exports.")
        try await wait("Dismiss the export sheet") { reopened.windowForSheet?.attachedSheet == nil }
        if dockTable { try toggleTable(expect: false) }
        try await reviewBrief(reopened)
        try await inspectReopenedFirms()
        try await inspectRegionalImport()
    }

    /// Work in a separate map so Québec is in view without altering the sample.
    func inspectRegionalImport() async throws {
        let map = MapDocument()
        map.fileType = "com.bettercartography.bcarto.project"
        NSDocumentController.shared.addDocument(map)
        defer { map.close() }
        map.makeWindowControllers()
        map.showWindows()
        let controller = try XCTUnwrap(map.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        controller.showCatalog()
        let model = try XCTUnwrap(controller.catalogWorkspace?.model)
        model.openDirectory(terms: "")
        try await wait("Open public catalogs") { window.attachedSheet != nil }
        model.chooseRegion()
        try await wait("Open regional sources") { model.showingRegions && window.attachedSheet != nil }
        let item = try CatalogRegionSource.lookup("hydrographie Québec", in: map.engine)
        XCTAssertEqual(item.datasetId, "qc.bassins")
        XCTAssertThrowsError(try map.engine.prepareRegion(datasetId: item.datasetId, path: "metadata.html",
                                                         control: .init()))
        XCTAssertTrue(map.engine.listLayers().isEmpty)
        try await Task.sleep(for: .milliseconds(500))
        try capture(try XCTUnwrap(window.attachedSheet), "catalog-regions")
        let layer = try await item.addVector(to: map, from: nil, control: .init())
        model.showingRegions = false
        try await wait("Close regional sources") { window.attachedSheet == nil }
        XCTAssertEqual(map.engine.listLayers().map(\.id), [layer])
        let text = try XCTUnwrap(map.engine.layerSource(layerId: layer))
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: text)
        XCTAssertEqual(report.snapshot.attribution, item.credit)
        XCTAssertEqual(report.snapshot.requestedDetail, item.delivery)
        controller.showMap()
        try await wait("Québec layer in map") { map.state.layers.contains { $0.id == layer } }
        // AppKit window caching can produce a white image for a Metal view.
        // Check for the basin's actual fill on the fitted, current frame.
        let style = try map.engine.styleRules(layerId: layer)
        let symbol = try XCTUnwrap(style.rules.first?.layers.first)
        guard case .fill(.constant(let color), _) = symbol, color.a == 255 else {
            throw Failure("Expected an opaque basin fill")
        }
        let fill = UInt32(color.r) << 16 | UInt32(color.g) << 8 | UInt32(color.b)
        window.makeKeyAndOrderFront(nil)
        controller.zoomToFit(nil)
        let canvas = try XCTUnwrap(controller.canvas?.view as? MapCanvasView)
        let renderer = try XCTUnwrap(canvas.delegate as? MapCanvasRenderer)
        let extent = map.engine.viewExtent()
        var frame: Result<NSBitmapImageRep, Error>?
        renderer.captureSettledTexture = { queue, texture in
            guard frame == nil, renderer.extent == extent, !map.engine.lastFrameWasStale() else { return }
            frame = Result { try SmokeCanvas.image(texture, on: queue, requiredFills: [fill]) }
        }
        defer { renderer.captureSettledTexture = nil }
        try await wait("Settled Québec basin frame", timeout: .seconds(60)) {
            if frame != nil { return true }
            canvas.needsDisplay = true
            return false
        }
        try write(XCTUnwrap(frame).get(), "catalog-regions-added")
        try log("Added the reviewed Québec sample with its credit and refused the metadata page.")
    }

    /// The smoke engine accepts only the recorded three-day request. The
    /// normal Add worker parses the CSV, writes the points and records the job.
    private func addRecordedFirms(to package: URL) async throws -> CatalogLayerSourceReport {
        let manager = NSDocumentController.shared
        let map = MapDocument()
        map.fileType = "com.bettercartography.bcarto.project"
        map.markDocumentNonUndoableChange()
        manager.addDocument(map)
        defer { if manager.documents.contains(map) { map.close() } }
        let engine = map.engine
        _ = try engine.setCrs(crs: "EPSG:4326")
        try engine.setViewExtent(extent: .init(minX: 22.5, minY: -28.6, maxX: 22.6, maxY: -28.5))
        try engine.installFirmsSmoke()
        engine.setJobJournalDirectory(path: root.appending(path: "firms-jobs").path)
        map.makeWindowControllers()
        map.showWindows()
        map.catalogJobs.attach()
        let controller = try XCTUnwrap(map.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 960))
        window.makeKeyAndOrderFront(nil)
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        controller.showCatalog()
        XCTAssertTrue(controller.isCatalogVisible)
        let revision = engine.revision()
        let area = CatalogAreaKind.typedBounds(bounds: .init(west: 22.5, south: -28.6, east: 22.6, north: -28.5))
        catalog.chooseArea(area)
        catalog.reviewSavedSource(CatalogFirmsReport.threeDays)
        await catalog.settle()
        catalog.layerName = "Recorded NOAA-20 thermal points"
        await catalog.settle()
        let plan = try XCTUnwrap(catalog.plan, catalog.planError ?? "No recorded FIRMS plan")
        guard plan.datasetId == CatalogFirmsReport.threeDays, plan.area.kind == area,
              plan.credential == .profile(profileId: "firms-smoke"),
              plan.destination.destinationHost == CatalogFirmsReport.host,
              plan.estimates.requests.value == 1, catalog.canAdd else {
            throw Failure(catalog.addDisabledReason ?? "Unexpected FIRMS review")
        }
        XCTAssertTrue(engine.listLayers().isEmpty)
        XCTAssertEqual(engine.revision(), revision)
        let job = try XCTUnwrap(catalog.add(), catalog.addError ?? "FIRMS Add did not start")
        try await wait("FIRMS Add") { map.catalogJobs.last?.id == job }
        XCTAssertEqual(map.catalogJobs.last?.state, .completed, map.catalogJobs.last?.diagnostic ?? "")
        let status = try CatalogJSON.decode(CatalogTransferStatus.self, from: engine.catalogTransferStatus(planId: plan.planId))
        let added = try XCTUnwrap(status.verifiedDelivery(plan: plan.planId, job: job, role: plan.datasetId,
            revision: engine.revision(), acceptedJobs: [], reviewedTransfer: plan.transfer))
        try await wait("FIRMS layer in the map") { map.state.layers.map(\.id) == [added.layerId] }
        let source = try XCTUnwrap(engine.layerSource(layerId: added.layerId))
        let saved = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: source)
        XCTAssertEqual(saved.snapshot.planId, plan.planId)
        XCTAssertEqual(saved.snapshot.deliveredCount, 15)
        XCTAssertEqual(saved.snapshot.completeness, .complete)
        try await Task.sleep(for: .milliseconds(500))
        try capture(window, "catalog-firms-add")
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            map.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        map.close()
        try await wait("Close FIRMS map") { !manager.documents.contains(map) }
        return saved
    }

    private func inspectReopenedFirms() async throws {
        let package = root.appending(path: "FIRMS.bcarto", directoryHint: .isDirectory)
        let saved = try await addRecordedFirms(to: package)
        let (opened, alreadyOpen) = try await NSDocumentController.shared.openDocument(withContentsOf: package, display: true)
        let cold = try XCTUnwrap(opened as? MapDocument)
        defer { cold.close() }
        XCTAssertFalse(alreadyOpen)
        let accounts = try CatalogJSON.decode(CatalogConnectionList.self, from: cold.engine.catalogConnections())
        XCTAssertFalse(accounts.profiles.contains { $0.providerProfile == CatalogFirmsReport.provider })
        XCTAssertEqual(cold.state.layers.map(\.id), [saved.layerId])
        let layer = try XCTUnwrap(cold.state.layers.first)
        XCTAssertEqual(try cold.engine.describeLayer(layerId: layer.id).rowCount, 15)
        let json = try XCTUnwrap(cold.engine.layerSource(layerId: layer.id))
        let restored = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: json)
        XCTAssertEqual(restored.snapshot, saved.snapshot)
        // Compare every timestamp, processing flag, confidence and coordinate.
        let sourceObject = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
        let snapshot = try XCTUnwrap(sourceObject["snapshot"] as? [String: Any])
        let actual = try XCTUnwrap(snapshot["firms"] as? NSDictionary)
        let expected = try Data(contentsOf: root.appending(path: "firms-delivery.json"))
        XCTAssertEqual(actual, try XCTUnwrap(JSONSerialization.jsonObject(with: expected) as? NSDictionary))
        let dataset = CatalogFirmsReport.threeDays
        let report = try CatalogFirmsReport.read(cold.engine, dataset: dataset, layer: layer.id)
        XCTAssertEqual(report.count, 15)
        XCTAssertEqual(report.observationStart, 1_798_332_180)
        XCTAssertEqual(report.observationEnd, 1_798_377_000)
        XCTAssertEqual(report.retrievedAt, 1_798_502_400)
        let cutoff = try XCTUnwrap(report.expiresAt)
        XCTAssertEqual(cutoff, 1_798_513_200)
        let source = try XCTUnwrap(layer.source)
        XCTAssertEqual(source.feedExpiresAt, cutoff)
        XCTAssertTrue(LayerSourcesList.subtitle(source, at: cutoff - 1).hasPrefix("Expires"))
        XCTAssertTrue(LayerSourcesList.subtitle(source, at: cutoff).hasPrefix("Stale"))
        XCTAssertEqual(report.checkedAt, cutoff)
        XCTAssertEqual(report.freshness, "expired")
        XCTAssertTrue(report.status.hasPrefix("Stale snapshot"))
        XCTAssertTrue(report.citation.contains("10.5067/VIIRS/VJ114IMG.002"))
        XCTAssertThrowsError(try CatalogFirmsReport.read(cold.engine, dataset: CatalogFirmsReport.day, layer: layer.id))
        let window = try XCTUnwrap(cold.windowForSheet)
        let inspector = VStack(alignment: .leading, spacing: 12) {
            Text(layer.name).font(.title2)
            CatalogFirmsSection(engine: cold.engine, dataset: dataset, layer: layer.id)
        }
        .padding(20)
        .frame(width: 530, height: 410, alignment: .topLeading)
        let sheet = NSWindow(contentViewController: NSHostingController(rootView: inspector))
        window.beginSheet(sheet, completionHandler: nil)
        defer { window.endSheet(sheet) }
        try await wait("Reopened FIRMS inspector did not appear") { sheet.isVisible }
        try await Task.sleep(for: .milliseconds(500))
        try capture(sheet, "catalog-firms-reopened")
        // A visible credit cannot make an expired snapshot publishable.
        _ = try cold.engine.pageAdd(specJson: #"{"size_pt":[960,500]}"#)
        let page = try XCTUnwrap(cold.engine.resolvePageRange(pages: "1").first)
        _ = try cold.engine.artAddFrame(pageId: page,
            specJson: #"{"at_pt":[24,24],"size_pt":[720,360],"center":[22.55,-28.55],"scale_denominator":120000}"#)
        _ = try cold.engine.pageAttributionAdd(pageId: page,
            specJson: #"{"at_pt":[24,440],"font":{"family":"Helvetica","size_pt":8}}"#)
        XCTAssertThrowsError(try cold.engine.preparePageExport(pageId: page, svg: true, dpi: 72,
                                                            includeBleed: false, svgUnit: .pt)) {
            let reason = tableErrorMessage($0)
            XCTAssertTrue(reason.contains("FIRMS snapshot stale") && reason.contains("2026-12-29T03:00:00Z"), reason)
        }
        try log("Added 15 recorded FIRMS points offline and reopened without a profile. Checked expiry and refused stale export.")
    }

    func reviewInputsAndDelivery() async throws {
        try await reviewRouteProfile()
        try await reviewContours()
        try await reviewClassPolygons()
        try await reviewScaleRepresentations()
        try await reviewImageExport()
        try await reviewDisplayProjection()
        try await reviewLocalIntake()
        try await reviewElevation()
        try await reviewMissingSources()
        try await reviewWorkflow()
    }

    // Keep both side panels docked. At 2× a full-height canvas and its
    // multisample buffers can crowd out a simultaneous export or proposal
    // preview. Keep the engine budget and Final quality unchanged.
    static let retinaTerrainSize = NSSize(width: 1120, height: 560)

    func reviewReliefAndLayout() async throws {
        // Layout proofs and a dual-surface export each own a full sample.
        // Keep their document lifetimes and XCTest deadlines independent.
        let sample = try await BundledSampleLoader.makeDocument()
        defer { sample.close() }
        NSDocumentController.shared.addDocument(sample)
        sample.makeWindowControllers()
        let window = try XCTUnwrap(sample.windowForSheet)
        window.setContentSize(window.backingScaleFactor > 1 ? Self.retinaTerrainSize : NSSize(width: 1320, height: 1260))
        sample.showWindows()
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        let relief = try XCTUnwrap(sample.state.layers.first { $0.kind == "terrain" && $0.name == "Relief" })
        try await rendered(sample, "relief-before", terrainIDs: [relief.id])
        try await soften(sample, layer: relief.id, controller: controller, window: window)
        try await withAgentUndo(sample) {
            try await projectionSkill(sample, controller: controller, window: window)
        }
    }

    func reviewMapDesign() async throws {
        // A fresh sample avoids carrying any print-frame overrides or
        // selected artwork from the export and typography exercises.
        let sample = try await BundledSampleLoader.makeDocument()
        defer { sample.close() }
        NSDocumentController.shared.addDocument(sample)
        sample.makeWindowControllers()
        let window = try XCTUnwrap(sample.windowForSheet)
        window.setContentSize(window.backingScaleFactor > 1 ? Self.retinaTerrainSize : NSSize(width: 1320, height: 1260))
        sample.showWindows()
        window.makeKeyAndOrderFront(nil)
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        let relief = try XCTUnwrap(sample.state.layers.first { $0.kind == "terrain" })
        try await rendered(sample, "design-sample", terrainIDs: [relief.id])
        try await diagnoseRivers(sample, controller: controller, window: window)
        // Undo restores the camera before its terrain render finishes.
        // Wait for that frame before the two comparison renders share the budget.
        try await rendered(sample, "design-restored", terrainIDs: [relief.id])
        try await withAgentUndo(sample) {
            try await riverWeight(sample, controller: controller, window: window)
        }
        try await missingTown(sample, controller: controller, window: window)
        try await mapTypography(sample, controller: controller, window: window)
        try await visualHierarchy(sample, controller: controller, window: window)
        try await joinFigures(sample, controller: controller, window: window)
    }

    /// Exercise the signed app resources and native history through a scripted
    /// SDK provider. The mounted inspector then reads the same stored receipt
    /// using its regular backend, without a second generation or model install.
    func soften(_ document: MapDocument, layer: String, controller: MapWindowController, window: NSWindow) async throws {
        let engine = document.engine
        let revision = engine.revision()
        let town = try XCTUnwrap(document.state.layers.first { $0.name == "Towns" }).id
        let river = try XCTUnwrap(document.state.layers.first { $0.name == "Rivers" }).id
        func read(_ id: String, _ target: String) throws -> JSONValue {
            let args: JSONValue = .object(["layer_id": .string(target)])
            let raw = try engine.invoke(operationId: id, argumentsJson: args.jsonText, expectedRevision: nil, idempotencyKey: nil)
            guard case .success(_, let result, _) = Outcome.decode(raw) else { throw Failure("No \(id) result") }
            return result
        }
        let old = try read("terrain.layer.get", layer)
        let overrides = try read("label.override.list", town)
        let style = try read("layer.style.get", river)
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/relief", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"relief-shading"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"relief-shading"}"#)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "smoke", name: "Scripted smoke", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        let model = document.proposalModel
        for discard in [true, false] {
            chat.newConversation()
            chat.composer = "Soften the mountains so the towns stand out"
            chat.submitComposer()
            try await wait("Compare active shading branches", timeout: .seconds(240)) { !chat.busy && !model.isBusy }
            XCTAssertEqual(chat.stage, .completed, chat.rows.last?.text ?? chat.activity)
            XCTAssertEqual(engine.revision(), revision)
            guard model.canApply, model.record?.targets == [layer] else {
                throw Failure("No relief comparison. " + (model.message ?? chat.rows.last?.text ?? chat.activity))
            }
            if discard {
                await model.discard()
                XCTAssertEqual(try read("terrain.layer.get", layer)["document"], old["document"])
                XCTAssertEqual(engine.revision(), revision)
            } else {
                controller.showInspector(tab: .assistant)
                document.chatModel.reload(conversationID: try XCTUnwrap(chat.conversationID))
                try await wait("Display relief comparison") { !document.chatModel.loadingHistory }
                try await Task.sleep(for: .milliseconds(350))
                try capture(window, "relief-review")
                await model.apply()
            }
        }
        XCTAssertEqual(engine.revision(), revision + 1)
        let new = try read("terrain.layer.get", layer)
        for key in ["sources", "preprocessing", "processing", "map_scale_denominator"] {
            XCTAssertEqual(new["document"]?[key], old["document"]?[key])
        }
        XCTAssertNotEqual(new["document"]?["pipeline"], old["document"]?["pipeline"])
        XCTAssertEqual(try read("label.override.list", town), overrides)
        XCTAssertEqual(try read("layer.style.get", river), style)
        try await rendered(document, "softened", terrainIDs: [layer])
        await model.checkRelief()
        XCTAssertTrue(model.message?.contains("Final relief matches") == true)
        document.undoManager?.undo()
        try await wait("Undo relief") { engine.revision() == revision + 2 }
        XCTAssertEqual(try read("terrain.layer.get", layer)["document"], old["document"])
        controller.showStyle(nil)
        try log("Discard kept elevations and overlays intact. Verified Final shading, then undid the single pipeline edit.")
    }

    func projectionSkill(_ document: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let revision = document.engine.revision()
        let canUndo = document.engine.canUndo()
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let skill = try library.read(id: "projection-selection").identity
        let expected = "\(skill.id) v\(skill.version) · \(skill.sha256)"
        let lakes = try XCTUnwrap(document.state.layers.first { $0.name == "Lakes" && $0.visible })
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/projection", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"projection-selection"}"#)]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Read the projection guidance. No edit made.","outcome":"done"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"projection-selection"}"#)]),
            .init(steps: [.toolCall(name: "projection_crs_get", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Checked the current CRS without editing the map.","outcome":"done"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"projection-selection"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"projection.crs.query Iceland"}"#)]),
            .init(steps: [.toolCall(name: "projection_crs_query", argumentsJSON: #"{"query":"Iceland","limit":5}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"projection.crs.get"}"#)]),
            .init(steps: [.toolCall(name: "projection_crs_get", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"I inspected Iceland candidates and the current projection. The map is unchanged.","outcome":"done"}"#)]),
            .init(steps: [.toolCall(name: "layer_visibility_set", argumentsJSON: #"{"layer_id":"\#(lakes.id)","visible":false}"#)]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Hid Lakes.","outcome":"done"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"compose-page"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"compose-page"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"required-names"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"map-furniture"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"map-furniture"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"page-preflight"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"source-credits"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"source-credits"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"page-preflight"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"page-preflight"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"page-export"}"#)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "smoke", name: "Scripted smoke", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        let prompt = "Which projection fits this map?"
        chat.composer = prompt
        chat.submitComposer()
        try await wait("Projection skill delivery") { !chat.busy }
        let conversation = try XCTUnwrap(chat.conversationID, chat.unavailable ?? "No conversation")
        let live = chat.rows.filter { $0.kind == .skill }
        XCTAssertEqual(chat.stage, .completed)
        XCTAssertEqual(live.map(\.text), [expected])
        let key = try XCTUnwrap(live.first?.operationKey)
        let mounted = document.chatModel
        try showAssistantInspector(controller)
        mounted.reload(conversationID: conversation)
        try await wait("Assistant history") { !mounted.loadingHistory }
        let restored = mounted.rows.filter { $0.kind == .skill }
        XCTAssertTrue(mounted.rows.contains { $0.kind == .user && $0.text == prompt })
        XCTAssertEqual(restored.map(\.text), [expected])
        XCTAssertEqual(restored.first?.operationKey, key)
        XCTAssertEqual(controller.inspector?.selectedTab, .assistant)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "projection-skill")
        XCTAssertEqual(provider.model.turnsPlayed, 2)
        XCTAssertFalse(mounted.busy)
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertEqual(document.engine.canUndo(), canUndo)
        try log("Scripted SDK read and native history agreed on \(expected).")

        // Keep the prompts separate so each receipt is attributable to its
        // request. The paraphrase gets a real CRS inspection without a switch.
        chat.newConversation()
        chat.composer = "Which coordinate system would minimize distortion in this region?"
        chat.submitComposer()
        try await wait("Coordinate system advice") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed)
        XCTAssertEqual(chat.rows.filter { $0.kind == .skill }.map(\.text), [expected])
        XCTAssertTrue(chat.rows.contains { $0.kind == .verified && $0.text.contains("projection.crs.get") })
        XCTAssertEqual(document.engine.revision(), revision)
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Reopen the paraphrase") { !mounted.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "projection-paraphrase")

        chat.newConversation()
        // Mirror sk01's headless prompt and trace. The sample's CRS can differ
        // from the empty eval fixture, so compare against this map's baseline.
        let originalCRS = document.engine.crs()
        XCTAssertEqual(skill, SkillCatalog.entries.first { $0.id == "projection-selection" }?.identity)
        chat.composer = "Which projection for Iceland?"
        chat.submitComposer()
        try await wait("Iceland projection advice") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed)
        XCTAssertEqual(chat.rows.filter { $0.kind == .skill }.map(\.text), [expected])
        for operation in ["projection.crs.query", "projection.crs.get"] {
            XCTAssertTrue(chat.rows.contains { $0.kind == .verified && $0.text.contains(operation) })
        }
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertEqual(document.engine.crs(), originalCRS)
        XCTAssertEqual(document.engine.canUndo(), canUndo)
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Reopen Iceland projection advice") { !mounted.loadingHistory }
        XCTAssertEqual(mounted.rows.filter { $0.kind == .skill }.map(\.text), [expected])
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "iceland-advice")
        try log("sk01-iceland-advice · \(expected) · inspected candidates and current CRS without changing CRS or Undo.")

        chat.newConversation()
        chat.composer = "Hide Lakes"
        chat.submitComposer()
        try await wait("Direct Lakes visibility edit") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed)
        XCTAssertEqual(document.engine.revision(), revision + 1)
        XCTAssertFalse(chat.rows.contains { $0.kind == .skill })
        try await wait("Direct edit in the map") {
            document.state.layers.contains { $0.id == lakes.id && !$0.visible } && document.undoManager?.canUndo == true
        }
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Reopen the direct edit") { !mounted.loadingHistory }
        XCTAssertFalse(mounted.rows.contains { $0.kind == .skill })
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "direct-hide-lakes")
        document.undoManager?.undo()
        try await wait("Undo the direct edit") {
            document.engine.revision() == revision + 2 && document.state.layers.contains { $0.id == lakes.id && $0.visible }
        }
        try log("Scripted paraphrase read the projection playbook. Hide Lakes used no playbook and was undone.")
        try await composePage(document, chat: chat, controller: controller, window: window)
        controller.showStyle(nil)
    }

    /// The full transcript, workflow and brief live in the Assistant inspector.
    /// Show Assistant opens the floating Ask editor in Studio.
    private func showAssistantInspector(_ controller: MapWindowController) throws {
        controller.showInspector(tab: .assistant)
        guard controller.inspector?.presentedTabs.contains(.assistant) == true else {
            throw Failure("Assistant inspector did not open")
        }
    }

    /// Inspect actual page data and render a page proof, independently of
    /// the Assistant transcript and the Metal surface in the window capture.
    func composePage(_ document: MapDocument, chat: AgentChatModel, controller: MapWindowController,
                     window: NSWindow) async throws {
        let engine = document.engine
        let before = engine.revision()
        let prompt = "Fit this map on an A4 portrait page"
        chat.newConversation()
        chat.composer = prompt
        chat.submitComposer()
        try await wait("Page review") { chat.question != nil || !chat.busy }
        let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing page review")
        XCTAssertTrue(question.question.contains("210 × 297 mm"))
        XCTAssertEqual(engine.revision(), before)
        AgentQuestionOptions(model: chat, question: question).choose("Set up page")
        try await wait("Confirmed page") { !chat.busy }
        let first = try XCTUnwrap(chat.pageResult, chat.rows.last?.text ?? "No verified frame")
        XCTAssertEqual(engine.revision(), before + 2)
        let mounted = document.chatModel
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Page history") { !mounted.loadingHistory }
        XCTAssertTrue(mounted.rows.contains { $0.kind == .skill && $0.text.hasPrefix("compose-page v1") })
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "compose-page")

        chat.newConversation()
        chat.composer = prompt
        chat.submitComposer()
        try await wait("Reuse existing page") { !chat.busy || chat.question != nil }
        XCTAssertNil(chat.question)
        let second = try XCTUnwrap(chat.pageResult, chat.rows.last?.text ?? "Frame was not reused")
        XCTAssertEqual(second.pageID, first.pageID)
        XCTAssertEqual(second.frameID, first.frameID)
        XCTAssertEqual(engine.revision(), before + 2)
        try await wait("Native page refresh") { second.isCurrent(document) }
        second.open(document)
        try await wait("Selected frame in Layout") {
            controller.isLayoutVisible && controller.layoutWorkspace?.model.selectedFrameItem?.id == first.frameID
        }
        let model = try XCTUnwrap(controller.layoutWorkspace?.model)
        let page = try XCTUnwrap(model.selectedPage)
        XCTAssertEqual(model.pages.count, 1)
        XCTAssertEqual(model.pageItems.count, 1)
        XCTAssertEqual(page.id, first.pageID)
        XCTAssertEqual(page.width / LayoutUnits.pointsPerMillimetre, 210, accuracy: 0.01)
        XCTAssertEqual(page.height / LayoutUnits.pointsPerMillimetre, 297, accuracy: 0.01)
        let frame = try XCTUnwrap(model.frameRecord(first.frameID))
        XCTAssertEqual(frame.crs, document.state.crs)
        XCTAssertGreaterThan(frame.scaleDenominator, 0)
        XCTAssertTrue(document.state.layers.contains { $0.name == "Relief" && $0.visible })
        try await Task.sleep(for: .milliseconds(500))
        try capture(window, "compose-layout")
        try log("Verified A4 page \(page.id), frame \(frame.id), 1:\(frame.scaleDenominator), \(frame.crs).")
        try await pageProof(document, pageID: page.id, name: "compose-proof")
        controller.showInspector(tab: .assistant)
        XCTAssertEqual(document.state.selectedArtIDs, [second.frameID])
        let current = try engine.projectJson()
        chat.newConversation()
        chat.composer = "Will visitors find Jackson Lake, Snake River, Moran and my pinned Colter Bay Village on this A4 sheet?"
        chat.submitComposer()
        try await wait("Review named places in the visitor proof") { !chat.busy }
        let review = try XCTUnwrap(chat.rows.last { $0.kind == .status }?.text)
        for fact in ["210 × 297 mm", "21 unplaced", "0 clipped", "Jackson Lake — unknown", "Snake River", "Moran",
                     "Colter Bay Village — placed, pinned", "human check", second.frameID] {
            XCTAssertTrue(review.contains(fact), review)
        }
        XCTAssertEqual(try engine.projectJson(), current)
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Required names history") { !mounted.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "required-names")
        try await furniture(document, chat: chat, controller: controller, window: window, frame: second)
    }

    func furniture(_ document: MapDocument, chat: AgentChatModel, controller: MapWindowController,
                   window: NSWindow, frame: AgentPageResult) async throws {
        let engine = document.engine
        let revision = engine.revision()
        let prompt = "Add a title, legend and kilometre scale"
        controller.showInspector(tab: .assistant)
        XCTAssertEqual(document.state.selectedArtIDs, [frame.frameID])
        chat.newConversation()
        chat.composer = prompt
        chat.submitComposer()
        try await wait("Reader-facing title") { chat.question != nil || !chat.busy }
        let title = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing title question")
        XCTAssertTrue(title.question.contains(frame.frameID))
        chat.composer = "Grand Teton National Park"
        chat.submitComposer()
        try await wait("Furniture review") { chat.question != nil || !chat.busy }
        let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing additions review")
        XCTAssertTrue(question.question.contains("Grand Teton National Park"))
        XCTAssertEqual(engine.revision(), revision)
        AgentQuestionOptions(model: chat, question: question).choose("Add furniture")
        try await wait("Furniture verification") { !chat.busy }
        let result = try XCTUnwrap(chat.pageResult, chat.rows.last?.text ?? "Missing furniture")
        XCTAssertEqual(result.frameID, frame.frameID)
        let items = try XCTUnwrap(JSONValue.parse(engine.artList(pageId: frame.pageID)).arrayValue)
        XCTAssertEqual(items.count, 4)
        for kind in ["legend", "scale_bar"] {
            let item = try XCTUnwrap(items.first { $0["node"]?["kind"]?["type"] == .string(kind) })
            XCTAssertEqual(item["node"]?["kind"]?["frame"], .string(frame.frameID))
        }
        XCTAssertTrue(items.contains { $0["node"]?["kind"]?["content"] == .string("Grand Teton National Park") })
        let mounted = document.chatModel
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Furniture history") { !mounted.loadingHistory }
        XCTAssertTrue(mounted.rows.contains { $0.kind == .skill && $0.text.hasPrefix("map-furniture v1") })
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "map-furniture")

        try await wait("Furniture refresh") { result.isCurrent(document) }
        chat.newConversation()
        chat.composer = prompt
        chat.submitComposer()
        try await wait("Recheck furniture") { !chat.busy || chat.question != nil }
        XCTAssertNil(chat.question)
        let reuse = try XCTUnwrap(chat.pageResult, chat.rows.last?.text ?? "Furniture was not reused")
        XCTAssertEqual(engine.revision(), result.revision)
        reuse.open(document)
        try await wait("Linked items in Layout") {
            controller.isLayoutVisible && controller.layoutWorkspace?.model.pageItems.count == 4
        }
        try await Task.sleep(for: .milliseconds(500))
        try capture(window, "furniture-layout")
        try await pageProof(document, pageID: frame.pageID, name: "furniture-proof")
        controller.showInspector(tab: .assistant)
        let withoutCredits = document.engine.revision()
        chat.newConversation()
        chat.composer = "Check this page proof"
        chat.submitComposer()
        try await wait("Find the missing terrain credit") { !chat.busy }
        XCTAssertEqual(chat.pageResult?.preflight?.profile, "proof")
        let finding = try XCTUnwrap(chat.rows.last { $0.kind == .status }?.text)
        XCTAssertTrue(finding.contains("Missing credit") && finding.contains(reuse.frameID), finding)
        XCTAssertEqual(document.engine.revision(), withoutCredits)
        try await credits(document, chat: chat, controller: controller, window: window, frame: reuse)
    }

    func credits(_ document: MapDocument, chat: AgentChatModel, controller: MapWindowController,
                 window: NSWindow, frame: AgentPageResult) async throws {
        let engine = document.engine
        let prompt = "Which sources should I credit?"
        let revision = engine.revision()
        controller.showInspector(tab: .assistant)
        chat.newConversation()
        chat.composer = prompt
        chat.submitComposer()
        try await wait("Source credit proposal") { chat.question != nil || !chat.busy }
        let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing credit review")
        for note in ["Courtesy", "3D Elevation Program", "GNIS", "NHD", "17040101", "17040103"] {
            XCTAssertTrue(question.question.contains(note), note)
        }
        XCTAssertEqual(engine.revision(), revision)
        AgentQuestionOptions(model: chat, question: question).choose("Add credits")
        try await wait("Credit verification") { !chat.busy }
        let result = try XCTUnwrap(chat.pageResult, chat.rows.last?.text ?? "Missing verified credits")
        XCTAssertEqual(engine.revision(), revision + 2)
        XCTAssertEqual(result.frameID, frame.frameID)
        let items = try XCTUnwrap(JSONValue.parse(engine.artList(pageId: frame.pageID)).arrayValue)
        let block = try XCTUnwrap(items.first { $0["node"]?["kind"]?["type"] == .string("attribution") })
        XCTAssertEqual(block["node"]?["kind"]?["scope"]?["id"], .string(frame.frameID))
        let terrain = try XCTUnwrap(block["node"]?["kind"]?["credits"]?.arrayValue)
        XCTAssertEqual(terrain, [.string("U.S. Geological Survey, 3D Elevation Program 1 arc-second DEM, tile n44w111")])
        let lines = items.compactMap { $0["node"]?["kind"]?["content"]?.stringValue }
        XCTAssertTrue(lines.contains("Grand Teton National Park"))
        XCTAssertTrue(lines.contains { $0.contains("GNIS") && $0.contains("NHD") })
        let mounted = document.chatModel
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Source history") { !mounted.loadingHistory }
        XCTAssertTrue(mounted.rows.contains { $0.kind == .skill && $0.text.hasPrefix("source-credits v1") })
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "source-credits")

        try await wait("Credit refresh") { result.isCurrent(document) }
        chat.newConversation()
        chat.composer = prompt
        chat.submitComposer()
        try await wait("Reuse credit lines") { !chat.busy || chat.question != nil }
        XCTAssertNil(chat.question)
        let reuse = try XCTUnwrap(chat.pageResult, chat.rows.last?.text ?? "Credits were not reused")
        XCTAssertEqual(engine.revision(), revision + 2)
        reuse.open(document)
        try await wait("Attribution in Layout") {
            controller.isLayoutVisible && controller.layoutWorkspace?.model.pageItems.count == 6
        }
        try await Task.sleep(for: .milliseconds(500))
        try capture(window, "credits-layout")
        try await pageProof(document, pageID: frame.pageID, name: "credits-proof")
        try await preflight(document, chat: chat, controller: controller, window: window, frame: frame)
        try await exportPage(document, chat: chat, controller: controller, window: window, frame: frame)
        guard controller.leaveLayout() else { throw Failure("Could not return from Layout") }
    }

    func preflight(_ document: MapDocument, chat: AgentChatModel, controller: MapWindowController,
                   window: NSWindow, frame: AgentPageResult) async throws {
        let engine = document.engine
        let items = try XCTUnwrap(JSONValue.parse(engine.artList(pageId: frame.pageID)).arrayValue)
        let title = try XCTUnwrap(items.first { $0["node"]?["name"] == .string("Map title") }?["node"]?["id"]?.stringValue)
        let args = JSONValue.object([
            "art_id": .string(title), "frame": try JSONValue.parse(#"{"type":"area","w":230,"h":6,"inset":1,"valign":"top"}"#)
        ])
        let shortened = try nativeEdit(document) {
            document.performEngineEdit("Shorten title box", onError: { XCTFail(String(describing: $0)) }) { engine in
                let raw = try engine.invoke(operationId: "art.text.set_frame", argumentsJson: args.jsonText,
                                            expectedRevision: engine.revision(), idempotencyKey: nil)
                guard case .success = Outcome.decode(raw) else { throw Failure(raw) }
                return true
            }
        }
        guard shortened else { throw Failure("Could not seed an overset title") }
        let revision = engine.revision()
        try await wait("Inspect current title") { UInt64(document.state.revision) == revision }
        let prompt = "Can I send this to print?"
        controller.showInspector(tab: .assistant)
        chat.newConversation()
        chat.composer = prompt
        chat.submitComposer()
        try await wait("Inspect press readiness") { !chat.busy }
        let result = try XCTUnwrap(chat.pageResult, chat.rows.last?.text ?? "Missing page review")
        XCTAssertEqual(result.preflight?.profile, "pdfx4")
        XCTAssertEqual(result.pageID, frame.pageID)
        XCTAssertEqual(engine.revision(), revision)
        let report = try XCTUnwrap(chat.rows.last { $0.kind == .status }?.text)
        for fact in ["TXT-01", title, "Terrain", "cannot certify PDF/X"] { XCTAssertTrue(report.contains(fact), report) }
        XCTAssertFalse(report.contains("Missing credit"))
        let mounted = document.chatModel
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Print review history") { !mounted.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "page-preflight")
        result.open(document)
        let review = document.printReview
        try await wait("Same page in Preflight") {
            controller.isLayoutVisible && review.result?.key == review.key(document)
        }
        let shown = try XCTUnwrap(review.result)
        let row = try XCTUnwrap(shown.report.findings.firstIndex { $0.code == "TXT-01" && $0.target.artID == title })
        let choice = try XCTUnwrap(shown.report.findings[row].remedies.firstIndex { $0.operationID == "art.text.set_frame" })
        try await Task.sleep(for: .milliseconds(400))
        try capture(window, "preflight-layout")
        try await nativeAsyncEdit(document) {
            await review.apply(row: row, choice: choice, from: shown, in: document)
        }
        try await wait("Retire old report") { engine.revision() == revision + 1 && !result.isCurrent(document) }
        controller.showInspector(tab: .assistant)
        chat.newConversation()
        chat.composer = prompt
        chat.submitComposer()
        try await wait("Recheck the revised page") { !chat.busy }
        let fresh = try XCTUnwrap(chat.pageResult, chat.rows.last?.text ?? "Missing fresh review")
        XCTAssertEqual(fresh.revision, revision + 1)
        XCTAssertFalse(try XCTUnwrap(chat.rows.last { $0.kind == .status }?.text).contains("TXT-01"))
        XCTAssertEqual(engine.revision(), revision + 1)
        document.undoManager?.undo()
        try await wait("Undo the correction") { engine.revision() == revision + 2 }
        document.undoManager?.undo()
        try await wait("Restore original title") { UInt64(document.state.revision) == revision + 3 }
        XCTAssertEqual(try JSONValue.parse(engine.artList(pageId: frame.pageID)).arrayValue, items)
        controller.showLayout()
        try await wait("Back in Layout") { controller.isLayoutVisible }
    }

    func exportPage(_ document: MapDocument, chat: AgentChatModel, controller: MapWindowController,
                    window: NSWindow, frame: AgentPageResult, continuation: UUID? = nil) async throws {
        let revision = document.engine.revision()
        let destination = evidence.appending(path: continuation == nil ? "visitor-page.pdf" : "visitor-revised.pdf")
        controller.showInspector(tab: .assistant)
        if let continuation {
            chat.nextVisitor(continuation, document: document)
        } else {
            chat.newConversation()
            chat.composer = "Export this whole page as a PDF"
            chat.submitComposer()
        }
        try await wait("Whole-page destination") { chat.question != nil || !chat.busy }
        let picker = try XCTUnwrap(chat.question?.pageDestination, chat.rows.last?.text ?? "No page picker")
        XCTAssertEqual(picker.pageID, frame.pageID)
        XCTAssertEqual(picker.revision, revision)
        XCTAssertEqual(picker.format, "pdf")
        // Supply the private test directory at the same boundary as NSSavePanel.
        chat.acceptPageDestination(destination, for: picker)
        try await wait("Page file approval") { chat.approval != nil || !chat.busy }
        let approval = try XCTUnwrap(chat.approval, chat.rows.last?.text ?? "No exact approval")
        XCTAssertEqual(approval.operationID, "export.page.run")
        XCTAssertEqual(approval.arguments["path"], .string(destination.path))
        XCTAssertEqual(approval.arguments["page_id"], .string(frame.pageID))
        XCTAssertFalse(FileManager.default.fileExists(atPath: destination.path))
        chat.allow()
        // The PDF writer prepares a fresh print-resolution terrain frame.
        // Keep the same five-minute limit as the other rendered exports.
        try await wait("Whole-page publication", timeout: .seconds(300)) { !chat.busy }
        XCTAssertEqual(chat.stage, .completed, chat.rows.last?.text ?? "No receipt")
        XCTAssertEqual(document.engine.revision(), revision)
        let jobs = document.engine.jobList().filter { $0.idempotencyKey == approval.key.description }
        XCTAssertEqual(jobs.count, 1)
        XCTAssertEqual(jobs.first?.state, .completed)
        let mounted = document.chatModel
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Whole-page export history") { !mounted.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        let captureName = continuation == nil ? "page-export" : "visitor-delivery"
        try capture(window, captureName)

        // Inspect the artifact independently of the capability's receipt.
        let pdf = try XCTUnwrap(PDFDocument(url: destination))
        XCTAssertEqual(pdf.pageCount, 1)
        let sheet = try XCTUnwrap(pdf.page(at: 0))
        let size = sheet.bounds(for: .mediaBox).size
        XCTAssertEqual(size.width, 595.276, accuracy: 0.01)
        XCTAssertEqual(size.height, 841.890, accuracy: 0.01)
        let bytes = try Data(contentsOf: destination)
        for key in ["/Subtype /Image", "/Name (Main map / Relief)", "/Name (Main map / Towns)", "/Name (Main map / Rivers)"] {
            XCTAssertNotNil(bytes.range(of: Data(key.utf8)), key)
        }
        let content = try XCTUnwrap(sheet.string).filter { !$0.isWhitespace }.lowercased()
        if continuation != nil {
            XCTAssertTrue(content.contains("visitor"))
            XCTAssertTrue(content.contains("colterbayvillage"), "Missing pinned town in visitor PDF")
        }
        let expectedTitle = continuation == nil ? "grandtetonnationalpark" : "grandteton"
        for line in [expectedTitle, "km", "3delevationprogram", "gnis", "nhd"] {
            XCTAssertTrue(content.contains(line), line)
        }
        XCTAssertTrue(["moose", "jackson", "kelly", "moran", "wilson", "grovont", "colterbay"].contains { content.contains($0) })
        let image = sheet.thumbnail(of: NSSize(width: 1191, height: 1684), for: .mediaBox)
        let bitmap = try XCTUnwrap(NSBitmapImageRep(data: XCTUnwrap(image.tiffRepresentation)))
        let rendered = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        try rendered.write(to: evidence.appending(path: captureName + "-proof.png"))
        try log("Confirmed a single A4 PDF with the selected frame, relief image, labels and credits.")
        controller.showLayout()
        try await wait("Layout after page PDF") { controller.isLayoutVisible }
    }

    func pageProof(_ document: MapDocument, pageID: String, name: String) async throws {
        let engine = document.engine
        let proof = evidence.appending(path: "\(name).png")
        let result = try await Task.detached {
            let job = try engine.preparePageExport(pageId: pageID, svg: false, dpi: 144, includeBleed: false, svgUnit: .mm)
            return try job.run(path: proof.path, listener: nil)
        }.value
        let receipt = try JSONValue.parse(result)
        XCTAssertEqual(receipt["page_id"], .string(pageID))
        let warnings = try XCTUnwrap(receipt["warnings"]?.arrayValue)
        XCTAssertFalse(warnings.contains { $0.jsonText.lowercased().contains("terrain") }, "\(warnings)")
        let image = try XCTUnwrap(NSBitmapImageRep(data: Data(contentsOf: proof)))
        // Both Letter symbol keys and A4 visitor maps are exported at
        // 144 dpi without bleed. Compare each proof to its actual trim.
        let pages = LayoutPageSummary.decodeList(engine.pageList())
        let page = try XCTUnwrap(pages.pages.first { $0.id == pageID }, pages.error ?? "Missing proof page")
        XCTAssertEqual(Double(image.pixelsWide), page.width * 2, accuracy: 1)
        XCTAssertEqual(Double(image.pixelsHigh), page.height * 2, accuracy: 1)
        try log("\(name) for \(pageID) · \(image.pixelsWide) × \(image.pixelsHigh).")
    }

    func missingTown(_ document: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let engine = document.engine
        let layer = try XCTUnwrap(document.state.layers.first { $0.name == "Towns" }).id
        let pins = try engine.labelOverrides(layerId: layer)
        let table = try engine.queryTable(layerId: layer, query: .init(offset: 0, limit: 10, sort: nil, filter: nil))
        let feature = try XCTUnwrap(table.rows.first { row in !pins.contains { $0.featureId == row.featureId } }).featureId
        let original = document.state.selectedLayerIDs
        let previous = document.state.selectedLabel
        defer { document.state.selectedLayerIDs = original; document.state.selectedLabel = previous }
        guard document.performEngineEdit("Hide a town name", onError: { XCTFail(String(describing: $0)) }, { engine in
            try engine.setLabelOverride(layerId: layer, featureId: feature,
                labelOverride: .init(position: nil, rotationDeg: nil, hidden: true, text: nil))
        }) else { throw Failure("Could not make the hidden label fixture") }
        document.state.selectedLayerIDs = [layer]
        document.state.selectedLabel = SelectedLabel(layerID: layer, featureID: feature)
        let revision = engine.revision()
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/labels", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"label-review"}"#)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "smoke", name: "Scripted smoke", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        chat.composer = "Why is this town missing?"
        chat.submitComposer()
        try await wait("Town label inspection") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed)
        XCTAssertTrue(chat.rows.contains { $0.kind == .status && $0.text.contains("Feature \(feature) is deliberately hidden") })
        XCTAssertEqual(engine.revision(), revision)
        controller.showInspector(tab: .assistant)
        document.chatModel.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Reopen town label evidence") { !document.chatModel.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "missing-town")
        document.undoManager?.undo()
        try await wait("Undo the manual hide") { engine.revision() == revision + 1 }
        XCTAssertEqual(try engine.labelOverrides(layerId: layer).count, pins.count)
        try log("Measured the hidden town without changing the map. Undid the fixture hide.")
        controller.showStyle(nil)
    }

    func riverWeight(_ document: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let engine = document.engine
        let rivers = try XCTUnwrap(document.state.layers.first { $0.name == "Rivers" }).id
        let towns = try XCTUnwrap(document.state.layers.first { $0.name == "Towns" }).id
        let before = try engine.getStyle(layerId: rivers)
        let revision = engine.revision()
        let label = try XCTUnwrap(engine.labelOverrides(layerId: towns).first { $0.labelOverride.position != nil })
        let skill = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let reference = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/rivers", revision: "pinned"),
                                      runtime: "fake", weightsBytes: 0)
        let layer = #"{"layer_id":"\#(rivers)"}"#
        let step = #"{"operation":"style.simple.set","arguments":{"layer_id":"\#(rivers)","width":1.1}}"#
        let proposal = #"{"title":"Stronger rivers","rationale":"From 0.8 to 1.1 pt. Keep names and colours.","base_revision":\#(revision),"steps":[\#(step)]}"#
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"style-labels"}"#)]),
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "layer_style_get", argumentsJSON: layer)]),
            .init(steps: [.toolCall(name: "style_simple_get", argumentsJSON: layer)]),
            .init(steps: [.toolCall(name: "label_override_list", argumentsJSON: #"{"layer_id":"\#(towns)"}"#)]),
            .init(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: proposal)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: reference)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "smoke", name: "Scripted smoke", text: reference.reference, vision: nil)
        }, skillLibrary: skill)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        let model = document.proposalModel
        chat.composer = "Give rivers more presence and leave the town names where I put them"
        chat.submitComposer()
        try await wait("River proposal from the scripted model", timeout: .seconds(180)) {
            if chat.question != nil || chat.approval != nil {
                throw Failure("The scripted river request unexpectedly needs input at \(chat.stage).")
            }
            return !chat.busy
        }
        try log("River proposal at \(chat.stage) after \(provider.model.turnsPlayed) model turns. Waiting for both previews.")
        // Each full comparison renders two relief images on the Mac runner.
        try await wait("River comparison", timeout: .seconds(300)) { !model.isBusy }
        XCTAssertEqual(chat.stage, .completed, chat.rows.last?.text ?? "Missing river proposal")
        XCTAssertTrue(chat.rows.contains { $0.kind == .skill && $0.text.contains("style-labels v4") })
        XCTAssertEqual(engine.revision(), revision)
        guard model.canApply, model.record?.targets == [rivers] else {
            throw Failure(model.message ?? "No river-only comparison")
        }
        try showAssistantInspector(controller)
        document.chatModel.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Show river request") { !document.chatModel.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "river-style")
        await model.apply()
        XCTAssertEqual(engine.revision(), revision + 1)
        XCTAssertEqual(try engine.simpleStyle(layerId: rivers)?.strokeWidth, 1.1)
        let pin = try XCTUnwrap(engine.labelOverrides(layerId: towns).first { $0.featureId == label.featureId })
        XCTAssertEqual(pin.labelOverride.position?.x, label.labelOverride.position?.x)
        XCTAssertEqual(pin.labelOverride.position?.y, label.labelOverride.position?.y)
        // Applying a proposal publishes engine history before the mounted
        // document finishes its native refresh. Never undo the previous edit.
        let undo = try XCTUnwrap(document.undoManager)
        let action = "Assistant: Stronger rivers"
        do {
            try await wait("River proposal in native history") {
                document.state.revision == Int(clamping: revision + 1)
                    && undo.canUndo && undo.undoActionName == action && undo.groupingLevel == 0
            }
            XCTAssertEqual(engine.revision(), revision + 1)
            undo.undo()
            try await wait("Undo river weight") {
                engine.revision() == revision + 2 && document.state.revision == Int(clamping: revision + 2)
            }
        } catch {
            try log("River Undo: base=\(revision), engine=\(engine.revision()), view=\(document.state.revision), ready=\(undo.canUndo), target=\(undo.undoActionName == action), groups=\(undo.groupingLevel).")
            throw error
        }
        XCTAssertEqual(try engine.getStyle(layerId: rivers), before)
        try log("Scripted river proposal applied once, retained the town pin and restored the original style on Undo.")
        controller.showStyle(nil)
    }

    func joinFigures(_ document: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let towns = try XCTUnwrap(document.state.layers.first { $0.name == "Towns" })
        let old = document.state.selectedLayerIDs
        document.state.selectedLayerIDs = [towns.id]
        defer { document.state.selectedLayerIDs = old }
        let revision = document.engine.revision()
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/join", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"join-attributes"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"data.layer.describe"}"#)]),
            .init(steps: [.toolCall(name: "data_layer_describe", argumentsJSON: #"{"layer_id":"\#(towns.id)"}"#)]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Choose a table and confirm the gnis_id field.","outcome":"done"}"#)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "join", name: "Scripted join", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        controller.showInspector(tab: .assistant)
        chat.composer = "Join these figures by gnis_id"
        chat.submitComposer()
        try await wait("Town key") { !chat.busy }
        let review = try XCTUnwrap(chat.joinReview, chat.unavailable ?? "Missing schema")
        XCTAssertEqual(review.rows, 11)
        XCTAssertEqual(review.key, "gnis_id")
        let mounted = document.chatModel
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Reopen key inspection") { !mounted.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "join-inspection")
        XCTAssertNil(mounted.joinReview)
        XCTAssertEqual(revision, document.engine.revision())

        let csv = root.appending(path: "editorial.csv")
        let values = ["numerator", "denominator"]
        let duplicate = JoinTableApproval(model: chat, review: review, snapshot: try ReviewedCSV(csv), displayName: "editorial.csv")
        var refused = false
        XCTAssertNil(duplicate.apply(document, key: review.key, fileKey: review.key, columns: values, prefix: nil) { _ in refused = true })
        XCTAssertTrue(refused)
        XCTAssertEqual(document.engine.revision(), revision)
        let subset = root.appending(path: "five.csv")
        let lines = try String(contentsOf: csv, encoding: .utf8).split(separator: "\n")
        try lines.prefix(6).joined(separator: "\n").write(to: subset, atomically: true, encoding: .utf8)
        let approved = JoinTableApproval(model: chat, review: review, snapshot: try ReviewedCSV(subset), displayName: "five.csv")
        let native = JoinTableSheet(document: document, layerID: towns.id, file: approved.snapshot.url, approval: approved)
        let panel = NSWindow(contentViewController: NSHostingController(rootView: native))
        panel.setContentSize(NSSize(width: 540, height: 520))
        panel.makeKeyAndOrderFront(nil)
        defer { panel.orderOut(nil) }
        try await Task.sleep(for: .seconds(1))
        try capture(panel, "join-review")
        let result = try XCTUnwrap(approved.apply(document, key: review.key, fileKey: review.key,
                                                columns: values, prefix: nil) { XCTFail(String(describing: $0)) })
        XCTAssertEqual(result.matched, 5)
        XCTAssertEqual(result.unmatchedLayerRows, 6)
        XCTAssertEqual(result.unconvertibleKeys, 0)
        XCTAssertFalse(approved.current(document))
        document.undoManager?.undo()
        try await wait("Remove joined attributes") {
            try !document.engine.describeLayer(layerId: towns.id).columns.contains { values.contains($0.name) }
        }
        try log("Conflicting keys refused, five matched, six unmatched, no conversion failures. Joined columns removed by Undo.")
        controller.showStyle(nil)
    }

    // These fixture documents have no windows. Report a failed import
    // directly to XCTest instead of waiting for a modal error to be closed.
    func importThematicLayer(_ file: URL, in document: MapDocument) throws -> String {
        try log("Importing \(file.lastPathComponent)")
        let imported = document.performEngineEdit("Import", changesSchema: true, onError: { XCTFail(String(describing: $0)) }) {
            _ = try $0.importVector(path: file.path, name: file.deletingPathExtension().lastPathComponent)
            return true
        }
        guard imported, document.state.layers.count == 1, let layer = document.state.layers.first else {
            throw Failure("Expected one imported layer in \(file.lastPathComponent)")
        }
        return layer.id
    }

    /// Init starts loading the catalog. Observe that request instead of
    /// replacing it and racing a second read against the cancelled worker.
    func waitForFields(_ model: ThematicInspectorModel, _ key: String) async throws {
        try log("\(key) loading fields")
        try await wait("\(key) fields") { !model.catalogRequest.isLoading }
        guard model.catalog != nil else { throw Failure(model.message ?? "Missing field catalog") }
        try log("\(key) verified fields")
    }

    func runClassificationPreview(_ model: ThematicInspectorModel, _ key: String) async throws {
        try log("\(key) starting preview")
        guard model.preview() != nil else { throw Failure(model.message ?? "Preview refused") }
        try await wait("\(key) preview") { !model.request.isLoading }
        guard model.report != nil else { throw Failure(model.message ?? "Missing preview") }
        try log("\(key) ready for native review")
    }

    /// Studio gives the controls and the classification review independent
    /// scroll views. Ignore nested fields and the narrow warning strip.
    private func showClassificationDetails(in window: NSWindow, settings: Bool, atEnd: Bool) throws {
        let content = try XCTUnwrap(window.contentView)
        content.layoutSubtreeIfNeeded()
        let scroll = try XCTUnwrap(find(content) { (view: NSScrollView) in
            let frame = view.convert(view.bounds, to: content)
            return !view.isHiddenOrHasHiddenAncestor && frame.width > content.bounds.width / 3
                && frame.height > content.bounds.height / 3
                && (settings ? frame.midX < content.bounds.midX : frame.midX > content.bounds.midX)
        }, settings ? "Missing classification controls" : "Missing classification review")
        // Move the clip directly. Responder-chain scrolling can re-enter XCTest.
        let clip = scroll.contentView
        let form = try XCTUnwrap(scroll.documentView)
        let top = form.bounds.minY
        let bottom = max(top, form.bounds.maxY - clip.bounds.height)
        clip.scroll(to: NSPoint(x: clip.bounds.minX, y: form.isFlipped == atEnd ? bottom : top))
        scroll.reflectScrolledClipView(clip)
    }

    func classificationWindow(_ model: ThematicInspectorModel, _ name: String) async throws -> NSWindow {
        try log("Opening \(name) inspector")
        let content = NSHostingView(rootView: ThematicInspector(model: model))
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: content.fittingSize),
                              styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = content
        window.orderFront(nil)
        do {
            try log("Mounted \(name) inspector")
            try await Task.sleep(for: .milliseconds(450))
            // Keep district counts in view, or reveal the linked size legend.
            try showClassificationDetails(in: window, settings: false, atEnd: model.report?.sizes != nil)
            try log("Showing \(name) classification result")
            try await Task.sleep(for: .milliseconds(300))
            return window
        } catch {
            window.close()
            throw error
        }
    }

    func classification(_ document: MapDocument, layer: String, prompt: String,
                        skill: String, key: String) async throws -> (AgentChatModel, ThematicInspectorModel) {
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/thematic", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"\#(skill)"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"data.layer.describe"}"#)]),
            .init(steps: [.toolCall(name: "data_layer_describe", argumentsJSON: #"{"layer_id":"\#(layer)"}"#)]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Check the measure and class counts in Review Classification.","outcome":"done"}"#)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "thematic", name: "Scripted thematic", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        try log("\(key) submitting the inspection")
        chat.composer = prompt
        chat.submitComposer()
        try await wait(key) { !chat.busy }
        try log("\(key) inspection ended at \(chat.stage)")
        let goal = try XCTUnwrap(chat.thematicReview, chat.unavailable ?? "No current thematic inspection")
        let guide = ThematicGuide(goal: goal, chat: chat)
        XCTAssertTrue(guide.available(document))
        let model = ThematicInspectorModel(document: document, guide: guide)
        try await waitForFields(model, key)
        return (chat, model)
    }

    func visitorCircles() async throws {
        let document = MapDocument()
        defer { document.close() }
        let source = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../evals/skills/data/visitor-points.geojson").standardized
        let layer = try importThematicLayer(source, in: document)
        let engine = document.engine
        let page = try JSONValue.parse(engine.pageAdd(specJson: #"{"name":"Key","size_pt":[612,792]}"#))
        let pageID = try XCTUnwrap(page["id"]?.stringValue)
        let frame = try JSONValue.parse(engine.artAddFrame(pageId: pageID,
            specJson: #"{"name":"Main","at_pt":[46,36],"size_pt":[520,495],"center":[260,260],"scale_denominator":6000}"#))
        let frameID = try XCTUnwrap(frame["node"]?["id"]?.stringValue)
        let legend = try JSONValue.parse(engine.pageLegendAdd(pageId: pageID,
            specJson: #"{"name":"Visitors","frame":"\#(frameID)","at_pt":[46,555],"heading":"Fictional visitor counts"}"#))
        let key = try XCTUnwrap(legend["node"]?["id"]?.stringValue)
        document.state.refresh(from: engine)
        document.state.activePageID = pageID
        document.state.selectedLayerIDs = [layer]
        let (chat, model) = try await classification(document, layer: layer,
            prompt: "Size the town circles by the number of visitors", skill: "proportional-symbols", key: "Visitor totals")
        defer { chat.invalidate(closing: true) }
        XCTAssertTrue(model.draft.magnitude.enabled)
        XCTAssertEqual(model.draft.magnitude.mapping, "area")
        model.draft.recipe.valueSql = #""visitors""#
        model.draft.recipe.method = "manual"
        model.draft.recipe.classes = 2
        model.draft.cuts = "4"
        model.draft.recipe.units = "visitors"
        model.draft.magnitude.samples = "1,4"
        try await runClassificationPreview(model, "Visitor totals")
        let sizes = try XCTUnwrap(model.report?.sizes, model.message ?? "Missing size samples")
        XCTAssertEqual(sizes.omitted, 3)
        XCTAssertEqual(sizes.capped, 1)
        XCTAssertEqual(sizes.zero, 1)
        XCTAssertEqual(sizes.entries.prefix(2).map(\.diameterPt), [6,12])
        let sheet = try await classificationWindow(model, "Visitor totals")
        defer { sheet.close() }
        try log("Capturing visitor-circles")
        try capture(sheet, "visitor-circles")
        XCTAssertTrue(model.commit())
        XCTAssertTrue(model.verifiedBinding)
        XCTAssertEqual(model.measured.prefix(2).map(\.diameterPt), [6,12])
        let linked = try JSONValue.parse(engine.pageLegendGet(artId: key))
        let entries = try XCTUnwrap(linked["entries"]?.arrayValue)
        XCTAssertEqual(entries.prefix(2).compactMap { $0["label"]?.stringValue }, sizes.entries.prefix(2).map(\.label))
        XCTAssertEqual(linked["overflow"], .array([]))
        try await Task.sleep(for: .milliseconds(300))
        // Applying mounts the saved-size controls at the end of Symbols.
        try showClassificationDetails(in: sheet, settings: true, atEnd: true)
        try await Task.sleep(for: .milliseconds(300))
        try capture(sheet, "visitor-size-check")
        try log("Area scaling verified at 1 and 4 visitors with linked key, three omissions and one cap.")
    }

    func districtClassification() async throws {
        let document = MapDocument()
        defer { document.close() }
        let url = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../evals/skills/data/district-rates.geojson").standardized
        let layer = try importThematicLayer(url, in: document)
        document.state.selectedLayerIDs = [layer]
        try await reviewMapForm(document, layer: layer)
        let (chat, model) = try await classification(document, layer: layer,
            prompt: "Shade these districts by vacancy rate", skill: "thematic-fill", key: "District rates")
        defer { chat.invalidate(closing: true) }
        let revision = document.engine.revision()
        model.draft.recipe.valueSql = #""vacant""#
        model.draft.recipe.method = "manual"
        model.draft.recipe.classes = 3
        model.draft.cuts = "0.2, 0.4"
        model.draft.recipe.units = "ratio"
        XCTAssertNil(model.preview())
        XCTAssertFalse(model.commit())
        model.draft.denominator = #""units""#
        try await runClassificationPreview(model, "District rates")
        let actual = try XCTUnwrap(model.report, model.message ?? "Missing histogram")
        XCTAssertEqual(actual.summary.counts, [2, 2, 2])
        XCTAssertEqual(actual.zeroValues, 1)
        XCTAssertEqual(actual.summary.nulls, 1)
        XCTAssertEqual(actual.summary.zeroDenominators, 1)
        XCTAssertEqual(document.engine.revision(), revision)
        let sheet = try await classificationWindow(model, "District rates")
        defer { sheet.close() }
        try log("Capturing district-preview")
        try capture(sheet, "district-preview")
        XCTAssertTrue(model.commit())
        XCTAssertTrue(model.verifiedBinding)
        let reopened = ThematicInspectorModel(document: document)
        XCTAssertEqual(reopened.saved?.counts, [2, 2, 2])
        XCTAssertEqual(reopened.draft.denominator, #""units""#)
        let preset = try SavedThematicPreset.read(reopened.savedPresetData())
        XCTAssertEqual(preset.thematic.fixedDomain?.cuts, [0.2, 0.4])
        try await Task.sleep(for: .milliseconds(350))
        try capture(sheet, "district-binding")
        try log("Vacancy fractions have two features per class. Zero, NULL and zero divisor distinguished. Reopened binding matches.")
    }

    /// A ready job alone can describe a newer image than the one on screen.
    /// Require current Final pixels and placed labels in the same settled draw.
    func rendered(_ document: MapDocument, _ name: String, terrainIDs: Set<String>) async throws {
        let window = try XCTUnwrap(document.windowForSheet)
        window.makeKeyAndOrderFront(nil)
        let content = try XCTUnwrap(window.contentView)
        let canvas = try XCTUnwrap(find(content) { (_: MapCanvasView) in true })
        let renderer = try XCTUnwrap(canvas.delegate as? MapCanvasRenderer)
        let vectors = Set(document.state.layers.filter { $0.kind == "vector" }.map(\.id))
        var captureResult: Result<Void, Error>?
        var frames = 0
        renderer.captureSettledTexture = { queue, texture in
            frames += 1
            guard captureResult == nil, !document.engine.lastFrameWasStale(),
                  document.engine.placedLabels().contains(where: { vectors.contains($0.layerId) }),
                  let reports = try? document.engine.terrainRenderStatus() else { return }
            let ready = reports.filter {
                $0.stage == .ready && $0.displayedQuality == .final && !$0.compatibleFallback
            }
            guard terrainIDs.isSubset(of: Set(ready.map(\.layerId))) else { return }
            captureResult = Result { try write(SmokeCanvas.image(texture, on: queue), name + "-metal") }
        }
        defer { renderer.captureSettledTexture = nil }
        // A cold reopen rebuilds both the original surface and the derived
        // shaded relief. A completion may precede installation of the hook.
        var nextCheck = ContinuousClock.now
        try await wait("\(name) requires a settled Metal frame with Final terrain and vector labels",
                       timeout: .seconds(300)) {
            if captureResult != nil { return true }
            if ContinuousClock.now >= nextCheck {
                let states = try document.engine.terrainRenderStatus().map { report in
                    "\(report.layerId): \(report.stage)/\(String(describing: report.displayedQuality)) "
                        + "fallback=\(report.compatibleFallback) windows=\(report.completedWindows)"
                }
                let labels = document.engine.placedLabels().filter { vectors.contains($0.layerId) }.count
                try log("\(name): \(frames) settled draws, stale=\(document.engine.lastFrameWasStale()), "
                        + "\(labels) labels, terrain \(states)")
                canvas.needsDisplay = true
                nextCheck = ContinuousClock.now.advanced(by: .seconds(15))
            }
            return false
        }
        try XCTUnwrap(captureResult).get()
        try capture(window, name)
        try log("\(name): read back a non-uniform Metal canvas with Final relief and placed vector labels.")
    }

    /// The scripted model can inspect the layer list only. Native review
    /// receives a fixture URL in place of the user's file panel choice.
    func prepareImport(_ document: MapDocument, goal: String, skill: String) async throws -> (AgentChatModel, NSWindow) {
        let (chat, window) = try await prepareReview(document, goal: goal, script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: JSONValue.object(["id": .string(skill)]).jsonText)]),
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Choose a local file for review. Nothing has been imported.","outcome":"done"}"#)])
        ])
        XCTAssertEqual(chat.importReview?.request.kind.rawValue, skill)
        return (chat, window)
    }

    func prepareReview(_ document: MapDocument, goal: String, script: [FakeTurn],
                       onPrepare: (@MainActor @Sendable () throws -> Void)? = nil,
                       resolve: FakeToolArgumentsResolver? = nil) async throws -> (AgentChatModel, NSWindow) {
        let engine = document.engine
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/local", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script,
            capabilities: [.toolCalling, .guidedGeneration], resolveToolArguments: resolve), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            try await onPrepare?()
            return ModelProfile(id: "local", name: "Scripted smoke", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        XCTAssertTrue(document.installChatPresentationForTesting(chat))
        NSDocumentController.shared.addDocument(document)
        document.makeWindowControllers()
        document.showWindows()
        let window = try XCTUnwrap(document.windowForSheet)
        window.setContentSize(NSSize(width: 1320, height: 1260))
        window.makeKeyAndOrderFront(nil)
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        if controller.layoutWorkspace?.model.selectedPage != nil {
            controller.showLayout()
            XCTAssertTrue(controller.isLayoutVisible)
        }
        controller.showInspector(tab: .assistant)
        try await wait("Assistant review history") { !chat.loadingHistory }
        let revision = engine.revision()
        chat.composer = goal
        chat.submitComposer()
        try await wait("Assistant review offer") { !chat.busy }
        XCTAssertEqual(engine.revision(), revision)
        return (chat, window)
    }

    func reviewElevation() async throws {
        let document = MapDocument()
        defer { document.close() }
        let (chat, window) = try await prepareImport(document, goal: "Import a local elevation GeoTIFF", skill: "terrain-intake")
        let review = try XCTUnwrap(chat.importReview, chat.unavailable ?? chat.activity)
        let file = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-3857-ft.tif").standardized
        let model = try XCTUnwrap(review.presentTerrain(file, document: document, chat: chat))
        try await wait("Elevation source metadata") { model.inspection != nil || model.problem != nil }
        let info = try XCTUnwrap(model.inspection?.info, model.problem ?? "No elevation metadata")
        XCTAssertEqual(info.verticalUnit, .internationalFeet)
        model.processingCRS = "EPSG:32632"
        model.resolution = "250"
        model.confirmed = true
        let preparation = try XCTUnwrap(model.prepare())
        await preparation.value
        XCTAssertNotNil(model.prepared, model.problem ?? "No elevation preview")
        try await Task.sleep(for: .milliseconds(350))
        try capture(try XCTUnwrap(window.attachedSheet), "terrain-intake")
        XCTAssertTrue(document.engine.listLayers().isEmpty)
        let publication = try XCTUnwrap(model.add())
        await publication.value
        try await wait("Verified terrain") { !review.layers.isEmpty && window.attachedSheet == nil }
        XCTAssertEqual(review.layers.map(\.id), document.engine.listLayers().map(\.id))
        XCTAssertTrue(review.layers.first?.detail.contains("international feet") == true)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "terrain-intake-result")
        try log("Reviewed an elevation GeoTIFF in feet and verified the managed grid and source.")
    }

    func prepareMapTool(_ document: MapDocument, goal: String, skill: String) async throws -> (AgentChatModel, NSWindow, GuidedMapTool) {
        let (chat, window) = try await prepareReview(document, goal: goal, script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: JSONValue.object(["id": .string(skill)]).jsonText)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"layer.tree.list"}"#)]),
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"I checked the layer list. Review the inputs and preview before applying.","outcome":"done"}"#)])
        ])
        let request = try XCTUnwrap(chat.toolReview, chat.unavailable ?? chat.activity)
        XCTAssertEqual(request.kind.rawValue, skill)
        return (chat, window, request)
    }

    func reviewRouteProfile() async throws {
        let document = MapDocument()
        defer { if document.windowForSheet != nil { document.close() } }
        let route = root.appending(path: "Walk.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"walk"},
        "geometry":{"type":"LineString","coordinates":[[10.015,50.075],[10.065,50.075]]}}]}
        """#.utf8).write(to: route)
        let dem = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        for file in [route, dem] {
            XCTAssertTrue(document.performEngineEdit("Import", changesSchema: true, onError: { XCTFail("\($0)") }) { engine in
                if file == route { _ = try engine.importVector(path: file.path, name: "Walk") }
                else { _ = try engine.importRaster(path: file.path, name: "Elevation") }
                return true
            })
        }
        let line = try XCTUnwrap(document.state.layers.first { $0.kind == "vector" })
        document.state.selectedLayerIDs = [line.id]
        let page = try XCTUnwrap(LayoutWorkspaceModel(document: document).addPage(.a4, landscape: false))
        let (chat, window, request) = try await prepareMapTool(document,
            goal: "Add a height profile for this route", skill: "route-profile")
        let profile = try XCTUnwrap(document.reviewProfile(request, chat: chat))
        XCTAssertEqual(profile.request.page, page.id)
        XCTAssertEqual(profile.request.source.route, line.id)
        XCTAssertFalse(profile.canPreview)
        profile.request.source.keyColumn = "code"
        profile.request.source.key = "walk"
        profile.request.source.missingUnit = "metres"
        profile.request.chart.showTotals = true
        await profile.preview()
        let sample = try XCTUnwrap(profile.review, profile.errorMessage ?? "No profile")
        XCTAssertEqual(sample.positions.first?.elevationM, 101)
        XCTAssertEqual(sample.report.metrics.lengthM, 3580, accuracy: 20)
        XCTAssertEqual(sample.report.metrics.missing, 0)
        profile.request.chart.title = "Valley walk"
        XCTAssertFalse(profile.canApply)
        await profile.preview()
        try await Task.sleep(for: .milliseconds(350))
        try capture(try XCTUnwrap(window.attachedSheet), "route-profile")
        XCTAssertTrue(profile.apply(), profile.errorMessage ?? "Profile refused")
        profile.host?.dismiss(nil)
        try await wait("Route profile inserted") { window.attachedSheet == nil }
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        let layout = try XCTUnwrap(controller.layoutWorkspace?.model)
        let group = try XCTUnwrap(layout.selection.items.first)
        XCTAssertEqual(group.kind, .group)
        XCTAssertTrue(layout.pageItems.contains { $0.parentID == group.id && $0.kind == .text })
        XCTAssertTrue(layout.pageItems.contains { $0.parentID == group.id && $0.kind == .path })
        document.undoManager?.undo()
        XCTAssertTrue(layout.pageItems.isEmpty)
        document.undoManager?.redo()
        XCTAssertTrue(layout.pageItems.contains { $0.id == group.id })
        let destination = evidence.appending(path: "route-profile.pdf")
        let export = PageExportRunner(engine: document.engine, documentName: "Walk", directory: evidence, preflight: {})
        export.run(to: destination)
        try await wait("PDF profile proof") { !export.isRunning }
        let pdf = try XCTUnwrap(PDFDocument(url: destination))
        XCTAssertEqual(pdf.pageCount, 1)
        let proof = try XCTUnwrap(pdf.page(at: 0))
        XCTAssertEqual(proof.bounds(for: .mediaBox).width, page.width, accuracy: 0.02)
        XCTAssertTrue(try XCTUnwrap(proof.string).filter { !$0.isWhitespace }.lowercased().contains("valleywalk"))
        let package = root.appending(path: "Walk.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        document.close()
        let (opened, existing) = try await NSDocumentController.shared.openDocument(withContentsOf: package, display: true)
        let copy = try XCTUnwrap(opened as? MapDocument)
        defer { copy.close() }
        XCTAssertFalse(existing)
        let saved = try CatalogJSON.decode(RouteProfileModel.Saved.self,
                                            from: copy.engine.describeRouteProfile(artId: group.id))
        XCTAssertEqual(saved.request.source, profile.request.source)
        XCTAssertEqual(saved.metrics.lengthM, sample.report.metrics.lengthM)
        XCTAssertEqual(saved.request.chart.units, "metric")
        try log("Verified the 50 m walk trace, editable text, Undo, PDF title and reopened linked profile.")
    }

    func reviewContours() async throws {
        let document = MapDocument()
        defer { document.close() }
        let file = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-4269-1as.tif").standardized
        let intake = GuidedTerrainReview(document: document, file: file)
        await intake.inspect()?.value
        intake.processingCRS = "EPSG:26914"
        intake.resolution = "30"
        intake.confirmed = true
        await intake.prepare()?.value
        await intake.add()?.value
        let source = try XCTUnwrap(document.state.selectedLayerID, intake.problem ?? "Missing ramp")
        let engine = document.engine
        let extent = try XCTUnwrap(engine.dataExtent())
        try engine.setViewExtent(extent: extent)
        document.state.refresh(from: engine)
        let revision = engine.revision()
        let (chat, window, _) = try await prepareMapTool(document,
            goal: "Add 20 m contours with each fifth line emphasized", skill: "contours")
        let review = try XCTUnwrap(chat.contourReview)
        await review.prepare(document: document, chat: chat)
        let count = try XCTUnwrap(review.stage.featureCount, review.message ?? review.stage.message ?? "No contours")
        XCTAssertGreaterThan(count, 0)
        XCTAssertEqual(review.plan?.indexInterval, 100)
        XCTAssertEqual(engine.revision(), revision)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "contours-ready")
        XCTAssertTrue(review.add(document: document, chat: chat))
        XCTAssertFalse(review.add(document: document, chat: chat))
        let id = try XCTUnwrap(review.resultID)
        let lineage = try XCTUnwrap(engine.terrainVectorLineage(layerId: id))
        XCTAssertEqual(lineage.sourceLayerId, source)
        XCTAssertEqual(lineage.featureCount, count)
        XCTAssertEqual(engine.revision(), revision + 1)
        XCTAssertTrue(review.message?.contains("contours verified") == true, review.message ?? "")
        let index = try engine.queryTable(layerId: id, query: .init(offset: 0, limit: 1, sort: nil,
            filter: "is_index AND elevation_m = 1600"))
        XCTAssertGreaterThan(index.total, 0)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "contours-hierarchy")
        try log("Verified 20 m contour elevations, 100 m index frequency, source lineage and line weights.")
    }

    func reviewScaleRepresentations() async throws {
        let document = MapDocument()
        defer { document.close() }
        // The frozen CSV contains WKT in the manifest's EPSG:3857 grid.
        // Give the vector reader the declared CRS and unchanged coordinates.
        let source = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../testdata/m5.5/shared-seam.csv").standardized
        let rows = try String(contentsOf: source, encoding: .utf8).split(whereSeparator: \.isNewline).dropFirst()
        let features: [JSONValue] = try rows.map { row in
            let columns = row.split(separator: ",", maxSplits: 1)
            let ring = try columns[1].dropFirst(#""POLYGON (("#.count).dropLast(3).split(separator: ",").map { pair in
                let coordinates = try pair.split(separator: " ").map { try XCTUnwrap(Int64($0)) }
                return JSONValue.array(coordinates.map(JSONValue.integer))
            }
            return .object(["type": .string("Feature"), "properties": .object(["area_id": .string(String(columns[0]))]),
                "geometry": .object(["type": .string("Polygon"), "coordinates": .array([.array(ring)])])])
        }
        let input = JSONValue.object(["type": .string("FeatureCollection"), "features": .array(features),
            "crs": .object(["type": .string("name"), "properties": .object(["name": .string("urn:ogc:def:crs:EPSG::3857")])])])
        let file = root.appending(path: "Coverage.geojson")
        try Data(input.jsonText.utf8).write(to: file)
        document.importFile(at: file)
        let id = try XCTUnwrap(document.engine.listLayers().first?.id)
        XCTAssertEqual(try document.engine.describeLayer(layerId: id).crs, "EPSG:3857")
        document.state.selectedLayerIDs = [id]
        let (chat, window, request) = try await prepareMapTool(document, goal: "Create an overview using 0.3 mm at 1:10,000", skill: "scale-representation")
        let model = try XCTUnwrap(document.reviewCoverage(request, chat: chat))
        try await wait("Coverage inspection") { model.info != nil || model.message != nil }
        let plan = try XCTUnwrap(model.plan)
        let field = try XCTUnwrap(model.fields.first { $0 == "area_id" }, model.message ?? "No stable field")
        model.settings.keyColumn = field
        model.printedWidth = "254"
        for overview in [false, true] {
            model.settings = plan.draft(overview: overview, keeping: model.settings)
            let revision = document.engine.revision()
            await model.preview()?.value
            let review = try XCTUnwrap(model.review, model.message ?? "Coverage preview failed")
            XCTAssertEqual(review.counts.sourceVertices, 18)
            XCTAssertEqual(review.counts.resultVertices, overview ? 10 : 18)
            XCTAssertEqual(review.groundMetres, overview ? 3 : 0.03, accuracy: 0.0001)
            XCTAssertEqual(review.after.paths.count, 2)
            XCTAssertEqual(document.engine.revision(), revision)
            try await Task.sleep(for: .milliseconds(350))
            try capture(try XCTUnwrap(window.attachedSheet), overview ? "coverage-overview" : "coverage-detail")
            XCTAssertTrue(model.apply())
            try await wait("Coverage reload") { model.info != nil && !model.request.isLoading }
            XCTAssertEqual(document.engine.revision(), revision + 1)
        }
        XCTAssertEqual(model.info?.variants.count, 2)
        model.settings.protectedKeys = ["west"]
        await model.preview()?.value
        XCTAssertEqual(model.review?.counts.changed, 0)
        model.discard()
        model.settings.minScale = 4999
        await model.preview()?.value
        XCTAssertNil(model.review)
        XCTAssertFalse(model.apply())
        model.host?.dismiss(nil)

        let export = DataExportModel(document: document)
        await export.load().value
        export.draft.format = "csv"
        await export.preview()?.value
        export.accepted = true
        let output = root.appending(path: "Authoritative.csv")
        await export.export(to: output, replace: false)?.value
        await export.publication?.value
        XCTAssertEqual(export.output, output, export.message ?? "Geographic export missing")
        let wkt = try String(contentsOf: output, encoding: .utf8)
        XCTAssertTrue(wkt.contains("west") && wkt.contains("east") && wkt.contains("11 2") && wkt.contains("9 4"))
        try log("Compared 18 and 10 coverage vertices, protected the west seam and verified original geographic export.")
    }

    func reviewImageExport() async throws {
        let document = try await BundledSampleLoader.makeDocument()
        defer { document.close() }
        let engine = document.engine
        let data = try XCTUnwrap(engine.dataExtent())
        let dx = (data.maxX - data.minX) * 0.35, dy = (data.maxY - data.minY) * 0.35
        // Finish the test zoom's Undo unit before the first agent request.
        try nativeEdit(document) {
            try engine.setViewExtent(extent: .init(minX: data.minX + dx, minY: data.minY + dy,
                                                   maxX: data.maxX - dx, maxY: data.maxY - dy))
            document.registerEngineUndo(actionName: "Change View")
        }
        document.state.refresh(from: engine)
        let before = try engine.projectJson(), revision = engine.revision(), undo = document.undoManager?.undoActionName
        let goal = "Save what I see as an 800 × 1000 PNG"
        let reviewTurns: [FakeTurn] = [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"export"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"output","reason":"export.terrain.check"}"#)]),
            .init(steps: [.toolCall(name: "export_terrain_check", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Check the view and terrain before choosing the PNG destination.","outcome":"done"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"output","reason":"export.raster.run"}"#)]),
            .init(steps: [.toolCall(name: "export_raster_run", argumentsJSON: "{}")])
        ]
        let finish = FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Check the job receipt.","outcome":"done"}"#)])
        let arguments = Mutex("{}")
        let (chat, window) = try await prepareReview(document, goal: goal,
            script: reviewTurns + reviewTurns + [finish] + reviewTurns + [finish], resolve: { tool, other in
                tool == "export_raster_run" ? arguments.withLock { $0 } : other
            })
        let url = root.appending(path: "Reviewed.png")
        let original = Data("Do not replace without approval.".utf8)
        try original.write(to: url)
        var exports: [Data] = []
        for index in 0...2 {
            if index > 0 {
                chat.composer = index == 1 ? goal : "Export all data as an 800 × 1000 PNG"
                chat.submitComposer()
                try await wait("Fresh export review") { !chat.busy }
            }
            let card = try XCTUnwrap(chat.imageReview, chat.unavailable ?? chat.activity)
            XCTAssertEqual(card.draft.mode, index == 2 ? .all : .view)
            await card.prepare(document: document, chat: chat)
            let checked = try XCTUnwrap(card.prepared, card.message ?? "Missing export plan")
            XCTAssertFalse(checked.terrain.isEmpty)
            XCTAssertEqual((checked.fit.maxX - checked.fit.minX) / (checked.fit.maxY - checked.fit.minY), 0.8, accuracy: 0.00001)
            if index < 2 {
                XCTAssertLessThan(checked.source.maxX - checked.source.minX, data.maxX - data.minX)
                let view = engine.viewExtent()
                XCTAssertLessThanOrEqual(checked.source.minX, view.minX + 0.00001)
                XCTAssertGreaterThanOrEqual(checked.source.maxY, view.maxY - 0.00001)
            } else {
                XCTAssertEqual(checked.source.minX, data.minX, accuracy: 0.00001)
            }
            if index == 0 {
                card.destination(nil, document: document, chat: chat)
                XCTAssertFalse(card.submitted)
                XCTAssertEqual(try Data(contentsOf: url), original)
            }
            if index == 1 {
                try await Task.sleep(for: .milliseconds(350))
                try capture(window, "visible-map-export")
            }
            let target = index == 2 ? root.appending(path: "AllLayers.png") : url
            let args = try XCTUnwrap(card.arguments(target))
            arguments.withLock { $0 = args.jsonText }
            card.destination(target, document: document, chat: chat)
            try await wait("Exact export approval") { chat.approval != nil || !chat.busy }
            let approval = try XCTUnwrap(chat.approval, chat.unavailable ?? chat.activity)
            XCTAssertEqual(approval.arguments.jsonText, args.jsonText)
            if index == 0 { chat.deny() } else { chat.allow() }
            try await wait("Terminal export receipt", timeout: .seconds(300)) { !chat.busy }
            if index == 0 {
                XCTAssertEqual(try Data(contentsOf: url), original)
                XCTAssertNil(card.jobID)
                continue
            }
            let job = try XCTUnwrap(card.jobID, card.message ?? "No job")
            XCTAssertEqual(engine.jobRecord(jobId: job)?.state, .completed)
            let bytes = try Data(contentsOf: target)
            let image = try XCTUnwrap(NSBitmapImageRep(data: bytes))
            XCTAssertEqual(image.pixelsWide, 800)
            XCTAssertEqual(image.pixelsHigh, 1000)
            var colors = Set<Int>()
            for y in stride(from: 0, to: 1000, by: 20) {
                for x in stride(from: 0, to: 800, by: 20) {
                    if let color = image.colorAt(x: x, y: y)?.usingColorSpace(.deviceRGB) {
                        colors.insert(Int(color.redComponent * 255))
                    }
                }
            }
            XCTAssertGreaterThan(colors.count, 16, "Expected varied relief tones")
            exports.append(bytes)
        }
        XCTAssertFalse(exports[0] == exports[1])
        XCTAssertEqual(try engine.projectJson(), before)
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(document.undoManager?.undoActionName, undo)
        try log("Declined a replacement, then approved distinct visible and all-data 800 × 1000 PNG jobs with relief.")
    }

    func reviewDisplayProjection() async throws {
        let document = MapDocument()
        defer { document.close() }
        let file = root.appending(path: "Iceland.geojson")
        let fixture = #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"Study area"},"geometry":{"type":"Polygon","coordinates":[[[-21,64],[-17,64],[-18,65.5],[-21,65],[-21,64]]]}}]}"#
        try Data(fixture.utf8).write(to: file)
        document.importFile(at: file)
        let engine = document.engine
        let id = try XCTUnwrap(engine.listLayers().first?.id)
        let before = engine.crs(), revision = engine.revision(), undo = document.undoManager?.undoActionName
        let source = try engine.describeLayer(layerId: id).crs
        let feature = #"{"source":{"type":"feature","layer_id":"\#(id)","feature_id":0}}"#
        let measure = try JSONValue.parse(engine.inspectMeasurement(requestJson: feature))
        let (chat, window) = try await prepareReview(document, goal: "Which projection fits Iceland?", script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"projection-selection"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"projection.crs.query Iceland"}"#)]),
            .init(steps: [.toolCall(name: "projection_crs_query", argumentsJSON: #"{"query":"Iceland","limit":5}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"projection.crs.get"}"#)]),
            .init(steps: [.toolCall(name: "projection_crs_get", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"I checked the display CRS and Iceland candidates. What do you want to compare?","outcome":"done"}"#)])
        ])
        let review = try XCTUnwrap(chat.projectionReview, chat.unavailable ?? chat.activity)
        XCTAssertEqual(review.request.region, "Iceland")
        await review.check(document: document, chat: chat, analysis: false)
        let choice = try XCTUnwrap(review.choice, review.message ?? "No area comparison")
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(document.undoManager?.undoActionName, undo)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "iceland-area-comparison")
        await review.apply(document: document, chat: chat)
        XCTAssertEqual(engine.crs(), choice.target)
        XCTAssertEqual(engine.revision(), revision + 1)
        XCTAssertEqual(try engine.describeLayer(layerId: id).crs, source)
        let after = try JSONValue.parse(engine.inspectMeasurement(requestJson: feature))
        XCTAssertEqual(after["area_m2"], try XCTUnwrap(measure["area_m2"]))
        let hash = try XCTUnwrap(measure["recipe"]?["source_geometry_sha256"])
        XCTAssertEqual(after["recipe"]?["source_geometry_sha256"], hash)
        XCTAssertEqual(after["recipe"]?["policy"], measure["recipe"]?["policy"])
        XCTAssertEqual(document.undoManager?.undoActionName, "Change Projection")
        document.undoManager?.undo()
        XCTAssertEqual(engine.crs(), before)
        try log("Previewed Iceland for area comparison and reversed one display change. The measured feature and its source CRS were unchanged.")
    }

    func reviewLocalIntake() async throws {
        let document = MapDocument()
        defer { document.close() }
        let (chat, window) = try await prepareImport(document, goal: "Import a local GeoPackage", skill: "local-intake")
        let review = try XCTUnwrap(chat.importReview, chat.unavailable ?? chat.activity)
        let file = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../testdata/intake/layers.gpkg").standardized
        let model = try XCTUnwrap(review.present(file, document: document, chat: chat))
        try await wait("Local layer choices") { model.report != nil && !model.request.isLoading }
        XCTAssertFalse(model.drafts.contains(where: \.include))
        let sites = try XCTUnwrap(model.drafts.first { $0.layer.name == "sites" })
        sites.include = true
        sites.accepted = true
        try await Task.sleep(for: .milliseconds(350))
        try capture(try XCTUnwrap(window.attachedSheet), "local-intake")
        XCTAssertTrue(document.engine.listLayers().isEmpty)
        let job = try XCTUnwrap(model.add())
        await job.value
        XCTAssertNil(model.message)
        try await wait("Verified import") { !review.layers.isEmpty && window.attachedSheet == nil }
        XCTAssertEqual(document.engine.listLayers().count, 1)
        XCTAssertEqual(review.layers.map(\.id), document.engine.listLayers().map(\.id))
        let id = try XCTUnwrap(review.layers.first?.id)
        XCTAssertEqual(try document.engine.describeLayer(layerId: id).rowCount, 2)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "local-intake-result")
        try log("Inspected the GeoPackage and added only the two selected sites.")
    }

    /// Exercise the bundled workflow offline. A separate loopback case
    /// below checks actual Add. Never download live public data from CI.
    func reviewMissingSources() async throws {
        let document = try await BundledSampleLoader.makeDocument()
        defer { document.close() }
        let engine = document.engine
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let goal = "Get trails and elevation for this valley"
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/sources", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"catalog-plans"}"#)]),
            .init(steps: [.toolCall(name: "catalog_proposal_get", argumentsJSON: JSONValue.object([
                "text": .string(goal), "area": .string("map_extent")]).jsonText)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "sources", name: "Scripted smoke", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        XCTAssertTrue(document.installChatPresentationForTesting(chat))
        NSDocumentController.shared.addDocument(document)
        document.makeWindowControllers()
        document.showWindows()
        let window = try XCTUnwrap(document.windowForSheet)
        window.setContentSize(NSSize(width: 1320, height: 1260))
        window.makeKeyAndOrderFront(nil)
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        controller.showInspector(tab: .assistant)
        try await wait("Assistant data history") { !chat.loadingHistory }
        let revision = engine.revision()
        chat.composer = "Get trails and elevation for Neverland"
        chat.submitComposer()
        XCTAssertNotNil(chat.areaQuestion)
        XCTAssertEqual(provider.model.turnsPlayed, 0)
        chat.composer = goal
        chat.submitComposer()
        try await wait("Offline source comparison") { !chat.busy }
        let review = try XCTUnwrap(chat.workflow, chat.unavailable ?? chat.activity)
        let data = try XCTUnwrap(review.data, review.reason ?? "Missing source evidence")
        XCTAssertEqual(data.missing, [.trails])
        XCTAssertEqual(data.bindings.first?.layerID, document.state.layers.first { $0.kind == "terrain" }?.id)
        XCTAssertEqual(review.phase, .suggested)
        let card = document.catalogPlanProposal
        try await wait("Bundled source descriptions") { card.descriptions["overture.transportation"] != nil }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "workflow-sources")
        XCTAssertTrue(controller.openCatalogPlan(card))
        await catalog.settleInterpretation()
        await catalog.settle()
        XCTAssertEqual(catalog.plan?.datasetId, "overture.transportation")
        XCTAssertFalse(engine.jobList().contains { $0.operationId == "catalog.acquisition.run" })
        XCTAssertEqual(engine.revision(), revision)
        try capture(window, "workflow-source-catalog")
        try log("Checked the Tetons terrain and opened a trail source in Catalog without starting a download.")
    }

    /// Use a disposable document and the repository's pinned GeoJSON. Only
    /// the native Add button's action starts a job, against loopback.
    func reviewWorkflow() async throws {
        let server = Process()
        let pipe = Pipe()
        server.executableURL = URL(fileURLWithPath: "/usr/bin/python3")
        let script = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../scripts/catalog-fixture-serve.py").standardized
        server.arguments = ["-u", script.path, "--port", "0", "--rate", "800"]
        server.standardOutput = pipe
        try server.run()
        defer { if server.isRunning { server.terminate() } }
        var lines = pipe.fileHandleForReading.bytes.lines.makeAsyncIterator()
        let first = try await lines.next()
        let startup = try XCTUnwrap(first)
        let address = try XCTUnwrap(startup.split(separator: " ").first { $0.hasPrefix("http://127.0.0.1:") })
        let document = MapDocument()
        defer { if NSDocumentController.shared.documents.contains(where: { $0 === document }) { document.close() } }
        let engine = document.engine
        _ = try engine.setCrs(crs: "EPSG:4326")
        engine.setJobJournalDirectory(path: root.appending(path: "workflow-jobs").path)
        try engine.setCatalogFixtureBaseUrl(url: String(address))
        try engine.setViewExtent(extent: .init(minX: 10.0, minY: 50.0, maxX: 10.2, maxY: 50.1))
        document.state.refresh(from: engine)
        let goal = "Get fixture data for this map"
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/review", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "catalog_proposal_get", argumentsJSON: JSONValue.object([
                "text": .string(goal), "area": .string("map_extent"),
                "dataset_ids": .array([.string("fixture.places")])]).jsonText)]),
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "catalog_proposal_get", argumentsJSON: JSONValue.object([
                "text": .string(goal), "area": .string("map_extent"),
                "dataset_ids": .array([.string("fixture.places")])]).jsonText)])
        ], capabilities: [.toolCalling, .guidedGeneration], resolveToolArguments: { tool, args in
            guard tool == "agent_proposal_begin" else { return args }
            guard let layer = engine.listLayers().first else { throw Failure("Missing acquired layer") }
            return JSONValue.object([
                "operation_id": .string("smoke-places"), "base_revision": .integer(Int64(engine.revision())),
                "title": .string("Soften the place markers"),
                "rationale": .string("Compare lighter markers against the map before applying."),
                "steps": .array([.object(["operation": .string("layer.opacity.set"),
                    "arguments": .string(JSONValue.object(["layer_id": .string(layer.id),
                                                           "opacity": .number(0.7)]).jsonText)])])
            ]).jsonText
        }), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "review", name: "Scripted smoke", text: identity.reference, vision: nil)
        })
        let chat = AgentChatModel(backend: backend)
        XCTAssertTrue(document.installChatPresentationForTesting(chat))
        NSDocumentController.shared.addDocument(document)
        document.makeWindowControllers()
        document.showWindows()
        let window = try XCTUnwrap(document.windowForSheet)
        window.setContentSize(NSSize(width: 1320, height: 1260))
        window.makeKeyAndOrderFront(nil)
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        controller.askAssistant(nil)
        XCTAssertTrue(controller.composerPresentation.isPresented)
        let host = try XCTUnwrap(controller.canvas?.assistantOverlay)
        chat.composer = goal
        var editor: AgentComposerTextView?
        try await wait("Workflow history and Ask editor") {
            editor = find(host) { (field: AgentComposerTextView) in
                field.window === window && !field.isHiddenOrHasHiddenAncestor && field.acceptsFirstResponder && field.string == goal
            }
            return !chat.loadingHistory && editor != nil
        }
        let submit = try XCTUnwrap(editor?.submit)
        submit()
        try await wait("Catalog suggestion") { !chat.busy }
        let review = try XCTUnwrap(chat.workflow, chat.unavailable ?? chat.activity)
        XCTAssertEqual(review.phase, .suggested)
        XCTAssertTrue(engine.jobList().isEmpty)
        XCTAssertTrue(controller.openCatalogPlan(document.catalogPlanProposal))
        await catalog.settleInterpretation()
        await catalog.settle()
        guard let reviewedPlan = catalog.plan, reviewedPlan.datasetId == "fixture.places", catalog.canAdd else {
            throw Failure("Expected the reviewed loopback plan: \(catalog.addDisabledReason ?? "no plan")")
        }
        try capture(window, "workflow-catalog")
        let job = try XCTUnwrap(catalog.add(), catalog.addError ?? "Could not add the fixture")
        try await wait("Verified Add") { chat.workflow?.phase != .adding }
        let added = try XCTUnwrap(chat.workflow)
        guard added.phase == .dataReady else { throw Failure(added.reason ?? "Unverified Add") }
        XCTAssertEqual(added.acquisitionJobID, job)
        XCTAssertEqual(added.layers, engine.listLayers().map(\.id))
        let planID = try XCTUnwrap(added.planID)
        let status = try CatalogJSON.decode(CatalogTransferStatus.self, from: engine.catalogTransferStatus(planId: planID))
        let receipt = try XCTUnwrap(status.verifiedDelivery(plan: planID, job: job, role: "fixture.places",
                                                           revision: engine.revision(), acceptedJobs: []))
        XCTAssertEqual(added.acquisitionSnapshotID, receipt.snapshotId)
        XCTAssertEqual(added.acquisitionRoleID, receipt.roleId)
        XCTAssertEqual(added.layers, [receipt.layerId])
        let terminal = try XCTUnwrap(engine.jobRecord(jobId: job))
        var duplicate = added
        duplicate.acquired(terminal, engine: engine)
        XCTAssertEqual(duplicate, added)
        var delayed = review
        delayed.added(proposalID: try XCTUnwrap(review.catalogProposalID), plan: reviewedPlan, jobID: job)
        XCTAssertEqual(delayed.phase, .adding)
        var unproven = delayed
        var missingSnapshot = terminal
        missingSnapshot.resultJson = JSONValue.object(["layer_id": .string(receipt.layerId)]).jsonText
        unproven.acquired(missingSnapshot, engine: engine)
        XCTAssertEqual(unproven.phase, .blocked)
        XCTAssertTrue(unproven.layers.isEmpty)
        XCTAssertEqual(provider.model.turnsPlayed, 1)
        controller.showMap()
        try showAssistantInspector(controller)
        try await wait("Workflow history after Add") { !chat.loadingHistory }
        chat.designWorkflow(review.id, document: document)
        try await wait("Unapplied design") { !chat.busy && !document.proposalModel.isBusy }
        let card = document.proposalModel
        guard chat.workflow?.phase == .waitingForApply, card.canApply else {
            throw Failure(card.message ?? chat.workflow?.reason ?? chat.unavailable ?? "Missing design comparison")
        }
        XCTAssertEqual(engine.revision(), added.revision)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "workflow-review")
        await card.apply()
        XCTAssertEqual(chat.workflow?.phase, .applied)
        // A real completed callback arriving after another edit is stale.
        delayed.acquired(terminal, engine: engine)
        XCTAssertEqual(delayed.phase, .blocked)
        XCTAssertTrue(delayed.layers.isEmpty)
        XCTAssertTrue(card.hasAppliedCard)
        card.hideCard()
        chat.reviewWorkflow(review.id, document: document)
        XCTAssertEqual(chat.workflow?.phase, .reviewed)
        XCTAssertEqual(provider.model.turnsPlayed, 3)
        XCTAssertEqual(engine.jobList().count, 1)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "workflow-continued")
        try log("Verified Catalog Add, native comparison, Apply and explicit review. No export was requested.")
        // A workflow title is checkpointed even though it is not a chat message.
        let beforeTitle = try XCTUnwrap(chat.workflow)
        chat.changeWorkflowTitle(review.id, title: "MAP_KEY=" + String(repeating: "a", count: 32))
        XCTAssertEqual(chat.unavailable, CatalogFirmsReport.keyHint)
        XCTAssertTrue(chat.workflow == beforeTitle)
        chat.changeWorkflowTitle(review.id, title: "Places along the river")
        XCTAssertNil(chat.unavailable)
        XCTAssertEqual(chat.workflow?.title, "Places along the river")
        chat.continueWorkflow(review.id, document: document)
        try await wait("Title and fit check") { !chat.busy }
        XCTAssertEqual(chat.workflow?.phase, .applied)
        XCTAssertEqual(chat.workflow?.layers, added.layers)
        XCTAssertEqual(engine.jobList().count, 1)
        XCTAssertEqual(provider.model.turnsPlayed, 3)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "workflow-title")

        // A new human request for a different area, never a retry of the
        // first job. Stop the exact registered job before the slow transfer.
        chat.newConversation()
        try engine.setViewExtent(extent: .init(minX: 10.0, minY: 50.0, maxX: 10.1, maxY: 50.08))
        document.state.refresh(from: engine)
        chat.composer = goal
        chat.submitComposer()
        try await wait("Second area request") { !chat.busy }
        let second = try XCTUnwrap(chat.workflow)
        XCTAssertNotEqual(second.id, review.id)
        catalog.select(nil)
        XCTAssertTrue(controller.openCatalogPlan(document.catalogPlanProposal))
        await catalog.settleInterpretation()
        await catalog.settle()
        guard catalog.plan?.datasetId == "fixture.places", catalog.canAdd else {
            throw Failure(catalog.addDisabledReason ?? "No second loopback plan")
        }
        let secondJob = try XCTUnwrap(catalog.add())
        XCTAssertNotEqual(secondJob, job)
        chat.stopWorkflow(second.id, document: document)
        try await wait("Stopped Add settled") { chat.workflow?.phase != .adding }
        let stopped = try XCTUnwrap(chat.workflow)
        XCTAssertTrue(stopped.stopped)
        XCTAssertTrue([.cancelled, .dataReady].contains(stopped.phase))
        await chat.settleCheckpoint()
        controller.showMap()
        let saved = root.appending(path: "Workflow.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: saved, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let manager = NSDocumentController.shared
        document.close()
        try await wait("Closing the workflow map") { !manager.documents.contains { $0 === document } }
        let (opened, alreadyOpen) = try await manager.openDocument(withContentsOf: saved, display: true)
        let reopened = try XCTUnwrap(opened as? MapDocument)
        defer { reopened.close() }
        XCTAssertFalse(alreadyOpen)
        let restoredWindow = try XCTUnwrap(reopened.windowForSheet)
        restoredWindow.setContentSize(NSSize(width: 1320, height: 1260))
        let restoredController = try XCTUnwrap(restoredWindow.windowController as? MapWindowController)
        restoredController.showInspector(tab: .assistant)
        let restored = reopened.chatModel
        restored.reload(conversationID: stopped.origin.conversationID)
        try await wait("Inspect restored workflow") { !restored.loadingHistory }
        XCTAssertNil(restored.workflow)
        XCTAssertEqual(restored.pausedWorkflow?.id, stopped.id)
        XCTAssertEqual(restored.pausedWorkflow?.acquisitionJobID, secondJob)
        XCTAssertFalse(restored.busy)
        XCTAssertEqual(provider.model.turnsPlayed, 4)
        try await Task.sleep(for: .milliseconds(350))
        try capture(restoredWindow, "workflow-reopened")
        try log("Checked a working title without a second download. A separate stopped job reopened passively.")
    }

    /// Exercise the mounted Assistant on a clean saved package. No model or
    /// credentials are installed on the smoke host.
    func reviewBrief(_ document: MapDocument) async throws {
        let window = try XCTUnwrap(document.windowForSheet)
        let content = try XCTUnwrap(window.contentView)
        let initialSize = content.bounds.size
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        let canvas = try XCTUnwrap(controller.canvas)
        let revision = document.engine.revision()
        let canUndo = document.engine.canUndo()
        let chat = document.chatModel
        try showAssistantInspector(controller)
        // Docking the inspector can change the canvas even after the Final
        // readback. The brief accepts only a frame the Labels tool can pick.
        content.layoutSubtreeIfNeeded()
        try await wait("Assistant history for the reopened map") { !chat.loadingHistory }
        try await wait("Settled label frame with Assistant open", timeout: .seconds(300)) {
            canvas.settledLabelFrame != nil && !document.engine.placedLabels().isEmpty
        }
        let frame = try XCTUnwrap(canvas.settledLabelFrame)
        let placed = document.engine.placedLabels()
        chat.composer = "Make an A4 visitor map for families"
        XCTAssertTrue(chat.canSubmitComposer)
        chat.submitComposer()
        try await wait("Read-only map brief") { !chat.busy }
        XCTAssertEqual(canvas.settledLabelFrame, frame)
        let label = try XCTUnwrap(chat.mapBrief?.labels.first, chat.unavailable ?? "Expected a placed label in the map brief")
        XCTAssertTrue(placed.contains {
            $0.layerId == label.layerID && $0.featureId == label.featureID && $0.text == label.text
        }, "The brief must offer a label from the settled map")
        chat.changeBriefOrientation("Landscape")
        try await wait("Brief orientation") { !chat.busy }
        chat.toggleBriefPin(label)
        try await wait("Brief pin") { !chat.busy }
        XCTAssertEqual(chat.mapBrief?.orientation, "Landscape")
        XCTAssertTrue(chat.mapBrief?.pins.contains(label) == true)
        // Enlarge the transcript only after the brief has frozen the drawing.
        window.setContentSize(NSSize(width: 1320, height: 1260))
        defer { window.setContentSize(initialSize) }
        XCTAssertEqual(controller.inspector?.selectedTab, .assistant)
        try await Task.sleep(for: .milliseconds(350))
        XCTAssertEqual(chat.mapBrief?.pins, [label])
        try capture(window, "map-brief")
        try await compareVisitorPlans(document, window: window)
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertEqual(document.engine.canUndo(), canUndo)
        XCTAssertFalse(document.isDocumentEdited)
        try log("Reviewed the visitor map brief, switched to landscape and pinned a label without editing the package.")
        controller.showStyle(nil)
    }

    func compareVisitorPlans(_ document: MapDocument, window: NSWindow) async throws {
        let prompt = "Make an A4 visitor PDF for families"
        let chat = document.chatModel
        chat.composer = prompt
        chat.submitComposer()
        try await wait("Visitor PDF plan") { !chat.busy }
        let plan = try XCTUnwrap(chat.mapBrief?.plan, chat.unavailable ?? "Expected a visitor PDF plan")
        XCTAssertNil(plan.stop)
        XCTAssertNotNil(plan.steps.first { $0.id == .elevation }?.binding)
        XCTAssertEqual(plan.steps.last?.operationID, "export.page.run")
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "visitor-plan")

        // Only the new, disposable sample changes during fixture setup.
        let copy = try await BundledSampleLoader.makeDocument()
        defer { copy.close(); window.makeKeyAndOrderFront(nil) }
        let relief = try XCTUnwrap(copy.state.layers.first { $0.kind == "terrain" })
        guard copy.performEngineEdit("Remove sample terrain", onError: { XCTFail(String(describing: $0)) }, {
            try $0.removeLayer(id: relief.id)
            return true
        }) else { throw Failure("Could not prepare the sample without terrain") }
        let revision = copy.engine.revision()
        let undo = copy.undoManager?.undoActionName
        NSDocumentController.shared.addDocument(copy)
        copy.makeWindowControllers()
        copy.showWindows()
        let otherWindow = try XCTUnwrap(copy.windowForSheet)
        otherWindow.setContentSize(NSSize(width: 1320, height: 1260))
        otherWindow.makeKeyAndOrderFront(nil)
        let controller = try XCTUnwrap(otherWindow.windowController as? MapWindowController)
        try showAssistantInspector(controller)
        let other = copy.chatModel
        other.reload()
        try await wait("Second sample history") { !other.loadingHistory }
        other.composer = prompt
        other.submitComposer()
        try await wait("Missing terrain plan") { !other.busy }
        let blocked = try XCTUnwrap(other.mapBrief?.plan, other.unavailable ?? "Expected an elevation request")
        XCTAssertNotEqual(plan.origin.documentID, blocked.origin.documentID)
        XCTAssertEqual(blocked.stop, .missing(.elevation))
        XCTAssertEqual(blocked.steps.last?.id, .catalogProposal)
        XCTAssertEqual(copy.engine.revision(), revision)
        XCTAssertEqual(copy.undoManager?.undoActionName, undo)
        try await Task.sleep(for: .milliseconds(350))
        try capture(otherWindow, "visitor-plan-needs-elevation")
        try log("A verified elevation source was reused. Only the copy without terrain requested elevation.")
    }
}

@MainActor
enum SmokeCanvas {
    /// Queue the copy behind Skia's writes, before the drawable is presented.
    /// Only the smoke host can access the app's own drawable.
    static func image(_ texture: any MTLTexture, on queue: any MTLCommandQueue,
                      requiredFills: Set<UInt32> = [],
                      checkLines: ((Data, Int, Int, Int) throws -> Void)? = nil) throws -> NSBitmapImageRep {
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
        if let checkLines, requiredFills.isEmpty {
            try checkLines(bytes, w, h, stride)
        } else if requiredFills.isEmpty {
            var colors = Set<UInt8>()
            for y in Swift.stride(from: 0, to: h, by: 8) {
                for x in Swift.stride(from: 0, to: w, by: 8) { colors.insert(bytes[y * stride + x * 4]) }
            }
            guard colors.count >= 17 else { throw Failure("Blank or nearly blank Metal canvas") }
        } else {
            // Read opaque BGRA pixels directly, before any display profile conversion.
            var counts = Dictionary(uniqueKeysWithValues: requiredFills.map { ($0, 0) })
            for y in Swift.stride(from: 0, to: h, by: 2) {
                for x in Swift.stride(from: 0, to: w, by: 2) {
                    let offset = y * stride + x * 4
                    guard bytes[offset + 3] == 255 else { continue }
                    let rgb = UInt32(bytes[offset + 2]) << 16 | UInt32(bytes[offset + 1]) << 8 | UInt32(bytes[offset])
                    counts[rgb]? += 1
                }
            }
            for (rgb, count) in counts where count < 8 {
                throw Failure("Expected map fill #\(String(rgb, radix: 16)), found only \(count) samples")
            }
        }
        let source = try XCTUnwrap(CGDataProvider(data: bytes as CFData))
        let info = CGBitmapInfo.byteOrder32Little.union(CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue))
        let image = try XCTUnwrap(CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32,
                                          bytesPerRow: stride, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: info,
                                          provider: source, decode: nil, shouldInterpolate: false, intent: .defaultIntent))
        return NSBitmapImageRep(cgImage: image)
    }
}

private extension Journey {
    func focusForMenu(_ window: NSWindow) async throws {
        // On a developer desktop Xcode can start the isolated smoke host
        // in the background. Ask Launch Services to foreground this exact
        // instance. Do not bypass the menu's native enablement or target.
        if !NSApp.isActive {
            let config = NSWorkspace.OpenConfiguration()
            config.activates = true
            config.createsNewApplicationInstance = false
            let app = try await NSWorkspace.shared.openApplication(at: Bundle.main.bundleURL, configuration: config)
            guard app.processIdentifier == ProcessInfo.processInfo.processIdentifier else {
                throw Failure("Expected the isolated smoke host")
            }
        }
        window.makeKeyAndOrderFront(nil)
        try await wait("Studio document must own the menu", timeout: .seconds(30)) {
            NSApp.keyWindow === window && window.attachedSheet == nil
        }
    }

    func export(_ document: MapDocument) async throws {
        let window = try XCTUnwrap(document.windowForSheet)
        try await openFileExport(.map, in: window)
        try await wait("Export Map sheet") { window.attachedSheet?.isVisible == true }
        let sheet = try XCTUnwrap(window.attachedSheet)
        let host = try XCTUnwrap(sheet.contentViewController as? NSHostingController<ExportSheet>)
        let runner = host.rootView.runner
        defer { runner.done() }
        for format in [ExportFormat.png, .svg] {
            runner.select(format: format)
            runner.resetToDefaults()
            if format == .png {
                runner.options.pixelWidth = 800
                runner.options.pixelHeight = 1000
            } else {
                guard runner.options.svgPhysicalPage else {
                    throw Failure("Terrain SVG lost its physical page")
                }
                let size = runner.options.pixelSize
                try log("Using the default physical SVG page (\(size.width) × \(size.height) samples).")
            }
            guard runner.hasTerrain, runner.usesBoundedExport, runner.problem == nil else {
                throw Failure(runner.problem ?? "Export lost the terrain layer")
            }
            let url = root.appending(path: "Smoketest.\(format.rawValue)")
            runner.destinationChosen(url)
            try await wait("Export \(format.rawValue)", timeout: .seconds(300)) { !runner.isRunning }
            guard case .finished(let files, _) = runner.phase, files.contains(url) else {
                throw Failure("Export \(format.rawValue) did not publish: \(runner.phase)")
            }
            let data = try Data(contentsOf: url)
            if format == .png {
                let image = try XCTUnwrap(NSBitmapImageRep(data: data))
                guard image.pixelsWide == 800, image.pixelsHigh == 1000,
                      data.starts(with: [137, 80, 78, 71, 13, 10, 26, 10]) else {
                    throw Failure("Invalid PNG or wrong dimensions")
                }
                runner.exportAgain()
            } else {
                let svg = String(decoding: data, as: UTF8.self)
                guard svg.contains("<svg"), svg.contains("<image"), svg.contains("<path"), svg.contains("</svg>") else {
                    throw Failure("SVG lacks raster relief or vector paths")
                }
                try capture(sheet, "export")
            }
            try log("Verified \(format.rawValue) export (\(data.count) bytes).")
        }
    }
}

extension Journey {
    /// The scripted model may only request its bundled playbook. All
    /// diagnostics and changes use the live document's native backend.
    func checkChat(_ document: MapDocument, skill: String) throws -> AgentChatModel {
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/\(skill)", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let args = JSONValue.object(["id": .string(skill)]).jsonText
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: args)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "smoke", name: "Scripted smoke", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        return AgentChatModel(backend: backend)
    }

    func captureCheck(_ chat: AgentChatModel, document: MapDocument, window: NSWindow, name: String) async throws {
        let mounted = document.chatModel
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Reload \(name)") { !mounted.loadingHistory }
        XCTAssertTrue(mounted.rows.contains { $0.kind == .skill && $0.text.hasPrefix(name + " v1") })
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, name)
    }

    func checkSurveyEstimates() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let survey = try engine.importVector(path: skillTasks.appending(path: "data/survey-reliability.geojson").path,
                                             name: "District survey")
        document.state.refresh(from: engine)
        document.state.selectedLayerIDs = [survey.id]
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1320, height: 1260))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        controller.showInspector(tab: .assistant)
        let original = try engine.projectJson(), revision = engine.revision(), undo = engine.canUndo()
        let chat = try checkChat(document, skill: "estimate-reliability")
        defer { chat.invalidate(closing: true) }
        chat.composer = "Which vacancy estimates need a warning under our survey’s published reliability rule?"
        chat.submitComposer()
        try await wait("Request the published margin rule") { chat.question != nil || !chat.busy }
        XCTAssertEqual(chat.question?.field, "survey-rule")
        chat.answer("Survey guide 2024 | percentage points | 90 | 90 | >= 5")
        try await wait("Confirm the published survey rule") { chat.question != nil || !chat.busy }
        let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "No survey rule confirmation")
        XCTAssertTrue(question.question.contains("Survey guide 2024"))
        AgentQuestionOptions(model: chat, question: question).choose("Confirm survey rule")
        try await wait("Reconcile six survey records") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed)
        let result = try XCTUnwrap(chat.rows.last?.text)
        for status in ["High uncertainty", "Reliable positive", "Observed zero", "Invalid denominator", "Missing", "Suppressed"] {
            XCTAssertTrue(result.contains(status + " · 1"), result)
        }
        XCTAssertFalse(chat.rows.contains { $0.text.contains("93171821") || $0.text.contains("do-not-disclose-this-row") })
        XCTAssertEqual(try engine.projectJson(), original)
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(engine.canUndo(), undo)
        try await captureCheck(chat, document: document, window: window, name: "estimate-reliability")
    }

    func diagnoseRivers(_ document: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let engine = document.engine
        let rivers = try XCTUnwrap(engine.listLayers().first { $0.name == "Rivers" })
        let id = rivers.id
        let undo = try XCTUnwrap(document.undoManager)
        controller.showInspector(tab: .assistant)
        try await Task.sleep(for: .milliseconds(250))
        let size = document.state.canvasSize
        let scale = engine.viewScaleDenominator(width: UInt32(size.width.rounded()), height: UInt32(size.height.rounded()))
        let maxScale = (scale * 1.25).rounded()
        let limited = try nativeEdit(document) {
            document.performEngineEdit("Limit river scale", onError: { XCTFail(String(describing: $0)) }) { engine in
                try engine.setLayerScaleRange(id: id, minScale: nil, maxScale: maxScale)
            }
        }
        guard limited else { throw Failure("Could not set a test river scale") }
        let canvas = try XCTUnwrap(controller.canvas)
        try await Task.sleep(for: .milliseconds(250))
        let before = engine.revision()
        let extent = engine.viewExtent()
        // Compact windows cover the canvas with the inspector. Dismiss it
        // before focusing the real viewport, then restore it for diagnosis.
        if controller.overlay != nil { controller.dismissOverlay() }
        guard window.makeFirstResponder(canvas.view), controller.allowsViewportCommand else {
            throw Failure("The map canvas did not accept focus for the river zoom")
        }
        try nativeEdit(document) { canvas.zoomOut(nil) }
        try await wait("Zoom beyond the visible river scale") { UInt64(document.state.revision) == before + 1 }
        XCTAssertNotEqual(engine.viewExtent(), extent)
        controller.showInspector(tab: .assistant)
        let original = try engine.projectJson()
        let chat = try checkChat(document, skill: "map-diagnostics")
        defer { chat.invalidate(closing: true) }
        chat.composer = "Where did the rivers go?"
        chat.submitComposer()
        try await wait("Explain the scale range") { chat.question != nil || !chat.busy }
        let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "No diagnosis")
        XCTAssertTrue(question.question.contains(id))
        XCTAssertTrue(question.question.contains("maximum 1:\(Int(maxScale))"), question.question)
        XCTAssertEqual(try engine.projectJson(), original)
        AgentQuestionOptions(model: chat, question: question).choose("Keep unchanged")
        try await wait("Decline the scale adjustment") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed)
        XCTAssertEqual(try engine.projectJson(), original)
        try await captureCheck(chat, document: document, window: window, name: "map-diagnostics")
        undo.undo()
        guard engine.revision() == before + 2, engine.viewExtent() == extent,
              engine.listLayers().first(where: { $0.id == id })?.maxScale == maxScale else {
            throw Failure("Undo did not restore only the test zoom at revision \(before + 2). Current revision \(engine.revision()).")
        }
        undo.undo()
        XCTAssertEqual(engine.revision(), before + 3)
        try await wait("Restore visible river range") { UInt64(document.state.revision) == before + 3 }
        let restored = try XCTUnwrap(engine.listLayers().first { $0.id == id })
        XCTAssertEqual(restored.minScale, rivers.minScale)
        XCTAssertEqual(restored.maxScale, rivers.maxScale)
    }
}

fileprivate extension Journey {
    func refreshClip() async throws {
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        let engine = document.engine
        func edit(_ name: String, _ action: () throws -> Void) throws {
            let changed = try nativeEdit(document) {
                document.performEngineEdit(name, changesSchema: true, onError: { XCTFail(String(describing: $0)) }) { _ in
                    try action()
                    return true
                }
            }
            guard changed else { throw Failure(name) }
        }
        func add(_ name: String, _ coordinates: String) throws -> String {
            let path = root.appending(path: name + ".geojson")
            let data = #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"A"},"geometry":{"type":"Polygon","coordinates":\#(coordinates)}}]}"#
            try data.write(to: path, atomically: true, encoding: .utf8)
            try edit("Add \(name)") { _ = try engine.importVector(path: path.path, name: name) }
            return try XCTUnwrap(engine.listLayers().first { $0.name == name }?.id)
        }
        func invoke(_ id: String, _ args: JSONValue) throws -> JSONValue {
            let raw = try engine.invoke(operationId: id, argumentsJson: args.jsonText,
                                        expectedRevision: engine.revision(), idempotencyKey: nil)
            guard case .success(_, let value, _) = Outcome.decode(raw) else { throw Failure("\(id) — \(raw.prefix(240))") }
            return value
        }
        let study = try add("Study area", "[[[0,0],[3,0],[3,2],[0,2],[0,0]]]")
        let mask = try add("Boundary mask", "[[[1,0],[4,1],[4,3],[1,3],[1,0]]]")
        let request = try JSONValue.parse(#"""
            {"source":"\#(study)","name":"Clipped study area","key_column":"code","keys":null,"replace":null,
             "process":{"processing_epsg":3857,"decimal_places":3,"operation":{"kind":"clip","other":{"layer":"\#(mask)","key_column":"code"}}}}
            """#)
        let report = try invoke("data.derived.preview", .object(["request": request]))
        try edit("Create clipped study area") { _ = try invoke("data.derived.apply", .object(["report": report])) }
        try edit("Update mask code") { try engine.setColumn(layerId: mask, name: "code", expr: "'B'") }
        let before = try JSONValue.parse(engine.derivedResults())
        XCTAssertEqual(before.arrayValue?.first?["stale"], .bool(true))
        document.state.selectedLayerIDs = [try XCTUnwrap(before.arrayValue?.first?["layer"]?.stringValue)]
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1320, height: 1260))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        controller.showInspector(tab: .assistant)
        let chat = try checkChat(document, skill: "derived-refresh")
        defer { chat.invalidate(closing: true) }
        let revision = engine.revision()
        chat.composer = "Which results need updating?"
        chat.submitComposer()
        try await wait("Review saved clip") { chat.question != nil || !chat.busy }
        let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing rerun")
        XCTAssertTrue(question.question.contains("Boundary mask") && question.question.contains("1 changed"), question.question)
        XCTAssertEqual(engine.revision(), revision)
        AgentQuestionOptions(model: chat, question: question).choose("Replace result")
        try await wait("Apply the reviewed clip") { !chat.busy }
        guard chat.stage == .completed, engine.revision() == revision + 1 else {
            let backend = NativeAgentChatBackend.product(document: document)
            let history = try? await backend.history(conversationID: chat.conversationID)
            let result = history?.events.last { $0.kind == .toolResult && $0.capabilityID == "data.derived.apply" }
            if let json = result?.payload?.json, case .failed(let message) = Outcome.decode(json) {
                throw Failure("Clip replacement failed: \(message.prefix(240))")
            }
            throw Failure(chat.rows.last?.text ?? "The reviewed clip did not advance the revision")
        }
        XCTAssertEqual(try JSONValue.parse(engine.derivedResults()).arrayValue?.first?["stale"], .bool(false))
        try await captureCheck(chat, document: document, window: window, name: "derived-refresh")
        let undo = try XCTUnwrap(document.undoManager)
        undo.undo()
        XCTAssertEqual(engine.revision(), revision + 2)
        XCTAssertEqual(try JSONValue.parse(engine.derivedResults()), before)
    }
}

fileprivate extension Journey {
    func compareDeliveredSources() async throws {
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        let ids = try nativeEdit(document) {
            let ids = try ["district-rates", "districts"].map { (name: String) in
                try document.engine.importVector(path: skillTasks.appending(path: "data/\(name).geojson").path, name: name).id
            }
            document.consumeNativeHistory()
            return ids
        }
        document.state.refresh(from: document.engine)
        document.state.selectedLayerIDs = Set(ids)
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1320, height: 1260))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        controller.showInspector(tab: .assistant)
        let chat = try checkChat(document, skill: "source-compatibility")
        defer { chat.invalidate(closing: true) }
        let before = try document.engine.projectJson()
        chat.composer = "Can I compare last year's district counts with these boundaries across the entire county?"
        chat.submitComposer()
        try await wait("Delivered layers") { chat.question != nil || !chat.busy }
        let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing source evidence")
        XCTAssertTrue(ids.allSatisfy { question.question.contains($0) })
        XCTAssertTrue(question.question.contains("Missing local provenance"))
        AgentQuestionOptions(model: chat, question: question).choose("District split")
        try await wait("Boundary change") { !chat.busy }
        XCTAssertTrue(chat.rows.contains { $0.text.contains("crosswalk") })
        XCTAssertEqual(try document.engine.projectJson(), before)
        try await captureCheck(chat, document: document, window: window, name: "source-compatibility")
    }

    func checkOffline() async throws {
        let study = try OfflineStudy(directory: root)
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        try document.read(from: study.package, ofType: "com.bettercartography.bcarto.project")
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1320, height: 1260))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        controller.showInspector(tab: .assistant)
        let chat = try checkChat(document, skill: "offline-review")
        defer { chat.invalidate(closing: true) }
        let original = try document.engine.projectJson()
        chat.composer = "Can I take this map offline?"
        chat.submitComposer()
        try await wait("Audit the reopened map") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed)
        let text = chat.rows.map(\.text).joined(separator: "\n")
        XCTAssertTrue(text.contains("Missing link linked-elevation.tif") && text.contains("Pinned source files 1"), text)
        XCTAssertTrue(text.contains("Limited coverage") && text.contains("visited tiles"))
        XCTAssertEqual(try document.engine.projectJson(), original)
        try await captureCheck(chat, document: document, window: window, name: "offline-review")
        let args = JSONValue.object(["width": .integer(192), "height": .integer(128)])
        let rendered = try document.engine.invoke(operationId: "render.png.render", argumentsJson: args.jsonText,
                                                   expectedRevision: nil, idempotencyKey: nil)
        guard case .success(_, let image, _) = Outcome.decode(rendered),
              image.stringValue?.hasPrefix("iVBORw0KGgo") == true else { throw Failure("Local-only preview failed") }
        try log("Verified local-only PNG with the pinned features visible and the missing elevation link hidden.")
    }
}

private extension Journey {
    func captureStudio(_ window: NSWindow, _ name: String) async throws {
        try await write(StudioWindowCapture.capture(window), name)
    }

    /// Exercise the real View menu through the responder chain. Capture the
    /// app's own frame, including the native toolbar, once the engine has
    /// returned the sample's current image. Never capture another window.
    func studioRoundTrip(_ document: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let revision = document.engine.revision()
        let selected = document.state.selectedLayerIDs
        let history = document.undoManager?.undoActionName
        let center = try XCTUnwrap(controller.catalogWorkspace?.mapCenter)
        try await focusForMenu(window)
        try await captureStudio(window, "studio-workbench")
        try menu("View", "Drawing Board")
        guard controller.studio.mode == .drawing && !controller.isLayersVisible else {
            throw Failure("Drawing Board did not focus the existing editor")
        }
        try await captureStudio(window, "studio-drawing-board")
        try menu("View", "Proof Room")
        try await wait("No current map preview in Proof Room") {
            guard let review = center.review else { return false }
            return find(review.view) { (view: NSImageView) in
                view.accessibilityLabel() == "Current map preview" && view.image != nil
            } != nil
        }
        try await captureStudio(window, "studio-map-review")
        try menu("View", "Workbench")
        guard controller.studio.mode == .workbench, center.review == nil, center.workspace == .map,
              document.engine.revision() == revision, document.state.selectedLayerIDs == selected,
              document.undoManager?.undoActionName == history else {
            throw Failure("Studio changed the sample's editor, history or selection")
        }
        try log("Studio returned from a real map preview to the same editor.")
    }
}
