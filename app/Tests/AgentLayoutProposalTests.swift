// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI
import Testing
#if CARTO_MAC_UI_SMOKE
@testable import BetterCartography
#endif

@MainActor @Suite(.serialized)
struct AgentLayoutProposalTests {
    @Test func compareBothPagesApplyBAndRevertOnlyTheFill() async throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let layout = LayoutWorkspaceModel(document: document)
        manager.beginUndoGrouping()
        let page = layout.addPage(.a4, landscape: true)
        manager.endUndoGrouping()
        let front = try #require(page)
        let engine = document.engine
        func add(_ json: String) throws -> String {
            manager.beginUndoGrouping()
            defer { manager.endUndoGrouping() }
            let added = try JSONValue.parse(engine.artAddText(pageId: front.id, specJson: json))
            document.consumeNativeHistory()
            return try #require(added["node"]?["id"]?.stringValue)
        }
        let title = try add(#"{"at_pt":[64,100],"name":"Title","content":"Larkspur Range","font":{"family":"Helvetica","size_pt":34}}"#)
        let label = try add(#"{"at_pt":[240,295],"name":"Summit","content":"Summit","font":{"family":"Helvetica","size_pt":18}}"#)
        manager.beginUndoGrouping()
        let locked = document.performEngineEdit("Lock Summit") { engine in
            try engine.artSetLocked(artId: label, locked: true)
        }
        manager.endUndoGrouping()
        try #require(locked)
        let revision = engine.revision()
        let arguments = try JSONValue.parse("""
        {"operation_id":"two-titles","title":"Two title treatments",
        "rationale":"Compare a larger heading with a bold blue heading. Keep the summit label in place.",
        "base_revision":\(revision),
        "steps":[{"operation":"art.text.set","arguments":{"art_id":"\(title)","font":{"size_pt":48}}}],
        "alternative_steps":[
          {"operation":"art.text.set","arguments":{"art_id":"\(title)","font":{"size_pt":58,"weight":700}}},
          {"operation":"art.node.set","arguments":{"art_id":"\(title)","fill":"#194978"}}]}
        """)
        let outcome = Outcome.decode(try engine.invoke(operationId: "agent.proposal.begin", argumentsJson: arguments.jsonText,
                                                      expectedRevision: revision, idempotencyKey: nil))
        try #require(outcome.tag == "success")
        let model = document.proposalModel
        model.accept(AgentToolCompletion(key: .init(runID: UUID(), index: 1), operationID: "agent.proposal.begin",
                                         arguments: arguments, expectedRevision: revision, outcome: outcome))
        let deadline = Date().addingTimeInterval(20)
        while model.isBusy, Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        try #require(model.canApply && model.comparesVariants, "\(model.message ?? "No review")")
        #expect(model.image === model.afterImage && model.applyTitle == "Apply A")
        #expect(!model.shownChanges.contains { $0.after == "#194978" })
        model.selectedVariant = "B"
        #expect(model.image === model.alternativeImage && model.applyTitle == "Apply B")
        #expect(model.shownChanges.contains { $0.after == "#194978" })
        #expect(engine.revision() == revision)
        try render(model)
        await model.apply()
        try #require(model.hasAppliedCard && model.record?.chosenVariant == "B")
        #expect(engine.revision() == revision + 1)
        let row = try #require(model.status?.rows.first { $0.path.hasSuffix("/fill") })
        #expect(row.revertState == "available")
        await model.revert(rowID: row.rowID)
        #expect(engine.revision() == revision + 2)
        #expect(model.status?.rows.first { $0.rowID == row.rowID }?.revertState == "reverted")
        let items = try JSONValue.parse(engine.artList(pageId: front.id)).arrayValue
        #expect(items?.first?["node"]?["kind"]?["font"]?["size_pt"]?.doubleValue == 58)
        #expect(items?.last?["node"]?["locked"] == .bool(true))
        #expect(items?.last?["node"]?["kind"]?["content"] == .string("Summit"))
    }

    private func render(_ model: AgentProposalModel) throws {
        #if CARTO_MAC_UI_SMOKE
        let rootPath = Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String
        let fallback = rootPath.map { $0 + "/evidence" }
        #else
        let fallback: String? = nil
        #endif
        guard let folder = ProcessInfo.processInfo.environment["CARTO_DESIGN_SYSTEM_RENDER_DIR"] ?? fallback else { return }
        _ = NSApplication.shared
        let host = NSHostingView(rootView: AgentProposalOverlay(model: model).frame(width: 1250, height: 800)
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
        let root = URL(fileURLWithPath: folder, isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let data = try #require(bitmap.representation(using: .png, properties: [:]))
        try data.write(to: root.appendingPathComponent("proposal-variants.png"))
    }
}
