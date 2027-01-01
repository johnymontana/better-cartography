// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import MetalKit
import CartoEngine
import XCTest
@testable import BetterCartography

/// A clean test process with its own preferences, sample copy and screenshot
/// directory. Nothing here opens an existing package or drives another app.
final class StudioSmokeTests: XCTestCase {
    /// Journeys share a screenshot root, but may move or overwrite their own
    /// sources and packages. Use the test name even inside shared setup helpers.
    @MainActor
    func fixtureDirectory(in root: URL) throws -> URL {
        let folder = name.filter { $0.isLetter || $0.isNumber }
        let directory = root.appending(path: folder, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        return directory
    }

    @MainActor
    func testStudioFileIdentity() async throws {
        do { try await exerciseFileIdentity() }
        catch {
            print("Studio file journey failed: \(error)")
            throw error
        }
    }

    @MainActor
    private func exerciseFileIdentity() async throws {
        let sample = try await StudioSample.open()
        let document = sample.document
        let manager = NSDocumentController.shared
        defer { if manager.documents.contains(document) { document.close() } }
        let type = "com.bettercartography.bcarto.project"
        let first = sample.output.appending(path: "Watershed.bcarto", directoryHint: .isDirectory)
        let child = sample.output.appending(path: "Tributaries.bcarto", directoryHint: .isDirectory)
        func save(_ url: URL, _ operation: NSDocument.SaveOperationType) async throws {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                document.save(to: url, ofType: type, for: operation) { error in
                    if let error { continuation.resume(throwing: error) } else { continuation.resume() }
                }
            }
        }
        func rename(_ name: String) throws {
            XCTAssertTrue(document.performEngineEdit("Rename Layer", onError: { XCTFail(String(describing: $0)) }, {
                try $0.renameLayer(id: sample.rivers, name: name)
            }))
            XCTAssertEqual(document.engine.listLayers().first { $0.id == sample.rivers }?.name, name)
        }

        try await sample.resize(1280, 800)
        try await save(first, .saveOperation)
        let parent = document.engine.documentId()
        let original = try Data(contentsOf: first.appending(path: "project.json"))
        let chat = document.chatModel
        XCTAssertEqual(chat.documentID, parent)
        try await sample.settle()
        try await sample.capture("file-original")
        try rename("Headwaters")
        XCTAssertTrue(sample.controller.switchStudio(to: .drawing))
        try await save(child, .saveAsOperation)
        let fork = document.engine.documentId()
        XCTAssertNotEqual(parent, fork)
        XCTAssertEqual(document.engine.parentDocumentId(), parent)
        XCTAssertEqual(chat.documentID, fork)
        XCTAssertFalse(document.isDocumentEdited)
        XCTAssertTrue(document.undoManager?.canUndo == true)
        XCTAssertEqual(sample.controller.studio.mode, .drawing)
        try await sample.settle()
        try await sample.capture("file-copy")
        try rename("Temporary edit")
        XCTAssertTrue(sample.controller.switchStudio(to: .proof))
        try await sample.settle()
        // A resized map may still be rebuilding relief. The engine correctly
        // refuses replacement until those jobs have reached a terminal state.
        let deadline = ContinuousClock.now.advanced(by: .seconds(180))
        while document.engine.jobList().contains(where: { [.queued, .running, .cancelling].contains($0.state) }) {
            guard ContinuousClock.now < deadline else { throw StudioSample.Failure.terrainDidNotSettle }
            try await sample.settle()
        }
        print("Studio files: reverting the child in Proof Room")
        try document.revert(toContentsOf: child, ofType: type)
        try await sample.settle()
        XCTAssertEqual(sample.controller.studio.mode, .proof)
        XCTAssertEqual(document.engine.listLayers().first { $0.id == sample.rivers }?.name, "Headwaters")
        XCTAssertEqual(chat.documentID, fork)
        XCTAssertFalse(document.isDocumentEdited)
        XCTAssertTrue(sample.controller.switchStudio(to: .workbench))
        try rename("North Fork")
        XCTAssertTrue(sample.controller.switchStudio(to: .proof))
        print("Studio files: saving the new name in Proof Room")
        try await save(child, .saveOperation)
        XCTAssertEqual(try Data(contentsOf: first.appending(path: "project.json")), original)
        print("Studio files: duplicating the child")
        let duplicate = try XCTUnwrap(try document.duplicate() as? MapDocument)
        defer { if manager.documents.contains(duplicate) { duplicate.close() } }
        XCTAssertNotEqual(duplicate.engine.documentId(), fork)
        XCTAssertEqual(duplicate.engine.parentDocumentId(), fork)
        XCTAssertEqual(duplicate.engine.listLayers().first { $0.id == sample.rivers }?.name, "North Fork")
        duplicate.close()
        document.close()
        print("Studio files: reopening both packages")
        for (url, id, layer) in [(first, parent, "Rivers"), (child, fork, "North Fork")] {
            let (opened, existing) = try await manager.openDocument(withContentsOf: url, display: true)
            let map = try XCTUnwrap(opened as? MapDocument)
            defer { if manager.documents.contains(map) { map.close() } }
            XCTAssertFalse(existing)
            XCTAssertEqual(map.engine.documentId(), id)
            XCTAssertEqual(map.engine.listLayers().first { $0.id == sample.rivers }?.name, layer)
            XCTAssertEqual(map.chatModel.documentID, id)
            XCTAssertFalse(map.isDocumentEdited)
            let owner = map.engine.documentLifecycleControl()
            if map.engine.jobList().contains(where: { [.queued, .running].contains($0.state) }) {
                print("Studio files: closing a reopened map with an active job")
            }
            map.close()
            XCTAssertTrue(owner.isClosed())
        }
    }

    @MainActor
    func testWelcomeAndOfflineHelp() async throws {
        let documents = NSDocumentController.shared
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              documents.documents.isEmpty else { throw StudioSample.Failure.requiresIsolatedHost }
        let app = try XCTUnwrap(NSApp.delegate as? AppDelegate)
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let output = URL(fileURLWithPath: path)
        let package = output.appending(path: "Test Valley.bcarto", directoryHint: .isDirectory)
        let sample = try XCTUnwrap(Bundle.main.url(forResource: "Tetons", withExtension: "bcarto", subdirectory: "Samples"))
        try FileManager.default.copyItem(at: sample, to: package)
        let missing = output.appending(path: "Missing.bcarto", directoryHint: .isDirectory)
        XCTAssertNotNil(BundledSampleLoader.preview())
        let welcome = WelcomeWindowController(loadSample: {}, createMap: {}, chooseMap: {}, chooseModels: {},
                                              recentURLs: { [missing, package] })
        defer { welcome.close() }
        try await StudioSample.activateHost()
        welcome.present()
        let window = try XCTUnwrap(welcome.window)
        window.makeKeyAndOrderFront(nil)
        func capture(_ surface: NSWindow, _ name: String) async throws {
            surface.contentView?.layoutSubtreeIfNeeded()
            surface.displayIfNeeded()
            try await Task.sleep(for: .milliseconds(650))
            XCTAssertTrue(surface.isVisible)
            XCTAssertTrue(surface.isKeyWindow)
            let image = try await StudioWindowCapture.capture(surface)
            let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try png.write(to: output.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
        }
        XCTAssertEqual(window.contentView?.bounds.size, NSSize(width: 760, height: 530))
        try await capture(window, "welcome")
        XCTAssertEqual(window.contentMinSize, NSSize(width: 680, height: 440))
        window.setContentSize(NSSize(width: 680, height: 440))
        XCTAssertEqual(window.contentView?.bounds.size, window.contentMinSize)
        try await capture(window, "welcome-compact")
        window.setContentSize(NSSize(width: 760, height: 530))
        app.showStudioHelp(nil)
        let help = try XCTUnwrap(NSApp.windows.first { $0.title == "Better Cartography Help" && $0.isVisible })
        XCTAssertGreaterThanOrEqual(help.contentView?.bounds.width ?? 0, 500)
        try await capture(help, "help")
        XCTAssertGreaterThanOrEqual(help.contentMinSize.width, 360)
        help.close()
        XCTAssertTrue(documents.documents.isEmpty)
        let failed = try XCTUnwrap(welcome.model.openRecent(missing))
        await failed.value
        XCTAssertEqual(welcome.model.failedRecent, missing)
        XCTAssertTrue(window.isVisible && documents.documents.isEmpty)
        try await capture(window, "missing-recent")
        let opened = try XCTUnwrap(welcome.model.openRecent(package))
        await opened.value
        let map = try XCTUnwrap(documents.documents.first as? MapDocument)
        defer { if documents.documents.contains(map) { map.close() } }
        XCTAssertEqual(map.fileURL?.standardizedFileURL.path, package.standardizedFileURL.path)
        XCTAssertFalse(window.isVisible)
        XCTAssertNil(welcome.model.problem)
        map.close()
        let recent = WelcomeWindowController(loadSample: {}, createMap: {}, chooseMap: {}, chooseModels: {})
        defer { recent.close() }
        recent.present()
        let saved = try XCTUnwrap(recent.model.recentMaps.first { $0.lastPathComponent == package.lastPathComponent })
        let reopened = try XCTUnwrap(recent.model.openRecent(saved))
        await reopened.value
        let copy = try XCTUnwrap(documents.documents.first as? MapDocument)
        defer { copy.close() }
        XCTAssertEqual(copy.fileURL?.standardizedFileURL.path, package.standardizedFileURL.path)
        XCTAssertEqual(copy.state.layers.count, 4)
    }

    @MainActor
    func testKeyboardStrokeAndAppearance() async throws {
        let sample = try await StudioSample.open()
        defer { sample.document.close() }
        let document = sample.document
        try await sample.resize(1280, 800)
        sample.controller.showStyle(nil)
        let original = try document.engine.styleRules(layerId: sample.rivers)
        let width = try await sample.field("Width")
        try await sample.reveal(width)
        let value = width.string == "1.75" ? "2.25" : "1.75"
        let editor = try XCTUnwrap(width.delegate as? SQLTextView.Coordinator)
        XCTAssertTrue(editor.textView(width, doCommandBy: #selector(NSResponder.insertTab(_:))))
        try await sample.settle()
        let following = try XCTUnwrap(sample.window.firstResponder as? NSView)
        XCTAssertFalse(following === width)
        if let field = following as? NSTextView, let next = field.delegate as? SQLTextView.Coordinator {
            XCTAssertTrue(next.textView(field, doCommandBy: #selector(NSResponder.insertBacktab(_:))))
            try await sample.settle()
            XCTAssertTrue(sample.window.firstResponder === width, "Backtab must leave the next field")
        }
        try await sample.reveal(width)
        width.insertText(value, replacementRange: NSRange(location: 0, length: width.string.utf16.count))
        XCTAssertTrue(editor.textView(width, doCommandBy: #selector(NSResponder.insertNewline(_:))))
        for _ in 0..<15 {
            try await sample.settle()
            if try document.engine.styleRules(layerId: sample.rivers) != original { break }
        }
        let edited = try document.engine.styleRules(layerId: sample.rivers)
        var expected = original
        let rule = try XCTUnwrap(expected.rules.indices.last)
        let index = try XCTUnwrap(expected.rules[rule].layers.firstIndex { $0.kind == .stroke })
        guard case var .stroke(stroke) = expected.rules[rule].layers[index] else { return XCTFail("Expected Rivers stroke") }
        stroke.width = .constant(try XCTUnwrap(Double(value)))
        expected.rules[rule].layers[index] = .stroke(stroke: stroke)
        XCTAssertEqual(edited, expected)
        let revision = document.engine.revision()
        try await sample.reveal(width)
        let selected = NSRange(location: 0, length: value.utf16.count)
        width.setSelectedRange(selected)
        for (appearance, name) in [(NSAppearance.Name.aqua, "light"), (.darkAqua, "dark"),
                                   (.accessibilityHighContrastDarkAqua, "contrast")] {
            let preview = CartoAccessibilityPreviewOptions(increasedContrast: name == "contrast",
                                                           reduceTransparency: name == "contrast")
            sample.controller.inspector?.previewStyle(preview)
            sample.controller.layersContext?.smokeAppearance = preview
            sample.window.appearance = try XCTUnwrap(NSAppearance(named: appearance))
            try await sample.settle()
            XCTAssertTrue(sample.window.firstResponder === width)
            XCTAssertEqual(width.selectedRange(), selected)
            XCTAssertEqual(width.string, value)
            XCTAssertTrue(width.accessibilityHelp()?.contains("pt") == true)
            XCTAssertGreaterThanOrEqual(width.enclosingScrollView?.layer?.borderWidth ?? 0, name == "contrast" ? 3 : 2)
            XCTAssertGreaterThanOrEqual(width.visibleRect.height, 15)
            XCTAssertEqual(try document.engine.styleRules(layerId: sample.rivers), expected)
            XCTAssertEqual(document.engine.revision(), revision)
            try await sample.capture("stroke-\(name)")
        }
        try await sample.resize(800, 500)
        sample.controller.showStyle(nil)
        try await sample.reveal(width)
        XCTAssertEqual(width.string, value)
        XCTAssertGreaterThanOrEqual(width.visibleRect.width, 70)
        try await sample.capture("stroke-compact")
        sample.controller.preparePanelFocusMove()
        document.undoManager?.undo()
        try await sample.settle()
        XCTAssertEqual(try document.engine.styleRules(layerId: sample.rivers), original)
    }

    @MainActor
    func testResizeWhileEditing() async throws {
        let sample = try await StudioSample.open()
        defer { sample.document.close() }
        let host = sample.controller
        try await sample.resize(1280, 790)
        let revision = sample.document.engine.revision()
        host.showStyle(nil)
        host.toggleAttributeTable(nil)
        let filter = try await sample.field("Filter")
        try await sample.reveal(filter)
        filter.insertText("CASE WHEN (", replacementRange: NSRange(location: 0, length: filter.string.utf16.count))
        let selection = NSRange(location: 5, length: 4)
        filter.setSelectedRange(selection)
        let typing = try XCTUnwrap(filter.undoManager)
        for width in [1100, 1099, 900, 899, 800, 1280] {
            try await sample.resize(CGFloat(width), width == 800 ? 500 : 740)
            if width == 800 {
                host.toggleInspector(nil)
                host.toggleLayersSidebar(nil)
                try await sample.settle()
                XCTAssertNotNil(host.transitionRefusal)
            }
            XCTAssertTrue(sample.window.firstResponder === filter && filter.undoManager === typing)
            XCTAssertEqual(filter.selectedRange(), selection)
            XCTAssertEqual(filter.string, "CASE WHEN (")
            XCTAssertFalse(filter.isHiddenOrHasHiddenAncestor)
            XCTAssertGreaterThanOrEqual(filter.visibleRect.height, min(16, filter.bounds.height),
                                        "Filter is below the fold at \(width)")
            XCTAssertEqual(sample.document.engine.revision(), revision)
            XCTAssertEqual(sample.document.state.selectedLayerID, sample.rivers)
            if [800, 1100, 1280].contains(width) {
                try await sample.capture("draft-\(width)")
            }
        }
    }
}

@MainActor
struct StudioSample {
    let document: MapDocument
    let window: NSWindow
    let controller: MapWindowController
    let rivers: String
    let output: URL

    enum Failure: Error { case requiresIsolatedHost, terrainDidNotSettle }

    // An admitted scene alone is insufficient. Each visible proof must
    // have submitted real artwork, including when the first GPU lease
    // was still in flight as the second pane attempted to draw.
    static func printedPanes(_ view: NSView) -> Int {
        let sizes = proofDrawables(view)
        if sizes.count == 2 { XCTAssertEqual(sizes.first, sizes.last, "Compare the same backing pixels") }
        return sizes.count
    }

    private static func proofDrawables(_ view: NSView) -> [CGSize] {
        guard !view.isHidden else { return [] }
        if let metal = view as? MTKView, let page = metal.delegate as? LayoutPageRenderer,
           page.request?.plates != nil, page.presentedArtwork { return [metal.drawableSize] }
        return view.subviews.flatMap { proofDrawables($0) }
    }

    static func activateHost() async throws {
        if !NSApp.isActive {
            let config = NSWorkspace.OpenConfiguration()
            config.activates = true
            config.createsNewApplicationInstance = false
            let instance = try await NSWorkspace.shared.openApplication(at: Bundle.main.bundleURL, configuration: config)
            guard instance.processIdentifier == ProcessInfo.processInfo.processIdentifier else {
                throw Failure.requiresIsolatedHost
            }
        }
    }

    static func open() async throws -> Self {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSDocumentController.shared.documents.isEmpty else { throw Failure.requiresIsolatedHost }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let document = try await BundledSampleLoader.makeDocument()
        do {
            let layer = try XCTUnwrap(document.state.layers.first { $0.name == "Rivers" })
            document.state.selectedLayerIDs = [layer.id]
            NSDocumentController.shared.addDocument(document)
            document.makeWindowControllers()
            try await activateHost()
            document.showWindows()
            let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
            let window = try XCTUnwrap(controller.window)
            window.makeKeyAndOrderFront(nil)
            let sample = Self(document: document, window: window, controller: controller,
                              rivers: layer.id, output: URL(fileURLWithPath: path))
            let deadline = ContinuousClock.now.advanced(by: .seconds(180))
            while try !window.isVisible || document.engine.placedLabels().isEmpty ||
                    !document.engine.terrainRenderStatus().contains(where: { $0.displayedQuality == .final }) {
                guard ContinuousClock.now < deadline else { throw Failure.terrainDidNotSettle }
                try await sample.settle()
            }
            return sample
        } catch {
            document.close()
            throw error
        }
    }

    func settle() async throws {
        window.contentView?.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        try await Task.sleep(for: .milliseconds(180))
    }

    func resize(_ width: CGFloat, _ height: CGFloat) async throws {
        let requested = NSSize(width: width, height: height)
        window.setFrame(NSRect(origin: window.frame.origin, size: requested), display: true)
        try await settle()
        XCTAssertEqual(window.frame.size, requested)
    }

    func field(_ label: String) async throws -> NSTextView {
        func match(_ view: NSView) -> NSTextView? {
            if view.isHidden { return nil }
            if let field = view as? NSTextView, field.accessibilityLabel() == label { return field }
            for child in view.subviews {
                if let field = match(child) { return field }
            }
            return nil
        }
        let content = try XCTUnwrap(window.contentView)
        for _ in 0..<25 {
            if let field = match(content) { return field }
            try await settle()
        }
        return try XCTUnwrap(match(content), "Expected \(label)")
    }

    func reveal(_ field: NSTextView) async throws {
        if let control = field.enclosingScrollView { control.scrollToVisible(control.bounds) }
        XCTAssertTrue(window.makeFirstResponder(field))
        try await settle()
    }

    func capture(_ name: String) async throws {
        let image = try await StudioWindowCapture.capture(window)
        let data = try XCTUnwrap(image.representation(using: .png, properties: [:]))
        try data.write(to: output.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
    }
}
