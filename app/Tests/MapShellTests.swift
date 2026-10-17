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

    private func fixture() throws -> (MapDocument, String, URL) {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let source = directory.appendingPathComponent("river.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let document = MapDocument()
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
        controller.showAssistant(nil)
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
        controller.showAssistant(nil)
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
        let old = try #require(texts(style.view).last { $0.accessibilityLabel() == "Zoomed in" })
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
        let fresh = try #require(texts(style.view).last { $0.accessibilityLabel() == "Zoomed in" })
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
        #expect(!document.inspectorEdits.hasPendingEdits)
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
        one.showAssistant(nil)
        #expect(one.inspector?.selectedTab == .assistant && two.inspector?.selectedTab == .style)
        #expect(first.chatModel !== second.chatModel)
        one.window?.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        one.applyShellLayout(); one.showAssistant(nil)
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
