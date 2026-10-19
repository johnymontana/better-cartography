// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// What the bridge does to model-written arguments before `invoke` (#502). It never
/// validates: the engine does, at the same JSON pointers the model wrote. It only undoes
/// what the generation schema had to change:
///
/// - a JSON null for an argument the schema marks optional and not nullable is removed
///   (a model writes `null` for "absent"); a required null, an empty string, a junk id
///   and an unknown field are sent unchanged, so the engine answers `type`, `format`,
///   `missing_target` or `unknown_field`;
/// - a required argument that allows null and was left out is sent as null;
/// - a JSON-text stand-in for an object argument is parsed back to JSON; text that is not
///   JSON is a local `validation_error` with code `invalid_json` at `/<name>`, in the
///   engine's shape.
///
/// Arguments that are not a JSON object are passed through for the engine to refuse.
public enum ArgumentNormalizer {
    public enum Result: Sendable, Equatable {
        case arguments(String)
        case invalid([ValidationProblem])
    }

    public static func normalize(_ json: String, bridged: BridgedSchema) -> Result {
        guard case .object(var object) = (try? JSONValue.parse(json)) ?? .null else { return .arguments(json) }
        var problems: [ValidationProblem] = []
        for name in bridged.jsonTextProperties.sorted() {
            guard case .string(let text)? = object[name] else { continue }
            do {
                object[name] = try JSONValue.parse(text)
            } catch {
                problems.append(ValidationProblem(path: "/\(pointerSegment(name))", code: "invalid_json",
                                                  message: "\(name) is not JSON text: \(describe(error))"))
            }
        }
        guard problems.isEmpty else { return .invalid(problems) }
        let schema = bridged.argumentSchema
        let defs = schema["$defs"]?.objectValue ?? [:]
        let normalized = Walker(defs: defs, nestedJSONTextSchemas: bridged.nestedJSONTextSchemas)
            .walk(.object(object), schema: schema, depth: 0, problems: &problems)
        guard problems.isEmpty else { return .invalid(problems) }
        return .arguments(normalized.jsonText)
    }

    static func pointerSegment(_ s: String) -> String {
        s.replacingOccurrences(of: "~", with: "~0").replacingOccurrences(of: "/", with: "~1")
    }

    static func describe(_ error: any Error) -> String {
        if case DecodingError.dataCorrupted(let context) = error {
            return context.underlyingError.map { String(describing: $0) } ?? context.debugDescription
        }
        return String(describing: error)
    }

    struct Walker {
        let defs: [String: JSONValue]
        let nestedJSONTextSchemas: [String: Set<JSONValue>]

        func resolve(_ schema: JSONValue, depth: Int) -> JSONValue {
            guard depth < 32, let ref = schema["$ref"]?.stringValue, ref.hasPrefix("#/$defs/"),
                  let target = defs[String(ref.dropFirst("#/$defs/".count))] else { return schema }
            return resolve(target, depth: depth + 1)
        }

        func allowsNull(_ schema: JSONValue, depth: Int = 0) -> Bool {
            guard depth < 32 else { return false }
            let s = resolve(schema, depth: depth)
            if s["type"] == .string("null") || s["const"] == .null { return true }
            if case .array(let types)? = s["type"], types.contains(.string("null")) { return true }
            if let values = s["enum"]?.arrayValue, values.contains(.null) { return true }
            if let choices = (s["anyOf"] ?? s["oneOf"])?.arrayValue {
                return choices.contains { allowsNull($0, depth: depth + 1) }
            }
            return false
        }

        /// A union's choices as schemas the walker reads: each one resolved, with the
        /// properties and `required` written beside a `$ref` (a tagged branch
        /// `{"properties": {"type": {"const": "label"}}, "$ref": "…LabelSymbol"}`) merged
        /// over the target's, and a choice that is itself a union (`T | null` around a
        /// tagged union) replaced by its choices.
        func flatten(_ choices: [JSONValue], depth: Int) -> [JSONValue] {
            guard depth < 32 else { return [] }
            return choices.flatMap { choice -> [JSONValue] in
                var merged = resolve(choice, depth: depth)
                if case .object(let sibling) = choice, sibling["$ref"] != nil, case .object(var target) = merged {
                    if let extra = sibling["properties"]?.objectValue {
                        var properties = target["properties"]?.objectValue ?? [:]
                        properties.merge(extra) { _, sibling in sibling }
                        target["properties"] = .object(properties)
                    }
                    if let extra = sibling["required"]?.arrayValue {
                        let existing = target["required"]?.arrayValue ?? []
                        target["required"] = .array(existing + extra.filter { !existing.contains($0) })
                    }
                    if target["type"] == nil, let type = sibling["type"] { target["type"] = type }
                    merged = .object(target)
                }
                if merged["properties"] == nil, let inner = (merged["oneOf"] ?? merged["anyOf"])?.arrayValue {
                    return flatten(inner, depth: depth + 1)
                }
                return [merged]
            }
        }

        /// The `oneOf`/`anyOf` branch a value belongs to, resolved: for an object, the
        /// branch whose constant tag (`properties[k].const`) equals the value's `k`, else
        /// the only object branch; for an array, the only array branch. Nil when no branch
        /// is certain: the value then passes unchanged and the engine validates it.
        func branch(of value: JSONValue, among choices: [JSONValue], depth: Int) -> JSONValue? {
            let resolved = flatten(choices, depth: depth + 1).filter { choice in
                !(choice["type"] == .string("null") || choice["const"] == .null)
            }
            func isType(_ choice: JSONValue, _ type: String) -> Bool {
                switch choice["type"] {
                case .string(let t)?: return t == type
                case .array(let types)?: return types.contains(.string(type))
                default: return type == "object" && choice["properties"] != nil
                }
            }
            switch value {
            case .object(let object):
                let tagged = resolved.filter { choice in
                    guard let properties = choice["properties"]?.objectValue else { return false }
                    return properties.contains { key, property in
                        guard let tag = property["const"], tag != .null else { return false }
                        return object[key] == tag
                    }
                }
                if tagged.count == 1 { return tagged[0] }
                guard tagged.isEmpty else { return nil }
                // A catch-all branch whose tag is one of an enumeration (a proposal
                // step's other operations, #731).
                let enumerated = resolved.filter { choice in
                    guard let properties = choice["properties"]?.objectValue else { return false }
                    return properties.contains { key, property in
                        guard let values = property["enum"]?.arrayValue, let value = object[key], value != .null else { return false }
                        return values.contains(value)
                    }
                }
                if enumerated.count == 1 { return enumerated[0] }
                guard enumerated.isEmpty else { return nil }
                let objects = resolved.filter { isType($0, "object") }
                // A value naming a tag no branch has is not this union's: pass it on.
                let hasTags = objects.contains { choice in
                    choice["properties"]?.objectValue?.contains { key, property in
                        property["const"] != nil && object[key] != nil
                    } ?? false
                }
                return objects.count == 1 && !hasTags ? objects[0] : nil
            case .array:
                let arrays = resolved.filter { isType($0, "array") }
                return arrays.count == 1 ? arrays[0] : nil
            default:
                return nil
            }
        }

        func walk(_ value: JSONValue, schema: JSONValue, depth: Int, path: String = "",
                  jsonTextSchemas: Set<JSONValue> = [], problems: inout [ValidationProblem]) -> JSONValue {
            guard depth < 32 else { return value }
            if jsonTextSchemas.contains(schema), case .string(let text) = value {
                do { return try JSONValue.parse(text) }
                catch {
                    problems.append(ValidationProblem(path: path, code: "invalid_json",
                        message: "The nested value is not JSON text: \(ArgumentNormalizer.describe(error))"))
                    return value
                }
            }
            let s = resolve(schema, depth: depth)
            if s["properties"] == nil, let choices = (s["oneOf"] ?? s["anyOf"])?.arrayValue {
                // A union: the rules apply inside the branch the value belongs to (#564).
                guard let branch = branch(of: value, among: choices, depth: depth) else { return value }
                return walk(value, schema: branch, depth: depth + 1, path: path,
                            jsonTextSchemas: jsonTextSchemas, problems: &problems)
            }
            switch value {
            case .object(var object):
                guard let properties = s["properties"]?.objectValue else { return value }
                let required = Set(s["required"]?.arrayValue?.compactMap(\.stringValue) ?? [])
                for (key, child) in object {
                    // Unknown fields stay: the engine reports them as `unknown_field`.
                    guard let childSchema = properties[key] else { continue }
                    if child.isNull, !required.contains(key), !allowsNull(childSchema) {
                        object.removeValue(forKey: key)
                    } else {
                        object[key] = walk(child, schema: childSchema, depth: depth + 1,
                            path: path + "/" + ArgumentNormalizer.pointerSegment(key),
                            jsonTextSchemas: depth == 0 ? (nestedJSONTextSchemas[key] ?? []) : jsonTextSchemas,
                            problems: &problems)
                    }
                }
                for key in required where object[key] == nil {
                    if let childSchema = properties[key], allowsNull(childSchema) { object[key] = .null }
                }
                return .object(object)
            case .array(let items):
                guard let itemSchema = s["items"] else { return value }
                return .array(items.enumerated().map { index, item in
                    walk(item, schema: itemSchema, depth: depth + 1, path: path + "/\(index)",
                         jsonTextSchemas: jsonTextSchemas, problems: &problems)
                })
            default:
                return value
            }
        }
    }
}
