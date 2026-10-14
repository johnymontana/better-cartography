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
        let normalized = Walker(defs: defs).walk(.object(object), schema: schema, depth: 0)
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

        func walk(_ value: JSONValue, schema: JSONValue, depth: Int) -> JSONValue {
            guard depth < 32 else { return value }
            let s = resolve(schema, depth: depth)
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
                        object[key] = walk(child, schema: childSchema, depth: depth + 1)
                    }
                }
                for key in required where object[key] == nil {
                    if let childSchema = properties[key], allowsNull(childSchema) { object[key] = .null }
                }
                return .object(object)
            case .array(let items):
                guard let itemSchema = s["items"] else { return value }
                return .array(items.map { walk($0, schema: itemSchema, depth: depth + 1) })
            default:
                return value
            }
        }
    }
}
