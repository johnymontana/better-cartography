// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import MetalKit
import SwiftUI
import XCTest
@testable import BetterCartography

/// An application-hosted test. No external process gets permission to inspect
/// the screen, send keystrokes or manipulate somebody else's document.
final class TetonsSmokeTests: XCTestCase {
    @MainActor
    func testWelcomeToExport() async throws {
        // Only the app-hosted test sees the generated application's type declarations.
        let types = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "UTExportedTypeDeclarations") as? [[String: Any]])
        for identifier in ["com.bettercartography.layout-page", "com.bettercartography.layout-symbol"] {
            let type = try XCTUnwrap(types.first { $0["UTTypeIdentifier"] as? String == identifier }, identifier)
            let parents = try XCTUnwrap(type["UTTypeConformsTo"] as? [String], identifier)
            XCTAssertTrue(parents.contains("public.data"), identifier)
        }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let journey = Journey(root: URL(fileURLWithPath: path, isDirectory: true))
        do {
            try await journey.run()
        } catch {
            try journey.log("Failed: \(error)")
            throw error
        }
    }
}

private struct Failure: Error, CustomStringConvertible {
    let description: String
    init(_ message: String) { description = message }
}

@MainActor
private struct Journey {
    let root: URL
    var evidence: URL { root.appending(path: "evidence", directoryHint: .isDirectory) }

    func log(_ message: String) throws {
        print("Tetons smoke: \(message)")
        let output = try FileHandle(forWritingTo: evidence.appending(path: "smoke.log"))
        defer { try? output.close() }
        try output.seekToEnd()
        try output.write(contentsOf: Data("\(Date()) \(message)\n".utf8))
    }

    func wait(_ description: String, timeout: Duration = .seconds(90), until ready: () throws -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: timeout)
        while try !ready() {
            guard ContinuousClock.now < deadline else { throw Failure("Timed out: \(description)") }
            try await Task.sleep(for: .milliseconds(150))
        }
    }

    func menu(_ menu: String, _ title: String) throws {
        let submenu = try XCTUnwrap(NSApp.mainMenu?.item(withTitle: menu)?.submenu)
        submenu.update()
        let item = try XCTUnwrap(submenu.item(withTitle: title))
        let action = try XCTUnwrap(item.action)
        guard item.isEnabled, NSApp.sendAction(action, to: item.target, from: item) else {
            throw Failure("Menu action unavailable: \(menu) → \(title)")
        }
    }

    func find<T: NSView>(_ view: NSView, matching predicate: (T) -> Bool) -> T? {
        if let match = view as? T, predicate(match) { return match }
        for child in view.subviews {
            if let result = find(child, matching: predicate) { return result }
        }
        return nil
    }

    /// Capture only the test's window content. Metal is read separately below.
    func capture(_ window: NSWindow, _ name: String) throws {
        guard window.isVisible else { throw Failure("Invisible window: \(name)") }
        let view = try XCTUnwrap(window.contentView)
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        try write(rep, name)
    }

    func write(_ rep: NSBitmapImageRep, _ name: String) throws {
        let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        let output = evidence.appending(path: "\(name).png")
        try data.write(to: output, options: .withoutOverwriting)
        guard try Data(contentsOf: output).starts(with: [137, 80, 78, 71, 13, 10, 26, 10]) else {
            throw Failure("Invalid capture: \(name).png")
        }
    }

    func run() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate, NSDocumentController.shared.documents.isEmpty else {
            throw Failure("Expected a clean, isolated application host")
        }
        guard CanvasGPU.queue != nil else { throw Failure("No Metal device or command queue") }
        NSApp.activate()
        try log("Application launched. Opening the bundled sample.")
        try menu("Window", "Welcome")
        let welcome = try XCTUnwrap(NSApp.windows.first { $0.windowController is WelcomeWindowController })
        try capture(welcome, "welcome")
        let content = try XCTUnwrap(welcome.contentView)
        let button = try XCTUnwrap(find(content) { (button: NSButton) in button.title == "Open Sample" })
        guard button.isEnabled else { throw Failure("Open Sample is disabled") }
        button.performClick(nil)
        let manager = NSDocumentController.shared
        try await wait("Open Sample did not display the Tetons map") {
            manager.documents.count == 1 && manager.documents.first?.windowForSheet?.isVisible == true
        }
        let sample = try XCTUnwrap(manager.documents.first as? MapDocument)
        defer { if manager.documents.contains(sample) { sample.close() } }
        guard sample.fileURL == nil, sample.isDocumentEdited,
              Set(sample.state.layers.map(\.name)) == Set(["Relief", "Lakes", "Rivers", "Towns"]) else {
            throw Failure("Sample was not a fresh Tetons document")
        }
        let identity = sample.engine.documentId()
        let relief = try XCTUnwrap(sample.state.layers.first { $0.kind == "terrain" && $0.name == "Relief" })
        let lakes = try XCTUnwrap(sample.state.layers.first { $0.name == "Lakes" && $0.kind == "vector" })
        let window = try XCTUnwrap(sample.windowForSheet)
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        try await rendered(sample, "sample", terrainIDs: [relief.id])
        // GitHub's display can open an 800 × 500 document. Give the live
        // inspector room for the question, Skill receipt and engine result.
        let initialSize = try XCTUnwrap(window.contentView).bounds.size
        window.setContentSize(NSSize(width: 1320, height: 1260))
        try await projectionSkill(sample, controller: controller, window: window)
        try await joinFigures(sample, controller: controller, window: window)
        try await districtClassification()
        try await visitorCircles()
        window.makeKeyAndOrderFront(nil)
        window.setContentSize(initialSize)

        // Run and Add are the bound actions of the visible surface recipe.
        sample.state.selectedLayerIDs = [relief.id]
        try menu("View", "Geoprocessing")
        let workspace = try XCTUnwrap(controller.processingWorkspace)
        let model = workspace.surface
        try await wait("Build Terrain Surface did not mount") {
            controller.isProcessingVisible && workspace.recipe == .surface && model.sourceID == relief.id
        }
        model.contourInterval = "100"
        let revision = sample.engine.revision()
        guard model.run() != nil else { throw Failure("Could not start the surface recipe") }
        try await wait("Generating contours") { model.stage.featureCount != nil || model.stage.message != nil }
        guard let count = model.stage.featureCount, count > 0, model.stage.surfacePreview != nil,
              sample.engine.revision() == revision else {
            throw Failure(model.stage.message ?? "No contour preview, or Run changed the document")
        }
        try capture(window, "contours")
        model.add()
        let group = try XCTUnwrap(sample.state.selectedLayerID)
        let derived = try XCTUnwrap(sample.state.layers.first { $0.parentId == group && $0.kind == "terrain" })
        let contours = try XCTUnwrap(sample.state.layers.first { $0.parentId == group && $0.kind == "vector" })
        guard try sample.engine.contourSourceInfo(layerId: contours.id).interval == 100 else {
            throw Failure("Wrong contour interval")
        }
        try log("Added \(count) contour features at 100 m.")
        try menu("View", "Geoprocessing")
        guard !controller.isProcessingVisible else { throw Failure("Could not return to the map") }

        // The inspector's edit path, without synthesizing a slider gesture.
        sample.state.selectedLayerIDs = [lakes.id]
        guard sample.performEngineEdit("Change Opacity", onError: { XCTFail(String(describing: $0)) }, {
            try $0.setLayerOpacity(id: lakes.id, opacity: 0.5)
        }) else { throw Failure("The Lakes opacity edit failed") }
        let url = root.appending(path: "Smoketest.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            sample.save(to: url, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        guard !sample.isDocumentEdited else { throw Failure("Save left uncommitted edits") }
        sample.close()
        try await wait("Closing the original map") { manager.documents.isEmpty }
        let (opened, alreadyOpen) = try await manager.openDocument(withContentsOf: url, display: true)
        let reopened = try XCTUnwrap(opened as? MapDocument)
        defer { reopened.close() }
        guard !alreadyOpen, reopened !== sample, reopened.engine.documentId() == identity,
              reopened.state.layers.contains(where: { $0.id == lakes.id && $0.opacity == 0.5 }),
              reopened.state.layers.contains(where: { $0.id == contours.id && $0.parentId == group }),
              try reopened.engine.terrainSurfaceRecipe(layerId: group)?.contourIntervalM == 100 else {
            throw Failure("Saved document identity, contours or Lakes opacity did not survive reopen")
        }
        try log("Reopened a new document instance with the recipe and Lakes opacity at 50%.")
        try await rendered(reopened, "reopened", terrainIDs: [relief.id, derived.id])
        try await export(reopened)
        try log("Verified PNG and SVG exports.")
    }

    /// Exercise the signed app resources and native history through a scripted
    /// SDK provider. The mounted inspector then reads the same stored receipt
    /// using its regular backend, without a second generation or model install.
    func projectionSkill(_ document: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let revision = document.engine.revision()
        let canUndo = document.engine.canUndo()
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let skill = try library.read(id: "projection-selection").identity
        let expected = "\(skill.id) v\(skill.version) · \(skill.sha256)"
        let lakes = try XCTUnwrap(document.state.layers.first { $0.name == "Lakes" && $0.visible })
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/projection", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"projection-selection"}"#)]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Read the projection guidance. No edit made.","outcome":"done"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"projection-selection"}"#)]),
            .init(steps: [.toolCall(name: "projection_crs_get", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Checked the current CRS without editing the map.","outcome":"done"}"#)]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"projection-selection"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"projection.crs.query Iceland"}"#)]),
            .init(steps: [.toolCall(name: "projection_crs_query", argumentsJSON: #"{"query":"Iceland","limit":5}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"projection.crs.get"}"#)]),
            .init(steps: [.toolCall(name: "projection_crs_get", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"I inspected Iceland candidates and the current projection. The map is unchanged.","outcome":"done"}"#)]),
            .init(steps: [.toolCall(name: "layer_visibility_set", argumentsJSON: #"{"layer_id":"\#(lakes.id)","visible":false}"#)]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Hid Lakes.","outcome":"done"}"#)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "smoke", name: "Scripted smoke", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        let prompt = "Which projection fits this map?"
        chat.composer = prompt
        chat.submitComposer()
        try await wait("Projection skill delivery") { !chat.busy }
        let conversation = try XCTUnwrap(chat.conversationID, chat.unavailable ?? "No conversation")
        let live = chat.rows.filter { $0.kind == .skill }
        XCTAssertEqual(chat.stage, .completed)
        XCTAssertEqual(live.map(\.text), [expected])
        let key = try XCTUnwrap(live.first?.operationKey)
        let mounted = document.chatModel
        controller.showAssistant(nil)
        mounted.reload(conversationID: conversation)
        try await wait("Assistant history") { !mounted.loadingHistory }
        let restored = mounted.rows.filter { $0.kind == .skill }
        XCTAssertTrue(mounted.rows.contains { $0.kind == .user && $0.text == prompt })
        XCTAssertEqual(restored.map(\.text), [expected])
        XCTAssertEqual(restored.first?.operationKey, key)
        XCTAssertEqual(controller.inspector?.selectedTab, .assistant)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "projection-skill")
        XCTAssertEqual(provider.model.turnsPlayed, 2)
        XCTAssertFalse(mounted.busy)
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertEqual(document.engine.canUndo(), canUndo)
        try log("Scripted SDK read and native history agreed on \(expected).")

        // Keep the prompts separate so each receipt is attributable to its
        // request. The paraphrase gets a real CRS inspection without a switch.
        chat.newConversation()
        chat.composer = "Which coordinate system would minimize distortion in this region?"
        chat.submitComposer()
        try await wait("Coordinate system advice") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed)
        XCTAssertEqual(chat.rows.filter { $0.kind == .skill }.map(\.text), [expected])
        XCTAssertTrue(chat.rows.contains { $0.kind == .verified && $0.text.contains("projection.crs.get") })
        XCTAssertEqual(document.engine.revision(), revision)
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Reopen the paraphrase") { !mounted.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "projection-paraphrase")

        chat.newConversation()
        // Mirror sk01's headless prompt and trace. The sample's CRS can differ
        // from the empty eval fixture, so compare against this map's baseline.
        let originalCRS = document.engine.crs()
        XCTAssertEqual(skill, SkillCatalog.entries.first { $0.id == "projection-selection" }?.identity)
        chat.composer = "Which projection for Iceland?"
        chat.submitComposer()
        try await wait("Iceland projection advice") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed)
        XCTAssertEqual(chat.rows.filter { $0.kind == .skill }.map(\.text), [expected])
        for operation in ["projection.crs.query", "projection.crs.get"] {
            XCTAssertTrue(chat.rows.contains { $0.kind == .verified && $0.text.contains(operation) })
        }
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertEqual(document.engine.crs(), originalCRS)
        XCTAssertEqual(document.engine.canUndo(), canUndo)
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Reopen Iceland projection advice") { !mounted.loadingHistory }
        XCTAssertEqual(mounted.rows.filter { $0.kind == .skill }.map(\.text), [expected])
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "iceland-advice")
        try log("sk01-iceland-advice · \(expected) · inspected candidates and current CRS without changing CRS or Undo.")

        chat.newConversation()
        chat.composer = "Hide Lakes"
        chat.submitComposer()
        try await wait("Direct Lakes visibility edit") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed)
        XCTAssertEqual(document.engine.revision(), revision + 1)
        XCTAssertFalse(chat.rows.contains { $0.kind == .skill })
        try await wait("Direct edit in the map") {
            document.state.layers.contains { $0.id == lakes.id && !$0.visible } && document.undoManager?.canUndo == true
        }
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Reopen the direct edit") { !mounted.loadingHistory }
        XCTAssertFalse(mounted.rows.contains { $0.kind == .skill })
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "direct-hide-lakes")
        document.undoManager?.undo()
        try await wait("Undo the direct edit") {
            document.engine.revision() == revision + 2 && document.state.layers.contains { $0.id == lakes.id && $0.visible }
        }
        try log("Scripted paraphrase read the projection playbook. Hide Lakes used no playbook and was undone.")
        controller.showStyle(nil)
    }

    func joinFigures(_ document: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let towns = try XCTUnwrap(document.state.layers.first { $0.name == "Towns" })
        let old = document.state.selectedLayerIDs
        document.state.selectedLayerIDs = [towns.id]
        defer { document.state.selectedLayerIDs = old }
        let revision = document.engine.revision()
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/join", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"join-attributes"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"data.layer.describe"}"#)]),
            .init(steps: [.toolCall(name: "data_layer_describe", argumentsJSON: #"{"layer_id":"\#(towns.id)"}"#)]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Choose a table and confirm the gnis_id field.","outcome":"done"}"#)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "join", name: "Scripted join", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        controller.showAssistant(nil)
        chat.composer = "Join these figures by gnis_id"
        chat.submitComposer()
        try await wait("Town key") { !chat.busy }
        let review = try XCTUnwrap(chat.joinReview, chat.unavailable ?? "Missing schema")
        XCTAssertEqual(review.rows, 11)
        XCTAssertEqual(review.key, "gnis_id")
        let mounted = document.chatModel
        mounted.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Reopen key inspection") { !mounted.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "join-inspection")
        XCTAssertNil(mounted.joinReview)
        XCTAssertEqual(revision, document.engine.revision())

        let csv = root.appending(path: "editorial.csv")
        let values = ["numerator", "denominator"]
        let duplicate = JoinTableApproval(model: chat, review: review, snapshot: try ReviewedCSV(csv), displayName: "editorial.csv")
        var refused = false
        XCTAssertNil(duplicate.apply(document, key: review.key, fileKey: review.key, columns: values, prefix: nil) { _ in refused = true })
        XCTAssertTrue(refused)
        XCTAssertEqual(document.engine.revision(), revision)
        let subset = root.appending(path: "five.csv")
        let lines = try String(contentsOf: csv, encoding: .utf8).split(separator: "\n")
        try lines.prefix(6).joined(separator: "\n").write(to: subset, atomically: true, encoding: .utf8)
        let approved = JoinTableApproval(model: chat, review: review, snapshot: try ReviewedCSV(subset), displayName: "five.csv")
        let native = JoinTableSheet(document: document, layerID: towns.id, file: approved.snapshot.url, approval: approved)
        let panel = NSWindow(contentViewController: NSHostingController(rootView: native))
        panel.setContentSize(NSSize(width: 540, height: 520))
        panel.makeKeyAndOrderFront(nil)
        defer { panel.orderOut(nil) }
        try await Task.sleep(for: .seconds(1))
        try capture(panel, "join-review")
        let result = try XCTUnwrap(approved.apply(document, key: review.key, fileKey: review.key,
                                                columns: values, prefix: nil) { XCTFail(String(describing: $0)) })
        XCTAssertEqual(result.matched, 5)
        XCTAssertEqual(result.unmatchedLayerRows, 6)
        XCTAssertEqual(result.unconvertibleKeys, 0)
        XCTAssertFalse(approved.current(document))
        document.undoManager?.undo()
        try await wait("Remove joined attributes") {
            try !document.engine.describeLayer(layerId: towns.id).columns.contains { values.contains($0.name) }
        }
        try log("Conflicting keys refused, five matched, six unmatched, no conversion failures. Joined columns removed by Undo.")
        controller.showStyle(nil)
    }

    func classification(_ document: MapDocument, layer: String, prompt: String,
                        skill: String, key: String) async throws -> (AgentChatModel, ThematicInspectorModel) {
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/thematic", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"\#(skill)"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"data.layer.describe"}"#)]),
            .init(steps: [.toolCall(name: "data_layer_describe", argumentsJSON: #"{"layer_id":"\#(layer)"}"#)]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Check the measure and class counts in Review Classification.","outcome":"done"}"#)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "thematic", name: "Scripted thematic", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        chat.composer = prompt
        chat.submitComposer()
        try await wait(key) { !chat.busy }
        let goal = try XCTUnwrap(chat.thematicReview, chat.unavailable ?? "No current thematic inspection")
        let guide = ThematicGuide(goal: goal, chat: chat)
        XCTAssertTrue(guide.available(document))
        let model = ThematicInspectorModel(document: document, guide: guide)
        await model.loadFields().value
        return (chat, model)
    }

    func visitorCircles() async throws {
        let document = MapDocument()
        defer { document.close() }
        let source = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../evals/skills/data/visitor-points.geojson").standardized
        document.importFile(at: source)
        let layer = try XCTUnwrap(document.state.layers.first?.id)
        let engine = document.engine
        let page = try JSONValue.parse(engine.pageAdd(specJson: #"{"name":"Key","size_pt":[612,792]}"#))
        let pageID = try XCTUnwrap(page["id"]?.stringValue)
        let frame = try JSONValue.parse(engine.artAddFrame(pageId: pageID,
            specJson: #"{"name":"Main","at_pt":[46,36],"size_pt":[520,495],"center":[260,260],"scale_denominator":6000}"#))
        let frameID = try XCTUnwrap(frame["node"]?["id"]?.stringValue)
        let legend = try JSONValue.parse(engine.pageLegendAdd(pageId: pageID,
            specJson: #"{"name":"Visitors","frame":"\#(frameID)","at_pt":[46,555],"heading":"Fictional visitor counts"}"#))
        let key = try XCTUnwrap(legend["node"]?["id"]?.stringValue)
        document.state.refresh(from: engine)
        document.state.activePageID = pageID
        document.state.selectedLayerIDs = [layer]
        let (chat, model) = try await classification(document, layer: layer,
            prompt: "Size the town circles by the number of visitors", skill: "proportional-symbols", key: "Visitor totals")
        defer { chat.invalidate(closing: true) }
        XCTAssertTrue(model.draft.magnitude.enabled)
        XCTAssertEqual(model.draft.magnitude.mapping, "area")
        model.draft.recipe.valueSql = #""visitors""#
        model.draft.recipe.method = "manual"
        model.draft.recipe.classes = 2
        model.draft.cuts = "4"
        model.draft.recipe.units = "visitors"
        model.draft.magnitude.samples = "1,4"
        await model.preview()?.value
        let sizes = try XCTUnwrap(model.report?.sizes, model.message ?? "Missing size samples")
        XCTAssertEqual(sizes.omitted, 3)
        XCTAssertEqual(sizes.capped, 1)
        XCTAssertEqual(sizes.zero, 1)
        XCTAssertEqual(sizes.entries.prefix(2).map(\.diameterPt), [6,12])
        let sheet = NSWindow(contentViewController: NSHostingController(rootView: ThematicInspector(model: model)))
        defer { sheet.orderOut(nil) }
        sheet.makeKeyAndOrderFront(nil)
        try await Task.sleep(for: .milliseconds(450))
        if let scroll = sheet.contentView.flatMap({ find($0) { (_: NSScrollView) in true } }) {
            scroll.documentView?.scrollToEndOfDocument(nil)
        }
        try await Task.sleep(for: .milliseconds(300))
        try capture(sheet, "visitor-circles")
        XCTAssertTrue(model.commit())
        XCTAssertTrue(model.verifiedBinding)
        XCTAssertEqual(model.measured.prefix(2).map(\.diameterPt), [6,12])
        let linked = try JSONValue.parse(engine.pageLegendGet(artId: key))
        let entries = try XCTUnwrap(linked["entries"]?.arrayValue)
        XCTAssertEqual(entries.prefix(2).compactMap { $0["label"]?.stringValue }, sizes.entries.prefix(2).map(\.label))
        XCTAssertEqual(linked["overflow"], .array([]))
        try await Task.sleep(for: .milliseconds(300))
        try capture(sheet, "visitor-size-check")
        try log("Area scaling verified at 1 and 4 visitors with linked key, three omissions and one cap.")
    }

    func districtClassification() async throws {
        let document = MapDocument()
        defer { document.close() }
        let url = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../evals/skills/data/district-rates.geojson").standardized
        document.importFile(at: url)
        let layer = try XCTUnwrap(document.state.layers.first?.id)
        document.state.selectedLayerIDs = [layer]
        let (chat, model) = try await classification(document, layer: layer,
            prompt: "Shade these districts by vacancy rate", skill: "thematic-fill", key: "District rates")
        defer { chat.invalidate(closing: true) }
        let revision = document.engine.revision()
        model.draft.recipe.valueSql = #""vacant""#
        model.draft.recipe.method = "manual"
        model.draft.recipe.classes = 3
        model.draft.cuts = "0.2, 0.4"
        model.draft.recipe.units = "ratio"
        XCTAssertNil(model.preview())
        XCTAssertFalse(model.commit())
        model.draft.denominator = #""units""#
        await model.preview()?.value
        let actual = try XCTUnwrap(model.report, model.message ?? "Missing histogram")
        XCTAssertEqual(actual.summary.counts, [2, 2, 2])
        XCTAssertEqual(actual.zeroValues, 1)
        XCTAssertEqual(actual.summary.nulls, 1)
        XCTAssertEqual(actual.summary.zeroDenominators, 1)
        XCTAssertEqual(document.engine.revision(), revision)
        let sheet = NSWindow(contentViewController: NSHostingController(rootView: ThematicInspector(model: model)))
        defer { sheet.orderOut(nil) }
        sheet.makeKeyAndOrderFront(nil)
        try await Task.sleep(for: .milliseconds(400))
        if let scroll = sheet.contentView.flatMap({ find($0) { (_: NSScrollView) in true } }) {
            scroll.documentView?.scrollToEndOfDocument(nil)
        }
        try await Task.sleep(for: .milliseconds(300))
        try capture(sheet, "district-preview")
        XCTAssertTrue(model.commit())
        XCTAssertTrue(model.verifiedBinding)
        let reopened = ThematicInspectorModel(document: document)
        XCTAssertEqual(reopened.saved?.counts, [2, 2, 2])
        XCTAssertEqual(reopened.draft.denominator, #""units""#)
        let preset = try SavedThematicPreset.read(reopened.savedPresetData())
        XCTAssertEqual(preset.thematic.fixedDomain?.cuts, [0.2, 0.4])
        try await Task.sleep(for: .milliseconds(350))
        try capture(sheet, "district-binding")
        try log("Vacancy fractions have two features per class. Zero, NULL and zero divisor distinguished. Reopened binding matches.")
    }

    /// A ready job alone can describe a newer image than the one on screen.
    /// Require current Final pixels and placed labels in the same settled draw.
    func rendered(_ document: MapDocument, _ name: String, terrainIDs: Set<String>) async throws {
        let window = try XCTUnwrap(document.windowForSheet)
        window.makeKeyAndOrderFront(nil)
        let content = try XCTUnwrap(window.contentView)
        let canvas = try XCTUnwrap(find(content) { (_: MapCanvasView) in true })
        let renderer = try XCTUnwrap(canvas.delegate as? MapCanvasRenderer)
        let vectors = Set(document.state.layers.filter { $0.kind == "vector" }.map(\.id))
        var captureResult: Result<Void, Error>?
        var frames = 0
        renderer.captureSettledTexture = { queue, texture in
            frames += 1
            guard captureResult == nil, !document.engine.lastFrameWasStale(),
                  document.engine.placedLabels().contains(where: { vectors.contains($0.layerId) }),
                  let reports = try? document.engine.terrainRenderStatus() else { return }
            let ready = reports.filter {
                $0.stage == .ready && $0.displayedQuality == .final && !$0.compatibleFallback
            }
            guard terrainIDs.isSubset(of: Set(ready.map(\.layerId))) else { return }
            captureResult = Result { try readback(texture, on: queue, name: name + "-metal") }
        }
        defer { renderer.captureSettledTexture = nil }
        // A cold reopen rebuilds both the original surface and the derived
        // shaded relief. A completion may precede installation of the hook.
        var nextCheck = ContinuousClock.now
        try await wait("\(name) requires a settled Metal frame with Final terrain and vector labels",
                       timeout: .seconds(300)) {
            if captureResult != nil { return true }
            if ContinuousClock.now >= nextCheck {
                let states = try document.engine.terrainRenderStatus().map { report in
                    "\(report.layerId): \(report.stage)/\(String(describing: report.displayedQuality)) "
                        + "fallback=\(report.compatibleFallback) windows=\(report.completedWindows)"
                }
                let labels = document.engine.placedLabels().filter { vectors.contains($0.layerId) }.count
                try log("\(name): \(frames) settled draws, stale=\(document.engine.lastFrameWasStale()), "
                        + "\(labels) labels, terrain \(states)")
                canvas.needsDisplay = true
                nextCheck = ContinuousClock.now.advanced(by: .seconds(15))
            }
            return false
        }
        try XCTUnwrap(captureResult).get()
        try capture(window, name)
        try log("\(name): read back a non-uniform Metal canvas with Final relief and placed vector labels.")
    }

    /// Queue the copy behind Skia's writes, before the drawable is presented.
    /// This runs twice, only on the smoke-test host. No desktop capture API.
    func readback(_ texture: any MTLTexture, on queue: any MTLCommandQueue, name: String) throws {
        let w = texture.width, h = texture.height
        guard texture.pixelFormat == .bgra8Unorm, w > 0, h > 0, w <= 8192, h <= 8192 else {
            throw Failure("Unexpected canvas dimensions or format")
        }
        let stride = ((4 * w + 255) / 256) * 256
        let buffer = try XCTUnwrap(queue.device.makeBuffer(length: stride * h, options: .storageModeShared))
        let copy = try XCTUnwrap(queue.makeCommandBuffer())
        let blit = try XCTUnwrap(copy.makeBlitCommandEncoder())
        blit.copy(from: texture, sourceSlice: 0, sourceLevel: 0, sourceOrigin: MTLOrigin(x: 0, y: 0, z: 0),
                  sourceSize: MTLSize(width: w, height: h, depth: 1), to: buffer, destinationOffset: 0,
                  destinationBytesPerRow: stride, destinationBytesPerImage: stride * h)
        blit.endEncoding()
        copy.commit()
        copy.waitUntilCompleted()
        guard copy.status == .completed else { throw Failure("Metal readback failed") }
        let bytes = Data(bytes: buffer.contents(), count: stride * h)
        var colors = Set<UInt8>()
        for y in Swift.stride(from: 0, to: h, by: 8) {
            for x in Swift.stride(from: 0, to: w, by: 8) { colors.insert(bytes[y * stride + x * 4]) }
        }
        guard colors.count > 16 else { throw Failure("Blank or nearly blank Metal canvas") }
        let source = try XCTUnwrap(CGDataProvider(data: bytes as CFData))
        let info = CGBitmapInfo.byteOrder32Little.union(CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue))
        let image = try XCTUnwrap(CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32,
                                          bytesPerRow: stride, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: info,
                                          provider: source, decode: nil, shouldInterpolate: false, intent: .defaultIntent))
        try write(NSBitmapImageRep(cgImage: image), name)
    }

    func export(_ document: MapDocument) async throws {
        let window = try XCTUnwrap(document.windowForSheet)
        try menu("File", "Export…")
        try await wait("Export Map sheet") { window.attachedSheet?.isVisible == true }
        let sheet = try XCTUnwrap(window.attachedSheet)
        let host = try XCTUnwrap(sheet.contentViewController as? NSHostingController<ExportSheet>)
        let runner = host.rootView.runner
        defer { runner.done() }
        for format in [ExportFormat.png, .svg] {
            runner.select(format: format)
            runner.resetToDefaults()
            if format == .png {
                runner.options.pixelWidth = 800
                runner.options.pixelHeight = 1000
            } else {
                guard runner.options.svgPhysicalPage else {
                    throw Failure("Terrain SVG lost its physical page")
                }
                let size = runner.options.pixelSize
                try log("Using the default physical SVG page (\(size.width) × \(size.height) samples).")
            }
            guard runner.hasTerrain, runner.usesBoundedExport, runner.problem == nil else {
                throw Failure(runner.problem ?? "Export lost the terrain layer")
            }
            let url = root.appending(path: "Smoketest.\(format.rawValue)")
            runner.destinationChosen(url)
            try await wait("Export \(format.rawValue)", timeout: .seconds(300)) { !runner.isRunning }
            guard case .finished(let files, _) = runner.phase, files.contains(url) else {
                throw Failure("Export \(format.rawValue) did not publish: \(runner.phase)")
            }
            let data = try Data(contentsOf: url)
            if format == .png {
                let image = try XCTUnwrap(NSBitmapImageRep(data: data))
                guard image.pixelsWide == 800, image.pixelsHigh == 1000,
                      data.starts(with: [137, 80, 78, 71, 13, 10, 26, 10]) else {
                    throw Failure("Invalid PNG or wrong dimensions")
                }
                runner.exportAgain()
            } else {
                let svg = String(decoding: data, as: UTF8.self)
                guard svg.contains("<svg"), svg.contains("<image"), svg.contains("<path"), svg.contains("</svg>") else {
                    throw Failure("SVG lacks raster relief or vector paths")
                }
                try capture(sheet, "export")
            }
            try log("Verified \(format.rawValue) export (\(data.count) bytes).")
        }
    }
}
