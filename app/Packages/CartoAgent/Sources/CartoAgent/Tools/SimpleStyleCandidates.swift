// Better Cartography — proprietary, see app/LICENSE.
import Foundation

extension PhaseRanking {
    /// A request for the simple style fields need not carry the schema for every
    /// vector symbol. Keep its reads and setters, and other work the request names,
    /// instead of filling spare slots with unrelated defaults. This changes only
    /// presentation: explicit full-style work still uses the unchanged typed tool.
    func simpleStyleCandidates(_ rows: [CapabilityRow], request: RoutingRequest) -> [CapabilityRow] {
        let words = Set(Self.literalTokens(of: request.text))
        let explicit = request.requestedOperationIDs.union(citedRows(in: request.text).map(\.id))
        let wholeStyle: Set<String> = ["layer.style.get", "layer.style.set"]
        let simple: Set<String> = ["style.simple.get", "style.simple.set", "layer.opacity.set"]
        let simpleWords: Set<String> = ["fill", "stroke", "width", "outline", "color", "colour", "colors", "colours",
                                        "opacity", "thicker", "thinner"]
        let advancedWords: Set<String> = ["rule", "rules", "symbol", "symbols", "symbology", "marker", "markers",
                                          "dash", "dashes", "dashed", "sql", "expression", "expressions", "filter", "filters",
                                          "ramp", "palette", "gradient", "preset", "presets", "raster", "label", "labels",
                                          "font", "halo", "pattern", "asset", "svg", "whole", "entire", "complete", "full",
                                          "align", "angle", "arrows", "arrow", "background", "cap", "closed", "cross",
                                          "family", "generalize", "italic", "join", "leader", "offset", "placement",
                                          "priority", "repeat", "rotation", "scale", "shape", "size", "smooth", "smoothing",
                                          "spacing", "stops", "text", "upright", "weight", "computed",
                                          "attribute", "column", "based"]
        guard !words.isDisjoint(with: simpleWords.union(ToolPhase.colourWords)) || !explicit.isDisjoint(with: simple),
              words.isDisjoint(with: advancedWords), explicit.isDisjoint(with: wholeStyle) else { return rows }

        // Never replace an available full tool with a missing or unavailable
        // shorthand. The same host-filtered catalog supplies every candidate.
        var required = explicit.intersection(simple)
        if words.contains("opacity") { required.insert("layer.opacity.set") }
        if !words.isDisjoint(with: simpleWords.subtracting(["opacity"]).union(ToolPhase.colourWords)) {
            required.insert("style.simple.set")
        }
        guard required.allSatisfy({ id in rows.contains { $0.id == id && $0.isImplemented } }) else { return rows }
        var candidates = rows
        if required.contains("style.simple.set") {
            guard let read = catalog.manifest.row(id: "style.simple.get"), read.isImplemented,
                  read.kind == "inspect" else { return rows }
            required.insert(read.id)
            if !candidates.contains(where: { $0.id == read.id }) { candidates.append(read) }
        }
        let naturalHints = Self.literalTokens(of: request.text)
            .filter { !$0.contains(".") && !$0.contains("_") }.joined(separator: " ")
        // Word overlap alone never keeps a host-only row (#338: "Set … width"
        // matched catalog.connection.set by its verb): the user's native flow
        // runs it, not this turn. Cited and hinted rows are kept as before.
        let callable = rows.filter { $0.availability.state != "host-only" }
        var kept = explicit.union(hintedRows(in: naturalHints).map(\.id)).union(required)
            .union(Self.matchingRows(callable, words: Self.words(of: naturalHints).subtracting(Self.filler)))
        kept.subtract(wholeStyle)
        return candidates.filter { kept.contains($0.id) }
    }
}
