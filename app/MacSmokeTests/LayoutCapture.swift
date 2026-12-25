// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import MetalKit
import SwiftUI
import XCTest
@testable import BetterCartography

/// A fresh private document per scenario. Use the actual sidebar, canvas
/// and inspector views. Only the test host gets the Metal readback hook.
@MainActor
final class LayoutCapture {
    let document: MapDocument
    let layout: LayoutWorkspaceModel
    let page: LayoutPageSummary
    let manager: UndoManager
    let folder: URL

    init() throws {
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        folder = URL(fileURLWithPath: path, isDirectory: true).appendingPathComponent("evidence")
        let doc = MapDocument()
        let undo = try XCTUnwrap(doc.undoManager)
        undo.groupsByEvent = false
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "layout-smoke-\(UUID().uuidString)"))
        let model = LayoutWorkspaceModel(document: doc, defaults: defaults)
        model.canvasSize = CGSize(width: 925, height: 870)
        undo.beginUndoGrouping()
        let added = model.addPage(.a4, landscape: true)
        undo.endUndoGrouping()
        page = try XCTUnwrap(added)
        document = doc
        layout = model
        manager = undo
        model.isShown = true
    }

    func close() {
        layout.isShown = false
        UserDefaults.standard.removeObject(forKey: "LayoutProof.v1." + document.engine.documentId())
        document.close()
    }

    @discardableResult
    func edit<T>(_ action: () throws -> T) throws -> T {
        manager.beginUndoGrouping()
        defer { manager.endUndoGrouping() }
        return try action()
    }

    func capture(_ name: String) async throws {
        try await capture(name, inspector: LayoutInspectorTabs(model: layout))
    }

    func capture(_ name: String, inspector: some View) async throws {
        func workspace(_ pixels: NSImage?) -> some View {
            HStack(spacing: 0) {
                LayoutPagesSidebar(model: layout).frame(width: 260)
                Divider()
                LayoutPageCanvas(model: layout, capturedMetal: pixels).frame(width: 925)
                Divider()
                inspector.frame(width: 370)
            }
            .frame(height: 870)
            .background(Color(nsColor: .windowBackgroundColor))
            .environment(\.pendingDocumentEdits, document.pendingEdits)
        }
        let revision = document.engine.revision()
        let host = NSHostingView(rootView: workspace(nil))
        let window = present(host)
        defer { window.close() }
        try await Task.sleep(for: .milliseconds(330))
        let deadline = ContinuousClock.now.advanced(by: .seconds(20))
        while document.proof.plates.loading && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(80))
        }
        if document.proof.plates.enabled {
            _ = try XCTUnwrap(layout.drawRequest?.plates, document.proof.plates.failure ?? "Plates not ready")
        }
        let size = layout.canvasSize
        let image = try readback(size, name: name)
        host.rootView = workspace(image)
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertEqual(layout.canvasSize, size)
        try save(window, name)
    }

    func capturePanel(_ panel: some View, name: String) async throws {
        let host = NSHostingView(rootView: panel.background(Color(nsColor: .windowBackgroundColor)))
        let window = present(host)
        defer { window.close() }
        try await Task.sleep(for: .milliseconds(320))
        try save(window, name)
    }

    private func present(_ host: NSView) -> NSWindow {
        host.appearance = NSAppearance(named: .aqua)
        host.setFrameSize(host.fittingSize)
        let window = NSWindow(contentRect: host.bounds, styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.center()
        window.orderFront(nil)
        host.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        return window
    }

    private func save(_ window: NSWindow, _ name: String) throws {
        XCTAssertTrue(window.isVisible)
        let host = try XCTUnwrap(window.contentView)
        host.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        let rep = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: rep)
        try write(rep, name)
    }

    private func write(_ rep: NSBitmapImageRep, _ name: String) throws {
        let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try data.write(to: folder.appendingPathComponent(name + ".png"), options: .atomic)
        print("Captured \(name).png (\(rep.pixelsWide) × \(rep.pixelsHigh), \(data.count) bytes)")
    }

    /// NSView.cacheDisplay cannot capture CAMetalLayer. Run the live request
    /// once into a shared texture and fence the same queue before reading it.
    /// Also retain the independent raw readback alongside each native window.
    private func readback(_ size: CGSize, name: String) throws -> NSImage {
        let queue = try XCTUnwrap(CanvasGPU.queue)
        let renderer = LayoutPageRenderer(engine: document.engine, queue: queue)
        renderer.request = try XCTUnwrap(layout.drawRequest)
        let width = Int(size.width * 2), height = Int(size.height * 2)
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(
            pixelFormat: .bgra8Unorm, width: width, height: height, mipmapped: false)
        descriptor.storageMode = .shared
        descriptor.usage = [.renderTarget, .shaderRead, .shaderWrite]
        let texture = try XCTUnwrap(queue.device.makeTexture(descriptor: descriptor))
        let rendered = try renderer.renderArtwork(into: texture, viewSize: size)
        XCTAssertTrue(rendered)
        let fence = try XCTUnwrap(queue.makeCommandBuffer())
        fence.commit()
        fence.waitUntilCompleted()
        XCTAssertEqual(fence.status, .completed)
        var data = Data(count: width * height * 4)
        data.withUnsafeMutableBytes { (buffer: UnsafeMutableRawBufferPointer) in
            if let address = buffer.baseAddress {
                texture.getBytes(address, bytesPerRow: width * 4,
                    from: MTLRegionMake2D(0, 0, width, height), mipmapLevel: 0)
            }
        }
        var painted = 0
        for i in stride(from: 0, to: data.count, by: 16)
            where data[i+3] > 0 && min(data[i], data[i+1], data[i+2]) < 240 {
            painted += 1
        }
        XCTAssertGreaterThan(painted, 200, "Missing page artwork: \(name)")
        let provider = try XCTUnwrap(CGDataProvider(data: data as CFData))
        let info = CGBitmapInfo.byteOrder32Little.union(CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue))
        let image = try XCTUnwrap(CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
            bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: info,
            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent))
        try write(NSBitmapImageRep(cgImage: image), name + "-metal")
        return NSImage(cgImage: image, size: size)
    }
}
