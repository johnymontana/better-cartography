// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import struct MLXLMCommon.RejectedToolCall
import struct MLXLMCommon.RejectedToolCallError
import Testing
@testable import CartoAgent

struct ObservedInputContractTests {
    @Test func arbitraryConstraintValueKeepsTheSharedRecordTypedWithoutGrantingAuthority() throws {
        let engine = Engine()
        let (catalog, _) = try BridgeFixtures.catalog(invoker: engine)
        let tool = try #require(catalog.tool(named: "agent_constraint_add"))
        #expect(tool.bridged.jsonTextProperties.isEmpty)
        #expect(tool.bridged.nestedJSONTextSchemas["record"]?.isEmpty == false)
        let schema = try SchemaBridgeTests.encoded(tool.parameters)
        let recordRef = try #require(schema["properties"]?["record"]?["$ref"]?.stringValue)
        let key = String(recordRef.dropFirst("#/$defs/".count))
        let record = try #require(schema["$defs"]?[key])
        #expect(Set(record["required"]?.arrayValue?.compactMap(\.stringValue) ?? [])
            == ["active", "kind", "lifetime", "provenance", "scope", "text"])
        #expect(record["properties"]?["value"]?["type"] == .string("string"))
        #expect(record["properties"]?["scope"]?["$ref"] != nil)
        #expect(record["properties"]?["provenance"]?["$ref"] != nil)
        #expect(record["properties"]?["lifetime"]?["$ref"] != nil)

        let arguments: JSONValue = .object(["record": .object([
            "kind": .string("preserve_manual_labels"), "text": .string("Keep my manual label placements"),
            "scope": .object(["document_id": .string(engine.documentId())]),
            "provenance": .object(["source": .string("user_explicit")]),
            "lifetime": .object(["kind": .string("until_revoked")]), "active": .bool(true),
            "value": .string("null"),
        ])])
        let result = tool.invoke(argumentsJSON: arguments.jsonText)
        #expect(result.outcome.tag == "needs_approval", "Typed model arguments cannot mint a trusted user-event authorization")
        let actual = Outcome.decode(try engine.invoke(operationId: "agent.constraint.list", argumentsJson: "{}",
                                                       expectedRevision: nil, idempotencyKey: nil))
        if case .success(_, let values, _) = actual { #expect(values == .array([])) }
        else { Issue.record("The actual constraint list must remain readable") }
        #expect(engine.revision() == 0)
    }

    @Test func nestedJSONFallbackParsesOnlyItsOwnTypedRootAndKeepsErrorPointers() throws {
        let schema = try JSONValue.parse(#"""
            {"type":"object","required":["typed","opaque"],"properties":{
              "typed":{"type":"object","required":["name"],"properties":{
                "name":{"type":"string"},"value":{"default":null}}},
              "opaque":{"type":"object","additionalProperties":true}}}
            """#)
        let bridged = try SchemaBridge.generationSchema(argumentSchema: schema, rowID: "test.values")
        #expect(bridged.jsonTextProperties == ["opaque"])
        let input = #"{"typed":{"name":"Current","value":"{\"n\":2}"},"opaque":"{\"value\":\"native string\"}"}"#
        let normalized = ArgumentNormalizer.normalize(input, bridged: bridged)
        #expect(normalized == .arguments(#"{"opaque":{"value":"native string"},"typed":{"name":"Current","value":{"n":2}}}"#))
        let invalid = ArgumentNormalizer.normalize(#"{"typed":{"name":"Current","value":"not JSON"},"opaque":"{}"}"#, bridged: bridged)
        guard case .invalid(let problems) = invalid else { Issue.record("Expected a precise nested JSON failure"); return }
        #expect(problems.count == 1 && problems[0].path == "/typed/value" && problems[0].code == "invalid_json")
    }

    @Test func discoverySchemaSeparatesManifestDomainsFromPhaseNames() throws {
        let schema = try SchemaBridgeTests.encoded(DiscoverCapabilitiesTool.Arguments.generationSchema)
        let domains = Set(schema["properties"]?["domain"]?["enum"]?.arrayValue?.compactMap(\.stringValue) ?? [])
        let actualDomains = Set(try CapabilityManifest.load(from: Engine()).rows.map(\.domain))
        #expect(domains == actualDomains)
        #expect(domains.contains("style") && domains.contains("label") && !domains.contains("style_labels"))
        #expect(schema["required"]?.arrayValue?.isEmpty == true)
    }

    @Test func nestedFallbackInAnArrayUsesTheActualElementPointer() throws {
        let schema = try JSONValue.parse(#"""
            {"type":"object","properties":{"steps":{"type":"array","items":{
              "type":"object","properties":{"name":{"type":"string"},"payload":true}}}}}
            """#)
        let bridged = try SchemaBridge.generationSchema(argumentSchema: schema, rowID: "test.steps")
        let normalized = ArgumentNormalizer.normalize(#"{"steps":[{"name":"first","payload":"1"},{"name":"second","payload":"invalid"}]}"#, bridged: bridged)
        guard case .invalid(let problems) = normalized else { Issue.record("Expected a precise array JSON failure"); return }
        #expect(problems.count == 1 && problems[0].path == "/steps/1/payload")
    }

    @Test func rejectedSDKCallsRetainOnlyReasonAndTrustedDeclaredIdentifier() async {
        for name in ["style_simple_get", "CustomerSecret123", "private path/secret", String(repeating: "x", count: 129)] {
            let rejected = RejectedToolCall(reason: .undeclaredTool, format: .json, toolName: name,
                rawText: "private argument and model prose", detail: "private diagnostic detail")
            let expectedName = name == "style_simple_get" ? name : "unknown"
            let expected = ProviderError.generationFailed("toolCallRejected: undeclared_tool tool=\(expectedName)")
            #expect(ProviderError(RejectedToolCallError(rejected))
                == .generationFailed("toolCallRejected: undeclared_tool tool=unknown"))
            let handle = GenerationHandle.start(declaredToolNames: ["style_simple_get"]) { _ in
                throw RejectedToolCallError(rejected)
            }
            var failures: [ProviderError] = []
            for await event in handle.events { if case .failed(let error) = event { failures.append(error) } }
            #expect(failures == [expected])
            await #expect(throws: expected) { try await handle.result() }
        }
        // #731: the runner's request names the trusted catalog, so a catalog tool the
        // turn did not list is named; a name outside the catalog stays unknown.
        let request = GenerationRequest(prompt: Prompt("x"), tools: [], catalogToolNames: ["layer_style_get"])
        for (name, shown) in [("layer_style_get", "layer_style_get"), ("not_a_catalog_tool", "unknown")] {
            let rejected = RejectedToolCall(reason: .undeclaredTool, format: .json, toolName: name,
                rawText: "private", detail: "private")
            let handle = GenerationHandle.start(declaredToolNames: Set(request.tools.map(\.name)).union(request.catalogToolNames)) { _ in
                throw RejectedToolCallError(rejected)
            }
            await #expect(throws: ProviderError.generationFailed("toolCallRejected: undeclared_tool tool=\(shown)")) {
                try await handle.result()
            }
        }
    }
}
