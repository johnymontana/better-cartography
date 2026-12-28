// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

/// A clean test process with its own preferences, sample copy and screenshot
/// directory. Nothing here opens an existing package or drives another app.
final class StudioSmokeTests: XCTestCase {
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
            if !NSApp.isActive {
                let config = NSWorkspace.OpenConfiguration()
                config.activates = true
                config.createsNewApplicationInstance = false
                let instance = try await NSWorkspace.shared.openApplication(at: Bundle.main.bundleURL, configuration: config)
                guard instance.processIdentifier == ProcessInfo.processInfo.processIdentifier else {
                    throw Failure.requiresIsolatedHost
                }
            }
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
