// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Rust argument schema → `GenerationSchema` (#502). The generation schema is read back
/// through its `Codable` form, which is what the SDK hands a model.
struct SchemaBridgeTests {
    static func encoded(_ schema: GenerationSchema) throws -> JSONValue {
        try JSONValue.parse(String(decoding: try JSONEncoder().encode(schema), as: UTF8.self))
    }

    static func bridge(_ json: String, id: String = "test.row.set", order: [String] = []) throws -> (BridgedSchema, JSONValue) {
        let bridged = try SchemaBridge.generationSchema(argumentSchema: try JSONValue.parse(json), rowID: id, order: order)
        return (bridged, try encoded(bridged.schema))
    }

    /// #731: the real agent_proposal_begin row bridges its steps as a union whose
    /// branches are named by their operation tag and type their arguments, and
    /// operation_id is optional.
    @Test func proposalBeginStepsAreTypedPerOperation() throws {
        let (catalog, _) = try BridgeFixtures.catalog(invoker: Engine())
        let tool = try #require(catalog.tool(named: "agent_proposal_begin"))
        #expect(!tool.bridged.jsonTextProperties.contains("steps"))
        let schema = try Self.encoded(tool.bridged.schema)
        let text = schema.jsonText
        #expect(text.contains("__style_simple_set"), "a branch named by its const tag")
        let required = schema["required"]?.arrayValue?.compactMap(\.stringValue) ?? []
        #expect(!required.contains("operation_id"))
        #expect(required.contains("steps"))
        guard case .object(let defs)? = schema["$defs"] else { Issue.record("no definitions"); return }
        let branch = try #require(defs.first { $0.key.hasSuffix("__style_simple_set") }?.value)
        let arguments = try #require(branch["properties"]?["arguments"])
        let resolved: JSONValue
        if let ref = arguments["$ref"]?.stringValue, let target = defs[String(ref.split(separator: "/").last ?? "")] {
            resolved = target
        } else {
            resolved = arguments
        }
        #expect(resolved["properties"]?["fill"]?["type"] == .string("string"))
        #expect(resolved["properties"]?["layer_id"]?["type"] == .string("string"))
    }

    @Test func primitivesUnitsAndRequiredness() throws {
        let (bridged, schema) = try Self.bridge(#"""
            {"type": "object", "additionalProperties": false, "required": ["opacity", "name"],
             "properties": {
               "opacity": {"type": "number", "minimum": 0, "maximum": 1, "x-unit": "fraction", "description": "How opaque."},
               "name": {"type": "string", "x-unit": "none", "description": "A name."},
               "count": {"type": "integer", "minimum": 0, "x-unit": "bytes"},
               "dpi": {"type": "number", "exclusiveMinimum": 0, "x-unit": "dpi"},
               "on": {"type": "boolean", "x-unit": "none"}}}
            """#, order: ["opacity", "name", "count", "dpi", "on"])
        #expect(bridged.fallbacks.isEmpty && bridged.jsonTextProperties.isEmpty)
        let properties = try #require(schema["properties"]?.objectValue)
        #expect(properties["opacity"]?["type"] == .string("number"))
        #expect(properties["opacity"]?["description"] == .string("How opaque. (unit: fraction, 0 to 1)"))
        #expect(properties["name"]?["type"] == .string("string"))
        #expect(properties["name"]?["description"] == .string("A name."))
        #expect(properties["count"]?["type"] == .string("integer"))
        #expect(properties["count"]?["description"] == .string("(unit: bytes, at least 0)"))
        #expect(properties["dpi"]?["description"] == .string("(unit: dpi, above 0)"))
        #expect(properties["on"]?["type"] == .string("boolean"))
        #expect(schema["required"] == .array([.string("opacity"), .string("name")]))
        // The row's argument order is the generation order.
        #expect(schema["x-order"] == .array(["opacity", "name", "count", "dpi", "on"].map(JSONValue.string)))
    }

    @Test func enumsConstantsAndStringUnions() throws {
        let (_, schema) = try Self.bridge(#"""
            {"type": "object", "required": ["format", "kind", "mode"],
             "properties": {
               "format": {"type": "string", "enum": ["png", "tiff"]},
               "kind": {"const": "hillshade"},
               "mode": {"oneOf": [{"const": "a"}, {"const": "b"}, {"enum": ["c", "d"]}]}}}
            """#)
        let properties = try #require(schema["properties"]?.objectValue)
        #expect(properties["format"]?["enum"] == .array([.string("png"), .string("tiff")]))
        #expect(properties["kind"]?["enum"] == .array([.string("hillshade")]))
        #expect(properties["mode"]?["enum"] == .array(["a", "b", "c", "d"].map(JSONValue.string)))
    }

    @Test func arraysKeepTheirBounds() throws {
        let (_, schema) = try Self.bridge(#"""
            {"type": "object", "required": ["ids", "pair"],
             "properties": {
               "ids": {"type": "array", "items": {"type": "string"}},
               "pair": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}}}
            """#)
        let properties = try #require(schema["properties"]?.objectValue)
        #expect(properties["ids"]?["type"] == .string("array"))
        #expect(properties["ids"]?["items"]?["type"] == .string("string"))
        #expect(properties["pair"]?["minItems"] == .integer(2))
        #expect(properties["pair"]?["maxItems"] == .integer(2))
    }

    @Test func nullableAndOptionalArgumentsAreOptional() throws {
        let (_, schema) = try Self.bridge(#"""
            {"type": "object", "required": ["parent_id", "tags"],
             "properties": {
               "parent_id": {"type": ["string", "null"]},
               "tags": {"type": ["array", "null"], "items": {"type": "string"}},
               "scale": {"anyOf": [{"type": "number"}, {"type": "null"}]},
               "values": {"type": "array", "items": {"type": ["number", "null"]}}}}
            """#)
        let properties = try #require(schema["properties"]?.objectValue)
        #expect(properties["parent_id"]?["type"] == .string("string"))
        #expect(properties["tags"]?["type"] == .string("array"))
        #expect(properties["scale"]?["type"] == .string("number"))
        // A null array element cannot be "absent": it is a union with null.
        #expect(properties["values"]?["items"] != nil)
        // Nullable required arguments are optional to the model; normalisation sends null.
        #expect(schema["required"] == .array([]))
    }

    @Test func taggedUnionsBecomeUnionsOfObjects() throws {
        let (bridged, schema) = try Self.bridge(#"""
            {"type": "object", "required": ["input"],
             "properties": {"input": {"$ref": "#/$defs/terrain.TerrainInput"}},
             "$defs": {"terrain.TerrainInput": {"oneOf": [
               {"type": "object", "properties": {"input": {"type": "string", "const": "original_elevation"}}, "required": ["input"]},
               {"type": "object", "properties": {"input": {"type": "string", "const": "node"}, "id": {"type": "string"}},
                "required": ["input", "id"]}]}}}
            """#)
        #expect(bridged.fallbacks.isEmpty)
        let defs = try #require(schema["$defs"]?.objectValue)
        let union = try #require(defs["terrain_TerrainInput"]?["anyOf"]?.arrayValue)
        #expect(union.count == 2)
        #expect(schema["properties"]?["input"]?["$ref"] == .string("#/$defs/terrain_TerrainInput"))
    }

    @Test func freeFormObjectsAndTuplesFallBackToDocumentedJSONText() throws {
        let (bridged, schema) = try Self.bridge(#"""
            {"type": "object", "required": ["arguments", "stops"],
             "properties": {
               "arguments": {"type": "object", "x-shape": "the row's arguments as a JSON object", "description": "Arguments."},
               "stops": {"type": "array", "items": {"prefixItems": [{"type": "number"}, {"type": "string"}]}},
               "map": {"type": "object", "additionalProperties": {"type": "number"}},
               "fine": {"type": "string"}}}
            """#, order: ["arguments", "stops", "map", "fine"])
        #expect(bridged.jsonTextProperties == ["arguments", "stops", "map"])
        #expect(bridged.fallbacks.map(\.argument) == ["arguments", "stops", "map"])
        let properties = try #require(schema["properties"]?.objectValue)
        #expect(properties["arguments"]?["type"] == .string("string"))
        let doc = try #require(properties["arguments"]?["description"]?.stringValue)
        #expect(doc.contains("JSON text: write the JSON value as one string"))
        #expect(doc.contains("shape: the row's arguments as a JSON object"))
        #expect(properties["fine"]?["type"] == .string("string"))
        #expect(schema["required"] == .array([.string("arguments"), .string("stops")]))
    }

    @Test func realDefinitionsResolveAsDependencies() throws {
        let (catalog, _) = try BridgeFixtures.catalog(invoker: Engine())
        // project.Bbox through `$ref`.
        let extent = try Self.encoded(try #require(catalog.tool(named: "view_extent_set")).parameters)
        #expect(extent["properties"]?["extent"]?["$ref"] == .string("#/$defs/project_Bbox"))
        #expect(extent["$defs"]?["project_Bbox"]?["required"] == .array(["max_x", "max_y", "min_x", "min_y"].map(JSONValue.string)))
        #expect(extent["properties"]?["extent"]?["description"]?.stringValue?.contains("unit: map_units") == true)
        // The terrain pipeline, its nodes and inputs: typed, not JSON text.
        let pipeline = try #require(catalog.tool(named: "terrain_pipeline_set"))
        #expect(pipeline.bridged.jsonTextProperties.isEmpty)
        let encoded = try Self.encoded(pipeline.parameters)
        let defs = try #require(encoded["$defs"]?.objectValue)
        #expect(defs.keys.contains { $0.hasPrefix("terrain_TerrainPipeline") })
        #expect(defs.keys.contains { $0.hasPrefix("terrain_TerrainNode") })
        // The whole vector style schema too.
        #expect(try #require(catalog.tool(named: "layer_style_set")).bridged.jsonTextProperties.isEmpty)
    }

    @Test func noArgumentsIsAnEmptyObject() throws {
        let (catalog, _) = try BridgeFixtures.catalog(invoker: Engine())
        let schema = try Self.encoded(try #require(catalog.tool(named: "layer_tree_list")).parameters)
        #expect(schema["type"] == .string("object"))
        #expect(schema["properties"]?.objectValue?.isEmpty ?? true)
    }
}
