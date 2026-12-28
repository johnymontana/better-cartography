// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The reader's stated priority limits both variants. A visibility or
/// geometry change is never needed to establish figure and ground.
struct VisualHierarchy: Sendable {
    static func matches(_ text: String) -> Bool {
        ["visual hierarchy", "figure and ground", "figure-ground", "first thing i see",
         "notice first", "read first", "background recede", "foreground and background"].contains(where: text.contains)
    }

    let request: StyleRequest
    private var revision: UInt64?
    private var eligible: Set<String> = []
    private var inspected: [String: JSONValue] = [:]

    init(request: StyleRequest) { self.request = request }

    mutating func note(_ operation: String, arguments: String, result: JSONValue, at current: UInt64) {
        if revision != current {
            revision = current
            eligible = []
            inspected = [:]
        }
        switch operation {
        case "layer.tree.list":
            let layers = result.arrayValue ?? []
            let bound = request.targets(layers: layers.compactMap {
                guard let id = $0["id"]?.stringValue, let name = $0["name"]?.stringValue else { return nil }
                return (id, name)
            }, selection: nil)
            eligible = Set(layers.compactMap { row -> String? in
                guard row["locked"] == .bool(false), row["visible"] == .bool(true),
                      let id = row["id"]?.stringValue, request.usesSelection || bound?.contains(id) == true else { return nil }
                return id
            })
        case "layer.style.get", "terrain.layer.get":
            if let id = (try? JSONValue.parse(arguments))?["layer_id"]?.stringValue {
                inspected[id] = result
            }
        default: break
        }
    }

    func permits(_ arguments: String, at current: UInt64) -> Bool {
        guard revision == current, let proposal = try? JSONValue.parse(arguments),
              let steps = proposal["steps"]?.arrayValue, !steps.isEmpty else { return false }
        let alternatives = proposal["alternative_steps"]?.arrayValue ?? []
        return (steps + alternatives).allSatisfy { step in
            guard let fields = step["arguments"]?.objectValue, let id = fields["layer_id"]?.stringValue,
                  eligible.contains(id), let style = inspected[id] else { return false }
            if request.symbols {
                return step["operation"] == .string("layer.style.set_patch")
                    && MapSymbols.permits(fields["patch"], style: style)
            }
            let keys = Set(fields.keys).subtracting(["layer_id"])
            switch step["operation"]?.stringValue {
            case "style.simple.set": return !keys.isEmpty && keys.isSubset(of: ["stroke", "width", "fill"])
            case "layer.opacity.set": return keys == ["opacity"] && (fields["opacity"]?.doubleValue ?? 0) > 0
            case "layer.blend.set": return keys == ["blend"]
            default: return false
            }
        }
    }
}
