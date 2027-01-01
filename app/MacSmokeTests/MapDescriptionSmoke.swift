// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import SwiftUI
import XCTest
@testable import BetterCartography

extension Journey {
    func mapDescription() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let source = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../evals/skills/data/district-rates.geojson").standardized
        let layer = try nativeEdit(document) {
            let id = try engine.importVector(path: source.path, name: "Districts").id
            document.registerEngineUndo(actionName: "Import districts", changesSchema: true)
            return id
        }
        document.state.refresh(from: engine)
        document.state.selectedLayerIDs = [layer]
        let model = ThematicInspectorModel(document: document)
        try await waitForFields(model, "Description districts")
        model.draft.recipe.valueSql = #"100.0 * "vacant""#
        model.draft.denominator = #""units""#
        model.draft.recipe.units = "%"
        model.draft.recipe.method = "manual"
        model.draft.recipe.classes = 3
        model.draft.cuts = "20, 40"
        try await runClassificationPreview(model, "Description districts")
        try nativeEdit(document) { XCTAssertTrue(model.commit(), model.message ?? "Could not classify the districts") }
        let (page, frame) = try nativeEdit(document) {
            let page = try JSONValue.parse(engine.pageAdd(specJson: #"{"name":"Housing","size_pt":[612,700]}"#))
            let id = try XCTUnwrap(page["id"]?.stringValue)
            let frame = try JSONValue.parse(engine.artAddFrame(pageId: id,
                specJson: #"{"name":"Harbor","at_pt":[40,50],"size_pt":[532,320],"center":[222639,111342],"scale_denominator":2500000}"#))
            let frameID = try XCTUnwrap(frame["node"]?["id"]?.stringValue)
            _ = try engine.pageLegendAdd(pageId: id, specJson: #"{"frame":"\#(frameID)","at_pt":[40,400]}"#)
            document.consumeNativeHistory()
            return (id, frameID)
        }
        document.state.refresh(from: engine)
        document.state.activePageID = page
        document.state.selectedArtIDs = [frame]
        let revision = engine.revision()
        let before = try engine.projectJson()
        let undo = document.undoManager?.undoActionName
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/descriptions", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let read = analysisTurn("read_skill", #"{"id":"map-description"}"#)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [read],
            capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "description", name: "Scripted description", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        chat.composer = "Write alt text and a longer explanation of this vacancy map for readers who cannot see it."
        chat.submitComposer()
        try await wait("Description context") { chat.question != nil || !chat.busy }
        let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "No description context")
        XCTAssertTrue(question.question.contains("measure | place | period"))
        chat.composer = "Vacancy rate | Harbor districts | 2025"
        chat.submitComposer()
        try await wait("Draft map descriptions") { !chat.busy }
        let draft = try XCTUnwrap(chat.mapDescription, chat.rows.last?.text ?? "No description")
        XCTAssertTrue(chat.canReviewDescription(draft) && draft.isCurrent(document))
        XCTAssertTrue(draft.short.contains("4 of 6 usable values are at least 20 percent"))
        XCTAssertTrue(draft.detailed.contains("one is zero"))
        let controller = NSHostingController(rootView: MapDescriptionEditor(draft: draft, document: document, chat: chat))
        let window = NSWindow(contentViewController: controller)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        window.setContentSize(NSSize(width: 640, height: 620))
        window.makeKeyAndOrderFront(nil)
        try await Task.sleep(for: .milliseconds(350))
        let short = try XCTUnwrap(find(controller.view) { (text: NSTextView) in text.string == draft.short })
        let detailed = try XCTUnwrap(find(controller.view) { (text: NSTextView) in text.string == draft.detailed })
        XCTAssertTrue(short.isEditable && detailed.isEditable)
        XCTAssertTrue(short.isAccessibilityElement() && detailed.isAccessibilityElement())
        try capture(window, "map-description")
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(try engine.projectJson(), before)
        XCTAssertEqual(document.undoManager?.undoActionName, undo)
        document.state.selectedArtIDs = ["another-frame"]
        XCTAssertFalse(draft.isCurrent(document))
    }
}
