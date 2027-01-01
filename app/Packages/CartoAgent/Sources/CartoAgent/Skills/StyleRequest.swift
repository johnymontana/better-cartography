// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Narrow safeguards inferred only from the human request. These can deny
/// an operation or require review, never authorize a change.
public struct StyleRequest: Sendable {
    let adviceOnly: Bool
    let constraintOnly: Bool
    let textFrameOnly: Bool
    let preserveLabels: Bool
    let emphasis: Bool
    let typography: Bool
    let hierarchy: Bool
    let quiet: QuietBasemap.Request?
    public var quietContext: Bool { quiet != nil }
    let symbols: Bool
    var usesSelection: Bool { selected }
    private let subject: String
    private let selected: Bool

    public init(_ goal: String) {
        let text = SkillDiscovery.intent(goal)
        let words = Set(text.split { !$0.isLetter }.map(String.init))
        let emphasisPhrases = ["more presence", "more prominent", "stand out", "more emphasis"]
        quiet = QuietBasemap.Request(text)
        hierarchy = quiet == nil && VisualHierarchy.matches(text)
        symbols = MapSymbols.matches(text)
        emphasis = quiet != nil || hierarchy || emphasisPhrases.contains(where: text.contains)
        typography = MapTypography.matches(text)
        let appearance = symbols || emphasis || typography || !words.isDisjoint(with: [
            "style", "styles", "restyle", "stroke", "fill", "color", "colour", "colors", "colours",
            "label", "labels", "halo", "font", "contrast", "legibility", "palette", "symbology"
        ])
        let asks = ["how could i ", "how can i ", "how should i ", "how would you ", "how do i ",
                    "what would you ", "what do you recommend", "should i ", "would it ", "can i ",
                    "which color", "which colour", "which style", "which palette", "suggest ways "]
        // A constraint can protect existing labels without editing the map.
        // Require an explicit, unquoted request for the approval-gated tool.
        constraintOnly = text.hasPrefix("add ") && words.contains("constraint")
            && PhaseRanking.literalTokens(of: text).contains("agent.constraint.add")
            && text.contains("do not edit the map")
        // A specific frame resize can protect the existing copy and type.
        // Treat "without editing" as scoped only for those named properties.
        let parts = text.components(separatedBy: " without editing ")
        let property = #"(?:the )?(?:wording|text|font(?: size)?)"#
        textFrameOnly = parts.count == 2
            && parts[0].range(of: #"^(?:set|resize|adjust) (?:the |its |this )?(?:text )?frame to \d"#,
                              options: .regularExpression) != nil
            && parts[1].range(of: "^\(property)(?: (?:or|and) \(property))?[.!]?$", options: .regularExpression) != nil
        adviceOnly = appearance && (asks.contains(where: text.hasPrefix)
            || ["advice only", "don't change anything"].contains(where: text.contains)
            || (text.contains("without editing") && !textFrameOnly)
            || (text.contains("do not edit") && !constraintOnly))
        preserveLabels = appearance && !words.isDisjoint(with: ["names", "labels", "positions", "pins"])
            && !words.isDisjoint(with: ["preserve", "keep", "leave", "retain", "untouched", "unchanged"])
        // Exclude the protected object from positive target matching. Do not
        // feed layer names to the router, even for a layer with a hostile name.
        let boundary = [" and leave ", " and keep ", " and preserve ", " but retain ", " but keep ", " while keeping ", " while retaining ", " without ", ", keep ", ", leave "]
            .compactMap { text.range(of: $0)?.lowerBound }.min() ?? text.endIndex
        subject = String(text[..<boundary])
        selected = subject.split { !$0.isLetter }.contains("selected")
    }

    /// Bind explicit selection at submission, before model preparation. An
    /// empty submitted selection cannot be replaced by a later one. For named
    /// emphasis requests, bind only complete, unique layer names.
    public func targets(layers: [(id: String, name: String)], selection: Set<String>?) -> [String]? {
        // In “soften the mountains so the towns stand out”, the towns
        // benefit from the change. The verified relief layer is its target.
        if let quiet { return quiet.targets(layers) }
        if ReliefShading.matches(subject) { return nil }
        guard symbols || emphasis || preserveLabels || typography else { return nil }
        if selected { return selection?.sorted() ?? [] }
        let matches = layers.filter { layer in
            let name = layer.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            guard !name.isEmpty, name.count <= 128 else { return false }
            let pattern = #"(?<![\p{L}\p{N}])"# + NSRegularExpression.escapedPattern(for: name) + #"(?![\p{L}\p{N}])"#
            return subject.range(of: pattern, options: .regularExpression) != nil
        }
        guard !matches.isEmpty else { return hierarchy || symbols ? [] : nil }
        guard Set(matches.map { $0.name.lowercased() }).count == matches.count else { return [] }
        return matches.map(\.id).sorted()
    }

    /// For feature emphasis with protected names, reject unrelated steps
    /// in BOTH variants. The engine validates types, locks and revision.
    static func onlyFeaturePaint(_ json: String) -> Bool {
        guard let request = try? JSONValue.parse(json), let steps = request["steps"]?.arrayValue,
              !steps.isEmpty else { return false }
        let variants = request["alternative_steps"]?.arrayValue ?? []
        return (steps + variants).allSatisfy { step in
            guard step["operation"] == .string("style.simple.set"),
                  let fields = step["arguments"]?.objectValue, fields["layer_id"]?.stringValue != nil
            else { return false }
            let changed = Set(fields.keys).subtracting(["layer_id"])
            return !changed.isEmpty && changed.isSubset(of: ["width", "stroke", "fill"])
        }
    }
}
