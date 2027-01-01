// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Only categories from the host selection may break ties. A layer name,
/// attribute or imported description is never part of the search query.
public enum SkillFocus: String, Sendable {
    case vector = "vector-layer", terrain = "elevation-surface", raster = "raster-layer"
    case label = "placed-label", artwork = "page-artwork"
}

/// Small, local retrieval over the build-time index. Discovery cannot invoke
/// operations. A weak match leaves the normal phase router in charge.
enum SkillDiscovery {
    enum Choice: Equatable {
        case direct, clarify, none, playbook(String)
    }

    private struct Document {
        let entry: SkillCatalog.Entry
        let examples: [Set<String>]
        let contrasts: [Set<String>]
        let terms: Set<String>

        init(_ entry: SkillCatalog.Entry) {
            self.entry = entry
            examples = entry.positiveRequests.map { tokens($0) }
            contrasts = entry.contrastingRequests.map { tokens($0) }
            terms = tokens(([entry.purpose] + entry.outputRoles).joined(separator: " "))
        }
    }

    private static let index = SkillCatalog.entries.map(Document.init)
    private static let filler: Set<String> = [
        "a", "an", "the", "for", "at", "of", "as", "are", "is", "to", "in", "on", "with", "all", "and", "or",
        "these", "this", "that", "me", "my", "i", "it", "you", "please", "what", "which", "how", "can",
        "map", "maps", "would", "layer", "layers", "do", "current", "selected", "change", "make", "help"
    ]
    private static let aliases = [
        "projections": "projection", "reproject": "projection", "crs": "projection",
        "labels": "label", "labelling": "label", "labeling": "label", "styles": "style", "restyle": "style",
        "colours": "color", "colour": "color", "colors": "color", "classification": "classify",
        "larger": "increase", "bigger": "increase", "smaller": "decrease",
        "points": "point", "lines": "line", "polygons": "polygon", "rivers": "river", "lakes": "lake",
        "countries": "country", "areas": "area", "trails": "trail", "districts": "district",
        "preserving": "preserve", "keep": "preserve", "saving": "save", "exporting": "export",
        "palettes": "palette", "rates": "rate", "hues": "hue", "categories": "category",
        "greyscale": "grayscale", "colourblind": "colorblind"
    ]

    private static func tokens(_ text: String) -> Set<String> {
        Set(text.lowercased().split { !$0.isLetter && !$0.isNumber }.compactMap {
            let word = String($0)
            return filler.contains(word) ? nil : aliases[word] ?? word
        })
    }

    /// Avoid treating a quoted name, path, URL or code span as an action.
    static func intent(_ goal: String) -> String {
        String(goal.prefix(8192)).lowercased()
            .replacingOccurrences(of: #""(?:\\.|[^"\\])*"|(?<!\w)'(?:\\.|[^'\\])*'|“[^”]*”|‘[^’]*’|`[^`]*`|\S*://\S+|\S*/\S+"#,
                                  with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"^(?:please\s+|(?:can|could|would) you\s+)+"#, with: "", options: .regularExpression)
            .split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    /// Outcome words disambiguate requests with the same nouns. Geometry and
    /// selection alone never trigger a skill. Keep the proposal and catalog
    /// decisions in the existing host latches.
    static func choose(_ goal: String, focus: Set<SkillFocus> = []) -> Choice {
        if MapForm.matches(goal) { return .playbook(MapForm.skill) }
        if let check = MapCheck.route(goal) { return .playbook(check.rawValue) }
        if let request = PageComposition.request(goal) { return .playbook(request.workflow.rawValue) }
        let text = intent(goal)
        if QuietBasemap.Request(text) != nil { return .playbook(QuietBasemap.skill) }
        if text.range(of: #"^make (?:the )?(?:main )?route thicker[.!?]?$"#, options: .regularExpression) != nil {
            return .playbook("style-labels")
        }
        if PageArrangement.matches(text) { return .playbook(PageArrangement.skill) }
        if PageTypography.matches(text) { return .playbook(PageTypography.skill) }
        if let analysis = SpatialAnalysis.match(text) { return .playbook(analysis.skill) }
        var words = tokens(text)
        guard !words.isEmpty else { return .none }
        func contains(_ phrases: [String]) -> Bool { phrases.contains { text.contains($0) } }
        if let tool = GuidedMapTool.intent(text) { return .playbook(tool.rawValue) }
        if let intake = GuidedImport.intent(text) { return .playbook(intake.rawValue) }
        if ThematicGoal.circleIntent(text) { return .playbook("proportional-symbols") }
        if text.hasPrefix("reproject "), words.contains("epsg") { return .direct }
        if words.contains("fill"), contains(["with a ", "with an ", "fill to ", "fill of "]),
           words.isDisjoint(with: ["label", "style", "color", "classify", "thematic"]) {
            return .direct
        }
        if words.isDisjoint(with: ["label", "style", "color", "classify", "thematic"]),
           ["zoom", "pan", "hide", "show", "rename", "lock", "unlock", "undo", "redo"].contains(
                text.split(whereSeparator: \.isWhitespace).first.map(String.init) ?? "") {
            return .direct
        }
        if contains(["do not export", "don't export", "without exporting"]) { words.remove("export") }
        if contains(["coordinate system", "coordinate reference", "true to scale", "relative sizes",
                     "minimize distortion", "minimise distortion", "equal area", "equal-area",
                     "preserve area", "keep areas", "preserve the area", "distort area"]) {
            words.insert("projection")
        }
        if contains(["stand out", "more prominent", "more presence", "easier to read"]) ||
            !words.isDisjoint(with: ["choropleth", "thematic", "quantiles", "proportional", "classify"]) {
            words.insert("style")
        }
        if !words.isDisjoint(with: ["save", "download", "send", "write", "deliver"]),
           !words.isDisjoint(with: ["png", "svg", "jpeg", "jpg", "tiff", "image", "drawing"]) {
            words.insert("export")
        }
        if AttributeJoin.requestedKey(goal) != nil { return .playbook("join-attributes") }
        if ThematicGoal.intent(text) != nil { return .playbook("thematic-fill") }
        if NamePlacement.matches(text) { return .playbook("name-placement") }
        if asksForLabelEvidence(text) { return .playbook("label-review") }
        if ReliefShading.matches(text) { return .playbook("relief-shading") }
        if words == ["population"] || words == ["rate"] { return .clarify }
        if MapSymbols.matches(text) { return .playbook("map-symbols") }
        if VisualHierarchy.matches(text) { return .playbook("visual-hierarchy") }
        if MapTypography.matches(text) { return .playbook("map-typography") }
        let thematicColors = !words.isDisjoint(with: ["palette", "color", "hue", "shade", "shaded", "ramp"])
            && (!words.isDisjoint(with: ["rate", "category", "reference", "pivot", "outlier", "zero",
                                          "diverging", "qualitative", "sequential", "deviation", "deviations"])
                || contains(["land cover", "same breaks", "fixed classes", "year to year"]))
        if thematicColors { words.insert("palette") }
        let proof = !words.isDisjoint(with: ["grayscale", "colorblind", "protan", "deutan", "tritan"])
            || contains(["without hue", "loss of hue", "color blind", "colour blind", "color-blind",
                         "colour-blind", "low contrast", "low-contrast", "color vision", "colour vision"])
            || (contains(["black and white", "black-and-white", "black & white"])
                && words.isDisjoint(with: ["set", "fill", "stroke", "replace", "paint", "export"]))
        if proof { words.insert("grayscale") }
        let roles = Set(focus.map(\.rawValue))
        var best = 0
        var result = Choice.none
        // Guided tools require their own intent check before the native
        // handoff. A map frame's scale alone never requests new geometry.
        for item in index where item.entry.id != "catalog-plans" && MapCheck(rawValue: item.entry.id) == nil
            && GuidedMapTool.Kind(rawValue: item.entry.id) == nil && !SpatialAnalysis.skills.contains(item.entry.id)
            && ![MapForm.skill, QuietBasemap.skill, PageArrangement.skill, PageTypography.skill, "thematic-fill", "proportional-symbols", "join-attributes", "label-review"].contains(item.entry.id)
            && GuidedImport.Kind(rawValue: item.entry.id) == nil && PageComposition.Workflow(rawValue: item.entry.id) == nil {
            // Strong anchors cover synonyms absent from a short example.
            // Examples and their counterexamples distinguish narrower skills.
            let overlap = item.terms.intersection(words)
            var anchors = overlap.intersection(["projection", "style", "label", "color", "export"])
            if thematicColors && overlap.contains("palette") { anchors.insert("palette") }
            if proof && overlap.contains("grayscale") { anchors.insert("grayscale") }
            let positive = item.examples.map { $0.intersection(words).count }.max() ?? 0
            let negative = item.contrasts.map { $0.intersection(words).count }.max() ?? 0
            if item.contrasts.contains(words) { continue }
            guard !anchors.isEmpty || positive >= 3 || (positive >= 2 && !overlap.isEmpty) else { continue }
            let exact = item.examples.contains(words) ? 12 : 0
            let contextual = roles.isDisjoint(with: item.entry.inputRoles) ? 0 : 1
            let score = exact + min(1, anchors.count) * 5 + 2 * (positive - negative) + min(3, overlap.count) + contextual
            if score > best {
                best = score
                result = .playbook(item.entry.id)
            } else if score > 0, score == best {
                result = .clarify
            }
        }
        return result
    }

    static func asksForLabelEvidence(_ text: String) -> Bool {
        let terms = tokens(text)
        let issue = !terms.isDisjoint(with: ["missing", "disappeared", "unplaced", "suppressed", "hidden",
                                             "clipped", "blocked", "placement", "collision", "collisions"])
            || ["not showing", "not visible", "doesn't appear", "not appear"].contains(where: text.contains)
        let diagnostic = ["why ", "which ", "what ", "explain ", "check ", "inspect ", "diagnose ", "find "]
            .contains(where: text.hasPrefix)
        let subject = !terms.isDisjoint(with: ["town", "towns", "name", "names", "label"])
        return diagnostic && issue && subject && (terms.contains("label") || !text.contains("layer"))
    }
}
