// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import Testing
#if CARTO_MAC_UI_SMOKE
@testable import BetterCartography
#endif

@MainActor @Suite(.serialized)
struct FreezeArtworkTests {
    private func fixture(_ document: MapDocument) throws -> (LayoutWorkspaceModel, FreezeArtworkModel, String) {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: file) }
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"High Route"},
        "geometry":{"type":"LineString","coordinates":[[0.1,0.1],[0.4,0.58],[0.9,0.9]]}}]}
        """#.utf8).write(to: file)
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        let imported = document.performEngineEdit("Import") { engine in
            _ = try engine.importVector(path: file.path, name: "High Route")
            return true
        }
        manager.endUndoGrouping()
        try #require(imported)
        let defaults = try #require(UserDefaults(suiteName: "freeze-\(UUID().uuidString)"))
        let layout = LayoutWorkspaceModel(document: document, defaults: defaults)
        manager.beginUndoGrouping()
        let page = layout.addPage(.a4, landscape: false)
        manager.endUndoGrouping()
        _ = try #require(page)
        manager.beginUndoGrouping()
        let frame = layout.addMapFrame()
        manager.endUndoGrouping()
        let layer = try #require(document.engine.listLayers().first { $0.name == "High Route" })
        return (layout, try FreezeArtworkModel(layer: layer, layout: layout), try #require(frame))
    }

    @Test func reviewFreezeEditAnAnchorAndUndoTwice() async throws {
        let document = MapDocument()
        defer { document.close() }
        let (layout, model, frame) = try fixture(document)
        let manager = try #require(document.undoManager)
        let revision = document.engine.revision()
        #expect(model.options.frame == frame && model.options.clip && model.options.hideOriginal)
        await model.prepare()
        let report = try #require(model.report, "\(model.errorMessage ?? "No freeze report")")
        #expect(report.paths > 0 && report.featureCount == 1)
        #expect(!report.losses.isEmpty && report.unavailable.isEmpty)
        #expect(document.engine.revision() == revision)
        try #require(model.canApply)
        manager.beginUndoGrouping()
        let changed = model.apply()
        manager.endUndoGrouping()
        try #require(changed)
        #expect(document.engine.revision() == revision + 1)
        #expect(manager.undoActionName == "Freeze to Artwork")
        let group = try #require(layout.selection.items.first)
        #expect(group.kind == .group && layout.expandedItemGroups.contains(group.id))
        #expect(layout.frameOverrides(frame)?.layers.first?.frameVisible == false)
        #expect(!model.apply())

        let path = try #require(layout.pageItems.first { $0.kind == .path && $0.name == "Path" })
        layout.selectItems([path.id])
        layout.tool = .anchor
        let node = try #require(layout.anchorPath?.nodes.first)
        layout.selectNodes([node.id])
        let before = try document.engine.artPathGet(artId: path.id)
        manager.beginUndoGrouping()
        let moved = layout.commitNodeCoordinate("50", vertical: false)
        manager.endUndoGrouping()
        try #require(moved)
        #expect(manager.undoActionName == "Move Anchor")
        #expect(try document.engine.artPathGet(artId: path.id) != before)
        manager.undo(); document.consumeNativeHistory()
        #expect(try document.engine.artPathGet(artId: path.id) == before)
        #expect(manager.undoActionName == "Freeze to Artwork")
        manager.undo(); document.consumeNativeHistory()
        #expect(layout.pageItems.map(\.id) == [frame])
        #expect(layout.frameOverrides(frame)?.layers.first?.frameVisible == true)
    }

    @Test func cancelAndReconfigureDoNotMutateTheDocument() async throws {
        let document = MapDocument()
        defer { document.close() }
        let (layout, model, frame) = try fixture(document)
        let revision = document.engine.revision()
        let task = Task { await model.prepare() }
        await Task.yield()
        model.cancel()
        task.cancel()
        await task.value
        #expect(!model.preparing && !model.canApply && model.report == nil)
        await model.prepare()
        try #require(model.canApply)
        let original = model.report?.snapshot
        model.options.clip = false
        model.options.hideOriginal = false
        #expect(!model.canApply && !model.apply())
        await model.prepare()
        #expect(model.canApply && model.report?.snapshot != original)
        model.cancel()
        #expect(!model.apply())
        #expect(document.engine.revision() == revision)
        #expect(layout.pageItems.map(\.id) == [frame])
        #expect(layout.frameOverrides(frame)?.layers.first?.frameVisible == true)
    }

    @Test func renderPreparedSheet() async throws {
        let document = MapDocument()
        defer { document.close() }
        let (_, model, _) = try fixture(document)
        await model.prepare()
        try #require(model.canApply)
        try render(model)
    }

    @Test func frameChoiceAndInterveningEditsInvalidateTheReview() async throws {
        let document = MapDocument()
        defer { document.close() }
        let (layout, _, first) = try fixture(document)
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping()
        let added = layout.addMapFrame()
        manager.endUndoGrouping()
        let second = try #require(added)
        let layer = try #require(document.engine.listLayers().first)
        let model = try FreezeArtworkModel(layer: layer, layout: layout)
        #expect(model.options.frame == second)
        await model.prepare()
        try #require(model.canApply)
        model.options.frame = first
        #expect(!model.canApply)
        await model.prepare()
        try #require(model.canApply)
        manager.beginUndoGrouping()
        let extra = layout.addMapFrame()
        manager.endUndoGrouping()
        let extraID = try #require(extra)
        let revision = document.engine.revision()
        // With groupsByEvent disabled an empty group masks the previous
        // undo name. The rejected operation must not register any undo.
        let changed = model.apply()
        #expect(!changed && model.errorMessage != nil)
        #expect(document.engine.revision() == revision)
        #expect(manager.undoActionName == "Add Map Frame")
        manager.undo()
        document.consumeNativeHistory()
        #expect(!layout.pageItems.contains { $0.id == extraID })
        #expect(layout.pageItems.contains { $0.id == second })
    }

    private func render(_ model: FreezeArtworkModel) throws {
        _ = NSApplication.shared
        let host = NSHostingView(rootView: FreezeArtworkSheet(model: model)
            .background(Color(nsColor: .windowBackgroundColor)))
        host.appearance = NSAppearance(named: .aqua)
        host.setFrameSize(host.fittingSize)
        let window = NSWindow(contentRect: host.bounds, styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        #if CARTO_MAC_UI_SMOKE
        window.center()
        window.orderFront(nil)
        #endif
        defer { window.close() }
        host.layoutSubtreeIfNeeded(); window.displayIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        #expect(host.bounds.width >= 450 && host.bounds.height >= 500)
        #if CARTO_MAC_UI_SMOKE
        let rootPath = Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String
        let fallback = rootPath.map { $0 + "/evidence" }
        #else
        let fallback: String? = nil
        #endif
        if let directory = ProcessInfo.processInfo.environment["CARTO_DESIGN_SYSTEM_RENDER_DIR"] ?? fallback {
            let root = URL(fileURLWithPath: directory, isDirectory: true)
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
            let data = try #require(bitmap.representation(using: .png, properties: [:]))
            try data.write(to: root.appendingPathComponent("freeze-artwork.png"))
        }
    }
}
