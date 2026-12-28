// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Only constant mark attributes on an existing inspected rule. The
/// original class filter, ordering, artwork and feature data stay intact.
enum MapSymbols {
    static func matches(_ intent: String) -> Bool {
        ["symbol key", "symbol conventions", "open and seasonal", "seasonal and open",
         "distinguish road classes", "campsite symbols"].contains(where: intent.contains)
    }

    static func permits(_ patches: JSONValue?, style: JSONValue?) -> Bool {
        guard let rules = style?["rules"]?.arrayValue, let patches = patches?.arrayValue,
              !patches.isEmpty else { return false }
        var seen: Set<String> = []
        return patches.allSatisfy { patch in
            guard let path = patch["path"]?.stringValue, seen.insert(path).inserted,
                  patch["op"] == .string("replace") || patch["op"] == .string("add"),
                  let value = patch["value"] else { return false }
            let parts = path.components(separatedBy: "/")
            guard parts.count == 7, parts[0].isEmpty, parts[1] == "rules",
                  let r = Int(parts[2]), rules.indices.contains(r), parts[3] == "symbol", parts[4] == "layers",
                  let symbols = rules[r]["symbol"]?["layers"]?.arrayValue,
                  let index = Int(parts[5]), symbols.indices.contains(index) else { return false }
            let symbol = symbols[index]
            switch (symbol["type"]?.stringValue, parts[6]) {
            case ("stroke", "width"), ("marker", "size"):
                return symbol[parts[6]]?.doubleValue != nil && (value.doubleValue ?? 0) > 0
            case ("stroke", "dash"):
                guard let lengths = value.arrayValue, !lengths.isEmpty, lengths.count.isMultiple(of: 2) else { return false }
                return lengths.allSatisfy { ($0.doubleValue ?? 0) > 0 }
            case ("marker", "shape"):
                return ["circle","square","triangle","diamond","cross","x","star","bar"].contains(value.stringValue ?? "")
            default: return false
            }
        }
    }
}
