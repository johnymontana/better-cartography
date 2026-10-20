// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Foundation
import Testing

/// The Catalog workspace switch in a real (never shown) map window (#52, D4).
@MainActor @Suite(.serialized)
struct CatalogShellTests {
    @Test func catalogSwitchKeepsSelectionTabsAndLayersAttached() async throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let source = directory.appendingPathComponent("river.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let document = MapDocument()
        defer { document.close() }
        document.importFile(at: source)
        let layer = try #require(document.engine.listLayers().first?.id)
        document.state.selectedLayerIDs = [layer]
        let suite = "52-catalog-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let window = try #require(controller.window)
        #expect(!window.isVisible)
        let workspace = try #require(controller.catalogWorkspace)
        let sidebar = try #require(workspace.sidebar), center = try #require(workspace.mapCenter)
        let inspector = try #require(controller.inspector)
        let canvas = try #require(controller.canvas?.view)
        let revision = document.engine.revision()
        let saved = defaults.dictionaryRepresentation()[MapShellPreferencesStore.key] as? Data

        #expect(!controller.isCatalogVisible)
        controller.toggleCatalog(nil)
        #expect(controller.isCatalogVisible)
        #expect(document.state.selectedLayerIDs == [layer])
        #expect(sidebar.workspace == .catalog && center.workspace == .catalog)
        #expect(sidebar.layerList.view.superview != nil && sidebar.layerList.view.isHidden)
        #expect(sidebar.view.window === window)
        #expect(sidebar.segmentedControl.selectedSegment == 1)
        #expect(sidebar.segmentedControl.accessibilityLabel() == "Sidebar workspace")
        // The canvas is hidden in place, never reparented.
        #expect(canvas.window === window && canvas.isHiddenOrHasHiddenAncestor)
        #expect(!workspace.center.view.isHidden)
        #expect(inspector.workspaceOverride === workspace.plan)
        #expect(inspector.hosts.values.allSatisfy { $0.view.isHidden && $0.view.isAccessibilityHidden() })
        #expect(workspace.plan.view.isDescendant(of: inspector.view))
        #expect(!controller.composerPresentation.isPresented)

        // Escape never leaves the catalog (D2).
        controller.cancelOperation(nil)
        #expect(controller.isCatalogVisible)

        // The menu item reflects the workspace; Ask Assistant waits for the map.
        let toggle = NSMenuItem(title: "Catalog", action: #selector(MapWindowController.toggleCatalog(_:)), keyEquivalent: "")
        _ = controller.validateMenuItem(toggle)
        #expect(toggle.state == .on)
        let ask = NSMenuItem(title: "Ask", action: #selector(MapWindowController.askAssistant(_:)), keyEquivalent: "")
        #expect(!controller.validateMenuItem(ask))

        // Browsing and planning commit nothing.
        await workspace.model.settle()
        workspace.model.select("overture.buildings")
        await workspace.model.settle()
        #expect(workspace.model.plan != nil)
        #expect(document.engine.revision() == revision)

        controller.toggleCatalog(nil)
        #expect(!controller.isCatalogVisible)
        #expect(document.state.selectedLayerIDs == [layer])
        #expect(!sidebar.layerList.view.isHidden && !canvas.isHiddenOrHasHiddenAncestor)
        #expect(inspector.workspaceOverride == nil)
        let selected = try #require(inspector.hosts[inspector.selectedTab])
        #expect(!selected.view.isHidden)
        #expect(inspector.hosts.filter { !$0.value.view.isHidden }.count == 1)
        #expect(workspace.plan.view.superview == nil)
        // Switching is not saved with the shell preferences.
        #expect(defaults.dictionaryRepresentation()[MapShellPreferencesStore.key] as? Data == saved)
        // Search state survives the switch.
        controller.showCatalog()
        #expect(workspace.model.selectedDatasetId == "overture.buildings")
        controller.showMap()
    }

    @Test func addDataToolbarItemTogglesTheWorkspace() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let suite = "52-toolbar-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let controller = MapWindowController(document: document, preferences: defaults)
        let toolbar = try #require(controller.window?.toolbar)
        #expect(controller.toolbarAllowedItemIdentifiers(toolbar).contains(MapWindowController.addDataToolbar))
        let item = try #require(toolbar.items.first { $0.itemIdentifier == MapWindowController.addDataToolbar })
        #expect(item.label == "Add Data")
        let button = try #require(item.view as? NSButton)
        button.performClick(nil)
        #expect(controller.isCatalogVisible && item.label == "Show Map")
        button.performClick(nil)
        #expect(!controller.isCatalogVisible && item.label == "Add Data")
    }
}
