// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioBoardTests {
    @Test func railMovesAwayFromSelectionOrDocksForFullWidth() {
        let compact = CGSize(width: 800, height: 412)
        let rail = BoardRailPlacement.resolve(in: compact, avoiding: [])
        #expect(rail == .leading)
        guard let frame = rail.frame(in: compact) else { Issue.record("Missing floating tools"); return }
        let alternate = BoardRailPlacement.resolve(in: compact, avoiding: [frame])
        #expect(alternate == .trailing)
        #expect(alternate.frame(in: compact)?.intersects(frame) == false)
        #expect(BoardRailPlacement.resolve(in: compact, avoiding: [CGRect(origin: .zero, size: compact)]) == .docked)
        #expect(BoardRailPlacement.resolve(in: .init(width: 400, height: 145), avoiding: []) == .docked)
    }

    @Test func drawingUsesTheLiveCanvasAndRestoresDocks() throws {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let host = MapWindowController(document: doc)
        let canvas = try #require(host.canvas)
        let surface = canvas.view
        let revision = doc.engine.revision()
        let extent = doc.engine.viewExtent()
        #expect(host.switchStudio(to: .drawing))
        #expect(host.canvas?.view === surface)
        #expect(canvas.board.active)
        host.chooseAnchors(nil)
        #expect(canvas.board.tool == .anchors)
        host.choosePan(nil)
        #expect(canvas.board.tool == .pan)
        #expect(host.switchStudio(to: .workbench))
        #expect(!canvas.board.active)
        #expect(host.canvas?.view === surface)
        #expect(doc.engine.viewExtent() == extent)
        #expect(doc.engine.revision() == revision)
    }
}
