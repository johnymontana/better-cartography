// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// #564: normalisation descends into `oneOf`/`anyOf` branches (picked by constant tag, or
/// the only object or array branch), so a null optional inside a union branch is removed
/// before invoke. Rust still validates everything; a value no branch certainly fits is
/// passed unchanged.
struct UnionNormalizationTests {
    static let schema = #"""
        {"type": "object", "additionalProperties": false, "required": ["node"],
         "properties": {
           "node": {"$ref": "#/$defs/t.Node"},
           "nodes": {"type": "array", "items": {"$ref": "#/$defs/t.Node"}},
           "maybe": {"anyOf": [{"$ref": "#/$defs/t.Node"}, {"type": "null"}]},
           "single": {"oneOf": [
             {"type": "object", "properties": {"gap": {"type": "number"}, "note": {"type": ["string", "null"]}}},
             {"type": "string"}]},
           "list": {"anyOf": [{"type": "array", "items": {"$ref": "#/$defs/t.Blur"}}, {"type": "string"}]}
         },
         "$defs": {
           "t.Node": {"oneOf": [
             {"type": "object", "required": ["kind", "ramp"],
              "properties": {"kind": {"type": "string", "const": "tint"}, "opacity": {"type": "number"},
                             "label": {"type": ["string", "null"]}, "ramp": {"type": ["string", "null"]}}},
             {"type": "object", "required": ["kind"],
              "properties": {"kind": {"type": "string", "const": "tone"}, "gamma": {"type": "number"}}},
             {"$ref": "#/$defs/t.Blur"},
             {"type": "object", "required": ["kind"], "properties": {"kind": {"type": "string", "const": "label"}},
              "$ref": "#/$defs/t.Text"}
           ]},
           "t.Blur": {"type": "object", "required": ["kind"],
                      "properties": {"kind": {"type": "string", "const": "blur"}, "radius": {"type": "number"}}},
           "t.Text": {"type": "object", "required": ["text"],
                      "properties": {"text": {"type": "string"}, "size": {"type": "number"}}}
         }}
        """#

    static let manifest = #"""
        {"operations": [{"id": "map.union.set", "domain": "map", "kind": "action", "summary": "A union-heavy row.",
          "arguments": [{"name": "node", "type": "json", "unit": "none", "required": true, "doc": "A node."}],
          "availability": {"state": "implemented"}, "effect": "reversible_edit"}]}
        """#

    /// The arguments the engine receives for `json`, through the catalog's tool.
    static func sent(_ json: String) throws -> JSONValue {
        let invoker = ScriptedInvoker(manifestJSON: manifest, schemas: ["map.union.set": #"{"argument_schema": \#(schema)}"#],
                                      outcomes: ["map.union.set": [#"{"outcome": "unchanged", "revision": 0}"#]])
        let (catalog, _) = try BridgeFixtures.catalog(invoker: invoker)
        let tool = try #require(catalog.tool(named: "map_union_set"))
        #expect(tool.invoke(argumentsJSON: json).outcome == .unchanged(revision: 0))
        return try JSONValue.parse(try #require(invoker.calls.last).argumentsJSON)
    }

    static func json(_ text: String) throws -> JSONValue { try JSONValue.parse(text) }

    @Test func aTaggedBranchStripsANullOptional() throws {
        // `opacity` is optional and not nullable: removed. `label` allows null: kept.
        // `ramp` is required and nullable: filled with null.
        #expect(try Self.sent(#"{"node": {"kind": "tint", "opacity": null, "label": null}}"#)
                == Self.json(#"{"node": {"kind": "tint", "label": null, "ramp": null}}"#))
        #expect(try Self.sent(#"{"node": {"kind": "tone", "gamma": null, "extra": null}}"#)
                == Self.json(#"{"node": {"kind": "tone", "extra": null}}"#), "unknown fields pass through")
    }

    @Test func refBranchesAreFollowed() throws {
        #expect(try Self.sent(#"{"node": {"kind": "blur", "radius": null}}"#) == Self.json(#"{"node": {"kind": "blur"}}"#))
        // A tag written beside a `$ref` (schemars' internally tagged enums) selects the
        // referenced definition.
        #expect(try Self.sent(#"{"node": {"kind": "label", "text": "x", "size": null}}"#)
                == Self.json(#"{"node": {"kind": "label", "text": "x"}}"#))
        // A nullable union around the tagged union.
        #expect(try Self.sent(#"{"node": {"kind": "tone"}, "maybe": {"kind": "blur", "radius": null}}"#)
                == Self.json(#"{"node": {"kind": "tone"}, "maybe": {"kind": "blur"}}"#))
        #expect(try Self.sent(#"{"node": {"kind": "tone"}, "maybe": null}"#) == Self.json(#"{"node": {"kind": "tone"}, "maybe": null}"#))
    }

    @Test func anUnknownTagPassesUnchanged() throws {
        let json = #"{"node": {"kind": "zap", "opacity": null}}"#
        #expect(try Self.sent(json) == Self.json(json))
        // No tag at all among several object branches: no branch is certain.
        let untagged = #"{"node": {"opacity": null}}"#
        #expect(try Self.sent(untagged) == Self.json(untagged))
    }

    @Test func theOnlyObjectBranchIsWalked() throws {
        #expect(try Self.sent(#"{"node": {"kind": "tone"}, "single": {"gap": null, "note": null}}"#)
                == Self.json(#"{"node": {"kind": "tone"}, "single": {"note": null}}"#))
        let text = #"{"node": {"kind": "tone"}, "single": "free text"}"#
        #expect(try Self.sent(text) == Self.json(text))
    }

    @Test func arraysOfUnionsAndTheOnlyArrayBranch() throws {
        #expect(try Self.sent(#"{"node": {"kind": "tone"}, "nodes": [{"kind": "tone", "gamma": null}, {"kind": "tint", "opacity": null}]}"#)
                == Self.json(#"{"node": {"kind": "tone"}, "nodes": [{"kind": "tone"}, {"kind": "tint", "ramp": null}]}"#))
        #expect(try Self.sent(#"{"node": {"kind": "tone"}, "list": [{"kind": "blur", "radius": null}]}"#)
                == Self.json(#"{"node": {"kind": "tone"}, "list": [{"kind": "blur"}]}"#))
    }

    /// The real manifest: `layer.style.set`'s `style` is typed (not JSON text), and a
    /// label `Placement` written with a null optional `offset` reaches the engine without
    /// it. The engine has no such layer, so the outcome is `validation_error`
    /// (`missing_target`, #327); the assertion is on what the engine received.
    @Test func aStylePlacementNullOffsetIsStripped() throws {
        let invoker = ScriptedInvoker()
        let (catalog, _) = try BridgeFixtures.catalog(invoker: invoker)
        let tool = try #require(catalog.tool(named: "layer_style_set"))
        #expect(!tool.bridged.jsonTextProperties.contains("style"))
        let style = #"""
            {"rules": [{"name": "labels", "symbol": {"layers": [
              {"type": "label", "text": "NAME", "size": null, "placement": {"type": "point", "offset": null}},
              {"type": "fill", "color": "#336699"}]}}]}
            """#
        let outcome = tool.invoke(argumentsJSON: #"{"layer_id": "\#(ToolBridgeHardeningTests.layerID)", "style": \#(style)}"#)
        #expect(outcome.outcome.tag == "validation_error", "\(outcome.text)")
        #expect(outcome.text.contains("missing_target"), "\(outcome.text)")
        let sent = try JSONValue.parse(try #require(invoker.calls.last).argumentsJSON)
        let label = try #require(sent["style"]?["rules"]?.arrayValue?.first?["symbol"]?["layers"]?.arrayValue?.first)
        #expect(label["placement"] == (try Self.json(#"{"type": "point"}"#)))
        #expect(label["size"] == nil, "a null optional size inside the tagged label branch is removed")
        #expect(label["text"] == .string("NAME"))
    }
}
