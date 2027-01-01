// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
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

    /// ⌘↩ belongs to Map › Apply Assistant Proposal; in the catalog the
    /// Assistant tab and card are hidden, so neither the menu item nor its
    /// action may commit (or flip) the proposal.
    @Test func commandReturnCannotApplyAHiddenProposalFromTheCatalog() async throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let source = directory.appendingPathComponent("trail.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let document = MapDocument()
        defer { document.close() }
        document.importFile(at: source)
        let layer = try #require(document.engine.listLayers().first?.id)
        let revision = document.engine.revision()
        let arguments: JSONValue = .object(["operation_id": .string("52-hidden"), "title": .string("Fade trail"),
            "rationale": .string("Test."), "base_revision": .number(Double(revision)),
            "steps": .array([.object(["operation": .string("layer.opacity.set"), "arguments": .object(["layer_id": .string(layer), "opacity": .number(0.5)])])])])
        let outcome = Outcome.decode(try document.engine.invoke(operationId: "agent.proposal.begin", argumentsJson: arguments.jsonText, expectedRevision: revision, idempotencyKey: nil))
        #expect(outcome.tag == "success")
        let proposal = document.proposalModel
        proposal.accept(AgentToolCompletion(key: .init(runID: UUID(), index: 1), operationID: "agent.proposal.begin",
                                            arguments: arguments, expectedRevision: revision, outcome: outcome))
        let deadline = Date().addingTimeInterval(15)
        while proposal.isBusy, Date() < deadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(proposal.canApply)
        let suite = "52-proposal-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let window = try #require(controller.window)
        window.makeFirstResponder(controller.canvas?.view)
        let apply = NSMenuItem(title: "Apply", action: #selector(MapWindowController.applyAssistantProposal(_:)), keyEquivalent: "\r")
        let compare = NSMenuItem(title: "Compare", action: #selector(MapWindowController.toggleAssistantComparison(_:)), keyEquivalent: "'")
        #expect(controller.validateMenuItem(apply))

        controller.showCatalog()
        // Not a text field: the responder the reviewer's scenario lands on.
        window.makeFirstResponder(window)
        #expect(!(window.firstResponder is NSText))
        #expect(!controller.acceptsAssistantProposalShortcut)
        #expect(!controller.validateMenuItem(apply) && !controller.validateMenuItem(compare))
        let showing = proposal.showingAfter
        controller.applyAssistantProposal(nil); controller.toggleAssistantComparison(nil)
        try await Task.sleep(for: .milliseconds(50))
        #expect(document.engine.revision() == revision && proposal.hasProposal && !proposal.hasAppliedCard)
        #expect(proposal.showingAfter == showing)
        #expect(document.engine.listLayers().first { $0.id == layer }?.opacity == 1)

        controller.showMap()
        #expect(controller.validateMenuItem(apply))
        await proposal.discard()
    }

    /// The acquisition plan is the catalog's inspector: showing the catalog
    /// reveals a collapsed inspector (docked when wide, the overlay when
    /// compact) and the map restores it, saving nothing. A layout pass while
    /// the plan is shown never marks a hidden tab presented, and View › Style
    /// leaves the catalog first.
    @Test func catalogRevealsThePlanInspectorWithoutSavingIt() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let suite = "52-inspector-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let window = try #require(controller.window)
        let inspector = try #require(controller.inspector)
        window.setFrame(NSRect(x: 0, y: 0, width: 1280, height: 800), display: false)
        controller.applyShellLayout()
        if controller.layoutState.inspectorDocked { controller.toggleInspector(nil) }
        #expect(!controller.layoutState.inspectorDocked && !controller.shellPreferences.inspectorRequested)
        let saved = defaults.dictionaryRepresentation()[MapShellPreferencesStore.key] as? Data

        controller.showCatalog()
        #expect(controller.layoutState.inspectorDocked)
        let plan = try #require(controller.catalogWorkspace?.plan)
        #expect(plan.view.isDescendant(of: inspector.view) && inspector.view.window === window)
        #expect(!controller.shellPreferences.inspectorRequested)
        // A resize re-runs the layout: the hidden tabs stay unpresented.
        window.setFrame(NSRect(x: 0, y: 0, width: 1200, height: 800), display: false)
        controller.applyShellLayout()
        #expect(inspector.presentedTabs.isEmpty)
        // Hiding the plan in the catalog is not saved either.
        controller.toggleInspector(nil)
        #expect(!controller.layoutState.inspectorDocked && !controller.shellPreferences.inspectorRequested)
        controller.toggleInspector(nil)
        #expect(controller.layoutState.inspectorDocked)

        controller.showMap()
        #expect(!controller.layoutState.inspectorDocked)
        #expect(defaults.dictionaryRepresentation()[MapShellPreferencesStore.key] as? Data == saved)

        // Compact: show results without an obstruction. Plan opens the temporary inspector.
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        controller.applyShellLayout()
        #expect(controller.overlay == nil)
        controller.showCatalog()
        #expect(controller.overlay == nil)
        controller.presentCatalogInspector()
        #expect(controller.overlay == .inspector && inspector.presentedTabs.isEmpty)
        controller.showMap()
        #expect(controller.overlay == nil)

        // View › Style from the catalog shows the map's Style tab.
        controller.showCatalog()
        controller.showStyle(nil)
        #expect(!controller.isCatalogVisible && inspector.selectedTab == .style)
        #expect(inspector.presentedTabs == [.style])
    }

    /// Like every shell transition, the catalog refuses to hide an
    /// unfinished field; once it is shown, the hidden layer list is not
    /// presented, so nothing in it can commit implicitly.
    @Test func catalogRefusesToHideAPendingField() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let suite = "52-pending-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let window = try #require(controller.window)
        window.setFrame(NSRect(x: 0, y: 0, width: 1280, height: 800), display: false)
        controller.applyShellLayout()
        let layers = try #require(controller.layersContext)
        let sidebar = try #require(controller.catalogWorkspace?.sidebar)
        #expect(controller.layoutState.sidebarDocked && layers.isPresented)

        // A pending layer rename: the switch is refused, with the usual words.
        let rename = UUID()
        layers.setPending(rename, true)
        controller.toggleCatalog(nil)
        #expect(!controller.isCatalogVisible && sidebar.workspace == .map)
        #expect(sidebar.segmentedControl.selectedSegment == 0)
        #expect(controller.transitionRefusal?.contains("Layers") == true)
        #expect(layers.isPresented)
        layers.setPending(rename, false)

        // Nothing pending: the catalog opens and the hidden list is unpresented.
        controller.showCatalog()
        #expect(controller.isCatalogVisible && controller.transitionRefusal == nil)
        #expect(!layers.isPresented && layers.suppressesImplicitCommit)
        controller.applyShellLayout()
        #expect(!layers.isPresented)
        controller.showMap()
        #expect(layers.isPresented)
    }

    /// ⌘K "Find …" on a window whose catalog was never opened (#777): the
    /// catalog shows the submitted query and its chips, the dataset index is
    /// filled even though the query superseded the first search, the draft
    /// is cleared and the assistant is never invoked.
    @Test func composerFindOpensTheCatalogWithTheQueryAndFillsTheIndex() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let suite = "777-find-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let model = try #require(controller.catalogWorkspace?.model)
        model.interpreter = nil
        let chat = document.chatModel
        let rows = chat.rows
        for draft in ["Find my saved station collection", "Find my paused download",
                      "Find editable trails", "Add data: editable trails",
                      "Find public hiking trails here", "Get public hiking trails here",
                      "Find editable USFS trails", "Get public editable USFS trails", "Find editable OSM trails",
                      "Find streamflow in this watershed last month", "Add data: streamflow last month in this watershed",
                      "Find county population map", "Find county population with uncertainty",
                      "Find public saved stations", "Find public download status",
                      "Get public saved stations", "Get public paused transfers",
                      "Find a downloadable version of this layer",
                      "Add data: a downloadable version of this layer",
                      "Get public building outlines in this district",
                      "Search public catalogs for my saved stations"] {
            chat.composer = draft
            #expect(controller.composerPresentation.catalogQuery(chat) == nil)
            #expect(!controller.composerPresentation.submitCatalogRoute(chat))
            #expect(!controller.isCatalogVisible && chat.composer == draft && chat.rows == rows)
        }
        for name in ["USFS trails", "OSM trails", "“public hiking trails”"] {
            chat.composer = "Find " + name
            #expect(controller.composerPresentation.catalogQuery(chat) == name)
        }
        chat.composer = "Find streamflow"
        #expect(controller.composerPresentation.catalogQuery(chat) == "streamflow")
        chat.composer = "Find rivers and lakes…"
        #expect(controller.composerPresentation.catalogQuery(chat) == "rivers and lakes")
        #expect(controller.composerPresentation.submitCatalogRoute(chat))
        #expect(controller.isCatalogVisible)
        #expect(chat.composer.isEmpty && !chat.busy && chat.rows == rows)
        #expect(model.query == "rivers and lakes")
        #expect(model.interpretation?.query == "rivers and lakes" && model.interpretation?.source == .keywords)
        await model.settleInterpretation()
        #expect(model.categoryWords == "rivers lakes")
        #expect(model.page?.text.contains("rivers") == true)
        // The sidebar's Overture section and the Data chip's choices.
        #expect(!model.overtureProducts.isEmpty)
        #expect(model.overtureProducts.contains { $0.product == "places" })
        #expect(model.searchError == nil)
        controller.showMap()

        // An ordinary request is not a catalog route: it goes to the assistant.
        chat.composer = "Make this river's stroke thinner"
        #expect(controller.composerPresentation.catalogQuery(chat) == nil)
        #expect(!controller.composerPresentation.submitCatalogRoute(chat))
        #expect(chat.composer == "Make this river's stroke thinner")
        chat.composer = ""
    }

    /// A refused switch (an unfinished field) keeps the ⌘K draft and sends
    /// no query: pending drafts are preserved.
    @Test func composerFindKeepsTheDraftWhenTheCatalogIsRefused() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let suite = "777-refused-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let layers = try #require(controller.layersContext)
        let model = try #require(controller.catalogWorkspace?.model)
        let chat = document.chatModel
        let rename = UUID()
        layers.setPending(rename, true)
        chat.composer = "Find rivers"
        #expect(controller.composerPresentation.submitCatalogRoute(chat))
        #expect(!controller.isCatalogVisible)
        #expect(controller.transitionRefusal?.contains("Layers") == true)
        #expect(chat.composer == "Find rivers" && !chat.busy)
        #expect(model.query.isEmpty && model.interpretation == nil)
        #expect(!controller.showCatalog(query: "rivers"))
        layers.setPending(rename, false)
        chat.composer = ""
    }
}
