// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Dispatch through the real menu and its key equivalents with two live
    /// document responder chains. Neither side can borrow the other's state.
    @MainActor
    func testStudioRoutes() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSDocumentController.shared.documents.isEmpty else { throw StudioSample.Failure.requiresIsolatedHost }
        let defaults = UserDefaults.standard
        let key = MapShellPreferencesStore.key
        let previous = defaults.object(forKey: key)
        defer { defaults.set(previous, forKey: key) }
        defaults.removeObject(forKey: key)
        let root = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let before = root.appending(path: "Prior.bcarto", directoryHint: .isDirectory)
        let seed = MapDocument()
        let path = root.appending(path: "Ridge.geojson")
        let line = #"{"type":"LineString","coordinates":[[-100,47],[-98,46],[-93,49],[-90,48]]}"#
        try line.write(to: path, atomically: true, encoding: .utf8)
        let ridge = try seed.engine.importVector(path: path.path, name: "Ridge")
        _ = try seed.engine.zoomToAll()
        try seed.engine.savePackage(path: before.path)
        seed.close()
        let bytes = try Data(contentsOf: before.appending(path: "project.json"))
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        XCTAssertLessThan(try XCTUnwrap(json["schema_version"] as? Int), 23)
        try await StudioSample.activateHost()
        let welcome = WelcomeWindowController(loadSample: {}, createMap: {}, chooseMap: {}, chooseModels: {},
                                              recentURLs: { [before] })
        defer { welcome.close() }
        welcome.present()
        let open = try XCTUnwrap(welcome.model.openRecent(before))
        await open.value
        XCTAssertNil(welcome.model.problem)
        let documents = NSDocumentController.shared
        let book = try XCTUnwrap(documents.document(for: before) as? MapDocument)
        defer { book.close() }
        let initial = try XCTUnwrap(book.windowControllers.first as? MapWindowController)
        XCTAssertEqual(initial.studio.mode, .workbench)
        XCTAssertEqual(initial.inspector?.selectedTab, .style)
        XCTAssertFalse(initial.responds(to: NSSelectorFromString("toggleAgentChat:")))
        // A pre-Studio record should affect only newly constructed windows.
        let prior = Data(#"{"version":1,"tab":"history","sidebarRequested":true,"inspectorRequested":true,"sidebarWidth":240,"inspectorWidth":320,"tableHeight":180}"#.utf8)
        defaults.set(prior, forKey: key)
        let blank = MapDocument()
        defer { blank.close() }
        XCTAssertEqual(book.engine.listLayers().first?.id, ridge.id)
        documents.addDocument(blank)
        blank.makeWindowControllers()
        func present(_ doc: MapDocument) throws -> StudioSample {
            doc.showWindows()
            let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
            let window = try XCTUnwrap(host.window)
            window.makeKeyAndOrderFront(nil)
            return StudioSample(document: doc, window: window, controller: host, rivers: "", output: root)
        }
        let saved = try present(book)
        try await saved.resize(1300, 840)
        let empty = try present(blank)
        XCTAssertEqual(empty.controller.studio.mode, .workbench)
        XCTAssertEqual(empty.controller.inspector?.selectedTab, .history)
        XCTAssertEqual(empty.controller.shellPreferences.tableHeight, 180)
        XCTAssertEqual(saved.controller.inspector?.selectedTab, .style)
        try await empty.resize(980, 730)
        let menu = try XCTUnwrap(NSApp.mainMenu)
        func item(_ group: String, _ title: String) throws -> NSMenuItem {
            let entries = try XCTUnwrap(menu.item(withTitle: group)?.submenu)
            entries.update()
            return try XCTUnwrap(entries.item(withTitle: title))
        }
        func command(_ title: String) throws {
            let entry = try item("View", title)
            XCTAssertTrue(entry.isEnabled, title)
            let action = try XCTUnwrap(entry.action)
            XCTAssertTrue(NSApp.sendAction(action, to: entry.target, from: entry), title)
        }
        func visit(_ ui: StudioSample, _ other: StudioSample) async throws {
            let host = ui.controller
            ui.window.makeKeyAndOrderFront(nil)
            try await ui.settle()
            XCTAssertTrue(ui.window.isKeyWindow)
            let previous = other.controller.studio.mode
            let rev = ui.document.engine.revision()
            for mode in [StudioMode.drawing, .proof, .workbench] {
                try command(mode.title)
                try await ui.settle()
                XCTAssertEqual(host.studio.mode, mode)
                XCTAssertEqual(other.controller.studio.mode, previous)
            }
            func shortcut(_ value: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = .command) throws {
                let key = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown,
                    location: .zero, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: ui.window.windowNumber, context: nil, characters: value,
                    charactersIgnoringModifiers: value, isARepeat: false, keyCode: code))
                XCTAssertTrue(menu.performKeyEquivalent(with: key))
            }
            for (mode, code) in [(StudioMode.drawing, 19), (.proof, 20), (.workbench, 18)] {
                try shortcut(mode.key, UInt16(code))
                try await ui.settle()
                XCTAssertEqual(host.studio.mode, mode)
                XCTAssertEqual(other.controller.studio.mode, previous)
            }
            XCTAssertFalse(try item("View", "Zoom to Selection").isEnabled)
            XCTAssertFalse(try item("Map", "Apply Assistant Proposal").isEnabled)
            host.askAssistant(nil)
            try await ui.settle()
            XCTAssertTrue(host.composerPresentation.isPresented)
            host.cancelOperation(nil)
            try await ui.settle()
            XCTAssertFalse(host.composerPresentation.isPresented)
            try shortcut("D", 2, [.shift, .command])
            try await ui.settle()
            XCTAssertTrue(host.isCatalogVisible)
            try shortcut("D", 2, [.shift, .command])
            try await ui.settle()
            XCTAssertFalse(host.isCatalogVisible)
            try command("Catalog")
            try await ui.settle()
            XCTAssertTrue(host.isCatalogVisible)
            try command("Drawing Board")
            try await ui.settle()
            XCTAssertFalse(host.isCatalogVisible)
            try command("Geoprocessing")
            try await ui.settle()
            XCTAssertTrue(host.isProcessingVisible)
            try command("Workbench")
            try await ui.settle()
            XCTAssertFalse(host.isProcessingVisible)
            try command("Layout")
            try await ui.settle()
            XCTAssertTrue(host.isLayoutVisible)
            XCTAssertFalse(try item("Layout", "Add Map Frame").isEnabled)
            try command("Layout")
            try await ui.settle()
            XCTAssertFalse(host.isLayoutVisible)
            try shortcut("L", 37, [.shift, .command])
            try await ui.settle()
            XCTAssertTrue(host.isLayoutVisible)
            try shortcut("L", 37, [.shift, .command])
            try await ui.settle()
            XCTAssertFalse(host.isLayoutVisible)
            XCTAssertEqual(ui.document.engine.revision(), rev)
            XCTAssertEqual(other.controller.studio.mode, previous)
        }
        try await visit(empty, saved)
        try await empty.capture("routes-empty")
        try command("Drawing Board")
        try await visit(saved, empty)
        XCTAssertEqual(empty.controller.studio.mode, .drawing)
        XCTAssertNotEqual(book.engine.documentId(), blank.engine.documentId())
        XCTAssertEqual(try Data(contentsOf: before.appending(path: "project.json")), bytes)
        try await saved.capture("routes-prior")
    }
}
