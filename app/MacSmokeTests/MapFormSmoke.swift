// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI
import XCTest
@testable import BetterCartography

extension Journey {
    func reviewMapForm(_ document: MapDocument, layer: String) async throws {
        let snapshot = try document.engine.projectJson()
        let undo = document.undoManager?.undoActionName
        let key = "MapFormSmoke-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: key))
        defer { defaults.removePersistentDomain(forName: key) }
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full
        let chat = AgentChatModel(backend: NativeAgentChatBackend(document: document, settings: settings,
            prepareProfile: { _ in throw CocoaError(.fileReadNoSuchFile) }))
        defer { chat.invalidate(closing: true) }
        chat.composer = "I have neighborhood boundaries, total housing units and vacant units. What kind of map should I make for renters?"
        chat.submitComposer()
        try await wait("Choose a map form") { !chat.busy }
        guard case .ready(let source)? = chat.mapBrief?.evidence.mapForm else {
            XCTFail(chat.unavailable ?? "Missing selected district schema")
            return
        }
        XCTAssertNil(chat.mapBrief?.plan)
        XCTAssertEqual(source.layerID, layer)
        chat.confirmMapForm(.init(measure: .share, value: "vacant", denominator: "units", units: "housing units"),
                            for: source, document: document)
        let brief = try XCTUnwrap(chat.mapBrief)
        XCTAssertEqual(brief.plan?.steps.last?.skill?.id, "thematic-fill")
        XCTAssertEqual(brief.form?.expression, "vacant ÷ units · share of housing units")
        let panel = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 510, height: 920),
                             styleMask: .borderless, backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        defer { panel.close() }
        panel.contentView = NSHostingView(rootView: StudioPlanPanel(model: chat, document: document, returnToAsk: {})
            .background(Color(nsColor: .windowBackgroundColor)))
        panel.orderFront(nil)
        try await Task.sleep(for: .milliseconds(350))
        try capture(panel, "map-form")
        chat.closeBrief()
        XCTAssertNil(chat.mapBrief)
        XCTAssertEqual(try document.engine.projectJson(), snapshot)
        XCTAssertEqual(document.undoManager?.undoActionName, undo)
        XCTAssertEqual(document.state.selectedLayerIDs, [layer])
    }
}
