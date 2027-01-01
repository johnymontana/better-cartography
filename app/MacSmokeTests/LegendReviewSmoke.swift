// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import SwiftUI
import XCTest
@testable import BetterCartography

extension Journey {
    func legendReview() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let source = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../evals/skills/data/legend-districts.geojson").standardized
        // The import registers Undo. Close its group here as for every other
        // scripted edit, or it keeps the history admission the assistant needs.
        let layer = try nativeEdit(document) { try importThematicLayer(source, in: document) }
        document.state.selectedLayerIDs = [layer]
        let model = ThematicInspectorModel(document: document)
        try await waitForFields(model, "Legend districts")
        model.draft.recipe.valueSql = #"100.0 * "vacant""#
        model.draft.denominator = #""units""#
        model.draft.recipe.units = "%"
        model.draft.recipe.method = "manual"
        model.draft.recipe.classes = 3
        model.draft.cuts = "10, 20"
        try await runClassificationPreview(model, "Legend districts")
        let report = try XCTUnwrap(model.report)
        XCTAssertEqual(report.summary.counts, [2, 1, 1])
        XCTAssertEqual(report.zeroValues, 1)
        XCTAssertEqual(report.summary.nulls, 1)
        XCTAssertEqual(report.summary.zeroDenominators, 1)
        try nativeEdit(document) { XCTAssertTrue(model.commit(), model.message ?? "Classification failed") }

        let (pageID, key, original) = try nativeEdit(document) {
            _ = try engine.setCrs(crs: "EPSG:3857")
            let page = try JSONValue.parse(engine.pageAdd(specJson: #"{"name":"Vacancy","size_pt":[612,640]}"#))
            let pageID = try XCTUnwrap(page["id"]?.stringValue)
            _ = try engine.artAddText(pageId: pageID,
                specJson: #"{"content":"Vacancy by district","at_pt":[46,46],"font":{"family":"Helvetica","size_pt":22,"weight":700}}"#)
            let frame = try JSONValue.parse(engine.artAddFrame(pageId: pageID,
                specJson: #"{"name":"Districts","at_pt":[46,60],"size_pt":[520,350],"center":[166979,111342],"scale_denominator":1900000}"#))
            let frameID = try XCTUnwrap(frame["node"]?["id"]?.stringValue)
            let keyRecord = try JSONValue.parse(engine.pageLegendAdd(pageId: pageID,
                specJson: #"{"name":"Vacancy","frame":"\#(frameID)","at_pt":[58,426],"heading":"Vacant homes (%) · synthetic districts","font":{"family":"Helvetica","size_pt":13}}"#))
            let key = try XCTUnwrap(keyRecord["node"]?["id"]?.stringValue)
            let entries = try XCTUnwrap(keyRecord["entries"]?.arrayValue)
            XCTAssertEqual(entries.count, 5)
            let entry = try XCTUnwrap(entries.first?["id"])
            let original = try XCTUnwrap(entries.first?["label"]?.stringValue)
            do {
                let admission = try engine.documentLifecycleControl().beginNativeEdit()
                defer { admission.finish() }
                let action = #"{"op":"set","entry_id":\#(entry.jsonText),"label":"Below 15%"}"#
                XCTAssertTrue(try engine.pageLegendEditOverride(admission: admission, artId: key,
                                                                expectedRevision: engine.revision(), actionJson: action))
            }
            document.consumeNativeHistory()
            return (pageID, key, original)
        }
        document.state.refresh(from: engine)
        document.state.activePageID = pageID
        document.state.selectedArtIDs = [key]
        let revision = engine.revision()
        let before = try JSONValue.parse(engine.pageLegendGet(artId: key))
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/legend", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let read = analysisTurn("read_skill", #"{"id":"legend-review"}"#)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [read, read],
            capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "legend", name: "Scripted legend review", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        chat.composer = "I changed the vacancy breaks and edited the key by hand. Is it still accurate?"
        chat.submitComposer()
        try await wait("Inspect the linked legend") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed, chat.rows.last?.text ?? "No legend review")
        XCTAssertTrue(chat.rows.contains { $0.text.contains("Below 15%") && $0.text.contains("≥ 10%") })
        let panel = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 650, height: 1000),
                             styleMask: .borderless, backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        defer { panel.close() }
        let presentation = InspectorPresentationContext(document: document)
        _ = presentation.claimInitialLoad()
        panel.contentView = NSHostingView(rootView: AgentChatPanel(model: chat, document: document)
            .environment(\.inspectorPresentationContext, presentation)
            .padding().background(Color(nsColor: .windowBackgroundColor)))
        panel.orderFront(nil)
        try await Task.sleep(for: .milliseconds(350))
        try capture(panel, "legend-review")
        chat.newConversation()
        chat.composer = "Restore the source label for legend entry 1"
        chat.submitComposer()
        try await wait("Review the proposed source label") { chat.question != nil || !chat.busy }
        let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing label review")
        XCTAssertTrue(question.question.contains("Below 15%") && question.question.contains(original))
        XCTAssertEqual(engine.revision(), revision)
        try await Task.sleep(for: .milliseconds(350))
        try capture(panel, "legend-restore")
        AgentQuestionOptions(model: chat, question: question).choose("Restore source label")
        try await wait("Verify the restored label") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed, chat.rows.last?.text ?? "No restore result")
        XCTAssertEqual(engine.revision(), revision + 1)
        let after = try JSONValue.parse(engine.pageLegendGet(artId: key))
        XCTAssertEqual(after["entries"]?.arrayValue?.first?["label"], .string(original))
        XCTAssertEqual(after["entries"]?.arrayValue?.dropFirst(), before["entries"]?.arrayValue?.dropFirst())
        try await pageProof(document, pageID: pageID, name: "legend-proof")
        document.undoManager?.undo()
        try await wait("Undo one legend edit") { engine.revision() == revision + 2 }
        XCTAssertEqual(try JSONValue.parse(engine.pageLegendGet(artId: key))["entries"], before["entries"])
    }
}
