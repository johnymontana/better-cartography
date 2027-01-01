// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import Testing

@MainActor @Suite(.serialized)
struct MapShellTests {
    @Test func thresholdsRequestedVisibilityAndIndependentDraftOwners() {
        func state(_ width: CGFloat, inspector: Bool = true, sidebar: Bool = true,
                   inspectorDraft: Bool = false, sidebarDraft: Bool = false) -> MapShellLayout.State {
            MapShellLayout.resolve(windowWidth: width, inspectorRequested: inspector, sidebarRequested: sidebar,
                                   pendingInspectorEdit: inspectorDraft, pendingSidebarEdit: sidebarDraft)
        }
        #expect(state(899) == .init(inspectorDocked: false, sidebarDocked: false))
        #expect(state(900) == .init(inspectorDocked: false, sidebarDocked: true))
        #expect(state(1099) == .init(inspectorDocked: false, sidebarDocked: true))
        #expect(state(1100) == .init(inspectorDocked: true, sidebarDocked: true))
        #expect(state(1280, inspector: false, sidebar: false) == .init(inspectorDocked: false, sidebarDocked: false))
        #expect(state(800, inspectorDraft: true) == .init(inspectorDocked: true, sidebarDocked: false))
        #expect(state(800, sidebarDraft: true) == .init(inspectorDocked: false, sidebarDocked: true))
        #expect(state(800, inspector: false, sidebar: false, inspectorDraft: true, sidebarDraft: true)
                == .init(inspectorDocked: true, sidebarDocked: true))
    }

    @Test func preferenceValidationAndWindowsTakeIndependentCopies() throws {
        #expect(MapShellPreferences.decode(Data("broken".utf8)) == MapShellPreferences())
        var unknown = MapShellPreferences(); unknown.version = 2
        #expect(MapShellPreferences.decode(try JSONEncoder().encode(unknown)) == MapShellPreferences())
        var large = MapShellPreferences(); large.sidebarWidth = .infinity
        large.inspectorWidth = 100_000; large.tableHeight = -10
        let bounded = large.bounded(contentSize: NSSize(width: 800, height: 450))
        #expect(bounded.sidebarWidth == 250 && bounded.inspectorWidth == 480 && bounded.tableHeight == 160)
        let defaults = try #require(UserDefaults(suiteName: "726-\(UUID().uuidString)"))
        let store = MapShellPreferencesStore(defaults: defaults)
        var first = store.load(); let second = store.load()
        first.tab = .assistant; first.inspectorWidth = 350; store.save(first)
        #expect(second.tab == .style && second.inspectorWidth == 310)
        #expect(store.load().tab == .assistant && store.load().inspectorWidth == 350)
        defaults.removeObject(forKey: MapShellPreferencesStore.key)
    }

    @Test func olderWindowsKeepTheirDocksWithoutRestoringAnotherEditor() throws {
        _ = NSApplication.shared
        let domain = "studio-upgrade-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: domain))
        defer { defaults.removePersistentDomain(forName: domain) }
        let store = MapShellPreferencesStore(defaults: defaults)
        #expect(store.load() == MapShellPreferences())
        let prior = Data(#"{"version":1,"tab":"assistant","sidebarRequested":false,"inspectorRequested":true,"sidebarWidth":260,"inspectorWidth":335,"tableHeight":195}"#.utf8)
        defaults.set(prior, forKey: "MapShell.preferences.v1")
        defaults.set(false, forKey: LayoutWorkspacePreference.key)
        let first = MapDocument(), second = MapDocument()
        defer { first.close(); second.close() }
        let original = try first.engine.projectJson()
        let a = MapWindowController(document: first, preferences: defaults)
        first.addWindowController(a)
        let b = MapWindowController(document: second, preferences: defaults)
        second.addWindowController(b)
        #expect(a.studio.mode == .workbench && b.studio.mode == .workbench)
        #expect(a.inspector?.selectedTab == .assistant && MapInspectorTab.assistant.title == "Chat")
        #expect(!a.shellPreferences.sidebarRequested && a.shellPreferences.inspectorRequested)
        #expect(a.shellPreferences.sidebarWidth == 260 && a.shellPreferences.inspectorWidth == 335)
        #expect(a.shellPreferences.tableHeight == 195 && a.shellPreferences == b.shellPreferences)
        #expect(!a.responds(to: NSSelectorFromString("toggleAgentChat:")))
        #expect(a.switchStudio(to: .drawing))
        #expect(a.switchStudio(to: .proof))
        #expect(a.switchStudio(to: .workbench))
        a.showInspector(tab: .data)
        #expect(b.inspector?.selectedTab == .assistant && b.studio.mode == .workbench)
        #expect(!LayoutWorkspacePreference.storedValue(defaults))
        #expect(try first.engine.projectJson() == original)
        #expect(!first.isDocumentEdited && !second.isDocumentEdited)
        let reopened = MapDocument()
        defer { reopened.close() }
        let next = MapWindowController(document: reopened, preferences: defaults)
        reopened.addWindowController(next)
        #expect(next.studio.mode == .workbench && next.inspector?.selectedTab == .data)
        #expect(!next.shellPreferences.sidebarRequested)
    }

    @Test func damagedOrMissingFieldsDoNotDiscardOtherWindowChoices() {
        let prior = Data(#"{"version":1,"tab":"unknown","sidebarRequested":false,"sidebarWidth":"bad","inspectorWidth":999,"tableHeight":180}"#.utf8)
        let restored = MapShellPreferences.decode(prior)
        #expect(restored.tab == .style && !restored.sidebarRequested && restored.inspectorRequested)
        #expect(restored.sidebarWidth == 250 && restored.inspectorWidth == 480 && restored.tableHeight == 180)
        #expect(MapShellPreferences.decode(Data(#"{"tab":"data"}"#.utf8)) == MapShellPreferences())
    }

    private func fixture(document suppliedDocument: MapDocument? = nil) throws -> (MapDocument, String, URL) {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let source = directory.appendingPathComponent("river.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let document = suppliedDocument ?? MapDocument()
        let manager = try #require(document.undoManager); manager.groupsByEvent = false
        manager.beginUndoGrouping(); document.importFile(at: source); manager.endUndoGrouping()
        let id = try #require(document.engine.listLayers().first?.id)
        document.state.selectedLayerIDs = [id]
        return (document, id, directory)
    }
    private func texts(_ view: NSView) -> [NSTextView] {
        (view as? NSTextView).map { [$0] } ?? view.subviews.flatMap(texts)
    }
    private func nativePane(_ item: NSSplitViewItem, in split: NSSplitView) throws -> NSView {
        try #require(split.subviews.first {
            item.viewController.view === $0 || item.viewController.view.isDescendant(of: $0)
        })
    }
    private func settle(_ view: NSView) async throws {
        for _ in 0..<4 { view.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
    }
    private func type(_ value: String, into text: NSTextView) {
        let manager = text.undoManager
        manager?.groupsByEvent = false
        let ownsGroup = manager?.groupingLevel == 0
        if ownsGroup { manager?.beginUndoGrouping() }
        text.insertText(value, replacementRange: NSRange(location: 0, length: text.string.utf16.count))
        text.breakUndoCoalescing()
        if ownsGroup { manager?.endUndoGrouping() }
    }

    private func rasterFixture(fieldName: String) async throws
        -> (RasterStylePendingProbeDocument, String, URL, URL, MapWindowController, NSView) {
        _ = NSApplication.shared
        let document = RasterStylePendingProbeDocument()
        let (_, _, directory) = try fixture(document: document)
        let source = directory.appendingPathComponent("rgb.tif")
        let export = try document.engine.prepareRasterExport(options: RasterExportOptions(
            format: .tiff(compression: .none), size: .pixels(width: 16, height: 16, dpi: 72),
            bits: 8, background: nil, worldFile: false, extent: nil))
        _ = try export.run(path: source.path, listener: nil)
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping(); document.importFile(at: source); manager.endUndoGrouping()
        let raster = try #require(document.state.layers.first { $0.kind == "raster" })
        document.state.selectedLayerIDs = [raster.id]
        if fieldName == "Min" || fieldName == "Max" {
            var singleBand = try document.engine.rasterStyle(layerId: raster.id)
            singleBand.bands = .singleBand(band: 1, ramp: .named(name: "viridis"), min: nil, max: nil, interpolate: true)
            let prepared = try document.engine.prepareRasterStyle(layerId: raster.id, style: singleBand)
            manager.beginUndoGrouping()
            document.performEngineEdit("Fixture single-band style") { engine in
                try engine.applyPreparedRasterStyle(layerId: raster.id, prepared: prepared)
            }
            manager.endUndoGrouping()
        }
        let package = directory.appendingPathComponent("raster-pending.bcarto")
        document.fileType = "com.bettercartography.bcarto.project"
        try await saveRasterFixture(document, to: package)
        #expect(!document.isDocumentEdited && !document.hasUnautosavedChanges)
        let defaults = try #require(UserDefaults(suiteName: "726-\(UUID().uuidString)"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let view = try #require(controller.inspector?.hosts[.style]).view
        controller.window?.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        controller.applyShellLayout(); controller.showInspector(tab: .style)
        try await settle(view)
        manager.groupsByEvent = true
        return (document, raster.id, directory, package, controller, view)
    }

    private func saveRasterFixture(_ document: MapDocument, to package: URL) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
    }

    @Test func rejectedRasterDraftSurvivesRemovalAndRemainsDiscardable() async throws {
        let (document, layer, directory, _, host, view) = try await rasterFixture(fieldName: "Min")
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let manager = try #require(document.undoManager)
        let inspector = try #require(host.inspector)
        for (label, value) in [("Min", "12"), ("Max", "1")] {
            let field = try #require(texts(view).first { $0.accessibilityLabel() == label })
            #expect(field.window?.makeFirstResponder(field) == true)
            type(value, into: field)
            _ = field.delegate?.textView?(field, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        }
        try await settle(view)
        #expect(document.terrainEdits.hasPendingEdits)
        host.preparePanelFocusMove()
        manager.beginUndoGrouping()
        document.deleteLayers([layer])
        manager.endUndoGrouping()
        try await settle(view)
        #expect(!document.state.layers.contains { $0.id == layer })
        #expect(inspector.hasPendingEdits)
        #expect(texts(view).contains { $0.accessibilityLabel() == "Max" && $0.string == "1" })
        document.terrainEdits.cancelAll()
        try await settle(view)
        #expect(!inspector.hasPendingEdits)
        #expect(!document.terrainEdits.hasPendingEdits)
    }

    @Test(arguments: ["Gamma", "Black point", "White point", "Min", "Max"], [false, true])
    func actualAcceptedRasterFieldRemainsOwnedForImmediateSaveAndClose(
        fieldName: String, waitForPreparation: Bool
    ) async throws {
        let (document, layer, directory, package, controller, view) = try await rasterFixture(fieldName: fieldName)
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let original = try Data(contentsOf: package.appendingPathComponent("project.json"))
        let baseline = try document.engine.rasterStyle(layerId: layer)
        let revision = document.engine.revision()
        let field = try #require(texts(view).first { $0.accessibilityLabel() == fieldName })
        let delegate = try #require(field.delegate)
        let value = switch fieldName {
        case "Gamma": "2.2"
        case "Black point": "16"
        case "White point": "240"
        case "Min": "0"
        default: "500"
        }
        var reachedPreparation = false
        var releasePreparation: CheckedContinuation<Void, Never>?
        RasterStyleLifecycleTestHooks.afterPrepare = {
            reachedPreparation = true
            await withCheckedContinuation { releasePreparation = $0 }
        }
        defer {
            RasterStyleLifecycleTestHooks.afterPrepare = nil
            releasePreparation?.resume()
        }
        #expect(field.window?.makeFirstResponder(field) == true)
        type(value, into: field)
        _ = delegate.textView?(field, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        if waitForPreparation {
            for _ in 0..<200 {
                if reachedPreparation { break }
                try await Task.sleep(for: .milliseconds(10))
            }
            #expect(reachedPreparation, "The hook holds the TRUE engine metadata result before admission")
        }
        // The immediate case reaches both real entry points before any yield
        // after Return; the other case reaches them while true metadata is held.
        var saveCalledBack = false
        var saveError: Error?
        document.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
            saveCalledBack = true; saveError = error
        }
        let close = RasterStyleCloseProbe()
        document.canClose(withDelegate: close,
                          shouldClose: #selector(RasterStyleCloseProbe.document(_:shouldClose:contextInfo:)),
                          contextInfo: nil)
        #expect(saveCalledBack && saveError?.localizedDescription.contains("raster style is still being checked") == true)
        #expect(close.decisions == [false])
        #expect(document.presentedErrors.last?.localizedDescription.contains("raster style is still being checked") == true)
        #expect(document.terrainEdits.hasPendingEdits && document.isDocumentEdited && document.hasUnautosavedChanges)
        #expect(!document.inspectorEdits.hasPendingEdits, "The raw field is accepted; its actual raster work is still owned")
        #expect(document.engine.revision() == revision)
        #expect(try document.engine.rasterStyle(layerId: layer) == baseline)
        #expect(try Data(contentsOf: package.appendingPathComponent("project.json")) == original)
        controller.applyShellLayout()
        #expect(controller.layoutState.inspectorDocked && controller.inspector?.hasPendingEdits == true)
        controller.toggleInspector(nil)
        #expect(controller.layoutState.inspectorDocked && controller.transitionRefusal != nil)
        #expect(document.undoManager?.groupingLevel == 0, "No native history group spans debounce/preparation or refusal")
        // Drain any real native completion on the old-source negative run too;
        // a wrongly admitted write must not outlive this private fixture.
        for _ in 0..<200 {
            if saveCalledBack && !close.decisions.isEmpty { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(saveCalledBack && close.decisions.count == 1)
        for _ in 0..<200 {
            if reachedPreparation { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(reachedPreparation)
        // Return to the normal current-owner path; no prepared value or engine
        // result has been fabricated. Only the post-read observation is released.
        RasterStyleLifecycleTestHooks.afterPrepare = nil
        releasePreparation?.resume(); releasePreparation = nil
        for _ in 0..<200 {
            if !document.terrainEdits.hasPendingEdits && document.engine.revision() > revision { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(!document.terrainEdits.hasPendingEdits && document.inspectorEdits.hasPendingEdits == false)
        #expect(document.engine.revision() == revision + 1, "One actual accepted style produces one native command")
        let accepted = try document.engine.rasterStyle(layerId: layer)
        switch accepted.bands {
        case let .rgb(_, _, _, _, levels):
            #expect(fieldName == "Gamma" ? levels.gamma == 2.2
                : fieldName == "Black point" ? levels.black == 16 : levels.white == 240)
        case let .singleBand(_, _, min, max, _):
            #expect(fieldName == "Min" ? min == 0 : max == 500)
        }
        try await saveRasterFixture(document, to: package)
        let reopened = Engine()
        try DocumentPackageIO.read(engine: reopened, from: package)
        #expect(try reopened.rasterStyle(layerId: layer) == accepted)
        #expect(!document.isDocumentEdited && !document.hasUnautosavedChanges)
        document.undoManager?.undo()
        #expect(try document.engine.rasterStyle(layerId: layer) == baseline)
        document.undoManager?.redo()
        #expect(try document.engine.rasterStyle(layerId: layer) == accepted)
        #expect(controller.window?.isVisible == false)
    }

    @Test func actualCloseRetiresAcceptedRasterWorkHeldAfterTruePreparation() async throws {
        let (document, layer, directory, package, controller, view) = try await rasterFixture(fieldName: "Gamma")
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let baseline = try document.engine.projectJson(), revision = document.engine.revision()
        let original = try Data(contentsOf: package.appendingPathComponent("project.json"))
        let field = try #require(texts(view).first { $0.accessibilityLabel() == "Gamma" })
        let delegate = try #require(field.delegate)
        var reachedPreparation = false
        var releasePreparation: CheckedContinuation<Void, Never>?
        RasterStyleLifecycleTestHooks.afterPrepare = {
            reachedPreparation = true
            await withCheckedContinuation { releasePreparation = $0 }
        }
        defer {
            RasterStyleLifecycleTestHooks.afterPrepare = nil
            releasePreparation?.resume()
        }
        type("2.2", into: field)
        _ = delegate.textView?(field, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        for _ in 0..<200 {
            if reachedPreparation { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(reachedPreparation && document.terrainEdits.hasPendingEdits)
        #expect(document.undoManager?.groupingLevel == 0)
        // close() represents the explicit Discard decision after canClose;
        // it must retire the owner, never apply its retained prepared result.
        document.close()
        #expect(document.engine.documentLifecycleControl().isClosed())
        #expect(!document.terrainEdits.hasPendingEdits && !document.inspectorEdits.hasPendingEdits)
        RasterStyleLifecycleTestHooks.afterPrepare = nil
        releasePreparation?.resume(); releasePreparation = nil
        for _ in 0..<8 { try await settle(view) }
        #expect(try document.engine.projectJson() == baseline)
        #expect(document.engine.revision() == revision)
        #expect(try Data(contentsOf: package.appendingPathComponent("project.json")) == original)
        let unchanged = try document.engine.rasterStyle(layerId: layer)
        if case let .rgb(_, _, _, _, levels) = unchanged.bands { #expect(levels.gamma == 1) }
        else { Issue.record("The retired fixture must remain RGB") }
        #expect(controller.window?.isVisible == false)
    }

    @Test func actualInspectorInvalidRawTextSurvivesTabsCompactLayoutAndSavePreflight() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let defaults = try #require(UserDefaults(suiteName: "726-\(UUID().uuidString)"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let window = try #require(controller.window)
        window.isReleasedWhenClosed = false
        #expect(!window.isVisible, "This hostless controller test is not native qualification")
        let inspector = try #require(controller.inspector)
        let originalHosts = inspector.hosts.mapValues(ObjectIdentifier.init)
        let chat = document.chatModel
        let style = try #require(inspector.hosts[.style])
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        controller.applyShellLayout(); controller.showInspector(tab: .style)
        #expect(controller.overlay == .inspector)
        try await settle(style.view)
        let field = try #require(texts(style.view).first { $0.accessibilityLabel() == "Zoomed in" })
        let revision = document.engine.revision()
        #expect(window.makeFirstResponder(field))
        type("-", into: field)
        let originalSelection = field.selectedRange()
        try await settle(style.view)
        #expect(document.inspectorEdits.hasPendingEdits && document.isDocumentEdited)
        #expect(controller.layoutState.inspectorDocked && controller.overlay == nil,
                "The first keystroke reparents this exact unfinished editor from overlay to dock")
        #expect(field.string == "-")
        #expect(window.firstResponder === field,
                "Typing the first character must not lose focus when the exact editor reparents into its dock")
        #expect(field.selectedRange() == originalSelection)
        let shell = try #require(window.contentViewController as? MapShellContainer)
        let splitItem = shell.split.splitViewItems[2]
        #expect(!splitItem.canCollapse && !splitItem.isCollapsed)
        let inspectorPane = try nativePane(splitItem, in: shell.split.splitView)
        #expect(shell.split.splitView.delegate?.splitView?(shell.split.splitView,
                canCollapseSubview: inspectorPane) == false)
        let typing = try #require(field.undoManager)
        #expect(typing !== document.undoManager && typing.canUndo)
        let stillEditing = try #require(window.firstResponder as? NSTextView)
        typing.beginUndoGrouping()
        stillEditing.insertText("2", replacementRange: stillEditing.selectedRange())
        stillEditing.breakUndoCoalescing()
        typing.endUndoGrouping()
        #expect(field.string == "-2" && field.selectedRange().location == 2)
        #expect(field.undoManager === typing && document.engine.revision() == revision)
        typing.undo()
        #expect(field.string == "-" && window.firstResponder === field)
        for tab in [MapInspectorTab.history, .data, .brief] {
            controller.showInspector(tab: tab)
            try await settle(inspector.view)
            #expect(inspector.presentedTabs == [tab])
            #expect(field.string == "-" && field.undoManager === typing)
            #expect(document.chatModel.mapBrief == nil)
        }
        controller.showInspector(tab: .assistant)
        try await settle(inspector.view)
        #expect(document.chatModel === chat && inspector.selectedTab == .assistant)
        #expect(document.engine.revision() == revision)
        #expect(throws: InspectorDraftError.self) { try document.flushPendingDocumentEdits() }
        controller.showInspector(tab: .style)
        try await settle(style.view)
        #expect(texts(style.view).contains { $0 === field && $0.string == "-" })
        #expect(field.undoManager === typing && typing.canUndo)
        typing.undo()
        try await settle(style.view)
        #expect(field.string.isEmpty && document.engine.revision() == revision)
        typing.redo()
        try await settle(style.view)
        #expect(field.string == "-" && document.engine.revision() == revision)
        #expect(inspector.hosts.mapValues(ObjectIdentifier.init) == originalHosts)
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        controller.applyShellLayout()
        #expect(controller.layoutState.inspectorDocked && !controller.layoutState.sidebarDocked)
        controller.toggleInspector(nil)
        #expect(controller.transitionRefusal != nil && controller.layoutState.inspectorDocked)
        type("250", into: field)
        try await settle(style.view)
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping(); try document.flushPendingDocumentEdits(); manager.endUndoGrouping()
        #expect(!document.inspectorEdits.hasPendingEdits)
        controller.applyShellLayout()
        #expect(splitItem.canCollapse)
        #expect(try document.engine.listLayers().first(where: { $0.id == layer })?.minScale == 250)
        manager.undo()
        #expect(try document.engine.listLayers().first(where: { $0.id == layer })?.minScale == nil)
        manager.redo()
        #expect(try document.engine.listLayers().first(where: { $0.id == layer })?.minScale == 250)
    }

    @Test func actualSidebarRenameAndInspectorKeepSeparatePendingOwnersAt800() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let sidebar = InspectorPresentationContext(document: document)
        let inspector = InspectorPresentationContext(document: document)
        let host = NSHostingView(rootView: HStack {
            LayerListView(state: document.state, document: document, initialRenameID: layer)
                .environment(\.inspectorPresentationContext, sidebar)
            InspectorNumberField(title: "Draft number", value: .constant(3))
                .environment(\.inspectorPresentationContext, inspector)
        }.frame(width: 600, height: 400))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 400), styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false; window.contentView = host
        defer { window.close() }
        try await settle(host)
        let rename = try #require(texts(host).first { $0.accessibilityLabel() == "Layer name" })
        #expect(window.makeFirstResponder(rename))
        type("Renamed draft", into: rename)
        try await settle(host)
        #expect(sidebar.hasPendingFields && !inspector.hasPendingFields)
        var state = MapShellLayout.resolve(windowWidth: 800, inspectorRequested: true, sidebarRequested: true,
            pendingInspectorEdit: inspector.hasPendingFields, pendingSidebarEdit: sidebar.hasPendingFields)
        #expect(state.sidebarDocked && !state.inspectorDocked)
        let number = try #require(texts(host).first { $0.accessibilityLabel() == "Draft number" })
        type("-", into: number)
        try await settle(host)
        state = MapShellLayout.resolve(windowWidth: 800, inspectorRequested: true, sidebarRequested: true,
            pendingInspectorEdit: inspector.hasPendingFields, pendingSidebarEdit: sidebar.hasPendingFields)
        #expect(state.sidebarDocked && state.inspectorDocked)
        let revision = document.engine.revision()
        #expect(throws: InspectorDraftError.self) { try document.flushPendingDocumentEdits() }
        #expect(document.engine.revision() == revision, "All raw fields validate before the valid rename can issue its Command")
        #expect(rename.string == "Renamed draft" && number.string == "-")
        #expect(!window.isVisible)
    }

    @Test func actualBothDraftOwnersRefuseNativeDividerCollapseUntilAccepted() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let defaults = try #require(UserDefaults(suiteName: "726-\(UUID().uuidString)"))
        let controller = MapWindowController(document: document, preferences: defaults, initialRenameID: layer)
        document.addWindowController(controller)
        let window = try #require(controller.window)
        let shell = try #require(window.contentViewController as? MapShellContainer)
        let sidebar = shell.split.splitViewItems[0], inspectorItem = shell.split.splitViewItems[2]
        func permitsCollapse(_ item: NSSplitViewItem) throws -> Bool? {
            shell.split.splitView.delegate?.splitView?(shell.split.splitView,
                canCollapseSubview: try nativePane(item, in: shell.split.splitView))
        }
        try await settle(shell.view)
        let rename = try #require(texts(shell.view).first { $0.accessibilityLabel() == "Layer name" })
        type("Retained Layers draft", into: rename)
        // Admission must see the real owner immediately, before an observed
        // layout task has a chance to update NSSplitViewItem presentation flags.
        #expect(try permitsCollapse(sidebar) == false)
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        controller.applyShellLayout()
        try await settle(shell.view)
        #expect(controller.layoutState.sidebarDocked && !controller.layoutState.inspectorDocked)
        #expect(try !sidebar.canCollapse && !sidebar.isCollapsed && permitsCollapse(sidebar) == false)
        controller.showInspector(tab: .style)
        let style = try #require(controller.inspector?.hosts[.style])
        try await settle(style.view)
        let number = try #require(texts(style.view).first { $0.accessibilityLabel() == "Zoomed in" })
        type("-", into: number)
        try await settle(shell.view)
        #expect(controller.layoutState == .init(inspectorDocked: true, sidebarDocked: true))
        #expect(controller.overlay == nil && rename.string == "Retained Layers draft" && number.string == "-")
        #expect(!sidebar.canCollapse && !inspectorItem.canCollapse)
        #expect(try permitsCollapse(sidebar) == false && permitsCollapse(inspectorItem) == false)
        type("300", into: number)
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping(); try document.flushPendingDocumentEdits(); manager.endUndoGrouping()
        try await settle(shell.view)
        #expect(!document.inspectorEdits.hasPendingEdits)
        window.setFrame(NSRect(x: 0, y: 0, width: 1280, height: 800), display: false)
        controller.applyShellLayout()
        #expect(sidebar.canCollapse && inspectorItem.canCollapse)
        #expect(try permitsCollapse(sidebar) == true && permitsCollapse(inspectorItem) == true)
        #expect(!window.isVisible)
    }

    @Test func activityShowCannotReleaseAcceptedRasterWorkOrBypassSaveClosePreflight() async throws {
        let (document, layer, directory, package, controller, view) = try await rasterFixture(fieldName: "Gamma")
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let revision = document.engine.revision()
        let original = try Data(contentsOf: package.appendingPathComponent("project.json"))
        let field = try #require(texts(view).first { $0.accessibilityLabel() == "Gamma" })
        var reachedPreparation = false
        var releasePreparation: CheckedContinuation<Void, Never>?
        RasterStyleLifecycleTestHooks.afterPrepare = {
            reachedPreparation = true
            await withCheckedContinuation { releasePreparation = $0 }
        }
        defer { RasterStyleLifecycleTestHooks.afterPrepare = nil; releasePreparation?.resume() }
        #expect(field.window?.makeFirstResponder(field) == true)
        type("2.2", into: field)
        _ = field.delegate?.textView?(field, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        for _ in 0..<200 {
            if reachedPreparation { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(reachedPreparation && document.terrainEdits.hasPendingEdits)
        let host = try activityHost(controller); try await settleActivityToolbar(host)
        #expect(controller.inspector?.selectedTab == .style)
        try pressActivityButton(try activityButton("Show Assistant", in: host))
        try await settle(view)
        #expect(controller.composerPresentation.isPresented)
        #expect(controller.inspector?.selectedTab == .style && controller.inspector?.hasPendingEdits == true)
        #expect(document.terrainEdits.hasPendingEdits && !document.inspectorEdits.hasPendingEdits)
        var saveError: Error?; var saveReturned = false
        document.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
            saveError = error; saveReturned = true
        }
        let close = RasterStyleCloseProbe()
        document.canClose(withDelegate: close,
                          shouldClose: #selector(RasterStyleCloseProbe.document(_:shouldClose:contextInfo:)), contextInfo: nil)
        #expect(saveReturned && saveError?.localizedDescription.contains("raster style is still being checked") == true)
        #expect(close.decisions == [false] && document.terrainEdits.hasPendingEdits)
        #expect(document.engine.revision() == revision && document.undoManager?.groupingLevel == 0)
        #expect(try Data(contentsOf: package.appendingPathComponent("project.json")) == original)
        RasterStyleLifecycleTestHooks.afterPrepare = nil
        releasePreparation?.resume(); releasePreparation = nil
        for _ in 0..<200 {
            if !document.terrainEdits.hasPendingEdits && document.engine.revision() > revision { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(!document.terrainEdits.hasPendingEdits && document.engine.revision() == revision + 1)
        guard case let .rgb(_, _, _, _, levels) = try document.engine.rasterStyle(layerId: layer).bands else {
            Issue.record("The actual fixture must retain RGB style"); return
        }
        #expect(levels.gamma == 2.2)
        #expect(controller.window?.isVisible == false)
    }

    @Test func mountedActivityShowRetainsBothRawOwnersCaretAndLocalTypingUndo() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let defaults = try #require(UserDefaults(suiteName: "727-drafts-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults, initialRenameID: layer)
        document.addWindowController(controller)
        let window = try #require(controller.window)
        let shell = try #require(window.contentViewController as? MapShellContainer)
        let style = try #require(controller.inspector?.hosts[.style])
        try await settle(shell.view)
        let rename = try #require(texts(shell.view).first { $0.accessibilityLabel() == "Layer name" })
        type("Unaccepted name", into: rename)
        let number = try #require(texts(style.view).first { $0.accessibilityLabel() == "Zoomed in" })
        #expect(window.makeFirstResponder(number))
        type("-", into: number)
        number.setSelectedRange(NSRange(location: 1, length: 0))
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        controller.applyShellLayout(); try await settle(shell.view)
        let host = try activityHost(controller); try await settleActivityToolbar(host)
        let revision = document.engine.revision(); let history = document.undoManager?.undoActionName
        let selection = document.state.selectedLayerIDs
        let localUndo = try #require(number.undoManager); let couldUndo = localUndo.canUndo
        #expect(document.inspectorEdits.hasPendingEdits)
        #expect(controller.inspector?.selectedTab == .style)
        try pressActivityButton(try activityButton("Show Assistant", in: host))
        try await settle(shell.view)
        #expect(controller.composerPresentation.isPresented && controller.inspector?.selectedTab == .style)
        #expect(controller.layoutState == .init(inspectorDocked: true, sidebarDocked: true))
        #expect(rename.string == "Unaccepted name" && number.string == "-")
        #expect(document.inspectorEdits.hasPendingEdits && document.engine.revision() == revision)
        #expect(document.state.selectedLayerIDs == selection)
        #expect(document.undoManager?.undoActionName == history && localUndo.canUndo == couldUndo)
        controller.cancelOperation(nil); try await settle(style.view)
        #expect(!controller.composerPresentation.isPresented)
        #expect(window.firstResponder === number && number.selectedRange() == NSRange(location: 1, length: 0))
        #expect(number.undoManager === localUndo && !window.isVisible)
    }

    @Test func actualRevertRetiresSameValueRawTextAndTypingUndoButKeepsTabHosts() async throws {
        let (document, _, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let fileType = "com.bettercartography.bcarto.project"
        let package = directory.appendingPathComponent("saved.bcarto")
        document.fileType = fileType
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: package, ofType: fileType, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let defaults = try #require(UserDefaults(suiteName: "726-\(UUID().uuidString)"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let inspector = try #require(controller.inspector)
        let style = try #require(inspector.hosts[.style])
        try await settle(style.view)
        let old = try #require(texts(style.view).first { $0.accessibilityLabel() == "Zoomed in" })
        type("-", into: old)
        try await settle(style.view)
        #expect(document.inspectorEdits.hasPendingEdits)
        controller.showInspector(tab: .assistant)
        try document.revert(toContentsOf: package, ofType: fileType)
        try await settle(inspector.view)
        controller.showInspector(tab: .style)
        try await settle(style.view)
        let fresh = try #require(texts(style.view).first { $0.accessibilityLabel() == "Zoomed in" })
        #expect(fresh !== old && fresh.string.isEmpty)
        #expect(!document.inspectorEdits.hasPendingEdits)
        #expect(fresh.undoManager?.canUndo != true)
        #expect(inspector.hosts[.style] === style)
        try document.flushPendingDocumentEdits()
        #expect(controller.window?.isVisible == false)
    }

    @Test(arguments: ["Zoomed in", "Filter"])
    func retainedActualEditorDelegateCannotEnterReplacementIncarnation(fieldName: String) async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let fileType = "com.bettercartography.bcarto.project"
        let package = directory.appendingPathComponent("callback-boundary.bcarto")
        document.fileType = fileType
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: package, ofType: fileType, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let defaults = try #require(UserDefaults(suiteName: "726-\(UUID().uuidString)"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let inspector = try #require(controller.inspector)
        let style = try #require(inspector.hosts[.style])
        try await settle(style.view)
        let old = try #require(texts(style.view).first { $0.accessibilityLabel() == fieldName })
        // Retain the real mounted representable's actual native delegate. This
        // delivers the same captured setter/Return callback, after the old view
        // has disappeared; no replacement setter or fabricated draft is used.
        let retiredDelegate = try #require(old.delegate)
        #expect(controller.window?.makeFirstResponder(old) == true)
        type(fieldName == "Filter" ? "1=1" : "-", into: old)
        try await settle(style.view)
        #expect(document.inspectorEdits.hasPendingEdits)
        let oldIncarnation = document.engine.documentLifecycleControl().incarnationId()
        try document.revert(toContentsOf: package, ofType: fileType)
        try await settle(style.view)
        let fresh = try #require(texts(style.view).first { $0.accessibilityLabel() == fieldName })
        #expect(fresh !== old)
        #expect(document.engine.documentLifecycleControl().incarnationId() != oldIncarnation)
        #expect(!document.inspectorEdits.hasPendingEdits)
        let replacement = try document.engine.projectJson()
        let revision = document.engine.revision()
        let engineUndo = document.engine.canUndo(), engineRedo = document.engine.canRedo()
        // Begin a real native text editing gesture without changing its empty
        // value. An idle SQL field intentionally resolves document Undo; this
        // active gesture must instead keep its empty local typing manager.
        #expect(controller.window?.makeFirstResponder(fresh) == true)
        let freshDelegate = try #require(fresh.delegate)
        #expect(freshDelegate.textView?(fresh, shouldChangeTextIn: NSRange(location: 0, length: 0), replacementString: "") == true)
        let currentTyping = try #require(fresh.undoManager)
        #expect(currentTyping !== document.undoManager)
        let typingUndo = currentTyping.canUndo, typingRedo = currentTyping.canRedo
        old.string = fieldName == "Filter" ? "0=1" : "450"
        retiredDelegate.textDidChange?(Notification(name: NSText.didChangeNotification, object: old))
        #expect(!document.inspectorEdits.hasPendingEdits,
                "A retained old binding must not register a draft against the replacement document")
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping()
        _ = old.resignFirstResponder() // actual native focus callback retained by this old field
        _ = retiredDelegate.textView?(old, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        try document.flushPendingDocumentEdits()
        manager.endUndoGrouping()
        try await settle(style.view)
        #expect(try document.engine.projectJson() == replacement)
        #expect(document.engine.revision() == revision)
        #expect(document.engine.canUndo() == engineUndo && document.engine.canRedo() == engineRedo)
        #expect(!document.inspectorEdits.hasPendingEdits && !document.pendingEdits.hasPendingEdits)
        #expect(fresh.string.isEmpty)
        #expect(fresh.undoManager === currentTyping && currentTyping.canUndo == typingUndo && currentTyping.canRedo == typingRedo)
        // The current incarnation's actual editor still registers and commits
        // through its ordinary owner. A global disable cannot pass this test.
        let delegate = try #require(fresh.delegate)
        type(fieldName == "Filter" ? "1=1" : "300", into: fresh)
        try await settle(style.view)
        #expect(document.inspectorEdits.hasPendingEdits)
        let currentRevision = document.engine.revision()
        old.string = fieldName == "Filter" ? "0=2" : "600"
        retiredDelegate.textDidChange?(Notification(name: NSText.didChangeNotification, object: old))
        _ = old.resignFirstResponder()
        _ = retiredDelegate.textView?(old, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        #expect(document.inspectorEdits.hasPendingEdits && document.engine.revision() == currentRevision)
        #expect(fresh.string == (fieldName == "Filter" ? "1=1" : "300"))
        manager.beginUndoGrouping()
        _ = delegate.textView?(fresh, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        try document.flushPendingDocumentEdits()
        manager.endUndoGrouping()
        #expect(document.engine.revision() > revision)
        #expect(!document.inspectorEdits.hasPendingEdits)
        if fieldName == "Filter" {
            #expect(try document.engine.styleRules(layerId: layer).rules.first?.filter == "1=1")
        } else {
            #expect(try document.engine.listLayers().first(where: { $0.id == layer })?.minScale == 300)
        }
        #expect(controller.window?.isVisible == false)
    }

    @Test func actualOldStyleDisappearanceCannotFlushIntoRevertedDocument() async throws {
        let (document, _, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let fileType = "com.bettercartography.bcarto.project"
        let package = directory.appendingPathComponent("style-lifecycle.bcarto")
        document.fileType = fileType
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: package, ofType: fileType, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let defaults = try #require(UserDefaults(suiteName: "726-\(UUID().uuidString)"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let style = try #require(controller.inspector?.hosts[.style])
        try await settle(style.view)
        // The rule scale is owned by StyleEditor's actual deferred rules
        // binding; no symbol selection or fabricated lifecycle callback.
        let old = try #require(texts(style.view).last { $0.accessibilityLabel() == "Rule minimum scale" })
        let delegate = try #require(old.delegate)
        let revision = document.engine.revision()
        type("425", into: old)
        _ = delegate.textView?(old, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        #expect(!document.inspectorEdits.hasPendingEdits && document.pendingEdits.hasPendingEdits)
        #expect(document.engine.revision() == revision, "The existing style owner has only scheduled its 100ms debounce")
        try document.revert(toContentsOf: package, ofType: fileType)
        let replacement = try document.engine.projectJson()
        let replacedRevision = document.engine.revision()
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping()
        // Actual SwiftUI destruction of the old incarnation delivers its real
        // onDisappear; its canceled style must not flush into the replacement.
        for _ in 0..<4 { try await settle(style.view) }
        manager.endUndoGrouping()
        #expect(try document.engine.projectJson() == replacement)
        #expect(document.engine.revision() == replacedRevision && !document.engine.canUndo())
        #expect(!document.pendingEdits.hasPendingEdits && !document.inspectorEdits.hasPendingEdits)
        let fresh = try #require(texts(style.view).last { $0.accessibilityLabel() == "Rule minimum scale" })
        #expect(fresh !== old && fresh.string != "425")
        #expect(controller.window?.isVisible == false)
    }

    @Test(arguments: [false, true])
    func actualOldRasterDisappearanceCannotFlushIntoRevertedDocument(finishPreparationFirst: Bool) async throws {
        let (document, _, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        // Produce a tiny georeferenced RGB fixture through the real engine,
        // then mount the ordinary RasterStyleEditor in its real tab host.
        let source = directory.appendingPathComponent("rgb.tif")
        let export = try document.engine.prepareRasterExport(options: RasterExportOptions(
            format: .tiff(compression: .none), size: .pixels(width: 16, height: 16, dpi: 72),
            bits: 8, background: nil, worldFile: false, extent: nil))
        _ = try export.run(path: source.path, listener: nil)
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping(); document.importFile(at: source); manager.endUndoGrouping()
        let raster = try #require(document.state.layers.first { $0.kind == "raster" })
        document.state.selectedLayerIDs = [raster.id]
        let fileType = "com.bettercartography.bcarto.project"
        let package = directory.appendingPathComponent("raster-lifecycle.bcarto")
        document.fileType = fileType
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: package, ofType: fileType, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let defaults = try #require(UserDefaults(suiteName: "726-\(UUID().uuidString)"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let style = try #require(controller.inspector?.hosts[.style])
        try await settle(style.view)
        let old = try #require(texts(style.view).first { $0.accessibilityLabel() == "Gamma" })
        let delegate = try #require(old.delegate)
        var reachedPreparation = false
        var releasePreparation: CheckedContinuation<Void, Never>?
        if finishPreparationFirst {
            RasterStyleLifecycleTestHooks.afterPrepare = {
                reachedPreparation = true
                await withCheckedContinuation { releasePreparation = $0 }
            }
        }
        defer {
            RasterStyleLifecycleTestHooks.afterPrepare = nil
            releasePreparation?.resume()
        }
        let revision = document.engine.revision()
        type("2.2", into: old)
        _ = delegate.textView?(old, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        #expect(!document.inspectorEdits.hasPendingEdits && document.engine.revision() == revision)
        #expect(document.terrainEdits.hasPendingEdits, "The accepted raster value stays owned through debounce/preparation")
        if finishPreparationFirst {
            for _ in 0..<200 {
                if reachedPreparation { break }
                try await Task.sleep(for: .milliseconds(10))
            }
            #expect(reachedPreparation, "The real engine metadata result is held before native admission")
            #expect(manager.groupingLevel == 0, "No native Undo group spans preparation or its await")
        }
        try document.revert(toContentsOf: package, ofType: fileType)
        let replacement = try document.engine.projectJson(), replacedRevision = document.engine.revision()
        manager.beginUndoGrouping()
        RasterStyleLifecycleTestHooks.afterPrepare = nil
        releasePreparation?.resume(); releasePreparation = nil
        for _ in 0..<8 { try await settle(style.view) }
        manager.endUndoGrouping()
        #expect(try document.engine.projectJson() == replacement)
        #expect(document.engine.revision() == replacedRevision && !document.engine.canUndo())
        #expect(!document.inspectorEdits.hasPendingEdits && !document.terrainEdits.hasPendingEdits)
        let fresh = try #require(texts(style.view).first { $0.accessibilityLabel() == "Gamma" })
        #expect(fresh !== old && fresh.string == "1")
        // The replacement's real owner still prepares and commits normally.
        manager.groupsByEvent = true
        type("1.4", into: fresh)
        let currentDelegate = try #require(fresh.delegate)
        _ = currentDelegate.textView?(fresh, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        for _ in 0..<8 { try await settle(style.view) }
        #expect(document.engine.revision() > replacedRevision && document.engine.canUndo())
        let accepted = try document.engine.rasterStyle(layerId: raster.id)
        if case let .rgb(_, _, _, _, levels) = accepted.bands {
            #expect(levels.gamma == 1.4)
        } else { Issue.record("The actual RGB raster style must retain its mode") }
        #expect(fresh.string == "1.4")
        #expect(controller.window?.isVisible == false)
    }

    @Test func twoActualControllersKeepTabsHostsAndSingleOverlayIndependent() throws {
        _ = NSApplication.shared
        let first = MapDocument(); let second = MapDocument()
        defer { first.close(); second.close() }
        let defaults = try #require(UserDefaults(suiteName: "726-\(UUID().uuidString)"))
        let one = MapWindowController(document: first, preferences: defaults)
        let two = MapWindowController(document: second, preferences: defaults)
        first.addWindowController(one); second.addWindowController(two)
        one.showInspector(tab: .assistant)
        #expect(one.inspector?.selectedTab == .assistant && two.inspector?.selectedTab == .style)
        #expect(first.chatModel !== second.chatModel)
        one.window?.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        one.applyShellLayout(); one.showInspector(tab: .assistant)
        #expect(one.overlay == .inspector)
        one.toggleLayersSidebar(nil)
        #expect(one.overlay == .layers && one.isLayersVisible)
        one.cancelOperation(nil)
        #expect(one.overlay == nil && !one.isLayersVisible)
        #expect(two.inspector?.selectedTab == .style && two.overlay == nil)
        one.window?.setFrame(NSRect(x: 0, y: 0, width: 1280, height: 800), display: false)
        one.applyShellLayout(); one.toggleInspector(nil)
        #expect(!one.shellPreferences.inspectorRequested)
        one.window?.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        one.applyShellLayout(); one.toggleInspector(nil)
        #expect(one.overlay == .inspector)
        one.window?.setFrame(NSRect(x: 0, y: 0, width: 1100, height: 700), display: false)
        one.applyShellLayout()
        #expect(one.overlay == nil && !one.layoutState.inspectorDocked)
        #expect(!one.shellPreferences.inspectorRequested, "A temporary overlay never overwrites requested visibility")
    }
}

@MainActor private final class RasterStylePendingProbeDocument: MapDocument {
    private(set) var presentedErrors: [Error] = []
    override func presentError(_ error: Error) -> Bool {
        presentedErrors.append(error)
        willNotPresentError(error)
        return false
    }
}

@MainActor private final class RasterStyleCloseProbe: NSObject {
    private(set) var decisions: [Bool] = []
    @objc func document(_ document: NSDocument, shouldClose: Bool,
                        contextInfo: UnsafeMutableRawPointer?) {
        decisions.append(shouldClose)
    }
}

extension MapShellTests {
    @Test func composerFocusAndEscapePreserveActualInvalidRawFieldAndTypingUndo() async throws {
        let (document, _, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let defaults = try #require(UserDefaults(suiteName: "507-raw-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults); document.addWindowController(controller)
        controller.showInspector(tab: .style)
        let style = try #require(controller.inspector?.hosts[.style])
        try await settle(style.view)
        let field = try #require(texts(style.view).first { $0.accessibilityLabel() == "Zoomed in" })
        #expect(field.window?.makeFirstResponder(field) == true)
        type("-", into: field)
        let value = field.string, selection = field.selectedRange(), undo = field.undoManager
        let before = try document.engine.projectJson(), revision = document.engine.revision()
        #expect(document.inspectorEdits.hasPendingEdits && controller.inspector?.hasPendingEdits == true)
        controller.askAssistant(nil)
        try await settle(try #require(controller.canvas?.assistantOverlay))
        controller.cancelOperation(nil)
        #expect(field.string == value && field.selectedRange() == selection && field.undoManager === undo)
        #expect(document.inspectorEdits.hasPendingEdits && document.engine.revision() == revision)
        #expect(try document.engine.projectJson() == before)
        #expect(!controller.composerPresentation.isPresented && controller.window?.isVisible == false)
    }

    @Test func composerFocusCannotDropAcceptedRasterPreparationAndSendRefusesBeforeProviders() async throws {
        let (document, _, directory, _, controller, view) = try await rasterFixture(fieldName: "Gamma")
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let field = try #require(texts(view).first { $0.accessibilityLabel() == "Gamma" })
        var prepared = false
        var release: CheckedContinuation<Void, Never>?
        RasterStyleLifecycleTestHooks.afterPrepare = {
            prepared = true
            await withCheckedContinuation { release = $0 }
        }
        defer { RasterStyleLifecycleTestHooks.afterPrepare = nil; release?.resume() }
        type("2.2", into: field)
        _ = field.delegate?.textView?(field, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        for _ in 0..<200 where !prepared { try await Task.sleep(for: .milliseconds(10)) }
        #expect(prepared && document.terrainEdits.hasPendingEdits)
        let revision = document.engine.revision()
        controller.askAssistant(nil); try await settle(view); controller.cancelOperation(nil)
        #expect(document.terrainEdits.hasPendingEdits && document.engine.revision() == revision)
        let chat = document.chatModel
        chat.composer = "Inspect this raster"; chat.send()
        for _ in 0..<200 where chat.busy { try await Task.sleep(for: .milliseconds(10)) }
        #expect(!chat.busy && chat.stage == .failed && chat.unavailable != nil)
        #expect(document.terrainEdits.hasPendingEdits)
        #expect(document.engine.revision() == revision && field.string == "2.2")
        RasterStyleLifecycleTestHooks.afterPrepare = nil; release?.resume(); release = nil
        for _ in 0..<200 where document.terrainEdits.hasPendingEdits { try await Task.sleep(for: .milliseconds(10)) }
        #expect(!document.terrainEdits.hasPendingEdits && document.engine.revision() == revision + 1)
        #expect(controller.window?.isVisible == false)
    }

    @Test func nativeKeyboardMapHasOneOwnerAndReservesFutureCandidates() throws {
        _ = NSApplication.shared
        func entries(_ menu: NSMenu) -> [NSMenuItem] {
            menu.items.flatMap { [$0] + ($0.submenu.map(entries) ?? []) }
        }
        let items = entries(MainMenu.build())
        let expected: [(Selector, String)] = [
            (#selector(MapWindowController.askAssistant(_:)), "k"),
            (#selector(MapWindowController.applyAssistantProposal(_:)), "\r"),
            (#selector(MapWindowController.toggleAssistantComparison(_:)), "'"),
            (#selector(MapWindowController.stopAssistant(_:)), "."),
        ]
        for (action, key) in expected {
            let matches = items.filter { $0.action == action }
            #expect(matches.count == 1 && matches.first?.keyEquivalent == key)
            #expect(matches.first?.keyEquivalentModifierMask == [.command])
        }
        let reserved: [(String, NSEvent.ModifierFlags)] = [
            ("g", [.command, .shift]),
            ("a", [.command, .option]), ("r", [.command]),
        ]
        for (key, modifiers) in reserved {
            #expect(!items.contains { $0.keyEquivalent.lowercased() == key && $0.keyEquivalentModifierMask == modifiers })
        }
        // #52 claims the reserved ⇧⌘D for View › Catalog, its only owner.
        let catalog = items.filter { $0.keyEquivalent.lowercased() == "d" && $0.keyEquivalentModifierMask == [.command, .shift] }
        #expect(catalog.count == 1 && catalog.first?.action == #selector(MapWindowController.toggleCatalog(_:)))
        #expect(items.contains { $0.keyEquivalent == "l" && $0.keyEquivalentModifierMask == [.command, .control] })
        #expect(items.contains { $0.keyEquivalent == "t" && $0.keyEquivalentModifierMask == [.command, .option] })
        #expect(items.contains { $0.keyEquivalent == "0" && $0.keyEquivalentModifierMask == [.command] })
    }
}

extension MapShellTests {
    @Test(arguments: [false, true])
    func unfocusedInitialComposerLeavesCompactEscapeToEachShellOverlay(showingInspector: Bool) async throws {
        _ = NSApplication.shared
        let first = MapDocument(), second = MapDocument()
        defer { first.close(); second.close() }
        let defaults = try #require(UserDefaults(suiteName: "507-escape-panels-\(UUID())"))
        let one = MapWindowController(document: first, preferences: defaults)
        let two = MapWindowController(document: second, preferences: defaults)
        first.addWindowController(one); second.addWindowController(two)
        let firstWindow = try #require(one.window), secondWindow = try #require(two.window)
        for controller in [one, two] {
            controller.window?.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
            controller.applyShellLayout()
        }
        if showingInspector {
            one.showInspector(tab: .style); two.toggleLayersSidebar(nil)
        } else {
            one.toggleLayersSidebar(nil); two.showInspector(tab: .style)
        }
        let target: MapShellOverlay = showingInspector ? .inspector : .layers
        one.composerPresentation.isPresented = true  // Already open but unfocused.
        #expect(one.overlay == target && one.composerPresentation.isPresented)
        #expect(one.composerPresentation.focusRequest == 0)
        #expect(firstWindow.makeFirstResponder(try #require(one.canvas?.view)))
        two.askAssistant(nil)
        let secondComposer = try #require(two.canvas?.assistantOverlay)
        try await settle(secondComposer)
        let secondField = try #require(composerFields(secondComposer).first)
        #expect(secondWindow.firstResponder === secondField)
        type("Other map draft", into: secondField)
        secondField.setSelectedRange(NSRange(location: 6, length: 3))
        let otherOverlay = two.overlay, otherTab = two.inspector?.selectedTab
        let otherUndo = secondField.typingUndo
        let project = try first.engine.projectJson(), revision = first.engine.revision()
        let otherProject = try second.engine.projectJson()
        first.chatModel.composer = "Unfocused map draft"
        one.cancelOperation(nil)
        #expect(one.overlay == nil && one.transitionRefusal == nil)
        #expect(one.composerPresentation.isPresented && one.composerPresentation.focusRequest == 0)
        #expect(first.chatModel.composer == "Unfocused map draft")
        #expect(two.overlay == otherOverlay && two.inspector?.selectedTab == otherTab)
        #expect(two.composerPresentation.isPresented && secondWindow.firstResponder === secondField)
        #expect(secondField.string == "Other map draft" && second.chatModel.composer == "Other map draft")
        #expect(secondField.selectedRange() == NSRange(location: 6, length: 3))
        #expect(secondField.typingUndo === otherUndo && otherUndo.canUndo)
        #expect(try first.engine.projectJson() == project)
        #expect(first.engine.revision() == revision && !first.chatModel.busy && !second.chatModel.busy)
        #expect(try second.engine.projectJson() == otherProject)
        #expect(!firstWindow.isVisible && !secondWindow.isVisible)
    }

    @Test(arguments: [false, true])
    func unfocusedComposerPreservesEachRealPendingPanelEscapeRefusal(showingInspector: Bool) async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let defaults = try #require(UserDefaults(suiteName: "507-escape-drafts-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults,
            initialRenameID: showingInspector ? nil : layer)
        document.addWindowController(controller)
        let window = try #require(controller.window)
        let shell = try #require(window.contentViewController as? MapShellContainer)
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        controller.applyShellLayout()
        if showingInspector { controller.showInspector(tab: .style) }
        else { controller.toggleLayersSidebar(nil) }
        try await settle(shell.view)
        let target: MapShellOverlay = showingInspector ? .inspector : .layers
        controller.composerPresentation.isPresented = true  // Already open but unfocused.
        #expect(controller.overlay == target && controller.composerPresentation.isPresented)
        let label = showingInspector ? "Zoomed in" : "Layer name"
        let field = try #require(texts(shell.view).first { $0.accessibilityLabel() == label })
        #expect(window.makeFirstResponder(field))
        let project = try document.engine.projectJson(), revision = document.engine.revision()
        let history = document.undoManager?.undoActionName
        type(showingInspector ? "-" : "Unaccepted Layers name", into: field)
        let value = field.string, selection = field.selectedRange()
        let localUndo = try #require(field.undoManager)
        #expect(document.inspectorEdits.hasPendingEdits && localUndo.canUndo)
        // Before the observation task reparents the panel into its retained
        // dock, Escape must synchronously consult the actual raw-field owner.
        #expect(controller.overlay == target)
        controller.cancelOperation(nil)
        #expect(controller.overlay == target && controller.transitionRefusal != nil)
        #expect(controller.composerPresentation.isPresented && controller.composerPresentation.focusRequest == 0)
        #expect(window.firstResponder === field && field.string == value && field.selectedRange() == selection)
        #expect(field.undoManager === localUndo && localUndo.canUndo)
        #expect(document.inspectorEdits.hasPendingEdits && document.engine.revision() == revision)
        #expect(document.undoManager?.undoActionName == history)
        #expect(try document.engine.projectJson() == project)
        try await settle(shell.view)
        #expect(controller.overlay == nil)
        #expect(showingInspector ? controller.layoutState.inspectorDocked : controller.layoutState.sidebarDocked)
        controller.cancelOperation(nil)
        #expect(controller.composerPresentation.isPresented && window.firstResponder === field)
        #expect(field.string == value && field.selectedRange() == selection && localUndo.canUndo)
        #expect(document.inspectorEdits.hasPendingEdits && document.engine.revision() == revision)
        #expect(try document.engine.projectJson() == project)
        #expect(!window.isVisible)
    }
}

extension MapShellTests {
    @Test func studioModesArePerWindowPresentation() throws {
        let (map, river, directory) = try fixture()
        let blank = MapDocument()
        defer { map.close(); blank.close(); try? FileManager.default.removeItem(at: directory) }
        let suite = "studio-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let one = MapWindowController(document: map, preferences: defaults)
        let two = MapWindowController(document: blank, preferences: defaults)
        map.addWindowController(one); blank.addWindowController(two)
        let engine = map.engine, canvas = one.canvas, history = map.undoManager
        let revision = engine.revision(), before = blank.engine.revision()
        let undo = history?.undoActionName
        let menu = try #require(MainMenu.build().item(withTitle: "View")?.submenu)
        let modes = [("Workbench", "1"), ("Drawing Board", "2"), ("Proof Room", "3")]
        for (title, key) in modes {
            let item = try #require(menu.item(withTitle: title))
            #expect(item.keyEquivalent == key && item.keyEquivalentModifierMask == [.command])
            #expect(one.validateMenuItem(item))
            let action = try #require(item.action)
            NSApp.sendAction(action, to: one, from: item)
            #expect(one.validateMenuItem(item) && item.state == .on)
            #expect(two.validateMenuItem(item))
            #expect(item.state == (key == "1" ? .on : .off))
            #expect(one.canvas === canvas && map.engine === engine && map.undoManager === history)
            #expect(map.state.selectedLayerIDs == [river] && blank.state.selectedLayerIDs.isEmpty)
            #expect(engine.revision() == revision && history?.undoActionName == undo)
        }
        let proof = try #require(menu.item(withTitle: "Proof Room"))
        NSApp.sendAction(try #require(proof.action), to: two, from: proof)
        #expect(two.canvas?.view.isHiddenOrHasHiddenAncestor == true)
        #expect(two.layoutWorkspace?.model.pages.isEmpty == true)
        #expect(blank.engine.revision() == before && !blank.isDocumentEdited)
        #expect(blank.undoManager?.canUndo == false)
    }
}

extension MapShellTests {
    @Test func studioToolbarNamesTheActiveModeAtCompactWidths() throws {
        _ = NSApplication.shared
        let doc = MapDocument()
        let suite = "studio-selector-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { doc.close(); defaults.removePersistentDomain(forName: suite) }
        let host = MapWindowController(document: doc, preferences: defaults)
        doc.addWindowController(host)
        let window = try #require(host.window)
        let item = try #require(window.toolbar?.items.first { $0.itemIdentifier == MapWindowController.studioToolbar })
        for width in [1100, 1099, 800, 1100] {
            window.setFrame(NSRect(x: 0, y: 0, width: width, height: 500), display: false)
            host.applyShellLayout()
            if width >= 1100 {
                let segments = try #require(item.view as? NSSegmentedControl)
                #expect(segments.selectedSegment == host.studio.mode.rawValue)
                #expect(segments.label(forSegment: 2) == "Proof Room")
            } else {
                let popup = try #require(item.view as? NSPopUpButton)
                #expect(popup.title == host.studio.mode.title)
                let drawing = try #require(popup.itemArray.dropFirst().first { $0.title == "Drawing Board" })
                NSApp.sendAction(try #require(drawing.action), to: drawing.target, from: drawing)
                #expect(host.studio.mode == .drawing && popup.title == "Drawing Board")
            }
        }
    }

    @Test func studioTaskReturnsToSamePageAndModeWithoutEditing() throws {
        _ = NSApplication.shared
        let doc = MapDocument()
        let suite = "studio-page-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { doc.close(); defaults.removePersistentDomain(forName: suite) }
        let host = MapWindowController(document: doc, preferences: defaults)
        doc.addWindowController(host)
        host.showLayout()
        let model = try #require(host.layoutWorkspace?.model)
        let manager = try #require(doc.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        let sheet = model.addPage(.a4, landscape: false)
        manager.endUndoGrouping()
        let page = try #require(sheet)
        let revision = doc.engine.revision()
        let before = host.shellPreferences
        model.textPress = LayoutTextPress(owner: doc.engine.documentLifecycleControl(), pageID: page.id,
                                          start: .zero, end: .zero)
        #expect(!host.switchStudio(to: .proof))
        #expect(model.textPress != nil && host.isLayoutVisible && host.studio.mode == .workbench)
        model.textPress = nil
        let toolbar = try #require(host.window?.toolbar)
        let add = try #require(toolbar.items.first { $0.itemIdentifier == MapWindowController.addDataToolbar })
        #expect(host.switchStudio(to: .drawing))
        #expect(!host.isLayersVisible && !host.layoutState.inspectorDocked)
        host.showProcessing()
        #expect(host.isProcessingVisible && add.label == "Show Layout")
        let back = try #require(add.view as? NSButton)
        back.performClick(nil)
        #expect(host.isLayoutVisible && host.studio.mode == .drawing)
        #expect(host.switchStudio(to: .proof))
        let center = try #require(host.catalogWorkspace?.mapCenter)
        let stage = try #require(center.review as? NSHostingController<StudioReview>)
        #expect(stage.rootView.session.pageID == page.id)
        #expect(stage.rootView.session.origin == .drawing)
        #expect(stage.rootView.session === host.studio.review)
        #expect(!host.acceptsAssistantProposalShortcut)
        #expect(host.performNativeViewAction("host.view.toggle_labels_tool") == nil)
        host.showCatalog()
        #expect(host.isCatalogVisible && add.label == "Show Layout")
        host.toggleCatalog(nil)
        #expect(host.isLayoutVisible && host.studio.mode == .proof)
        #expect(host.switchStudio(to: .workbench) && center.review == nil)
        #expect(host.shellPreferences == before)
        #expect(model.selectedPage?.id == page.id && doc.engine.revision() == revision)
        manager.undo()
        #expect(model.pages.isEmpty)
    }

    @Test func studioKeepsUnfinishedFieldsAndRestoresPresentation() throws {
        let (doc, _, root) = try fixture()
        let suite = "studio-draft-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { doc.close(); defaults.removePersistentDomain(forName: suite); try? FileManager.default.removeItem(at: root) }
        let host = MapWindowController(document: doc, preferences: defaults)
        doc.addWindowController(host)
        let panel = try #require(host.layersContext)
        let token = UUID()
        host.composerPresentation.isPresented = true
        host.toggleAttributeTable(nil)
        let item = NSMenuItem(title: "Table", action: #selector(MapWindowController.toggleAttributeTable(_:)), keyEquivalent: "")
        let revision = doc.engine.revision()
        panel.setPending(token, true)
        #expect(!host.switchStudio(to: .drawing))
        #expect(!host.switchStudio(to: .proof))
        #expect(panel.isPresented && host.studio.mode == .workbench)
        #expect(host.transitionRefusal?.contains("Layers") == true)
        #expect(host.validateMenuItem(item) && item.state == .on)
        panel.setPending(token, false)
        #expect(host.switchStudio(to: .drawing))
        #expect(!host.composerPresentation.isPresented)
        #expect(host.validateMenuItem(item) && item.state == .off)
        #expect(host.switchStudio(to: .proof))
        #expect(host.switchStudio(to: .workbench))
        #expect(host.validateMenuItem(item) && item.state == .on)
        #expect(host.composerPresentation.isPresented && doc.engine.revision() == revision)
        host.window?.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        host.applyShellLayout()
        host.toggleLayersSidebar(nil)
        #expect(host.overlay == .layers)
        #expect(host.switchStudio(to: .drawing) && host.overlay == nil)
        #expect(host.switchStudio(to: .workbench) && host.overlay == .layers)
    }
}

extension MapShellTests {
    @Test func studioSymbolDebounceDoesNotRemoveCompactInspector() async throws {
        let (doc, _, root) = try fixture()
        let suite = "studio-pass-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { doc.close(); defaults.removePersistentDomain(forName: suite); try? FileManager.default.removeItem(at: root) }
        let host = MapWindowController(document: doc, preferences: defaults)
        doc.addWindowController(host)
        let window = try #require(host.window)
        window.setFrame(NSRect(x: 10, y: 10, width: 800, height: 500), display: false)
        host.applyShellLayout()
        host.showInspector(tab: .style)
        let shell = try #require(window.contentViewController as? MapShellContainer)
        try await settle(shell.view)
        #expect(host.overlay == .inspector)
        let edit = PendingDocumentEdit()
        edit.set(in: doc.pendingEdits, phase: .style, action: {})
        host.applyShellLayout()
        #expect(host.overlay == .inspector)
        host.dismissOverlay()
        #expect(host.overlay == .inspector)
        edit.cancel()
        host.applyShellLayout()
        #expect(host.overlay == .inspector && shell.overlay.isHidden == false)
        host.dismissOverlay()
        #expect(host.overlay == nil)
    }

    @Test func studioScalePairAndFilterHaveIndependentHistoryAndValidation() async throws {
        let (doc, layer, root) = try fixture()
        let suite = "studio-range-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { doc.close(); defaults.removePersistentDomain(forName: suite); try? FileManager.default.removeItem(at: root) }
        let manager = try #require(doc.undoManager)
        var expected = try doc.engine.styleRules(layerId: layer)
        expected.rules[0].minScale = 100
        expected.rules[0].maxScale = 200
        manager.beginUndoGrouping()
        #expect(doc.performEngineEdit("Set range") { try $0.setStyleRules(layerId: layer, rules: expected) })
        manager.endUndoGrouping()
        let host = MapWindowController(document: doc, preferences: defaults)
        doc.addWindowController(host)
        let window = try #require(host.window)
        let content = try #require(window.contentView)
        window.setFrame(NSRect(x: 10, y: 10, width: 1320, height: 900), display: false)
        host.applyShellLayout()
        try await settle(content)
        func enter(_ title: String, _ value: String) async throws {
            let text = try #require(texts(content).first { $0.accessibilityLabel() == title })
            manager.beginUndoGrouping()
            #expect(window.makeFirstResponder(text))
            type(value, into: text)
            _ = text.delegate?.textView?(text, doCommandBy: #selector(NSResponder.insertNewline(_:)))
            // Settle the scheduled style inside this explicit test event.
            doc.pendingEdits.flush()
            manager.endUndoGrouping()
            try await settle(content)
        }
        try await enter("Filter", "missing_column =")
        try await enter("Rule minimum scale", "300")
        #expect(try doc.engine.styleRules(layerId: layer) == expected)
        #expect(throws: (any Error).self) { try doc.flushPendingDocumentEdits() }
        try await enter("Rule maximum scale", "400")
        expected.rules[0].minScale = 300
        expected.rules[0].maxScale = 400
        #expect(try doc.engine.styleRules(layerId: layer) == expected)
        #expect(manager.undoActionName == "Change Rule Scales")
        #expect(throws: (any Error).self) { try doc.flushPendingDocumentEdits() }
        try await enter("Filter", "1=1")
        #expect(manager.undoActionName == "Change Rule Filter")
        manager.undo()
        #expect(try doc.engine.styleRules(layerId: layer) == expected)
        try await enter("Rule maximum scale", "200")
        #expect(throws: (any Error).self) { try doc.flushPendingDocumentEdits() }
        #expect(try doc.engine.styleRules(layerId: layer) == expected)
    }

    @Test func studioRejectsInvalidRuleSQLAndKeepsCasingOnRepair() async throws {
        let (doc, layer, root) = try fixture()
        let suite = "studio-symbol-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { doc.close(); defaults.removePersistentDomain(forName: suite); try? FileManager.default.removeItem(at: root) }
        let manager = try #require(doc.undoManager)
        manager.beginUndoGrouping()
        #expect(doc.performEngineEdit("Apply Roads") { try $0.applyStylePreset(layerId: layer, presetId: "roads") })
        manager.endUndoGrouping()
        let original = try doc.engine.styleRules(layerId: layer)
        #expect(original.symbolLevels && original.rules.first?.layers.count == 2)
        let host = MapWindowController(document: doc, preferences: defaults)
        doc.addWindowController(host)
        let window = try #require(host.window)
        let content = try #require(window.contentView)
        window.setFrame(NSRect(x: 10, y: 10, width: 1360, height: 880), display: false)
        host.applyShellLayout()
        try await settle(content)
        let field = try #require(texts(content).first { $0.accessibilityLabel() == "Filter" })
        #expect(window.makeFirstResponder(field))
        let revision = doc.engine.revision()
        type("missing_column =", into: field)
        let responder = try #require(field.delegate)
        manager.beginUndoGrouping()
        _ = responder.textView?(field, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        #expect(throws: (any Error).self) { try doc.flushPendingDocumentEdits() }
        manager.endUndoGrouping()
        try await settle(content)
        #expect(doc.engine.revision() == revision && field.string == "missing_column =")
        #expect(doc.inspectorEdits.hasPendingEdits)
        #expect(try doc.engine.styleRules(layerId: layer) == original)
        #expect(window.makeFirstResponder(field))
        type("1 = 1", into: field)
        manager.beginUndoGrouping()
        _ = responder.textView?(field, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        try doc.flushPendingDocumentEdits()
        manager.endUndoGrouping()
        var expected = original
        expected.rules[0].filter = "1 = 1"
        #expect(try doc.engine.styleRules(layerId: layer) == expected)
        #expect(manager.undoActionName == "Change Rule Filter")
        manager.undo()
        #expect(try doc.engine.styleRules(layerId: layer) == original)
    }

    @Test func studioResizePreservesSQLRangeAndPreferredDockSizes() async throws {
        let (doc, layer, root) = try fixture()
        let suite = "studio-size-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { doc.close(); defaults.removePersistentDomain(forName: suite); try? FileManager.default.removeItem(at: root) }
        let preferences = MapShellPreferences(sidebarWidth: 360, inspectorWidth: 440, tableHeight: 360)
        MapShellPreferencesStore(defaults: defaults).save(preferences)
        let host = MapWindowController(document: doc, preferences: defaults)
        doc.addWindowController(host)
        let window = try #require(host.window)
        let shell = try #require(window.contentViewController as? MapShellContainer)
        func resize(_ width: CGFloat, height: CGFloat = 800) async throws {
            window.setFrame(NSRect(x: 10, y: 10, width: width, height: height), display: false)
            host.applyShellLayout()
            try await settle(shell.view)
        }
        host.toggleAttributeTable(nil)
        try await resize(1280)
        let field = try #require(texts(shell.view).first { $0.accessibilityLabel() == "Filter" })
        let revision = doc.engine.revision()
        #expect(window.makeFirstResponder(field))
        type("CASE WHEN (", into: field)
        let range = NSRange(location: 5, length: 4)
        field.setSelectedRange(range)
        let undo = try #require(field.undoManager)
        for width in [1100, 1099, 900, 899, 800, 1100, 1280] {
            try await resize(CGFloat(width), height: width == 800 ? 500 : 800)
            let center = shell.split.splitViewItems[1].viewController.view
            #expect(center.bounds.width >= 360)
            #expect(host.layoutState.inspectorDocked && !field.isHiddenOrHasHiddenAncestor)
            #expect(window.firstResponder === field && field.selectedRange() == range)
            #expect(host.shellPreferences == preferences)
            #expect(field.string == "CASE WHEN (" && field.undoManager === undo)
            if width == 800 {
                host.toggleInspector(nil)
                host.toggleLayersSidebar(nil)
                #expect(host.transitionRefusal != nil && host.overlay == nil)
                #expect(window.firstResponder === field)
            }
        }
        #expect(doc.engine.revision() == revision && doc.state.selectedLayerID == layer && undo.canUndo)
        #expect(abs(shell.split.splitViewItems[0].viewController.view.bounds.width - 360) < 2)
        #expect(abs(shell.split.splitViewItems[2].viewController.view.bounds.width - 440) < 2)
        try await resize(800, height: 500)
        undo.undo()
        try await settle(shell.view)
        #expect(field.string.isEmpty && host.overlay == .inspector && window.firstResponder === field)
        #expect(undo.canRedo && field.undoManager === undo)
        undo.redo()
        try await settle(shell.view)
        #expect(field.string == "CASE WHEN (" && window.firstResponder === field && doc.engine.revision() == revision)
        undo.undo()
        try await settle(shell.view)
        let coordinator = try #require(field.delegate as? SQLTextView.Coordinator)
        #expect(coordinator.textView(field, doCommandBy: #selector(NSResponder.cancelOperation(_:))))
        #expect(window.firstResponder === host.canvas?.view && host.overlay == .inspector)
        let canvas = try #require(host.canvas?.view as? MapCanvasView)
        #expect(canvas.onProposalEscape?() == true)
        #expect(host.overlay == nil && doc.engine.revision() == revision)
    }

    @Test func studioCompactTableKeepsAskReachableAndRetainsTyping() async throws {
        let (doc, _, root) = try fixture()
        let suite = "studio-ask-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { doc.close(); defaults.removePersistentDomain(forName: suite); try? FileManager.default.removeItem(at: root) }
        let host = MapWindowController(document: doc, preferences: defaults)
        doc.addWindowController(host)
        let window = try #require(host.window)
        let shell = try #require(window.contentViewController as? MapShellContainer)
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        host.toggleAttributeTable(nil)
        host.applyShellLayout()
        try await settle(shell.view)
        let overlay = try #require(host.canvas?.assistantOverlay)
        let field = try #require(composerFields(overlay).first)
        let revision = doc.engine.revision()
        #expect(!field.acceptsFirstResponder && !field.canBecomeKeyView)
        let filter = try #require(texts(shell.view).first { $0.accessibilityLabel() == "Attribute table filter" })
        #expect(window.makeFirstResponder(filter))
        filter.setMarkedText("地", selectedRange: NSRange(location: 1, length: 0),
                             replacementRange: NSRange(location: 0, length: 0))
        host.toggleAttributeTable(nil)
        host.applyShellLayout()
        #expect(host.transitionRefusal != nil && filter.hasMarkedText())
        host.askAssistant(nil)
        try await settle(shell.view)
        #expect(filter.hasMarkedText() && window.firstResponder === filter)
        filter.unmarkText()
        type("CASE WHEN (", into: filter)
        let range = NSRange(location: 5, length: 4)
        filter.setSelectedRange(range)
        try await settle(shell.view)
        host.toggleAttributeTable(nil)
        #expect(host.transitionRefusal != nil && !filter.isHiddenOrHasHiddenAncestor)
        #expect(!host.switchStudio(to: .drawing))
        #expect(window.firstResponder === filter && filter.selectedRange() == range)
        // Mouse-down hit testing runs before the SwiftUI button action.
        overlay.beforeFocusMove?()
        host.composerPresentation.onAsk?()
        try await settle(shell.view)
        #expect(field.acceptsFirstResponder && window.firstResponder === field)
        type("Draft about rivers", into: field)
        host.cancelOperation(nil)
        try await settle(shell.view)
        #expect(!host.composerPresentation.isPresented && !field.acceptsFirstResponder)
        #expect(window.firstResponder === filter && filter.string == "CASE WHEN (" && filter.selectedRange() == range)
        host.askAssistant(nil)
        try await settle(shell.view)
        #expect(window.firstResponder === field && field.string == "Draft about rivers")
        #expect(!doc.chatModel.busy && doc.engine.revision() == revision)
    }

    @Test func studioClosingOverlayDoesNotCommitAnUnrelatedRename() async throws {
        let (doc, layer, root) = try fixture()
        let suite = "studio-rename-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { doc.close(); defaults.removePersistentDomain(forName: suite); try? FileManager.default.removeItem(at: root) }
        let host = MapWindowController(document: doc, preferences: defaults, initialRenameID: layer)
        doc.addWindowController(host)
        let window = try #require(host.window)
        let shell = try #require(window.contentViewController as? MapShellContainer)
        try await settle(shell.view)
        let rename = try #require(texts(shell.view).first { $0.accessibilityLabel() == "Layer name" })
        let revision = doc.engine.revision()
        #expect(window.makeFirstResponder(rename))
        type("Unfinished", into: rename)
        let range = NSRange(location: 1, length: 2)
        rename.setSelectedRange(range)
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        host.applyShellLayout()
        try await settle(shell.view)
        host.toggleInspector(nil)
        let manager = try #require(doc.undoManager)
        manager.beginUndoGrouping()
        if host.overlay == .inspector { shell.onCloseOverlay?() }
        try await settle(shell.view)
        manager.endUndoGrouping()
        #expect(window.firstResponder === rename && rename.selectedRange() == range)
        #expect(rename.string == "Unfinished" && host.layersContext?.hasPendingFields == true)
        #expect(doc.engine.revision() == revision)
    }

    @Test func studioDoesNotReparentMarkedTextUntilCompositionEnds() async throws {
        let (doc, _, root) = try fixture()
        let suite = "studio-ime-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { doc.close(); defaults.removePersistentDomain(forName: suite); try? FileManager.default.removeItem(at: root) }
        let host = MapWindowController(document: doc, preferences: defaults)
        doc.addWindowController(host)
        let window = try #require(host.window)
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        host.applyShellLayout()
        host.showStyle(nil)
        let shell = try #require(window.contentViewController as? MapShellContainer)
        try await settle(shell.view)
        let field = try #require(texts(shell.overlayBody).first { $0.accessibilityLabel() == "Filter" })
        let revision = doc.engine.revision()
        #expect(window.makeFirstResponder(field))
        field.setMarkedText("地", selectedRange: NSRange(location: 1, length: 0),
                            replacementRange: NSRange(location: 0, length: 0))
        #expect(field.hasMarkedText())
        window.setFrame(NSRect(x: 0, y: 0, width: 1100, height: 700), display: false)
        host.applyShellLayout()
        try await settle(shell.view)
        host.toggleInspector(nil)
        host.cancelOperation(nil)
        #expect(field.hasMarkedText() && field.string == "地" && window.firstResponder === field)
        #expect(host.overlay == .inspector && field.isDescendant(of: shell.overlayBody))
        #expect(doc.engine.revision() == revision && host.transitionRefusal != nil)
        field.unmarkText()
        host.applyShellLayout()
        try await settle(shell.view)
        #expect(host.overlay == nil && host.layoutState.inspectorDocked)
        #expect(window.firstResponder === field && field.string == "地" && doc.engine.revision() == revision)
    }
}

extension MapShellTests {
    private func saveStudio(_ document: MapDocument, at url: URL, as operation: NSDocument.SaveOperationType) async throws {
        let type = "com.bettercartography.bcarto.project"
        document.fileType = type
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: url, ofType: type, for: operation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
    }

    @Test func sameHistoryForkRetainsRawInspectorTypingAfterSnapshot() async throws {
        let (doc, layer, root) = try fixture()
        defer { doc.close(); try? FileManager.default.removeItem(at: root) }
        let suite = "studio-fork-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let host = MapWindowController(document: doc, preferences: defaults, initialRenameID: layer)
        doc.addWindowController(host)
        let view = try #require(host.window?.contentView)
        let style = try #require(host.inspector?.hosts[.style])
        try await settle(view)
        let rename = try #require(texts(view).first { $0.accessibilityLabel() == "Layer name" })
        let raw = try #require(texts(style.view).first { $0.accessibilityLabel() == "Zoomed in" })
        let copy = try doc.engine.preparePackageWrite().withNewDocumentIdentity()
        type("After capture", into: rename)
        type("-", into: raw)
        let range = NSRange(location: 1, length: 2)
        rename.setSelectedRange(range)
        #expect(doc.engine.adoptDocumentIdentity(contents: copy))
        doc.state.refresh(from: doc.engine)
        try await settle(view)
        #expect(texts(view).contains { $0 === rename } && rename.string == "After capture")
        let observedSelection = rename.selectedRange()
        #expect(observedSelection == range)
        #expect(host.layersContext?.hasPendingFields == true)
        #expect(texts(style.view).contains { $0 === raw } && raw.string == "-")
        #expect(doc.hasRegisteredDrafts && doc.isDocumentEdited)
        #expect(throws: (any Error).self) { try doc.flushPendingDocumentEdits() }
    }

    @Test func studioFileMenuUsesTheNativeDocumentResponder() throws {
        let menu = try #require(MainMenu.build().item(withTitle: "File")?.submenu)
        let duplicate = try #require(menu.item(withTitle: "Duplicate"))
        #expect(duplicate.action == #selector(NSDocument.duplicate(_:)))
        #expect(duplicate.target == nil)
        #expect(duplicate.keyEquivalent == "d" && duplicate.keyEquivalentModifierMask == .command)
    }

    @Test func failedStudioRevertKeepsTheCurrentDraftAndItsOwner() async throws {
        let (document, _, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("original.bcarto")
        try await saveStudio(document, at: package, as: .saveOperation)
        let original = try document.engine.projectJson()
        let current = document.engine.documentLifecycleControl().incarnationId()
        let draft = PendingDocumentEdit()
        var commits = 0
        draft.set(in: document.pendingEdits, phase: .text) { commits += 1 }
        let broken = directory.appendingPathComponent("broken.bcarto")
        try FileManager.default.createDirectory(at: broken, withIntermediateDirectories: true)
        #expect(throws: (any Error).self) {
            try document.revert(toContentsOf: broken, ofType: "com.bettercartography.bcarto.project")
        }
        #expect(document.engine.documentLifecycleControl().incarnationId() == current)
        #expect(try document.engine.projectJson() == original)
        #expect(document.pendingEdits.hasPendingEdits && document.isDocumentEdited)
        #expect(commits == 0)
        try document.flushPendingDocumentEdits()
        #expect(commits == 1)
    }

    @Test func studioSaveAsRebindsInactiveChatBeforeReturningAndPreservesHistory() async throws {
        let (document, _, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("original.bcarto")
        let copy = directory.appendingPathComponent("copy.bcarto")
        try await saveStudio(document, at: package, as: .saveOperation)
        let data = try Data(contentsOf: package.appending(path: "project.json"))
        let chat = document.chatModel
        let parent = document.engine.documentId()
        let undo = try #require(document.undoManager)
        let action = undo.undoActionName
        chat.composer = "A draft, never sent"
        #expect(chat.documentID == parent)
        try await saveStudio(document, at: copy, as: .saveAsOperation)
        let child = document.engine.documentId()
        #expect(child != parent && document.engine.parentDocumentId() == parent)
        #expect(chat.documentID == child && chat.composer == "A draft, never sent")
        #expect(!chat.busy && chat.approval == nil && chat.conversationID == nil)
        #expect(try Data(contentsOf: package.appending(path: "project.json")) == data)
        #expect(undo.canUndo && undo.undoActionName == action)
        #expect(!document.isDocumentEdited)
    }
}
