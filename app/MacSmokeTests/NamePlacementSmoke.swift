// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import XCTest
@testable import BetterCartography

extension Journey {
    func namePlacement() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let url = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../evals/skills/data/name-placement.geojson").standardized
        let (path, pageID) = try nativeEdit(document) {
            let path = try engine.importVector(path: url.path, name: "Trail")
            _ = try engine.setStyle(layerId: path.id,
                json: ##"{"rules":[{"name":"Trail","symbol":{"layers":[{"type":"stroke","width":1.5,"color":"#416850"}]}}]}"##)
            _ = try engine.setLabelOverride(layerId: path.id, featureId: 2,
                labelOverride: .init(position: nil, rotationDeg: nil, hidden: false, text: "Crête · East"))
            _ = try engine.setLabelOverride(layerId: path.id, featureId: 4,
                labelOverride: .init(position: nil, rotationDeg: nil, hidden: true, text: nil))
            let page = try JSONValue.parse(engine.pageAdd(specJson: #"{"name":"Names","size_pt":[612,792]}"#))
            let pageID = try XCTUnwrap(page["id"]?.stringValue)
            for (y, scale) in [(60,20000),(425,40000)] {
                _ = try engine.artAddText(pageId: pageID,
                    specJson: #"{"at_pt":[50,\#(y - 20)],"content":"Trails  ·  1:\#(scale)","font":{"family":"Helvetica","size_pt":16}}"#)
                _ = try engine.artAddFrame(pageId: pageID,
                    specJson: #"{"at_pt":[50,\#(y)],"size_pt":[512,282],"center":[0,0],"scale_denominator":\#(scale)}"#)
            }
            document.consumeNativeHistory()
            return (path, pageID)
        }
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1320, height: 1100))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        let revision = engine.revision()
        let layer = #"{"layer_id":"\#(path.id)"}"#
        var script: [FakeTurn] = [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"name-placement"}"#)]),
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "layer_style_get", argumentsJSON: layer)]),
            .init(steps: [.toolCall(name: "label_override_list", argumentsJSON: layer)]),
            .init(steps: [.toolCall(name: "data_layer_describe", argumentsJSON: layer)])
        ]
        var patches: [JSONValue] = []
        for column in ["local_name", "abbr"] {
            let sql = #"COALESCE(NULLIF(TRIM(CAST("\#(column)" AS VARCHAR)), ''), NULLIF(TRIM(CAST("name" AS VARCHAR)), ''))"#
            let encoded = JSONValue.string(sql).jsonText
            script.append(.init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"style_labels","reason":"style.sql.check"}"#)]))
            script.append(.init(steps: [.toolCall(name: "style_sql_check",
                argumentsJSON: #"{"layer_id":"\#(path.id)","kind":"text","sql":\#(encoded)}"#)]))
            let scale = column == "abbr" ? #""min_scale":25000.000000000004"# : #""max_scale":25000"#
            patches.append(try JSONValue.parse(##"""
            {"op":"add","path":"/rules/-","value":{"name":"\##(column)",\##(scale),"symbol":{"layers":[
                {"type":"label","text":{"sql":\##(encoded)},"color":"#1a352d","halo":{"width":1,"color":"#ffffff"},
                 "placement":{"type":"line","upright":true},"size":10,"suppress_duplicates":true}]}}}
            """##))
        }
        let proposal = #"""
        {"title":"Names by scale","rationale":"Through 1:25000 use local names. Beyond that use supplied abbreviations. Check both frames and short lines.","base_revision":\#(revision),"steps":[
        {"operation":"layer.style.set_patch","arguments":{"layer_id":"\#(path.id)","patch":\#(JSONValue.array(patches).jsonText)}}]}
        """#
        script.append(.init(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: proposal)]))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/names", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration]),
                                         identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let suite = "NamePlacement-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, settings: settings, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "smoke", name: "Scripted smoke", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        chat.composer = "Use full trail names in the detail map and shorter ones on the overview. Prefer local_name through 1:25000 and abbr beyond. Fall back to name."
        chat.submitComposer()
        let model = document.proposalModel
        try await wait("Name placement review") { !chat.busy && !model.isBusy }
        XCTAssertTrue(chat.rows.contains { $0.kind == .skill && $0.text.hasPrefix("name-placement v1") })
        XCTAssertTrue(model.canApply, model.message ?? "No comparison")
        XCTAssertEqual(engine.revision(), revision)
        controller.showInspector(tab: .assistant)
        document.chatModel.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Open name placement") { !document.chatModel.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "name-placement")
        try await nativeAsyncEdit(document) { await model.apply() }
        XCTAssertEqual(engine.revision(), revision + 1)
        let proof = evidence.appending(path: "name-frames.png")
        let receipt = try await Task.detached {
            let job = try engine.preparePageExport(pageId: pageID, svg: false, dpi: 144, includeBleed: false, svgUnit: .mm)
            return try job.run(path: proof.path, listener: nil)
        }.value
        XCTAssertEqual(try JSONValue.parse(receipt)["page_id"], .string(pageID))
        let control = try engine.beginAgentRun(documentId: engine.documentId())
        defer { control.stop() }
        func read(_ id: String, _ args: String) throws -> JSONValue {
            let result = Outcome.decode(try engine.invokeAgentControlled(control: control, operationId: id,
                argumentsJson: args, expectedRevision: engine.revision(), idempotencyKey: nil))
            guard case .success(_, let value, _) = result else { throw CocoaError(.fileReadCorruptFile) }
            return value
        }
        // At 72 dpi the diagnostic preview has one pixel per point. Use
        // exactly the same centred extents as the two metric page frames.
        for (scale, expected, fallback) in [(20_000.0, "Río del Sol", "North Pass"), (40_000.0, "R. Sol", "N. Pass")] {
            let metresPerPoint = scale * (0.0254 / 72)
            let x = 256 * metresPerPoint, y = 141 * metresPerPoint
            let args = #"{"width":512,"height":282,"extent":{"min_x":-\#(x),"max_x":\#(x),"min_y":-\#(y),"max_y":\#(y)}}"#
            let preview = try read("label.preview.render", args)
            let resolution = try XCTUnwrap(preview["preview"]?["pixel_to_map"]?.arrayValue?.first?.doubleValue)
            XCTAssertEqual(resolution, metresPerPoint, accuracy: 0.000001)
            let id = try XCTUnwrap(preview["preview"]?["preview_id"])
            let diagnostics = try read("label.placed.list", JSONValue.object(["preview_id": id]).jsonText)
            let names = try XCTUnwrap(diagnostics["labels"]?.arrayValue?.compactMap { $0["text"]?.stringValue })
            XCTAssertEqual(names.filter { $0 == expected }.count, 1)
            XCTAssertEqual(names.filter { $0 == fallback }.count, 1)
            XCTAssertTrue(names.contains("Crête · East"))
            XCTAssertFalse(names.contains("Hidden") || names.contains("Do not draw"))
            let decisions = try XCTUnwrap(diagnostics["placement"]?["decisions"]?.arrayValue)
            for row in decisions where row["state"] != .string("placed") {
                try log("Frame 1:\(Int(scale)) · feature \(row["feature_id"]?.jsonText ?? "?") · \(row["reason"]?.jsonText ?? "?") · blocker \(row["other_label"]?.jsonText ?? "none")")
            }
        }
    }
}
