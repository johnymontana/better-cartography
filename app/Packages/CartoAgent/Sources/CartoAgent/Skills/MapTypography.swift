// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import CoreText

/// A type-system proposal can touch only inspected label symbols. Engine
/// locks, approvals, constraints and native target checks remain authoritative.
struct MapTypography: Sendable {
    static func matches(_ text: String) -> Bool {
        text.range(of: #"^(?:enlarge|make larger) (?:the )?(?:town|city|river|lake|place) names[.!?]?$"#,
                   options: .regularExpression) != nil ||
        ["type system", "type hierarchy", "typography", "typographic hierarchy", "font hierarchy",
         "consistent lettering", "consistent type", "type conventions"].contains(where: text.contains)
    }

    var uprightOnly = false
    private var revision: UInt64?
    private var styles: [String: JSONValue] = [:]
    private var fields: [String: Set<String>] = [:]
    private var overrides: Set<String> = []

    mutating func retainGuide(_ intent: String) {
        let terms = ["no italics", "without italics", "avoid italics", "forbids italics", "upright only",
                     "no italic", "don't italicize", "do not italicize"]
        uprightOnly = uprightOnly || terms.contains(where: intent.contains)
    }

    mutating func note(_ operation: String, arguments: String, result: JSONValue, at current: UInt64) {
        guard let id = (try? JSONValue.parse(arguments))?["layer_id"]?.stringValue else { return }
        if current != revision {
            styles = [:]; fields = [:]; overrides = []
            revision = current
        }
        switch operation {
        case "layer.style.get": styles[id] = result
        case "data.layer.describe":
            fields[id] = Set(result["columns"]?.arrayValue?.compactMap { $0["name"]?.stringValue } ?? [])
        case "label.override.list": overrides.insert(id)
        default: break
        }
    }

    func permits(_ arguments: String, at current: UInt64) -> Bool {
        guard current == revision, let proposal = try? JSONValue.parse(arguments),
              let steps = proposal["steps"]?.arrayValue, !steps.isEmpty else { return false }
        let variants = [steps, proposal["alternative_steps"]?.arrayValue ?? []]
        return variants.allSatisfy { steps in
            var seen: Set<String> = []
            return steps.allSatisfy { step in
                guard step["operation"] == .string("layer.style.set_patch"), let args = step["arguments"],
                      let id = args["layer_id"]?.stringValue, seen.insert(id).inserted,
                      let rules = styles[id]?["rules"]?.arrayValue, overrides.contains(id),
                      let changes = args["patch"]?.arrayValue, !changes.isEmpty else { return false }
                var paths: Set<String> = []
                return changes.allSatisfy { change in
                    guard let path = change["path"]?.stringValue, paths.insert(path).inserted,
                          change["op"] == .string("add") || change["op"] == .string("replace"),
                          let value = change["value"] else { return false }
                    let parts = path.components(separatedBy: "/")
                    guard [6, 7].contains(parts.count), parts[0].isEmpty, parts[1] == "rules",
                          let r = Int(parts[2]), rules.indices.contains(r), parts[3] == "symbol", parts[4] == "layers",
                          let symbols = rules[r]["symbol"]?["layers"]?.arrayValue else { return false }
                    if parts.count == 6 {
                        // A previously unlabelled class may gain one label using
                        // an actual column, with no arbitrary SQL or new family.
                        guard parts[5] == "-", change["op"] == .string("add"), value["type"] == .string("label"),
                              !symbols.contains(where: { $0["type"] == .string("label") }),
                              let keys = value.objectValue?.keys, Set(keys).isSubset(of: ["type","text","font","size","color","halo"]),
                              let name = value["text"]?["sql"]?.stringValue, fields[id]?.contains(name) == true,
                              name.range(of: #"^[A-Za-z_][A-Za-z0-9_]*$"#, options: .regularExpression) != nil,
                              value["size"]?.doubleValue != nil, value["color"]?.stringValue != nil,
                              let font = value["font"] else { return false }
                        return validFont(font, prior: nil) && (value["halo"].map(validHalo) ?? true)
                    }
                    guard let i = Int(parts[5]), symbols.indices.contains(i) else { return false }
                    let symbol = symbols[i]
                    guard symbol["type"] == .string("label") else { return false }
                    if let family = symbol["font"]?["family"]?.stringValue,
                       !(CTFontManagerCopyAvailableFontFamilyNames() as? [String] ?? []).contains(family) { return false }
                    switch parts[6] {
                    case "size": return symbol["size"]?.doubleValue != nil && value.doubleValue != nil
                    case "font": return validFont(value, prior: symbol["font"])
                    case "halo": return validHalo(value)
                    default: return false
                    }
                }
            }
        }
    }

    private func validFont(_ value: JSONValue, prior: JSONValue?) -> Bool {
        guard let italic = value["italic"]?.boolValue, value["weight"]?.doubleValue != nil,
              value["family"] == prior?["family"] else { return false }
        return !uprightOnly || !italic
    }

    private func validHalo(_ value: JSONValue) -> Bool {
        value["width"]?.doubleValue != nil && value["color"]?.stringValue != nil
    }
}
