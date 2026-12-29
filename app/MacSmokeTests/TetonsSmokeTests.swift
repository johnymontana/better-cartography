// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import MetalKit
import SwiftUI
import XCTest
@testable import BetterCartography

/// An application-hosted test. No external process gets permission to inspect
/// the screen, send keystrokes or manipulate somebody else's document.
final class TetonsSmokeTests: XCTestCase {
    @MainActor
    func testWelcomeToExport() async throws {
        // Only the app-hosted test sees the generated application's type declarations.
        let types = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "UTExportedTypeDeclarations") as? [[String: Any]])
        for identifier in ["com.bettercartography.layout-page", "com.bettercartography.layout-symbol"] {
            let type = try XCTUnwrap(types.first { $0["UTTypeIdentifier"] as? String == identifier }, identifier)
            let parents = try XCTUnwrap(type["UTTypeConformsTo"] as? [String], identifier)
            XCTAssertTrue(parents.contains("public.data"), identifier)
        }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let journey = Journey(root: URL(fileURLWithPath: path, isDirectory: true))
        do {
            try await journey.run()
        } catch {
            try journey.log("Failed: \(error)")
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

    func menu(_ menu: String, _ title: String) throws {
        let submenu = try XCTUnwrap(NSApp.mainMenu?.item(withTitle: menu)?.submenu)
        submenu.update()
        let item = try XCTUnwrap(submenu.item(withTitle: title))
        let action = try XCTUnwrap(item.action)
        guard item.isEnabled, NSApp.sendAction(action, to: item.target, from: item) else {
            throw Failure("Menu action unavailable: \(menu) → \(title)")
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

    /// The same Add Source draft as the sidebar, backed by a loopback
    /// service. Never touch the Mac account's real saved references.
    func inspectSource(_ sample: MapDocument, model: CatalogSearchModel, window: NSWindow) async throws {
        let config = try XCTUnwrap(ProcessInfo.processInfo.environment["CARTO_CONFIG_DIR"])
        guard URL(fileURLWithPath: config).standardizedFileURL.path == root.appending(path: "source-test").standardizedFileURL.path else {
            throw Failure("Add Source needs the isolated smoke configuration")
        }
        let address = try String(contentsOf: root.appending(path: "ogc-address"), encoding: .utf8)
        guard address.hasPrefix("http://127.0.0.1:") else { throw Failure("Expected loopback address") }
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
        }
    }

    /// Never touch a developer's Keychain or send a key to a network in smoke.
    private struct SmokeStore: CatalogSecretStore {
        let profile = CatalogConnectionProfile(profileId: "qa-account", providerProfile: "fixture",
                                                destinationHost: "127.0.0.1:9")
        func profiles() throws -> [CatalogConnectionProfile] { [profile] }
        func secret(profileId: String) throws -> String? { "synthetic-local-fixture" }
        func save(_ profile: CatalogConnectionProfile, secret: String) throws { throw Failure("Unexpected key write") }
        func remove(profileId: String) throws { throw Failure("Unexpected key deletion") }
    }

    private func inspectConnections(_ sample: MapDocument, _ window: NSWindow) async throws {
        let store = SmokeStore()
        let connections = CatalogConnections(store: store)
        await connections.primeOnce(engine: sample.engine)
        defer { _ = try? sample.engine.removeCatalogCredential(profileId: store.profile.profileId) }
        try connections.test(store.profile, engine: sample.engine)
        let root = CatalogConnectionsSheet(engine: sample.engine, plan: nil, connections: connections)
        let sheet = NSWindow(contentViewController: NSHostingController(rootView: root))
        window.beginSheet(sheet, completionHandler: nil)
        try await wait("Connections sheet was not displayed") { sheet.isVisible }
        try await Task.sleep(for: .milliseconds(250))
        try capture(sheet, "catalog-connections")
        window.endSheet(sheet)
        try await wait("Connections sheet did not close") { window.attachedSheet == nil }
    }

    /// Exercise the isolated cache through the visible sheet. This replay
    /// has no authority to use a real account or contact a portal.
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
        XCTAssertEqual(engine.revision(), before)
        model.showingDirectory = false
        try await wait("Close public catalogs") { window.attachedSheet == nil }
    }

    func run() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate, NSDocumentController.shared.documents.isEmpty else {
            throw Failure("Expected a clean, isolated application host")
        }
        guard CanvasGPU.queue != nil else { throw Failure("No Metal device or command queue") }
        NSApp.activate()
        try log("Application launched. Opening the bundled sample.")
        try menu("Window", "Welcome")
        let welcome = try XCTUnwrap(NSApp.windows.first { $0.windowController is WelcomeWindowController })
        try capture(welcome, "welcome")
        let content = try XCTUnwrap(welcome.contentView)
        let button = try XCTUnwrap(find(content) { (button: NSButton) in button.title == "Open Sample" })
        guard button.isEnabled else { throw Failure("Open Sample is disabled") }
        button.performClick(nil)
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
        try await rendered(sample, "sample", terrainIDs: [relief.id])
        try await projectionSkill(sample, controller: controller, window: window)

        // Inspect a real bundled product with no live provider contact.
        let beforeRegistry = sample.engine.revision()
        // Leave room for the sidebar, detail and plan in the capture.
        let healthFrame = window.frame
        window.setContentSize(NSSize(width: 1440, height: 960))
        controller.showCatalog()
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        let product = "overture.buildings"
        catalog.select(product)
        try await wait("Catalog source details") { catalog.descriptor?.id == product && catalog.plan != nil }
        let health = try CatalogRegistryReview.decode(sample.engine.catalogRegistryStatus(datasetId: product))
        XCTAssertEqual(health.active.identity.product, product)
        XCTAssertEqual(sample.engine.revision(), beforeRegistry)
        let details = try XCTUnwrap(controller.catalogWorkspace?.center.view)
        do {
            try await wait("Source Health did not expose Check for Updates", timeout: .seconds(30)) {
                details.layoutSubtreeIfNeeded()
                return hasHealthButton(in: details, window: window)
            }
        } catch {
            try capture(window, "catalog-health-failure")
            throw error
        }
        try capture(window, "catalog-health")
        controller.showMap()
        window.setFrame(healthFrame, display: true)

        // #1140, board 04. The mounted workspace interprets without a model.
        catalog.interpreter = nil
        let beforeSearch = sample.engine.revision()
        // Leave room for the sidebar, detail and plan in the capture.
        let searchFrame = window.frame
        window.setContentSize(NSSize(width: 1440, height: 960))
        XCTAssertTrue(controller.showCatalog(query: "1 m DEM"))
        await catalog.settleInterpretation()
        let first = try XCTUnwrap(catalog.visibleHits.first)
        XCTAssertEqual(first.datasetId, "usgs.3dep-1m")
        XCTAssertEqual(first.listing, "blocked")
        catalog.select(first.datasetId)
        await catalog.settle()
        XCTAssertEqual(catalog.plan?.acquirable, false)
        XCTAssertEqual(sample.engine.revision(), beforeSearch)
        try await Task.sleep(for: .milliseconds(500))
        try capture(window, "catalog-search")
        try await inspectSource(sample, model: catalog, window: window)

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
        try await inspectDirectory(sample, model: catalog, window: window)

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
        catalog.select(landCover)
        await catalog.settle()
        XCTAssertEqual(catalog.descriptor?.id, landCover)
        XCTAssertEqual(sample.engine.revision(), beforeSearch)
        try await Task.sleep(for: .milliseconds(500))
        try capture(window, "catalog-worldcover")
        controller.showMap()
        window.setFrame(searchFrame, display: true)
        try await inspectConnections(sample, window)

        // Run and Add are the bound actions of the visible surface recipe.
        sample.state.selectedLayerIDs = [relief.id]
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
        let (opened, alreadyOpen) = try await manager.openDocument(withContentsOf: url, display: true)
        let reopened = try XCTUnwrap(opened as? MapDocument)
        defer { reopened.close() }
        guard !alreadyOpen, reopened !== sample, reopened.engine.documentId() == identity,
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
        savedWindow.setFrame(libraryFrame, display: true)
        savedController.showMap()
        // The library resize schedules a new terrain preview. Wait for that
        // final frame at the restored size before allocating the export tiles.
        try await rendered(reopened, "reopened", terrainIDs: [relief.id, derived.id])
        try await export(reopened)
        try log("Verified PNG and SVG exports.")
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

    /// Exercise the signed app resources and native history through a scripted
    /// SDK provider. The mounted inspector then reads the same stored receipt
    /// using its regular backend, without a second generation or model install.
    func projectionSkill(_ document: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let revision = document.engine.revision()
        let canUndo = document.engine.canUndo()
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let skill = try library.read(id: "projection-selection").identity
        let expected = "\(skill.id) v\(skill.version) · \(skill.sha256)"
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/projection", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"projection-selection"}"#)]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Read the projection guidance. No edit made.","outcome":"done"}"#)])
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
        controller.showAssistant(nil)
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
        controller.showStyle(nil)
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

}

@MainActor
enum SmokeCanvas {
    /// Queue the copy behind Skia's writes, before the drawable is presented.
    /// Only the smoke host can access the app's own drawable.
    static func image(_ texture: any MTLTexture, on queue: any MTLCommandQueue,
                      requiredFills: Set<UInt32> = []) throws -> NSBitmapImageRep {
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
        if requiredFills.isEmpty {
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
    func export(_ document: MapDocument) async throws {
        let window = try XCTUnwrap(document.windowForSheet)
        try menu("File", "Export…")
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
