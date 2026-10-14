// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Synchronization
import Testing
@testable import CartoAgent

/// Scripted generated content through the SDK Tool.call path and the real engine.
/// This proves tool/schema integration; it is not a real-model qualification.
struct StyleSchemaRoundTripTests {
    final class Recorder: CapabilityInvoker {
        let engine: Engine
        private let arguments = Mutex<[String]>([])

        init(engine: Engine) { self.engine = engine }
        func capabilitiesJSON() -> String { engine.capabilitiesJson() }
        func describeCapability(id: String) throws -> String { try engine.describeCapability(id: id) }
        func currentRevision() -> UInt64 { engine.revision() }
        func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
            arguments.withLock { $0.append(argumentsJSON) }
            return try engine.invoke(operationId: operationID, argumentsJson: argumentsJSON,
                                     expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
        }
        var sent: [String] { arguments.withLock { $0 } }
    }

    /// Read the constant from the schema a model receives. The old bridge cannot
    /// supply this tag, even though the engine's source schema has it.
    static func tag(_ wanted: String, from tool: ManifestTool) throws -> String {
        let encoded = try SchemaBridgeTests.encoded(tool.parameters)
        let definitions = try #require(encoded["$defs"]?.objectValue)
        let union = try #require(definitions.first { $0.key.hasSuffix("_SymbolLayer") }?.value["anyOf"]?.arrayValue)
        for choice in union {
            let branch = try SchemaReferenceSiblingTests.resolved(choice, in: encoded)
            let tag = try SchemaReferenceSiblingTests.resolved(#require(branch["properties"]?["type"]), in: encoded)
            if tag["enum"] == .array([.string(wanted)]) { return wanted }
        }
        Issue.record("no generated SymbolLayer branch for \(wanted)")
        return ""
    }

    @Test func generatedFillTagReachesTheRealStyleAdapter() async throws {
        let (engine, layer, directory) = try BridgeFixtures.engineWithSquare()
        defer { withExtendedLifetime(directory) {} }
        let invoker = Recorder(engine: engine)
        let (catalog, turn) = try BridgeFixtures.catalog(invoker: invoker)
        let tool = try #require(catalog.tool(named: "layer_style_set"))
        #expect(tool.bridged.fallbacks.isEmpty)
        let fill = try Self.tag("fill", from: tool)
        let generated = try GeneratedContent(json: #"""
            {"layer_id": "\#(layer.id)", "style": {"rules": [{"name": "fill", "symbol": {"layers": [
              {"type": "\#(fill)", "color": "#336699"}]}}]}}
            """#)
        let outcome = try await tool.call(arguments: generated)
        #expect(outcome.outcome.tag == "success", "\(outcome.text)")
        #expect(engine.revision() == 2 && turn.lastKnownRevision == 2)
        let stored = try JSONValue.parse(engine.getStyle(layerId: layer.id))
        let symbol = try #require(stored["rules"]?.arrayValue?.first?["symbol"]?["layers"]?.arrayValue?.first)
        #expect(symbol["type"] == .string("fill"))
        #expect(symbol["color"] == .string("#336699"))
    }

    @Test func generatedLabelTagSurvivesNestedOptionalNullNormalization() async throws {
        let (engine, layer, directory) = try BridgeFixtures.engineWithSquare()
        defer { withExtendedLifetime(directory) {} }
        let invoker = Recorder(engine: engine)
        let (catalog, _) = try BridgeFixtures.catalog(invoker: invoker)
        let tool = try #require(catalog.tool(named: "layer_style_set"))
        let label = try Self.tag("label", from: tool)
        let generated = try GeneratedContent(json: #"""
            {"layer_id": "\#(layer.id)", "style": {"rules": [{"name": "labels", "symbol": {"layers": [
              {"type": "\#(label)", "text": "Square", "size": null,
               "placement": {"type": "point", "offset": null}}]}}]}}
            """#)
        let outcome = try await tool.call(arguments: generated)
        #expect(outcome.outcome.tag == "success", "\(outcome.text)")
        let sent = try JSONValue.parse(#require(invoker.sent.last))
        let sentLabel = try #require(sent["style"]?["rules"]?.arrayValue?.first?["symbol"]?["layers"]?.arrayValue?.first)
        #expect(sentLabel["type"] == .string("label"))
        #expect(sentLabel["size"] == nil)
        #expect(sentLabel["placement"] == .object(["type": .string("point")]))
        let stored = try JSONValue.parse(engine.getStyle(layerId: layer.id))
        let storedLabel = try #require(stored["rules"]?.arrayValue?.first?["symbol"]?["layers"]?.arrayValue?.first)
        #expect(storedLabel["type"] == .string("label") && storedLabel["text"] == .string("Square"))
        #expect(engine.revision() == 2)
    }
}
