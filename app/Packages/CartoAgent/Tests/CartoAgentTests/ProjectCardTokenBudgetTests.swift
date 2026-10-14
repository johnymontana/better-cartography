// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import MLXLMCommon
import Testing
@testable import CartoAgent

/// The project card (#323) fits its 1500-token target, measured with the
/// MLX text profile's own tokenizer (Qwen3-4B-Instruct-2507). Skips when the
/// snapshot is not installed under `LocalModelStore.defaultRoot`; never
/// downloads. The system model's tokenizer is not public: its count is only
/// approximated at the measured ratio (`CHARS_PER_TOKEN` in the engine).
private let installedText: InstalledModel? = try? LocalModelStore().installedSnapshot(for: TestSubjects.text)

struct ProjectCardTokenBudgetTests {
    /// The engine's `DEFAULT_CARD_CHARS`: 1500 tokens at its `CHARS_PER_TOKEN`.
    private static let defaultCardChars: UInt32 = 2175

    /// Twelve layers of a typical reference map, two of them in a locked
    /// group, a selected layer and feature, two user constraints and the
    /// recent changes; `extraLayers` more for the worst case, a card cut to
    /// its budget.
    private func fixtureEngine(extraLayers: Int = 0) throws -> (Engine, URL) {
        let directory = FileManager.default.temporaryDirectory.appending(path: "card-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let data = directory.appending(path: "features.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"name":"Snake"},"geometry":{"type":"LineString","coordinates":[[-117,46],[-111,43]]}},
        {"type":"Feature","properties":{"name":"Clearwater"},"geometry":{"type":"LineString","coordinates":[[-116,46],[-115,47]]}}]}
        """#.utf8).write(to: data)
        let engine = Engine()
        _ = try engine.setCrs(crs: "EPSG:8857")
        let names = ["Ocean", "Countries", "Urban areas", "Parks", "Glaciers", "Lakes", "Rivers", "Roads",
                     "Railways", "Populated places", "Coastline", "Graticule"]
            + (0..<extraLayers).map { "Survey sheet \($0)" }
        let ids = try names.map { try engine.importVector(path: data.path, name: $0).id }
        func id(_ name: String) -> String { ids[names.firstIndex(of: name) ?? 0] }
        let group = try engine.groupLayers(ids: [id("Ocean"), id("Countries")], name: "Basemap")
        _ = try engine.setLayerLocked(id: group.id, locked: true)
        _ = try engine.setLayerOpacity(id: id("Parks"), opacity: 0.6)
        _ = try engine.setLayerVisibility(id: id("Graticule"), visible: false)
        let extent = engine.viewExtent()
        let context: [String: Any] = [
            "document_id": engine.documentId(),
            "revision": engine.revision(),
            "selected_layer_ids": [id("Rivers")],
            "selected_feature_ids": [[id("Rivers"), 1]],
            "selected_label_ids": [],
            "view_extent": ["min_x": extent.minX, "min_y": extent.minY, "max_x": extent.maxX, "max_y": extent.maxY],
            "canvas_size": [1200, 800],
        ]
        let json = String(decoding: try JSONSerialization.data(withJSONObject: context), as: UTF8.self)
        try engine.setHostContext(json: json)
        for (kind, text, value) in [("units", "use metres for every distance", #"{"unit":"metres"}"#),
                                    ("preserve_manual_labels", "keep the labels I placed by hand", "null")] {
            let record = """
            {"record":{"id":"","kind":"\(kind)","text":"\(text)","value":\(value),
             "scope":{"document_id":"\(engine.documentId())","layer_ids":[]},
             "provenance":{"source":"user_explicit","event_id":4},
             "lifetime":{"kind":"document"},"active":true}}
            """
            var outcome = try engine.invoke(operationId: "agent.constraint.add", argumentsJson: record,
                                            expectedRevision: nil, idempotencyKey: nil)
            // A constraint is a settings change the policy stages (#322): approve it as the user.
            if let staged = try JSONSerialization.jsonObject(with: Data(outcome.utf8)) as? [String: Any],
               staged["outcome"] as? String == "needs_approval",
               let approvalID = staged["approval_id"] as? String {
                _ = try engine.grantApproval(approvalId: approvalID)
                outcome = try engine.invokeRequest(requestJson: """
                {"operation_id":"agent.constraint.add","arguments":\(record),"approval_id":"\(approvalID)"}
                """)
            }
            #expect(outcome.contains(#""outcome":"success""#), "\(outcome)")
        }
        return (engine, directory)
    }

    /// The card's text, its token count with the MLX tokenizer, and the card.
    private func measure(_ engine: Engine, _ snapshot: InstalledModel, label: String) async throws
        -> (tokens: Int, card: [String: Any]) {
        let cardJSON = engine.projectCardJson(maxChars: Self.defaultCardChars)
        let card = try #require(JSONSerialization.jsonObject(with: Data(cardJSON.utf8)) as? [String: Any])
        let text = try #require(card["text"] as? String)
        let tokenizer = try await TransformersTokenizerLoader().load(from: snapshot.directory)
        let tokens = tokenizer.encode(text: text, addSpecialTokens: false).count
        var layerChars = 0, layerTokens = 0
        for line in text.split(separator: "\n") {
            let count = tokenizer.encode(text: String(line), addSpecialTokens: false).count
            if line.contains(" vector r") || line.contains(" group r") {
                layerChars += line.count
                layerTokens += count
            }
        }
        print("\(label): \(text.count) characters, \(tokens) tokens, "
              + "\(Double(text.count) / Double(tokens)) characters per token "
              + "(layer lines \(Double(layerChars) / Double(max(layerTokens, 1)))); "
              + "engine estimate \(card["estimated_tokens"] ?? "?"); "
              + "model \(snapshot.reference.repo) commit \(snapshot.commit)")
        return (tokens, card)
    }

    @Test(.enabled(if: installedText != nil, "Qwen3-4B-Instruct-2507-4bit is not installed"))
    func cardFitsTheTokenBudgetWithTheMLXTokenizer() async throws {
        let snapshot = try #require(installedText)
        let (engine, directory) = try fixtureEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let (tokens, card) = try await measure(engine, snapshot, label: "twelve-layer card")
        let omitted = (card["omitted"] as? [[String: Any]]) ?? []
        #expect(!omitted.contains { $0["section"] as? String == "layers" }, "every layer is on the card")
        #expect(card["over_budget"] as? Bool == false)
        #expect(tokens <= 1500)
        // The engine's estimate does not undercount.
        let estimated = try #require(card["estimated_tokens"] as? Int)
        #expect(estimated >= tokens, "estimated \(estimated), measured \(tokens)")
    }

    /// Sixty layers: the card is cut to its budget and still fits 1500 tokens.
    @Test(.enabled(if: installedText != nil, "Qwen3-4B-Instruct-2507-4bit is not installed"))
    func aCardCutToItsBudgetStillFits() async throws {
        let snapshot = try #require(installedText)
        let (engine, directory) = try fixtureEngine(extraLayers: 48)
        defer { try? FileManager.default.removeItem(at: directory) }
        let (tokens, card) = try await measure(engine, snapshot, label: "sixty-layer card")
        let omitted = (card["omitted"] as? [[String: Any]]) ?? []
        #expect(omitted.contains { $0["section"] as? String == "layers" }, "layers are paged")
        #expect(tokens <= 1500)
        let estimated = try #require(card["estimated_tokens"] as? Int)
        #expect(estimated >= tokens, "estimated \(estimated), measured \(tokens)")
    }
}
