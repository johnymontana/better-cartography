// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// One row's arguments as Foundation Models takes them, with what the bridge had to
/// change on the way (#502).
public struct BridgedSchema: Sendable {
    public let rowID: String
    public let schema: GenerationSchema
    /// Arguments the generation schema carries as a JSON-text string because the SDK
    /// cannot express their shape (free-form objects, maps, tuples, or a shape
    /// `GenerationSchema(root:dependencies:)` refuses). The tool parses them back to JSON
    /// before `invoke`, so the engine still validates the real value.
    public let jsonTextProperties: Set<String>
    /// Unsupported nested fragments of otherwise typed arguments. Kept per root
    /// argument so parsing an opaque whole-argument fallback cannot decode twice.
    let nestedJSONTextSchemas: [String: Set<JSONValue>]
    /// Why each JSON-text argument fell back, in argument order.
    public let fallbacks: [(argument: String, reason: String)]
    /// The engine's draft 2020-12 argument schema, which argument normalisation reads.
    public let argumentSchema: JSONValue
}

/// Converts `registry::argument_schema` output (draft 2020-12, `x-unit`, `$defs` as
/// `<file>.<Name>`) into a `GenerationSchema` built from `DynamicGenerationSchema`. No row
/// is ever rejected: an argument the SDK cannot take becomes a documented JSON-text
/// string and is listed in `BridgedSchema.fallbacks`.
public enum SchemaBridge {
    /// What builds a whole row's `GenerationSchema`; tests replace it to reach the
    /// fallbacks the macOS 27.0 SDK never takes on the real manifest.
    typealias Assemble = (DynamicGenerationSchema, [DynamicGenerationSchema]) throws -> GenerationSchema

    static func sdkAssemble(_ root: DynamicGenerationSchema, _ dependencies: [DynamicGenerationSchema]) throws -> GenerationSchema {
        try GenerationSchema(root: root, dependencies: dependencies)
    }

    public static func generationSchema(argumentSchema: JSONValue, row: CapabilityRow) throws -> BridgedSchema {
        try generationSchema(argumentSchema: argumentSchema, rowID: row.id, summary: row.summary,
                             order: row.arguments.map(\.name))
    }

    /// `order` lists argument names in the row's order; properties it omits follow in
    /// name order.
    ///
    /// Never throws for a shape the SDK refuses (#564). Level 1: every argument typed,
    /// except one the SDK refuses alone (JSON text). Level 2, when the whole row is
    /// refused: every argument with dependencies becomes JSON text. Level 3, when that is
    /// refused too: every argument is JSON text with no dependencies (reasons prefixed
    /// "whole schema:"), a schema of string properties only. Level 4, if the SDK refuses
    /// even that: a schema with no properties from `@Generable`, which cannot throw; every
    /// argument is listed in `fallbacks` ("whole schema: no arguments could be bridged")
    /// and a call sends `{}`, so the engine names what is missing. The engine still
    /// validates every value; Swift never does.
    public static func generationSchema(argumentSchema: JSONValue, rowID: String, summary: String? = nil,
                                        order: [String] = []) throws -> BridgedSchema {
        try generationSchema(argumentSchema: argumentSchema, rowID: rowID, summary: summary, order: order,
                             assemble: sdkAssemble)
    }

    static func generationSchema(argumentSchema: JSONValue, rowID: String, summary: String? = nil,
                                 order: [String] = [], assemble: Assemble) throws -> BridgedSchema {
        let properties = argumentSchema["properties"]?.objectValue ?? [:]
        let required = Set(argumentSchema["required"]?.arrayValue?.compactMap(\.stringValue) ?? [])
        let defs = argumentSchema["$defs"]?.objectValue ?? [:]
        let names = order.filter { properties[$0] != nil }
            + properties.keys.filter { !order.contains($0) }.sorted()
        let rootName = schemaName(rowID)

        var converted: [(name: String, property: DynamicGenerationSchema.Property,
                         dependencies: [String: DynamicGenerationSchema], nestedJSON: Set<JSONValue>)] = []
        var jsonText: Set<String> = []
        var fallbacks: [(argument: String, reason: String)] = []
        for name in names {
            guard let schema = properties[name] else { continue }
            let isRequired = required.contains(name)
            do {
                var converter = Converter(defs: defs, rowName: rootName)
                let (dynamic, nullable) = try converter.convert(schema, name: "\(rootName)__\(schemaName(name))")
                let property = DynamicGenerationSchema.Property(
                    name: name, description: describe(schema), schema: dynamic, isOptional: !isRequired || nullable)
                // Ask the SDK about this argument alone, so one shape it refuses costs
                // that argument its typed schema and nothing else.
                _ = try GenerationSchema(root: DynamicGenerationSchema(name: rootName, properties: [property]),
                                         dependencies: Array(converter.dependencies.values))
                converted.append((name, property, converter.dependencies, converter.nestedJSONTextSchemas))
                if !converter.nestedFallbacks.isEmpty {
                    fallbacks.append((name, converter.nestedFallbacks.map {
                        "nested field \($0.argument): \($0.reason)"
                    }.joined(separator: "; ")))
                }
            } catch {
                jsonText.insert(name)
                fallbacks.append((name, reason(error)))
                converted.append((name, jsonTextProperty(name: name, schema: schema, isRequired: isRequired), [:], []))
            }
        }

        func build() throws -> GenerationSchema {
            var dependencies: [String: DynamicGenerationSchema] = [:]
            for entry in converted { dependencies.merge(entry.dependencies) { first, _ in first } }
            let root = DynamicGenerationSchema(name: rootName, description: summary ?? argumentSchema["description"]?.stringValue,
                                               properties: converted.map(\.property))
            return try assemble(root, Array(dependencies.values))
        }
        func bridged(_ schema: GenerationSchema) -> BridgedSchema {
            BridgedSchema(rowID: rowID, schema: schema, jsonTextProperties: jsonText,
                          nestedJSONTextSchemas: Dictionary(uniqueKeysWithValues: converted.map { ($0.name, $0.nestedJSON) }),
                          fallbacks: fallbacks,
                          argumentSchema: argumentSchema)
        }
        func fallBack(_ index: Int, reason: String) {
            let name = converted[index].name
            jsonText.insert(name)
            fallbacks.removeAll { $0.argument == name }
            fallbacks.append((name, reason))
            converted[index] = (name, jsonTextProperty(name: name, schema: properties[name] ?? .object([:]),
                                                       isRequired: required.contains(name)), [:], [])
        }

        // Level 1: every argument typed that the SDK takes alone.
        do {
            return bridged(try build())
        } catch {
            // Level 2. Arguments that compile alone but not together (a dependency name
            // two of them define differently): every argument with dependencies falls back.
            let combined = reason(error)
            for index in converted.indices where !converted[index].dependencies.isEmpty {
                fallBack(index, reason: "combined schema: \(combined)")
            }
        }
        do {
            return bridged(try build())
        } catch {
            // Level 3: every argument is JSON text, with no dependencies.
            let whole = reason(error)
            for index in converted.indices where !jsonText.contains(converted[index].name) {
                fallBack(index, reason: "whole schema: \(whole)")
            }
        }
        do {
            return bridged(try build())
        } catch {
            // Level 4, which no row of the real manifest reaches: the SDK refused even
            // string properties (an odd root name, say). The tool takes no arguments; a
            // call reaches the engine with `{}` and its validation error names what is
            // missing, so one row's schema still never fails the bridge (#564).
            let last = reason(error)
            return BridgedSchema(rowID: rowID, schema: UnbridgedArguments.generationSchema, jsonTextProperties: [],
                                 nestedJSONTextSchemas: [:],
                                 fallbacks: names.map { ($0, "whole schema: no arguments could be bridged: \(last)") },
                                 argumentSchema: argumentSchema)
        }
    }

    /// The level-4 schema: no properties, from `@Generable`, so building it cannot throw.
    @Generable
    struct UnbridgedArguments {}

    /// A GenerationSchema name for an id: letters, digits and underscores.
    static func schemaName(_ id: String) -> String {
        String(id.map { $0.isLetter || $0.isNumber ? $0 : "_" })
    }

    static func jsonTextProperty(name: String, schema: JSONValue, isRequired: Bool) -> DynamicGenerationSchema.Property {
        var shape = schema["x-shape"]?.stringValue
        if shape == nil, let ref = schema["$ref"]?.stringValue {
            shape = String(ref.split(separator: "/").last ?? Substring(ref))
        }
        var text = describe(schema)
        text += text.isEmpty ? "" : " "
        text += "JSON text: write the JSON value as one string"
        if let shape { text += ", shape: \(shape)" }
        text += "."
        return DynamicGenerationSchema.Property(name: name, description: text,
                                                schema: DynamicGenerationSchema(type: String.self), isOptional: !isRequired)
    }

    /// The description the model sees: the schema's own text, then the unit and bounds,
    /// "Layer opacity (unit: fraction, 0 to 1)".
    static func describe(_ schema: JSONValue) -> String {
        var text = schema["description"]?.stringValue ?? ""
        var notes: [String] = []
        if let unit = schema["x-unit"]?.stringValue, unit != "none" { notes.append("unit: \(unit)") }
        let minimum = schema["minimum"]?.doubleValue
        let maximum = schema["maximum"]?.doubleValue
        switch (minimum, maximum) {
        case let (low?, high?): notes.append("\(number(low)) to \(number(high))")
        case let (low?, nil): notes.append("at least \(number(low))")
        case let (nil, high?): notes.append("at most \(number(high))")
        default: break
        }
        if let low = schema["exclusiveMinimum"]?.doubleValue { notes.append("above \(number(low))") }
        if let pattern = schema["pattern"]?.stringValue, pattern.contains("{8}-") { notes.append("a UUID") }
        if !notes.isEmpty { text += (text.isEmpty ? "(" : " (") + notes.joined(separator: ", ") + ")" }
        return text
    }

    static func number(_ value: Double) -> String {
        value == value.rounded() && abs(value) < 1e15 ? String(Int64(value)) : String(value)
    }

    static func reason(_ error: any Error) -> String {
        if let unsupported = error as? Unsupported { return unsupported.reason }
        if let schemaError = error as? GenerationSchema.SchemaError {
            switch schemaError {
            case .duplicateType(_, let type, _): return "GenerationSchema refused: duplicate type \(type)"
            case .duplicateProperty(_, let property, _): return "GenerationSchema refused: duplicate property \(property)"
            case .emptyTypeChoices(let schema, _): return "GenerationSchema refused: empty choices in \(schema)"
            case .undefinedReferences(_, let references, _):
                return "GenerationSchema refused: undefined references \(references.joined(separator: ", "))"
            @unknown default: return "GenerationSchema refused: \(schemaError)"
            }
        }
        return String(describing: error)
    }

    struct Unsupported: Error {
        let reason: String
    }

    /// Converts one schema tree, collecting the named definitions it refers to.
    struct Converter {
        let defs: [String: JSONValue]
        let rowName: String
        private(set) var dependencies: [String: DynamicGenerationSchema] = [:]
        private(set) var nestedJSONTextSchemas: Set<JSONValue> = []
        private(set) var nestedFallbacks: [(argument: String, reason: String)] = []
        private var inProgress: Set<String> = []
        private var usedNames: Set<String> = []
        private var depth = 0

        init(defs: [String: JSONValue], rowName: String) {
            self.defs = defs
            self.rowName = rowName
            usedNames = Set(defs.keys.map(SchemaBridge.schemaName))
            usedNames.insert(rowName)
        }

        /// A schema name nobody in this tree uses yet.
        mutating func claim(_ base: String) -> String {
            var name = base
            var n = 2
            while usedNames.contains(name) {
                name = "\(base)_\(n)"
                n += 1
            }
            usedNames.insert(name)
            return name
        }

        /// The converted schema and whether JSON null is also allowed.
        mutating func convert(_ schema: JSONValue, name: String) throws -> (DynamicGenerationSchema, Bool) {
            depth += 1
            defer { depth -= 1 }
            guard depth < 48 else { throw Unsupported(reason: "nested deeper than 48 levels") }
            guard case .object(let s) = schema else {
                if schema == .bool(true) { throw Unsupported(reason: "any value (schema true)") }
                throw Unsupported(reason: "a schema that is not an object")
            }
            if s["patternProperties"] != nil { throw Unsupported(reason: "\(name): patternProperties (a keyed map)") }
            if s["prefixItems"] != nil { throw Unsupported(reason: "\(name): prefixItems (a tuple)") }
            if s["allOf"] != nil || s["not"] != nil || s["if"] != nil {
                throw Unsupported(reason: "\(name): allOf/not/if")
            }
            if let ref = s["$ref"]?.stringValue {
                // Schemars writes an internally tagged enum's discriminator beside
                // its struct reference. It belongs to this use of the struct, not to
                // the shared definition (a nested MarkerSymbol.stroke is untagged).
                if s["properties"] != nil || s["required"] != nil {
                    return try convert(.object(mergingObjectReference(s, name: name)), name: name)
                }
                return try reference(ref, name: name)
            }
            if let choices = (s["anyOf"] ?? s["oneOf"])?.arrayValue {
                if s["properties"] != nil { throw Unsupported(reason: "\(name): properties beside oneOf/anyOf") }
                return try union(choices, name: name, description: s["description"]?.stringValue)
            }
            if let constant = s["const"] {
                guard let value = constant.stringValue else { throw Unsupported(reason: "\(name): a non-string const") }
                return (DynamicGenerationSchema(name: claim(name), anyOf: [value]), false)
            }
            if let values = s["enum"]?.arrayValue {
                let strings = values.compactMap(\.stringValue)
                let nullable = values.contains(.null)
                guard strings.count + (nullable ? 1 : 0) == values.count, !strings.isEmpty else {
                    throw Unsupported(reason: "\(name): an enum of non-string values")
                }
                return (DynamicGenerationSchema(name: claim(name), description: s["description"]?.stringValue, anyOf: strings),
                        nullable)
            }
            var nullable = false
            let type: String
            switch s["type"] {
            case .string(let t)?: type = t
            case .array(let types)?:
                let names = types.compactMap(\.stringValue)
                nullable = names.contains("null")
                let others = names.filter { $0 != "null" }
                guard others.count == 1 else { throw Unsupported(reason: "\(name): several types \(names)") }
                type = others[0]
            default:
                throw Unsupported(reason: "\(name): no type")
            }
            switch type {
            case "string": return (DynamicGenerationSchema(type: String.self), nullable)
            case "number": return (DynamicGenerationSchema(type: Double.self), nullable)
            case "integer": return (DynamicGenerationSchema(type: Int.self), nullable)
            case "boolean": return (DynamicGenerationSchema(type: Bool.self), nullable)
            case "null": return (DynamicGenerationSchema.null, true)
            case "array":
                guard let items = s["items"] else { throw Unsupported(reason: "\(name): an array without items") }
                let item = try element(items, name: "\(name)_item")
                let minimum = s["minItems"]?.doubleValue.map { Int($0) }
                let maximum = s["maxItems"]?.doubleValue.map { Int($0) }
                return (DynamicGenerationSchema(arrayOf: item, minimumElements: minimum, maximumElements: maximum), nullable)
            case "object":
                return (try object(s, name: name), nullable)
            default:
                throw Unsupported(reason: "\(name): type \(type)")
            }
        }

        /// A schema where null cannot be a property's absence: `T | null` becomes a union.
        mutating func element(_ schema: JSONValue, name: String) throws -> DynamicGenerationSchema {
            let (dynamic, nullable) = try convert(schema, name: name)
            guard nullable else { return dynamic }
            return DynamicGenerationSchema(name: claim("\(name)_or_null"), anyOf: [dynamic, .null])
        }

        mutating func object(_ s: [String: JSONValue], name: String) throws -> DynamicGenerationSchema {
            let properties = s["properties"]?.objectValue
            if let additional = s["additionalProperties"], additional != .bool(false) {
                throw Unsupported(reason: "\(name): additionalProperties (a keyed map)")
            }
            guard let properties else {
                if s["additionalProperties"] == .bool(false) {
                    return DynamicGenerationSchema(name: claim(name), description: s["description"]?.stringValue, properties: [])
                }
                let shape = s["x-shape"]?.stringValue.map { " (\($0))" } ?? ""
                throw Unsupported(reason: "\(name): a free-form object\(shape)")
            }
            let required = Set(s["required"]?.arrayValue?.compactMap(\.stringValue) ?? [])
            let objectName = claim(name)
            var converted: [DynamicGenerationSchema.Property] = []
            // Required first, then the rest, each in name order: stable across runs.
            let keys = properties.keys.sorted { (required.contains($0) ? 0 : 1, $0) < (required.contains($1) ? 0 : 1, $1) }
            for key in keys {
                guard let child = properties[key] else { continue }
                let beforeChild = self
                do {
                    let (dynamic, nullable) = try convert(child, name: "\(objectName)__\(SchemaBridge.schemaName(key))")
                    converted.append(DynamicGenerationSchema.Property(
                        name: key, description: SchemaBridge.describe(child).nonEmpty, schema: dynamic,
                        isOptional: !required.contains(key) || nullable))
                } catch {
                    // An optional arbitrary JSON value must not erase its parent's
                    // required typed scope, provenance or tagged fields. Restore any
                    // partial dependencies before installing this precise fallback.
                    self = beforeChild
                    nestedJSONTextSchemas.insert(child)
                    nestedFallbacks.append((key, SchemaBridge.reason(error)))
                    converted.append(SchemaBridge.jsonTextProperty(name: key, schema: child,
                                                                  isRequired: required.contains(key)))
                }
            }
            return DynamicGenerationSchema(name: objectName, description: s["description"]?.stringValue, properties: converted)
        }

        mutating func union(_ choices: [JSONValue], name: String, description: String?) throws -> (DynamicGenerationSchema, Bool) {
            let isNull: (JSONValue) -> Bool = { $0["type"]?.stringValue == "null" || $0["const"] == .null }
            let nullable = choices.contains(where: isNull)
            let rest = choices.filter { !isNull($0) }
            guard !rest.isEmpty else { return (DynamicGenerationSchema.null, true) }
            if rest.count == 1 {
                let (dynamic, innerNullable) = try convert(rest[0], name: name)
                return (dynamic, nullable || innerNullable)
            }
            // A choice of string constants is a string enumeration.
            let constants = rest.compactMap { choice -> [String]? in
                if let value = choice["const"]?.stringValue { return [value] }
                if let values = choice["enum"]?.arrayValue {
                    let strings = values.compactMap(\.stringValue)
                    return strings.count == values.count ? strings : nil
                }
                return nil
            }
            let unionName = claim(name)
            if constants.count == rest.count {
                return (DynamicGenerationSchema(name: unionName, description: description, anyOf: constants.flatMap { $0 }), nullable)
            }
            var branches: [DynamicGenerationSchema] = []
            for (index, choice) in rest.enumerated() {
                let tag = choice["properties"]?.objectValue?.values.compactMap { $0["const"]?.stringValue }.first
                let branchName = "\(unionName)__\(tag.map(SchemaBridge.schemaName) ?? String(index))"
                branches.append(try element(choice, name: branchName))
            }
            return (DynamicGenerationSchema(name: unionName, description: description, anyOf: branches), nullable)
        }

        mutating func reference(_ ref: String, name: String) throws -> (DynamicGenerationSchema, Bool) {
            guard ref.hasPrefix("#/$defs/") else { throw Unsupported(reason: "\(name): reference \(ref)") }
            let key = String(ref.dropFirst("#/$defs/".count))
            guard let target = defs[key] else { throw Unsupported(reason: "\(name): undefined reference \(ref)") }
            let depName = SchemaBridge.schemaName(key)
            if dependencies[depName] != nil { return (DynamicGenerationSchema(referenceTo: depName), false) }
            // A definition that is a named type (an object or a union) is a dependency
            // referred to by name, which also carries recursion; anything else (a string,
            // an array) is inlined where it is used.
            if isNamedType(target) {
                if inProgress.contains(depName) { return (DynamicGenerationSchema(referenceTo: depName), false) }
                inProgress.insert(depName)
                defer { inProgress.remove(depName) }
                usedNames.remove(depName)
                let (dynamic, nullable) = try convert(target, name: depName)
                // Only a conversion that named its top schema `depName` can be referred to
                // by that name; `T | null`, or a definition that is itself one reference,
                // is used inline.
                let named = usedNames.contains(depName)
                usedNames.insert(depName)
                guard named, !nullable else { return (dynamic, nullable) }
                dependencies[depName] = dynamic
                return (DynamicGenerationSchema(referenceTo: depName), false)
            }
            if inProgress.contains(depName) { throw Unsupported(reason: "\(name): a recursive \(key) that is not an object") }
            inProgress.insert(depName)
            defer { inProgress.remove(depName) }
            return try convert(target, name: "\(name)__\(depName)")
        }

        /// Resolve an object reference with sibling fields without installing the
        /// result under the shared definition's name. Follow aliases too: required
        /// lists accumulate at every level. Only additive or identical properties
        /// can be flattened without discarding the reference's intersection semantics.
        /// Unsupported composition remains in the result for `convert` to refuse,
        /// rather than dropping constraints while resolving the reference.
        func mergingObjectReference(_ sibling: [String: JSONValue], name: String,
                                    visited: Set<String> = []) throws -> [String: JSONValue] {
            guard let ref = sibling["$ref"]?.stringValue, ref.hasPrefix("#/$defs/") else {
                throw Unsupported(reason: "\(name): reference \(sibling["$ref"]?.stringValue ?? "without a name")")
            }
            guard visited.count < 48, !visited.contains(ref) else {
                throw Unsupported(reason: "\(name): recursive object reference with sibling fields")
            }
            let key = String(ref.dropFirst("#/$defs/".count))
            guard case .object(var target)? = defs[key] else {
                throw Unsupported(reason: "\(name): undefined or non-object reference \(ref)")
            }
            if target["$ref"] != nil {
                target = try mergingObjectReference(target, name: name, visited: visited.union([ref]))
            }
            // Object siblings on a union or scalar need an intersection the SDK
            // cannot express. Preserve that limitation as a JSON-text fallback.
            guard target["properties"] != nil || target["type"] == .string("object") else {
                throw Unsupported(reason: "\(name): object fields beside a non-object reference")
            }
            if let type = sibling["type"], let targetType = target["type"], type != targetType {
                throw Unsupported(reason: "\(name): incompatible types beside a reference")
            }
            let targetKeys = Set(target["properties"]?.objectValue?.keys.map { $0 } ?? [])
            let siblingKeys = Set(sibling["properties"]?.objectValue?.keys.map { $0 } ?? [])
            let targetIsClosed = target["additionalProperties"] == .bool(false)
            if sibling["additionalProperties"] == .bool(false), !targetKeys.isSubset(of: siblingKeys) {
                throw Unsupported(reason: "\(name): referenced fields forbidden by a closed sibling object")
            }
            for (key, value) in sibling where key != "$ref" {
                switch key {
                case "properties":
                    guard let extra = value.objectValue else {
                        throw Unsupported(reason: "\(name): properties that are not an object")
                    }
                    var properties = target[key]?.objectValue ?? [:]
                    if targetIsClosed, !siblingKeys.isSubset(of: targetKeys) {
                        throw Unsupported(reason: "\(name): sibling fields forbidden by a closed referenced object")
                    }
                    for (property, schema) in extra {
                        if let existing = properties[property], existing != schema {
                            throw Unsupported(reason: "\(name): unequal overlapping property \(property) beside a reference")
                        }
                        properties[property] = schema
                    }
                    target[key] = .object(properties)
                case "required":
                    guard let extra = value.arrayValue else {
                        throw Unsupported(reason: "\(name): required that is not an array")
                    }
                    let existing = target[key]?.arrayValue ?? []
                    target[key] = .array(existing + extra.filter { !existing.contains($0) })
                default:
                    target[key] = value
                }
            }
            let required = Set(target["required"]?.arrayValue?.compactMap(\.stringValue) ?? [])
            let propertyKeys = Set(target["properties"]?.objectValue?.keys.map { $0 } ?? [])
            guard required.isSubset(of: propertyKeys) else {
                throw Unsupported(reason: "\(name): required sibling fields without property schemas")
            }
            return target
        }

        /// Whether converting `schema` yields a schema with its own name.
        func isNamedType(_ schema: JSONValue) -> Bool {
            if schema["anyOf"] != nil || schema["oneOf"] != nil || schema["const"] != nil || schema["enum"] != nil { return true }
            if schema["$ref"] != nil { return false }
            switch schema["type"] {
            case .string("object")?: return true
            case .array(let types)?: return types.contains(.string("object"))
            default: return false
            }
        }
    }
}

extension String {
    var nonEmpty: String? { isEmpty ? nil : self }
}
