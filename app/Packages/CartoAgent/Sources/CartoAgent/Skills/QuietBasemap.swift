// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// An immutable list of context layers in the human request. Never collect
/// names from the keep clause or grant targets from model-supplied text.
struct QuietBasemap: Sendable {
    static let skill = "quiet-basemap"

    struct Request: Sendable {
        let names: [String]
        let keep: String
        let opacity: Double?

        init?(_ text: String) {
            let prefix = #"^(?:(?:keep|retain|preserve) (.+?) (?:exactly as drawn|unchanged|fixed|as drawn)[.,] )?"#
            let change = #"(?:push (.+?) (?:back|into the background)|(?:quiet|mute|tone down|subdue) (.+?)|make (.+?) quieter)"#
            let suffix = #"(?: (?:at|with) (\d{1,2})% opacity)?(?:,? (?:but |while |and )?(?:leave|keep|preserve|retain|leaving|keeping) (.+?))?[.!?]?$"#
            guard let regex = try? NSRegularExpression(pattern: prefix + change + suffix),
                  let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) else { return nil }
            func part(_ index: Int) -> String {
                Range(match.range(at: index), in: text).map { String(text[$0]) } ?? ""
            }
            let target = part(2) + part(3) + part(4)
            names = target.replacingOccurrences(of: #",? and "#, with: ",", options: .regularExpression)
                .components(separatedBy: ",").map {
                    $0.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: #"^the "#, with: "", options: .regularExpression)
                }
            keep = [part(1), part(6)].filter { !$0.isEmpty }.joined(separator: " ")
            opacity = Double(part(5)).map { $0 / 100 }
        }

        func targets(_ layers: [(id: String, name: String)]) -> [String] {
            guard (1...4).contains(names.count), Set(names).count == names.count else { return [] }
            var ids: [String] = []
            for name in names {
                let matches = layers.filter { $0.name.lowercased() == name }
                guard !name.isEmpty, matches.count == 1, let match = matches.first else { return [] }
                ids.append(match.id)
            }
            return ids.sorted()
        }
    }

    let request: Request
    private var keep: String
    private var hasContext: Bool
    private var revision: UInt64?
    private var tree: [JSONValue] = []
    private var styles: [String: JSONValue] = [:]
    private var overrides: [String: JSONValue] = [:]
    private var frames: Set<String>?
    private var frameLayers: [String: [JSONValue]] = [:]

    init(_ request: Request) {
        self.request = request
        keep = request.keep
        hasContext = !request.keep.isEmpty
    }

    /// Only an actual question reply can add further protected landmarks.
    /// Replies cannot enlarge the list of editable layers.
    mutating func protect(_ answer: String) {
        let text = SkillDiscovery.intent(answer)
        if text.hasPrefix("keep ") || text.hasPrefix("retain ") { hasContext = true }
        // Even a bare or quoted name can answer “Which layers must stay fixed?”.
        // Such replies may veto a target, never enable an otherwise unapproved edit.
        keep += " " + answer.lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    mutating func note(_ operation: String, arguments: String, result: JSONValue, at current: UInt64) {
        if revision != current {
            revision = current
            tree = []
            styles = [:]
            overrides = [:]
            frames = nil
            frameLayers = [:]
        }
        guard let args = try? JSONValue.parse(arguments) else { return }
        switch operation {
        case "layer.tree.list": tree = result.arrayValue ?? []
        case "layer.style.get", "label.override.list":
            guard let id = args["layer_id"]?.stringValue else { return }
            if operation == "layer.style.get" { styles[id] = result } else { overrides[id] = result }
        case "art.tree.list":
            guard args == .object([:]), let items = result.arrayValue else { return }
            frames = Set(items.compactMap { item -> String? in
                guard item["node"]?["kind"]?["type"] == .string("frame") else { return nil }
                return item["node"]?["id"]?.stringValue
            })
        case "art.frame_override.list":
            guard let frame = args["art_id"]?.stringValue, result["art_id"] == .string(frame),
                  let layers = result["layers"]?.arrayValue else { return }
            frameLayers[frame] = layers
        default: break
        }
    }

    func refusal(_ arguments: String, at current: UInt64) -> String? {
        guard current == revision, let proposal = try? JSONValue.parse(arguments),
              proposal["base_revision"] == .integer(Int64(clamping: current)) else {
            return "The map changed. Read the layers, styles, pins and frames again."
        }
        guard hasContext, !request.names.contains(where: { name in
            let pattern = #"(?<![\p{L}\p{N}])"# + NSRegularExpression.escapedPattern(for: name) + #"(?![\p{L}\p{N}])"#
            return keep.range(of: pattern, options: .regularExpression) != nil
        }) else { return "Which landmarks, roads or boundaries must stay easy to find? Keep them out of the proposed changes." }
        let targets = request.targets(tree.compactMap { layer in
            guard layer["kind"] == .string("vector"), let id = layer["id"]?.stringValue,
                  let name = layer["name"]?.stringValue else { return nil }
            return (id, name)
        })
        guard !targets.isEmpty else { return "Name each background layer unambiguously in a new request." }
        guard let frames, frames.count <= 4, frames.isSubset(of: Set(frameLayers.keys)) else {
            return "Check the page artwork and every frame’s overrides. Review larger sets manually in Layout."
        }
        for id in targets {
            var parent: String? = id
            var seen: Set<String> = []
            while let layer = parent {
                guard seen.insert(layer).inserted, let row = tree.first(where: { $0["id"] == .string(layer) }),
                      row["visible"] == .bool(true), row["locked"] == .bool(false),
                      row["assistant_protected"] == .bool(false), (row["opacity"]?.doubleValue ?? 0) > 0 else {
                    return "A background layer or its group is hidden, locked, protected or unavailable. Leave it unchanged."
                }
                guard frames.allSatisfy({ frame in
                    let rule = frameLayers[frame]?.first { $0["layer_id"] == .string(layer) }
                    return rule?["frame_visible"] == .bool(true) && rule?["overridden"] == .bool(false)
                }) else { return "This shared layer has a frame exception. Review frame visibility in Layout." }
                parent = row["parent_id"]?.stringValue
            }
            guard overrides[id] == .array([]), let style = styles[id], Self.constantPaint(style) else {
                return "Check each style and manual pin. Labels, overrides, mixed symbols or computed paint need separate review. Do not fade this layer."
            }
        }
        var variants = [proposal["steps"]?.arrayValue ?? []]
        if let other = proposal["alternative_steps"]?.arrayValue { variants.append(other) }
        for variant in variants {
            var seen: Set<String> = []
            for step in variant {
                guard let args = step["arguments"]?.objectValue, let id = args["layer_id"]?.stringValue,
                      targets.contains(id), seen.insert(id).inserted, let style = styles[id] else {
                    return "Propose just one change per named background layer. Keep the subject and landmarks fixed."
                }
                switch step["operation"]?.stringValue {
                case "layer.style.set_patch":
                    guard request.opacity == nil, Set(args.keys) == ["layer_id", "patch"], Self.patches(args["patch"], style) else {
                        return "Replace only existing constant fill or stroke colors or reduce a constant stroke width."
                    }
                case "layer.opacity.set":
                    guard Set(args.keys) == ["layer_id", "opacity"], let opacity = request.opacity, opacity > 0,
                          args["opacity"]?.doubleValue == opacity,
                          let row = tree.first(where: { $0["id"] == .string(id) }),
                          opacity < (row["opacity"]?.doubleValue ?? 0) else {
                        return "Use only the lower, nonzero opacity explicitly requested for this unlabelled layer."
                    }
                default: return "Keep visibility, geometry, labels and ordering unchanged."
                }
            }
            guard seen == Set(targets) else { return "Review all named layers together in each treatment." }
        }
        return nil
    }

    private static func opaque(_ color: JSONValue?) -> Bool {
        color?.stringValue?.range(of: #"^#[0-9a-fA-F]{6}$"#, options: .regularExpression) != nil
    }

    private static func constantPaint(_ style: JSONValue) -> Bool {
        guard let rules = style["rules"]?.arrayValue, !rules.isEmpty else { return false }
        return rules.allSatisfy { rule in
            guard let symbols = rule["symbol"]?["layers"]?.arrayValue, !symbols.isEmpty else { return false }
            return symbols.allSatisfy { mark in
                // A gradient stores its fallback in color. Neither a fallback nor a
                // computed offset is evidence of a simple constant background.
                guard opaque(mark["color"]), mark["gradient"] == nil, mark["arrows"] == nil,
                      mark["offset"] == nil || mark["offset"]?.doubleValue != nil else { return false }
                switch mark["type"]?.stringValue {
                case "fill": return true
                case "stroke": return (mark["width"]?.doubleValue ?? 0) > 0
                default: return false
                }
            }
        }
    }

    private static func patches(_ edits: JSONValue?, _ style: JSONValue) -> Bool {
        guard let edits = edits?.arrayValue, !edits.isEmpty, let rules = style["rules"]?.arrayValue else { return false }
        var seen: Set<String> = []
        return edits.allSatisfy { edit in
            guard edit["op"] == .string("replace"), let path = edit["path"]?.stringValue, seen.insert(path).inserted,
                  let value = edit["value"] else { return false }
            let p = path.components(separatedBy: "/")
            guard p.count == 7, p[0].isEmpty, p[1] == "rules", let r = Int(p[2]), rules.indices.contains(r),
                  p[3] == "symbol", p[4] == "layers", let marks = rules[r]["symbol"]?["layers"]?.arrayValue,
                  let i = Int(p[5]), marks.indices.contains(i) else { return false }
            let mark = marks[i]
            if p[6] == "color" { return opaque(value) && value != mark["color"] }
            guard p[6] == "width", mark["type"] == .string("stroke"), let before = mark["width"]?.doubleValue,
                  let after = value.doubleValue else { return false }
            return after >= 0.3 && after < before
        }
    }
}
