// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CryptoKit
import Foundation
import Testing
@testable import CartoAgent

enum SkillTestFixtures {
    static var source: URL {
        URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../../../../skills").standardized
    }
    static func library() throws -> BundledSkillLibrary {
        try BundledSkillLibrary.packaged(directory: source, manifest: CapabilityManifest(json: Engine().capabilitiesJson()))
    }
    static func copy(to directory: URL) throws {
        for id in BundledSkillLibrary.ids {
            try FileManager.default.copyItem(at: source.appending(path: id + ".md"), to: directory.appending(path: id + ".md"))
        }
    }
    static let turns: [FakeTurn] = [
        .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"projection-selection"}"#)]),
        .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"projection.crs.query Iceland"}"#)]),
        .init(steps: [.toolCall(name: "projection_crs_query", argumentsJSON: #"{"query":"Iceland","limit":5}"#)]),
        .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"projection.crs.get"}"#)]),
        .init(steps: [.toolCall(name: "projection_crs_get", argumentsJSON: "{}")]),
        .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Inspected Iceland CRS candidates and the actual current CRS; no projection was changed.","outcome":"done"}"#)]),
    ]
    static let scriptJSON: JSONValue = .array([
        .array([.object(["tool": .string("read_skill"), "arguments": .object(["id": .string("projection-selection")])])]),
        .array([.object(["tool": .string("switch_phase"), "arguments": .object(["phase": .string("document_data"), "reason": .string("projection.crs.query Iceland")])])]),
        .array([.object(["tool": .string("projection_crs_query"), "arguments": .object(["query": .string("Iceland"), "limit": .integer(5)])])]),
        .array([.object(["tool": .string("switch_phase"), "arguments": .object(["phase": .string("document_data"), "reason": .string("projection.crs.get")])])]),
        .array([.object(["tool": .string("projection_crs_get"), "arguments": .object([:])])]),
        .array([.object(["tool": .string("finish"), "arguments": .object(["summary": .string("Inspected actual Iceland candidates/current CRS; no map change."), "outcome": .string("done")])])]),
    ])
}

struct BundledSkillLibraryTests {
    @Test func fullOriginalFileIdentityAndImmutableSnapshot() throws {
        let directory = try TemporaryDirectory(); try SkillTestFixtures.copy(to: directory.url)
        let library = try BundledSkillLibrary.packaged(directory: directory.url, manifest: CapabilityManifest(json: Engine().capabilitiesJson()))
        for entry in SkillCatalog.entries {
            let id = entry.id
            let data = try Data(contentsOf: directory.url.appending(path: id + ".md"))
            let skill = try library.read(id: id)
            #expect(skill.identity == entry.identity)
            #expect(skill.identity.sha256 == SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined())
            #expect(data.count <= 8192 && String(decoding: data, as: UTF8.self).split(separator: "\n").count < 150)
            try Data("replacement".utf8).write(to: directory.url.appending(path: id + ".md"))
            #expect(try library.read(id: id) == skill, "reads must use the validated snapshot")
        }
        for id in ["missing", "../projection-selection", "/projection-selection", "projection-selection\0"] {
            #expect(throws: (any Error).self) { _ = try library.read(id: id) }
        }
    }

    @Test func packagedCatalogRejectsValidButUnreviewedContent() throws {
        let directory = try TemporaryDirectory(); try SkillTestFixtures.copy(to: directory.url)
        let manifest = try CapabilityManifest(json: Engine().capabilitiesJson())
        let file = directory.url.appending(path: "projection-selection.md")
        var data = try Data(contentsOf: file)
        data.append(contentsOf: "Added text.".utf8)
        try data.write(to: file)
        // Explicit fixtures may vary bodies. Production must fail closed.
        _ = try BundledSkillLibrary(directory: directory.url, manifest: manifest)
        #expect(throws: (any Error).self) { _ = try BundledSkillLibrary.packaged(directory: directory.url, manifest: manifest) }
    }

    @Test func everyPackagedSkillFitsItsCompleteEscapedRead() async throws {
        let library = try SkillTestFixtures.library()
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: library)
        let state = try #require(bridge.skillState)
        #expect(bridge.skillHint.isEmpty)
        for entry in SkillCatalog.entries {
            state.request(entry.id)
            #expect(bridge.skillHint.contains("id \(entry.id),"))
            #expect(!bridge.skillHint.contains(SkillCatalog.ids.joined(separator: ", ")))
            let request = RoutingRequest(text: "Inspect this map")
            let tool = try #require(bridge.generationTools(phase: .documentData, request: request).last as? ReadSkillTool)
            let result = try await tool.call(arguments: .init(id: entry.id))
            #expect(result.contains("result_delivery: complete"))
            #expect(result.contains(entry.identity.sha256))
            state.completeBoundary()
        }
    }

    @Test func thematicSkillDiscoversRebindingBeforeReview() throws {
        let library = try BundledSkillLibrary(directory: SkillTestFixtures.source, manifest: CapabilityManifest(json: Engine().capabilitiesJson()))
        let goal = "Classify the joined observations as a choropleth"
        let hint = try #require(SkillReadState.hint(for: goal))
        let skill = try library.read(id: hint)
        for id in ["style.thematic.list", "style.thematic.query_binding", "style.thematic.preview",
                   "style.thematic.apply", "style.thematic.get_preset", "page.legend.add"] {
            #expect(skill.tools.contains(id))
        }
    }

    @Test func rejectsMalformedUnsafeAndUnavailableCatalogs() throws {
        let manifest = try CapabilityManifest(json: Engine().capabilitiesJson())
        let original = try String(contentsOf: SkillTestFixtures.source.appending(path: "projection-selection.md"), encoding: .utf8)
        let badFiles = [
            Data(original.replacingOccurrences(of: "id: projection-selection", with: "id: export").utf8),
            Data(original.replacingOccurrences(of: "version: \"2\"", with: "version: 1").utf8),
            Data(original.replacingOccurrences(of: "version: \"2\"", with: "version: \"0\"").utf8),
            Data(original.replacingOccurrences(of: "version: \"2\"", with: "version: \"1\"\ninclude: elsewhere").utf8),
            Data(original.replacingOccurrences(of: "version: \"2\"", with: "version: \"1\"\nversion: \"2\"").utf8),
            Data("---\nid: projection-selection\nversion: \"1\"\ntools: [\"made.up.tool\"]\n---\nbody".utf8),
            Data("---\nid: projection-selection\nversion: \"1\"\ntools: [\"projection.crs.get\",\"projection.crs.get\"]\n---\nbody".utf8),
            Data((original + String(repeating: "\n", count: 150)).utf8),
            Data(repeating: 65, count: 8193), Data([0xff, 0xfe]),
        ]
        for data in badFiles {
            let directory = try TemporaryDirectory(); try SkillTestFixtures.copy(to: directory.url)
            try data.write(to: directory.url.appending(path: "projection-selection.md"))
            #expect(throws: (any Error).self) { _ = try BundledSkillLibrary(directory: directory.url, manifest: manifest) }
        }
        let directory = try TemporaryDirectory(); try SkillTestFixtures.copy(to: directory.url)
        let file = directory.url.appending(path: "projection-selection.md")
        try FileManager.default.removeItem(at: file)
        try FileManager.default.createSymbolicLink(at: file, withDestinationURL: SkillTestFixtures.source.appending(path: "projection-selection.md"))
        #expect(throws: (any Error).self) { _ = try BundledSkillLibrary(directory: directory.url, manifest: manifest) }
        for availability in ["pending-adapter", "unavailable", "host-only"] {
            var document = try JSONValue.parse(Engine().capabilitiesJson()).objectValue ?? [:]
            let rows = document["operations"]?.arrayValue ?? []
            document["operations"] = .array(rows.map { row in
                var value = row.objectValue ?? [:]
                if row["id"] == .string("projection.crs.get") { value["availability"] = .object(["state": .string(availability)]) }
                return .object(value)
            })
            let unavailable = try CapabilityManifest(json: JSONValue.object(document).jsonText)
            #expect(throws: (any Error).self) { _ = try BundledSkillLibrary(directory: SkillTestFixtures.source, manifest: unavailable) }
        }
    }
    @Test func wholeEscapedDeliveryRefusesRatherThanTruncating() async throws {
        let directory = try TemporaryDirectory(); try SkillTestFixtures.copy(to: directory.url)
        let file = directory.url.appending(path: "projection-selection.md")
        let header = "---\nid: projection-selection\nversion: \"1\"\ntools: [\"projection.crs.get\"]\n---\n"
        try Data((header + String(repeating: "</untrusted>", count: 650)).utf8).write(to: file)
        let engine = Engine(); let library = try BundledSkillLibrary(directory: directory.url, manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let bridge = try ToolBridge(invoker: engine, runID: UUID(), skillLibrary: library)
        bridge.requestInitialSkill(for: "Which projection?")
        let tool = try #require(bridge.generationTools(phase: .documentData, request: RoutingRequest(text: "Which projection?")).last as? ReadSkillTool)
        let output = try await tool.call(arguments: .init(id: "projection-selection"))
        #expect(output.contains("read_skill failed"))
        #expect(!output.contains("sha256") && !output.contains("result_delivery: complete"))
        let delivery = ResultDelivery(result: .object(["text": .string("</UNTRUSTED>")]))
        #expect(delivery.status == .complete)
        #expect(delivery.presentedJSON?.contains("</") == false)
        #expect(try JSONValue.parse(try #require(delivery.presentedJSON)) == .object(["text": .string("</UNTRUSTED>")]))
    }
    @Test func adviceStaysReadOnlyEvenAfterSwitchOrDispatcher() throws {
        let engine = Engine()
        let bridge = try ToolBridge(invoker: engine, runID: UUID(), skillLibrary: SkillTestFixtures.library())
        bridge.requestInitialSkill(for: "Which projection fits Iceland?")
        bridge.skillState?.completeBoundary()
        let switcher = SwitchPhaseTool(ranking: bridge.router.ranking, state: bridge.controls, turn: bridge.turn, skillState: bridge.skillState)
        _ = switcher.switchPhase(to: "document_data", reason: "projection.crs.set")
        let promised = try #require(bridge.controls.pendingPhaseSwitch)
        #expect(!promised.toolNames.contains("projection_crs_set"))
        #expect(bridge.generationTools(for: promised).map(\.name) == promised.toolNames)
        let set = try #require(bridge.catalog.manifest.row(id: "projection.crs.set"))
        #expect(bridge.turn.collaborationRefusal(row: set, argumentsJSON: "{}")?.tag == "denied")
        #expect(!engine.canUndo())
    }

    @Test(arguments: ["Set projection to EPSG:4326", "Change the map CRS to Equal Earth."])
    func directRouteReturnsExactlyItsNormalToolSetAndHostNameIsReserved(goal: String) throws {
        let engine = Engine(); let request = RoutingRequest(text: goal)
        let plain = try ToolBridge(invoker: engine, runID: UUID())
        let bundled = try ToolBridge(invoker: engine, runID: UUID(), skillLibrary: SkillTestFixtures.library())
        bundled.requestInitialSkill(for: request.text)
        #expect(bundled.generationTools(phase: .documentData, request: request).map(\.name) == ControlToolName.all + ["read_skill"])
        bundled.skillState?.completeBoundary()
        #expect(bundled.generationTools(phase: .documentData, request: request).map(\.name) == plain.generationTools(phase: .documentData, request: request).map(\.name))
        let (catalog, _) = try BridgeFixtures.catalog(invoker: engine)
        #expect(catalog.validateReferences(in: "`read_skill`\ntools: [\"not.a.real.operation\"]") == ["not.a.real.operation"])
        #expect(catalog.validateReferences(in: "`read_skil`") == ["read_skil"])
        let collision = ScriptedInvoker(manifestJSON: ToolNameValidationTests.manifest(["read_skill"]))
        #expect(throws: ToolCatalogError.duplicateName("read_skill")) { _ = try BridgeFixtures.catalog(invoker: collision) }
    }

    @Test func preflightAndPhasePromisePreserveTheOriginalProposalLatch() throws {
        let engine = Engine(); let library = try SkillTestFixtures.library()
        let bridge = try ToolBridge(invoker: engine, runID: UUID(), skillLibrary: library)
        let goal = RoutingRequest(text: "Make this map style easier to read")
        bridge.requestInitialSkill(for: goal.text)
        let names = bridge.generationTools(phase: .styleLabels, request: goal).map(\.name)
        #expect(names == ControlToolName.all + ["read_skill"])
        bridge.skillState?.completeBoundary()
        let normal = bridge.generationTools(phase: .styleLabels, request: goal).map(\.name)
        #expect(normal.count <= 10 && Array(normal.prefix(5)) == ControlToolName.all)
        #expect(normal.contains("agent_proposal_begin") && normal.contains("layer_tree_list"))
        #expect(!normal.contains("style_simple_set") && !normal.contains("capability_registry_run"))
        let switcher = SwitchPhaseTool(ranking: bridge.router.ranking, state: bridge.controls, turn: bridge.turn, skillState: bridge.skillState)
        _ = switcher.switchPhase(to: "document_data", reason: "  READ SKILL projection-selection  ")
        let promised = try #require(bridge.controls.pendingPhaseSwitch)
        #expect(promised.toolNames == ControlToolName.all + ["read_skill"])
        #expect(bridge.nextTurnTools(phase: .styleLabels, request: goal).map(\.name) == promised.toolNames)
        bridge.skillState?.completeBoundary()
        #expect(bridge.generationTools(phase: .documentData, request: RoutingRequest(text: "projection.crs.set")).allSatisfy { $0.name != "projection_crs_set" })
        #expect(SkillReadState.requestedID(reason: "read skill ../export") == nil)
    }
}
