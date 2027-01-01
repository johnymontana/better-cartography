// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// Quoted names/values are arguments rather than design intent. Backticks are
/// handled separately so an actual catalog operation can still be cited as code.
private let collaborationQuotedArguments = #""(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|“[^”]*”|‘[^’]*’"#

/// What routing reads of a turn's request.
public struct RoutingRequest: Sendable {
    public var text: String
    /// Operation ids the caller already knows the turn needs (a skill's steps, a retry).
    public var requestedOperationIDs: Set<String>
    public var previousPhase: ToolPhase?

    public init(text: String, requestedOperationIDs: Set<String> = [], previousPhase: ToolPhase? = nil) {
        self.text = text
        self.requestedOperationIDs = requestedOperationIDs
        self.previousPhase = previousPhase
    }
}

/// Equal requests rank equally: `PhaseSwitch` carries the request its answer was ranked for.
extension RoutingRequest: Equatable {}

/// Ranks a phase's manifest tools for a request (#502). The candidates are the rows of
/// the phase's domains, pinned `defaults` and explicitly related implemented layer
/// operations; in order: explicitly requested
/// operation ids; tool names or ids cited in the text; rows a request word names directly
/// (`ToolPhase.hints`); rows whose id and summary share the most informative request
/// words (words most of the phase's rows share, and filler, are ignored); implemented
/// defaults, then other implemented rows; the remaining defaults; then the other rows in
/// manifest order. A selected implemented operation that requires a layer ID keeps
/// one tree read available within the same budget. At most `PhaseRouter.maximumDomainTools`.
public struct PhaseRanking: Sendable {
    public let catalog: ToolCatalog

    public init(catalog: ToolCatalog) {
        self.catalog = catalog
    }

    func analysisTools(_ task: SpatialAnalysis, request: RoutingRequest) -> [ManifestTool] {
        let allowed = task.inspections
        let cited = citedRows(in: request.text).map(\.id).filter(allowed.contains)
        let ids = cited + allowed.filter { !cited.contains($0) }
        return Array(ids.compactMap { id -> ManifestTool? in
            guard let tool = catalog.tool(named: CapabilityManifest.toolName(for: id)),
                  tool.row.isImplemented, tool.row.kind == "inspect" else { return nil }
            return tool
        }.prefix(PhaseRouter.maximumDomainTools))
    }

    /// Known operation IDs/tool names explicitly cited by the request, in text
    /// order. Whole tokens keep a longer unknown name from naming a real tool.
    func citedRows(in text: String) -> [CapabilityRow] {
        var seen: Set<String> = []
        return Self.literalTokens(of: text).compactMap { token in
            guard let row = catalog.manifest.rows.first(where: { $0.id == token || $0.toolName == token }),
                  seen.insert(row.id).inserted else { return nil }
            return row
        }
    }

    /// Only exact operations in this host's actual catalog can clarify intent.
    /// Ranking hints, URL paths and quoted names never supply that evidence.
    func collaborationRoute(for request: RoutingRequest) -> CollaborationRoute {
        let citationText = request.text
            .replacingOccurrences(of: collaborationQuotedArguments, with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"\b[A-Za-z][A-Za-z0-9+.-]*://[^\s]+"#, with: " ", options: .regularExpression)
        var actual = request
        actual.requestedOperationIDs = Set(citedRows(in: citationText).map(\.id))
        if request.requestedOperationIDs.contains("agent.proposal.begin_labels"), catalog.manifest.row(id: "agent.proposal.begin_labels") != nil {
            actual.requestedOperationIDs.insert("agent.proposal.begin_labels")
        }
        return PhaseRouter.collaborationRoute(for: actual)
    }

    /// Intent words retain the user's action order. A generic "layer" or "map"
    /// noun must not make every compound style request begin in document_data.
    func hintedRows(in text: String) -> [CapabilityRow] {
        var seen: Set<String> = []
        return text.lowercased().split { !$0.isLetter && !$0.isNumber }.flatMap { word in
            var hints = ToolPhase.hints[String(word)] ?? []
            if ToolPhase.colourWords.contains(String(word)) { hints.append("layer.style.set") }
            return hints.compactMap { id -> CapabilityRow? in
                guard seen.insert(id).inserted else { return nil }
                return catalog.manifest.row(id: id)
            }
        }
    }

    /// Preserve identifier punctuation when looking for an explicit citation or
    /// natural constraint noun, rather than a component of an unknown identifier.
    static func literalTokens(of text: String) -> [String] {
        text.lowercased().split {
            !$0.isLetter && !$0.isNumber && $0 != "_" && $0 != "."
        }.map { $0.trimmingCharacters(in: CharacterSet(charactersIn: ".")) }
    }

    /// The rows a phase may present.
    public func candidates(for phase: ToolPhase) -> [CapabilityRow] {
        let pinned = Set(phase.defaults)
        return catalog.manifest.rows.filter { row in
            guard row.id != "agent.proposal.apply", row.id != "agent.proposal.revert" else { return false }
            return ToolPhase.phase(forDomain: row.domain) == phase || phase.domains.contains(row.domain) || pinned.contains(row.id) || (phase == .styleLabels && row.id == "agent.proposal.begin")
        }
    }

    public func domainTools(for phase: ToolPhase, request: RoutingRequest,
                            limit: Int = PhaseRouter.maximumDomainTools) -> [ManifestTool] {
        guard limit > 0 else { return [] }
        let rows = simpleStyleCandidates(layerTargetCandidates(for: phase, request: request), request: request)
        guard !rows.isEmpty else { return [] }
        let ids = Set(rows.map(\.id))
        let text = request.text.lowercased()
        let words = Self.words(of: text).subtracting(Self.filler)
        var ranked: [String] = []
        func add(_ candidates: [String]) {
            for id in candidates where ids.contains(id) && !ranked.contains(id) { ranked.append(id) }
        }
        add(rows.map(\.id).filter { request.requestedOperationIDs.contains($0) })
        add(citedRows(in: text).map(\.id))
        if Self.needsLabelPlacement(words) {
            add(["label.preview.render", "label.placed.list", "label.override.list"])
        }
        var hinted = words.sorted().flatMap { ToolPhase.hints[$0] ?? [] }
        // Keep the setter beside the layer read when a request explicitly locks a layer.
        // Other operations can mention locked layers in their capability descriptions.
        if phase == .documentData, !words.isDisjoint(with: ["lock", "unlock", "locked", "unlocked"]),
           !words.isDisjoint(with: ["layer", "layers"]) {
            let target = #"(?:(?:a|the|this|that|all|selected|current|map)\s+)*layers?\b"#
            let action = #"\b(?:un)?lock\s+"# + target + #"|\bset\s+"# + target + #"\s+(?:to\s+)?(?:un)?locked\b"#
            let intent = text.replacingOccurrences(of: collaborationQuotedArguments, with: " ", options: .regularExpression)
            if intent.range(of: action, options: .regularExpression) != nil { hinted.append("layer.lock.set") }
        }
        if !words.isDisjoint(with: ToolPhase.colourWords) { hinted.append("layer.style.set") }
        add(hinted)
        add(words.sorted().flatMap { ToolPhase.rankingHints[$0] ?? [] })
        add(Self.matchingRows(rows, words: words))
        let implemented = Set(rows.filter(\.isImplemented).map(\.id))
        add(phase.defaults.filter { implemented.contains($0) })
        add(rows.filter(\.isImplemented).map(\.id))
        add(phase.defaults)
        add(rows.map(\.id))
        var selected = Array(ranked.prefix(limit))
        let layerReads: Set<String> = ["layer.tree.list", "layer.tree.query"]
        let hasLayerRead = selected.contains { id in
            guard layerReads.contains(id), let row = catalog.manifest.row(id: id) else { return false }
            return row.isImplemented && row.kind == "inspect"
        }
        let needsLayerID = selected.contains { id in
            guard let row = catalog.manifest.row(id: id), row.isImplemented else { return false }
            return Self.requiresLayerID(row)
        }
        // Use only this host's catalog, never fetch or expose an operation outside
        // its selected scope. One ID read replaces the lowest-ranked slot; the
        // requested operation and the existing tool limit remain intact.
        if limit > 1, needsLayerID, !hasLayerRead,
           let read = catalog.manifest.row(id: "layer.tree.list"), read.isImplemented, read.kind == "inspect" {
            if selected.count == limit { selected.removeLast() }
            selected.append(read.id)
        }
        return selected.compactMap { catalog.tool(named: CapabilityManifest.toolName(for: $0)) }
    }

    func adviceTools(for phase: ToolPhase, request: RoutingRequest) -> [ManifestTool] {
        let ranked = proposalTools(for: phase, request: request, limit: PhaseRouter.maximumDomainTools)
        return ranked.filter { $0.row.kind == "inspect" }
    }

    func proposalTools(for phase: ToolPhase, request: RoutingRequest, limit: Int, labelOverlap: Bool = false) -> [ManifestTool] {
        if labelOverlap || PhaseRouter.isLabelOverlapRequest(request) {
            // A comparison inspection replaces one slot, never adds a sixth.
            let comparison = request.requestedOperationIDs.contains("agent.proposal.preview") || citedRows(in: request.text).contains { $0.id == "agent.proposal.preview" }
            let ids = ["layer.tree.list", "label.preview.render", "agent.proposal.begin_labels"] + (comparison ? ["agent.proposal.preview"] : [])
            return Array(ids.compactMap { catalog.tool(named: CapabilityManifest.toolName(for: $0)) }.prefix(max(0, limit)))
        }
        // No model turn follows a staged proposal (#731: the host ends it there), and
        // the native host runs check/preview itself, so those two slots go to
        // current-value inspections.
        let fixed = ["agent.proposal.begin", "layer.tree.list"]
        // The current-value reads of the step rows the request points at come first
        // (#731): "deeper blue fill" needs style.simple.get, "labels larger" the style
        // and its overrides, whichever phase the request first plans.
        let currentValues = Self.currentValueReads(for: request.text, hinted: hintedRows(in: request.text).map(\.id)
            + citedRows(in: request.text).map(\.id))
            .compactMap { id -> ManifestTool? in
                guard let tool = catalog.tool(named: CapabilityManifest.toolName(for: id)),
                      tool.row.isImplemented, tool.row.kind == "inspect" else { return nil }
                return tool
            }
        let inspections = domainTools(for: phase, request: request, limit: catalog.manifest.rows.count)
            .filter { $0.row.isImplemented && $0.row.kind == "inspect" && !fixed.contains($0.row.id) }
        // A cited current-value/source inspection can occupy the remaining
        // slot. Switching phases never exposes a direct mutation or wrapper.
        var tools = fixed.compactMap { catalog.tool(named: CapabilityManifest.toolName(for: $0)) }
        for tool in currentValues + inspections where !tools.contains(where: { $0.name == tool.name }) { tools.append(tool) }
        return Array(tools.prefix(max(0, limit)))
    }

    private static func needsLabelPlacement(_ words: Set<String>) -> Bool {
        !words.isDisjoint(with: ["label", "labels"]) &&
            !words.isDisjoint(with: ["unplaced", "clipped", "missing", "suppressed", "diagnostics", "placement"])
    }

    /// The read-only rows that show the current value a hinted or cited step row
    /// would change, in a stable order. Routing only; the engine still refuses any
    /// direct mutation on the proposal route.
    static func currentValueReads(for text: String, hinted: [String]) -> [String] {
        let words = Self.words(of: text)
        var reads: [String] = []
        func add(_ id: String) { if !reads.contains(id) { reads.append(id) } }
        for id in Self.literalTokens(of: text) where ["art.tree.list", "art.frame_override.list", "host.selection.get", "art.frame.get", "page.legend.get",
            "page.scale_bar.get", "page.preflight.run"].contains(id) { add(id) }
        if PageArrangement.matches(SkillDiscovery.intent(text)) {
            add("page.tree.list"); add("art.tree.list"); add("host.selection.get")
        }
        // A phase switch can ask for a specific inspection before the three
        // usual page slots fill up. No write is eligible on this route.
        for id in Self.literalTokens(of: text) where ["host.selection.get", "art.text_layout.get",
            "art.font_report.get", "page.preflight.run"].contains(id) { add(id) }
        if hinted.contains("style.sql.check") { add("style.sql.check") }
        for id in ["label.preview.render", "label.placed.list", "page.legend.get", "page.legend_override.list"] where hinted.contains(id) { add(id) }
        if QuietBasemap.Request(SkillDiscovery.intent(text)) != nil {
            add("layer.style.get"); add("label.override.list"); add("art.tree.list")
        }
        if StyleRequest(text).symbols {
            add("layer.style.get"); add("style.preset.list"); add("style.symbol_default.get")
        }
        if StyleRequest(text).typography || NamePlacement.matches(SkillDiscovery.intent(text)) {
            add("layer.style.get"); add("label.override.list"); add("data.layer.describe")
        }
        if StyleRequest(text).emphasis {
            add("style.simple.get"); add("layer.style.get"); add("label.override.list")
        }
        if needsLabelPlacement(words) {
            add("label.preview.render")
            add("label.placed.list")
            add("label.override.list")
        }
        if !words.isDisjoint(with: ["layout", "artwork", "page", "title", "treatments", "variants"]) {
            add("art.tree.list"); add("page.tree.list"); add("art.text.get")
        }
        for id in hinted {
            switch id {
            case "style.thematic.apply", "style.thematic.remove_binding": add("style.thematic.get")
            case "style.simple.set": add("style.simple.get")
            case "label.simple.set", "label.simple.get": add("label.simple.get")
            case "layer.style.set", "layer.style.set_patch": add("layer.style.get")
            case "label.override.set", "label.override.remove", "label.override.list", "label.layer_overrides.remove":
                add("layer.style.get"); add("label.override.list")
            default: break
            }
        }
        if !words.isDisjoint(with: ["label", "labels", "font", "halo", "text"]) {
            add("label.simple.get"); add("layer.style.get"); add("label.override.list")
        }
        return reads
    }

    /// Lower-case words of at least three letters.
    static func words(of text: String) -> Set<String> {
        Set(text.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init).filter { $0.count >= 3 })
    }

    /// Existing informative-word ranking, also used to retain other requested
    /// work when simple-style presentation omits unrelated default fillers.
    static func matchingRows(_ rows: [CapabilityRow], words: Set<String>) -> [String] {
        let rowWords = rows.map { Self.words(of: $0.id.replacingOccurrences(of: ".", with: " ") + " " + $0.summary) }
        let common = max(2, rows.count / 4)
        let informative = words.filter { word in rowWords.filter { Self.matches(word, $0) }.count <= common }
        let scored = zip(rows, rowWords).map { row, words in
            (row.id, informative.filter { Self.matches($0, words) }.count)
        }.filter { $0.1 > 0 }
        return scored.enumerated().sorted { ($0.element.1, -$0.offset) > ($1.element.1, -$1.offset) }.map(\.element.0)
    }

    /// Request words that say nothing about which tool.
    static let filler: Set<String> = ["the", "and", "for", "all", "are", "can", "you", "what", "which", "there", "this",
                                      "that", "these", "those", "with", "from", "into", "then", "them", "they", "their",
                                      "make", "please", "now", "want", "would", "could", "should", "how", "have", "has",
                                      "its", "one", "some", "any", "our", "your", "out", "about", "like", "also", "again"]

    /// Whether a request word matches a row's words: equal, or for words of five letters
    /// or more, one containing the other ("reproject" and "projection").
    static func matches(_ word: String, _ rowWords: Set<String>) -> Bool {
        rowWords.contains(word) || (word.count >= 5 && rowWords.contains { other in
            other.count >= 5 && (other.contains(word) || word.contains(other))
        })
    }
}

/// Presents each turn the five control tools and one to five phase-ranked tools,
/// including explicitly related implemented layer operations and a prerequisite
/// tree read when selected implemented operations require layer IDs
/// (#502, PLAN §4.9): between 6 and 10 tools, however large the manifest grows. A request
/// that spans domains is planned as several phases, so no capability it names is lost to
/// the first phase's routing; `switch_phase` moves between them.
public struct PhaseRouter: Sendable {
    public static let maximumTools = 10
    public static let maximumDomainTools = maximumTools - ControlToolName.all.count
    private static let constraintWords: Set<String> = ["constraint", "constraints"]

    private static func namesConstraint(in text: String) -> Bool {
        PhaseRanking.literalTokens(of: text).contains { constraintWords.contains($0) }
    }

    public let ranking: PhaseRanking
    /// The five control tools, in `ControlToolName.all` order.
    public let controlTools: [any Tool]

    public init(catalog: ToolCatalog, controlTools: [any Tool]) {
        self.ranking = PhaseRanking(catalog: catalog)
        self.controlTools = controlTools
    }

    /// The control tools, then the phase's domain tools for the request.
    public func tools(for phase: ToolPhase, request: RoutingRequest) -> [any Tool] {
        controlTools + domainTools(for: phase, request: request).map { $0 as any Tool }
    }

    /// Give the first relevant inspection one existing slot immediately after
    /// delivery. Leave the remaining slots, explicit citations, requested tool
    /// phase and the prerequisite layer read under the normal ranking rules.
    func prioritizingInspections(_ ids: [String], phase: ToolPhase, request: RoutingRequest) -> RoutingRequest {
        let candidates = ranking.candidates(for: phase)
        guard ranking.citedRows(in: request.text).isEmpty,
              let first = ids.first(where: { id in
                  candidates.contains { $0.id == id && $0.isImplemented && $0.kind == "inspect" }
              }) else { return request }
        var ranked = request
        ranked.requestedOperationIDs.insert(first)
        return ranked
    }

    public func domainTools(for phase: ToolPhase, request: RoutingRequest) -> [ManifestTool] {
        if ranking.collaborationRoute(for: request) == .proposal {
            return ranking.proposalTools(for: phase, request: request, limit: Self.maximumTools - controlTools.count)
        }
        return ranking.domainTools(for: phase, request: request, limit: Self.maximumTools - controlTools.count)
    }

    /// Explicit operation citations come first, then constraint intent and hinted
    /// actions in text order. Other vocabulary phases follow. Never empty: a request
    /// that names no domain plans `document_data`.
    public func plan(for text: String) -> [ToolPhase] {
        let lower = text.lowercased()
        let words = PhaseRanking.words(of: lower)
        var phases: Set<ToolPhase> = []
        for phase in ToolPhase.allCases where !words.isDisjoint(with: phase.vocabulary) {
            phases.insert(phase)
        }
        let cited = ranking.citedRows(in: lower)
        for word in words {
            for id in ToolPhase.hints[word] ?? [] {
                if let row = ranking.catalog.manifest.row(id: id) { phases.formUnion(Self.phases(of: id, domain: row.domain)) }
            }
        }
        var ordered: [ToolPhase] = []
        for row in cited {
            let citedPhases = Self.phases(of: row.id, domain: row.domain)
            for phase in ToolPhase.allCases where citedPhases.contains(phase) && !ordered.contains(phase) {
                ordered.append(phase)
            }
        }
        if Self.namesConstraint(in: lower), !ordered.contains(.control) {
            ordered.append(.control)
        }
        for row in ranking.hintedRows(in: lower) {
            let preferred = ToolPhase.allCases.first { $0.defaults.contains(row.id) }
                ?? ToolPhase.phase(forDomain: row.domain)
            if !ordered.contains(preferred) { ordered.append(preferred) }
        }
        ordered += ToolPhase.allCases.filter { phases.contains($0) && !ordered.contains($0) }
        return ordered.isEmpty ? [.documentData] : ordered
    }

    /// The phase of a row's domain and every phase that pins it as a default.
    static func phases(of id: String, domain: String) -> Set<ToolPhase> {
        Set([ToolPhase.phase(forDomain: domain)] + ToolPhase.allCases.filter { $0.defaults.contains(id) })
    }

    /// Known operation requests precede vocabulary. Explicit constraints belong to
    /// control; otherwise use the planned phase or the previous unnamed phase.
    public func initialPhase(for request: RoutingRequest) -> ToolPhase {
        // Known host requests and explicit citations outrank incidental words
        // such as "map" or "labels"; they must be callable in the first phase.
        if let requested = ranking.catalog.manifest.rows.first(where: { request.requestedOperationIDs.contains($0.id) }) {
            return ToolPhase.phase(forDomain: requested.domain)
        }
        if let cited = ranking.citedRows(in: request.text).first {
            return ToolPhase.phase(forDomain: cited.domain)
        }
        let words = PhaseRanking.words(of: request.text)
        if Self.namesConstraint(in: request.text) { return .control }
        let named = ToolPhase.allCases.contains { !words.isDisjoint(with: $0.vocabulary) }
        if !named, let previous = request.previousPhase { return previous }
        return plan(for: request.text).first ?? .documentData
    }
}

extension PhaseRouter {
    enum SourceInspection: String, Sendable {
        case rights = "selected_rights_only"
        case seamless = "selected_s1m_only"

        var tools: [String] { ["host.selection.get", "catalog.source.describe"] }
    }

    /// Rights questions concern an existing source. Keep selection and the
    /// edition report available even when the goal also names GNIS lookouts.
    /// A quoted layer name or URL cannot turn an edit into a rights inquiry.
    static func sourceInspection(_ request: RoutingRequest) -> SourceInspection? {
        let text = request.text.lowercased()
            .replacingOccurrences(of: collaborationQuotedArguments, with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"\b[A-Za-z][A-Za-z0-9+.-]*://[^\s]+"#, with: " ", options: .regularExpression)
        let words = literalIntentWords(text)
        let terms = Set(words)
        let lookouts = !terms.isDisjoint(with: ["gnis", "lookout", "lookouts"])
        let reads = ["can", "may", "am", "are", "is", "do", "does", "what", "which", "how",
                     "check", "inspect", "explain", "get", "show", "describe"]
        guard let first = words.first, reads.contains(first),
              lookouts || !terms.isDisjoint(with: ["selected", "selection", "layer", "layers", "source", "dataset", "edition"]),
              !terms.isDisjoint(with: ["rights", "licence", "license", "terms", "credit", "attribution", "permission",
                                      "permissions", "permitted", "allowed", "licensed", "restrictions", "redistribute", "redistribution", "reuse",
                                      "embed", "embedding", "share", "sharing", "publish", "print", "printing", "cache", "caching"])
        else { return asksForSeamlessEvidence(words) ? .seamless : nil }
        return .rights
    }
}

/// A collaboration path is selected from the trusted human goal, separately from
/// phase ranking. Several precise edits can still execute directly.
public enum CollaborationRoute: Sendable, Equatable { case direct; case proposal }
extension PhaseRouter {
    /// A place alone cannot identify the product. Saved layers, paused
    /// transfers, explicit catalog feeds and edits retain their own routes.
    static func asksForRegion(_ words: [String]) -> Bool {
        guard !asksForLibrary(words), !asksForTransfer(words), !asksForSourceRefresh(words),
              !namesDirectoryFeed(words), !asksForDistrictOutlines(words) else { return false }
        let terms = Set(words)
        guard terms.isDisjoint(with: ["export", "print", "style", "render", "hide", "opacity", "delete", "rename",
                                      "color", "colour", "png", "pdf", "svg", "jpeg", "jpg", "tiff", "geotiff",
                                      "label", "labels", "stroke", "fill", "width", "snap"]) else { return false }
        if !terms.isDisjoint(with: ["hydrographie", "höhenmodell", "linz", "awa", "mapbiomas", "cobertura",
                                   "wofs", "deafrica", "maji"]) { return true }
        if terms.isSuperset(of: ["eau", "afrique"]) || terms.isSuperset(of: ["digital", "earth", "africa"]) { return true }
        guard terms.isDisjoint(with: ["editable", "osm", "openstreetmap", "overture", "wms", "wmts", "wfs", "natural",
                                      "hydrosheds", "arcgis", "gebco", "landsat", "sentinel", "naip"]) else { return false }
        if !terms.isDisjoint(with: ["québec", "quebec"]) {
            return !terms.isDisjoint(with: ["hydrography", "bassins", "watersheds"])
        }
        if !terms.isDisjoint(with: ["shorelines", "coastlines"]) {
            return !terms.isDisjoint(with: ["australia", "australian", "dea"])
                || terms.isSubset(of: ["get", "find", "show", "shorelines", "coastlines"])
        }
        return terms.contains("aotearoa") && !terms.isDisjoint(with: ["rivers", "centrelines"])
    }

    static func asksForSwissSurvey(_ words: [String]) -> Bool {
        guard !asksForLibrary(words), !asksForTransfer(words) else { return false }
        let terms = Set(words)
        guard terms.isDisjoint(with: ["export", "print", "style", "render", "hide", "opacity", "delete", "rename", "png", "pdf", "svg"]) else { return false }
        if terms.contains("swissalti3d") { return true }
        // Keep compact spacings on the survey route, including unsupported requests like 1m.
        let units: Set<String> = ["metre", "meter", "metres", "meters", "m", "cm"]
        let hasSpacing = terms.contains { word in
            units.contains(String(word.drop(while: { $0.isNumber })))
        }
        return !terms.isDisjoint(with: ["terrain", "dtm", "elevation", "dem", "heights"])
            && !terms.isDisjoint(with: ["alpine", "alps", "switzerland", "swiss", "swisstopo", "matterhorn"])
            && (hasSpacing || !terms.isDisjoint(with: ["half", "swisstopo"]))
    }

    static func namesOpenTopography(_ words: [String]) -> Bool {
        words.contains("opentopography") || zip(words, words.dropFirst()).contains {
            $0.0 == "open" && $0.1 == "topography"
        }
    }

    static func asksForOpenTopography(_ words: [String]) -> Bool {
        let terms = Set(words)
        guard namesOpenTopography(words),
              terms.isDisjoint(with: ["export", "png", "pdf", "svg", "hide", "rename", "delete", "style", "layer", "layers"]) else { return false }
        // Plain Find OpenTopography remains a descriptor search. Reviewing a
        // product from this distributor cannot start direct USGS discovery.
        return !terms.isDisjoint(with: ["get", "download", "fetch", "review", "check", "eligibility", "quota", "access", "limits"])
            || ((words.first == "find" || words.starts(with: ["add", "data"]))
                && !terms.isDisjoint(with: ["dem", "terrain", "usgs", "usgs1m", "3dep", "elevation", "1m"]))
    }

    enum FirmsIntent: Sendable, Equatable { case propose, inspect, savedLayer }

    static func firmsIntent(_ words: [String]) -> FirmsIntent? {
        let terms = Set(words)
        if terms.contains("firms"), asksForSourceRefresh(words) { return .savedLayer }
        guard let first = words.first,
              ["show", "find", "get", "fetch", "download", "check", "is", "are", "was", "were", "what", "where",
               "when", "which", "how", "can", "should", "could", "would", "please", "add", "firms"].contains(first)
        else { return nil }
        let safety = !terms.isDisjoint(with: ["safe", "safely", "safety", "evacuate", "evacuation"])
        let freshness = terms.contains("firms")
            && !terms.isDisjoint(with: ["stale", "fresh", "expired", "expires", "expiry", "retrieved", "observed", "current"])
            && terms.isDisjoint(with: ["hide", "rename", "style", "delete", "export", "print"])
        if first == "find", !safety && !freshness { return nil }
        guard safety || freshness || terms.isDisjoint(with: nonCatalogWords) else { return nil }
        if terms.contains("firms") {
            if !terms.isDisjoint(with: ["selected", "layer", "saved", "snapshot", "cached"]) { return .savedLayer }
            return safety || freshness || asksForTransfer(words) ? .inspect : .propose
        }
        guard terms.isDisjoint(with: ["lookout", "lookouts"]),
              !terms.isDisjoint(with: ["fire", "fires", "wildfire", "wildfires"]) else { return nil }
        if safety { return .inspect }
        return terms.isDisjoint(with: ["recent", "active", "thermal", "hotspots"]) ? nil : .propose
    }

    static func asksForSourceRefresh(_ words: [String]) -> Bool {
        let terms = Set(words)
        return terms.contains("refresh") && terms.isDisjoint(with: ["derived", "derivation", "rerun", "render", "canvas"])
            && !terms.isDisjoint(with: ["source", "sources", "buildings", "features", "layer", "edits", "provider", "catalog", "dataset", "conflicts", "firms"])
    }

    private static let qualityWords: Set<String> = ["clearest", "clear", "cloud", "clouds", "cloudless", "mask"]

    private static let changeWords: Set<String> = ["change", "loss", "gain", "gains", "changes"]

    // "Which colors distinguish the land cover categories?" asks for a key.
    // A request for data with its original colors still needs Catalog review.
    private static func asksForLandCoverKey(_ words: [String]) -> Bool {
        guard let land = words.firstIndex(of: "land"),
              words[land...].starts(with: ["land", "cover"]),
              let subject = words[..<land].dropFirst().drop(while: { ["a", "the", "some"].contains($0) }).first,
              ["colors", "colours", "palette", "palettes", "hue", "hues"].contains(subject)
        else { return false }
        return Set(words).isDisjoint(with: ["add", "download", "fetch", "import", "data", "worldcover", "nlcd", "corine"])
    }

    static func asksForLandCover(_ words: [String]) -> Bool {
        let terms = Set(words)
        guard !asksForLibrary(words), !asksForTransfer(words),
              !asksForLandCoverKey(words),
              terms.isDisjoint(with: ["opacity", "style", "color", "colour", "rename", "hide", "delete", "legend",
                                      "export", "png", "pdf", "svg", "jpeg", "jpg", "tiff", "geotiff",
                                      "editable", "overture"]) else { return false }
        return !terms.isDisjoint(with: ["worldcover", "nlcd", "corine"])
            || terms.isSuperset(of: ["land", "cover"])
            || (terms.contains("forest") && !changeWords.isDisjoint(with: terms))
            || (terms.contains("jrc") && terms.contains("water"))
    }

    static func asksForAerial(_ words: [String]) -> Bool {
        let terms = Set(words)
        guard !asksForLibrary(words), !asksForTransfer(words), !namesDirectoryFeed(words),
              terms.isDisjoint(with: ["editable", "wms", "wmts", "wfs", "arcgis", "style", "opacity", "rename", "hide",
                                      "delete", "export", "colour", "color", "png", "jpg", "jpeg", "svg", "pdf", "tiff", "geotiff"]) else { return false }
        if terms.contains("naip") { return true }
        return terms.contains("aerial") && !terms.isDisjoint(with: ["imagery", "image", "images", "photography", "photo", "photos"])
    }

    static func asksForScenes(_ words: [String]) -> Bool {
        let terms = Set(words)
        guard let first = words.first,
              ["get", "find", "compare", "show", "check"].contains(first) || words.starts(with: ["add", "data"]),
              !asksForLibrary(words), !asksForTransfer(words), !namesDirectoryFeed(words),
              terms.isDisjoint(with: ["editable", "wms", "wmts", "wfs", "export", "png", "jpg", "jpeg", "svg", "pdf", "tiff", "geotiff"]) else { return false }
        if terms.contains("landsat") {
            return terms.isDisjoint(with: ["layer", "layers", "hide", "opacity", "rename", "style", "color", "colour"])
        }
        if asksForAerial(words) && !terms.contains("sentinel") { return false }
        return !terms.isDisjoint(with: ["image", "images", "imagery", "scene", "scenes", "sentinel"])
            && (terms.contains("sentinel") || !qualityWords.isDisjoint(with: terms))
    }

    static func asksForACS(_ words: [String]) -> Bool {
        let terms = Set(words)
        guard terms.isDisjoint(with: ["export", "png", "pdf", "svg", "hide", "rename", "delete", "style"]) else { return false }
        if terms.contains("acs") && !terms.isDisjoint(with: ["estimates", "population", "census", "b01003", "uncertainty", "join", "margin"]) { return true }
        return terms.contains("population") && !terms.isDisjoint(with: ["county", "counties", "state", "states"])
            && (!terms.isDisjoint(with: ["uncertainty", "moe"]) || (terms.contains("margin") && terms.contains("error")))
    }

    static func asksForCensus(_ words: [String]) -> Bool {
        let terms = Set(words)
        guard terms.isDisjoint(with: ["export", "png", "pdf", "svg", "hide", "rename", "delete", "style", "layer", "layers"]) else { return false }
        if terms.contains("population") && !terms.isDisjoint(with: ["county", "counties"])
            && !terms.isDisjoint(with: ["map", "maps"]) { return true }
        return !terms.isDisjoint(with: ["census", "tiger", "geoid"])
            && !terms.isDisjoint(with: ["county", "counties", "state", "states", "boundary", "boundaries", "vintage", "population"])
    }

    static func asksForTerrain(_ words: [String]) -> Bool {
        let terms = Set(words)
        return (!terms.isDisjoint(with: ["terrain", "elevation", "copernicus", "terrarium", "dem", "dtm", "dsm"])
                || (terms.contains("bare") && terms.contains("earth")))
            && (!terms.isDisjoint(with: ["budget", "limit", "bytes", "mb", "mib", "zoom", "compare", "terrarium", "copernicus"])
                || asksForBareEarth(words))
    }

    static func asksForBareEarth(_ words: [String]) -> Bool {
        words.contains("dtm") || words.contains("ground") || words.joined(separator: " ").contains("bare earth")
    }

    /// Public hiking access needs the curated evidence. Explicit feature
    /// delivery, named feeds and document edits keep their own routes.
    static func asksForOutdoors(_ words: [String]) -> Bool {
        let terms = Set(words)
        return terms.isSuperset(of: ["public", "hiking"]) && !terms.isDisjoint(with: ["trail", "trails"])
            && !namesDirectoryFeed(words) && !asksForDistrictOutlines(words)
            && terms.isDisjoint(with: ["editable", "osm", "openstreetmap", "geofabrik", "pbf", "wms", "wmts", "wfs", "overture",
                                      "delete", "rename", "hide", "snap", "snapping"])
            && nonCatalogWords.isDisjoint(with: terms) && ToolPhase.colourWords.isDisjoint(with: terms)
    }

    static func asksForArcGIS(_ words: [String]) -> Bool {
        let terms = Set(words)
        guard terms.contains("editable"), terms.contains("arcgis") || terms.isSuperset(of: ["usfs", "trails"]),
              !namesDirectoryFeed(words), !asksForDistrictOutlines(words),
              terms.isDisjoint(with: ["osm", "openstreetmap", "geofabrik", "pbf", "wfs", "wms", "wmts", "overture"]),
              terms.isDisjoint(with: nonCatalogWords.subtracting(["layer", "layers", "features"])),
              terms.isDisjoint(with: ["make", "rename", "hide", "delete", "snap", "snapping"]),
              ToolPhase.colourWords.isDisjoint(with: terms) else { return false }
        return true
    }

    /// Route the original basemap goal to the bounded offline role report.
    /// A quoted name, code span or layer edit cannot select a recipe.
    static func requestedRecipe(_ words: [String]) -> String? {
        guard let first = words.first, ["build", "plan", "preview", "get", "add", "check", "verify", "make", "create"].contains(first)
        else { return nil }
        let terms = Set(words)
        guard !asksForTransfer(words), !asksForSourceRefresh(words), !terms.isDisjoint(with: ["basemap", "recipe"]),
              terms.isDisjoint(with: ["style", "delete", "rename", "export", "print", "hide", "png", "pdf"]) else { return nil }
        if terms.contains("hiking") { return "hiking" }
        if terms.contains("urban") { return "urban-context" }
        if terms.contains("world") { return "world-reference" }
        if terms.contains("regional") { return "regional-editorial" }
        if terms.contains("tetons") { return "tetons" }
        return nil
    }

    static func asksForOSM(_ words: [String]) -> Bool {
        guard let first = words.first else { return false }
        let terms = Set(words)
        // Keep ordinary Find searches in Catalog. Editable delivery or a
        // transfer budget needs a proposal and a whole-file review.
        if first == "find" {
            guard !terms.isDisjoint(with: ["editable", "budget"]) else { return false }
        } else if !["get", "fetch", "import", "download", "add", "editable", "openstreetmap", "osm", "pbf"].contains(first) {
            return false
        }
        guard !asksForArcGIS(words), !namesDirectoryFeed(words), !asksForDistrictOutlines(words),
              nonCatalogWords.isDisjoint(with: terms), ToolPhase.colourWords.isDisjoint(with: terms),
              terms.isDisjoint(with: ["delete", "rename", "hide", "show", "snap", "snapping"]) else { return false }
        return !terms.isDisjoint(with: ["osm", "openstreetmap", "geofabrik", "pbf"])
            || (terms.contains("editable") && !terms.isDisjoint(with: ["streets", "trails", "water", "roads", "paths"])
                && terms.isDisjoint(with: ["wms", "wmts", "wfs", "sentinel", "overture", "public"]))
    }

    static func asksForTransfer(_ words: [String]) -> Bool {
        let terms = Set(words)
        guard terms.isDisjoint(with: ["export", "png", "svg", "pdf", "tiff", "geotiff", "jpeg", "jpg", "upload"]) else { return false }
        if mentionsSurvey(words), !terms.isDisjoint(with: ["paused", "stopped", "interrupted", "resume", "retry", "checkpoint"]) {
            return true
        }
        return !terms.isDisjoint(with: ["transfer", "transfers", "download", "downloads"])
            && !terms.isDisjoint(with: ["catalog", "status", "paused", "stopped", "interrupted", "resume", "retry",
                                        "checkpoint", "delivery", "progress", "budget", "remaining", "eligible", "eligibility"])
    }

    private static func mentionsSurvey(_ words: [String]) -> Bool {
        let terms = Set(words)
        if terms.contains("s1m") { return true }
        let metre = terms.contains("1m") ||
            zip(words, words.dropFirst()).contains { number, unit in
                ["1", "one"].contains(number) && ["m", "meter", "metre"].contains(unit)
            }
        return metre && (terms.isSuperset(of: ["bare", "earth"]) ||
            !terms.isDisjoint(with: ["3dep", "dem", "dtm", "elevation", "lidar", "survey", "surveys", "surveyed", "seamless"]))
    }

    static func asksForSurvey(_ words: [String]) -> Bool {
        mentionsSurvey(words) && !asksForLibrary(words) && !asksForTransfer(words)
    }

    /// Questions about this grid refer to the selected delivery, which
    /// may have a different extent or generation from today's TNM listing.
    static func asksForSeamlessEvidence(_ words: [String]) -> Bool {
        guard let first = words.first, ["where", "which", "what", "inspect", "explain"].contains(first),
              asksForSurvey(words), nonCatalogWords.subtracting(["layer", "fill"]).isDisjoint(with: words) else { return false }
        let terms = Set(words)
        return !terms.isDisjoint(with: ["this", "selected"])
            && !terms.isDisjoint(with: ["grid", "s1m", "seamless"])
            && !terms.isDisjoint(with: ["surveyed", "lidar", "measured", "backfill", "blend", "blended",
                                       "interpolated", "footprints", "quality", "sources"])
    }

    static func catalogRequestText(_ request: RoutingRequest) -> String {
        request.text.lowercased()
            .replacingOccurrences(of: collaborationQuotedArguments, with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"`[^`]*`"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// The trusted, unquoted question can request the selected layer's
    /// source evidence. A paused source-type download needs transfer status.
    static func asksForGebcoEvidence(_ words: [String]) -> Bool {
        guard let first = words.first, !["get", "fetch", "add", "download", "export"].contains(first) else { return false }
        let terms = Set(words)
        // “Find GEBCO source types” searches for data. A question about
        // measurements here or the selected grid needs local evidence.
        if first == "find", terms.isDisjoint(with: ["here", "selected", "this", "these", "measured", "interpolated"]) {
            return false
        }
        return !terms.isDisjoint(with: ["gebco", "depth", "depths", "bathymetry", "seafloor"])
            && !terms.isDisjoint(with: ["measured", "measurements", "source", "sources", "tid", "navigation",
                                        "navigate", "safe", "coastline", "shoreline", "interpolated"])
            && !asksForTransfer(words) && !asksForLibrary(words)
    }

    static func asksForLibrary(_ words: [String]) -> Bool {
        let terms = Set(words)
        return terms.isSuperset(of: ["my", "sources"])
            || (terms.contains("saved") && (mentionsSurvey(words)
                || !terms.isDisjoint(with: ["collection", "collections", "source", "sources", "stations", "station", "dataset", "datasets"])))
    }

    static func asksForDownloadableLayer(_ words: [String]) -> Bool {
        let addData = words.starts(with: ["add", "data"])
        guard let verb = words.first, addData || ["get", "fetch", "find"].contains(verb) else { return false }
        let terms = Set(words.dropFirst(addData ? 2 : 1))
        return !terms.isDisjoint(with: ["this", "selected"]) && terms.isSuperset(of: ["downloadable", "layer"]) &&
            terms.isSubset(of: ["a", "the", "downloadable", "version", "copy", "of", "this", "selected", "layer"])
    }

    static func namesDirectoryFeed(_ words: [String]) -> Bool {
        words.contains("dcat") || (words.contains("ogc") && words.contains("records"))
    }

    /// Shared by the ⌘K composer and the assistant. Quoted names and
    /// dataset titles cannot switch the trusted route.
    public static func asksForPlaces(_ request: RoutingRequest) -> Bool {
        let words = catalogRequestText(request).split { !$0.isLetter && !$0.isNumber }.map(String.init)
        guard let first = words.first, words.contains("offline"),
              !asksForLibrary(words), !asksForTransfer(words) else { return false }
        if first == "locate" { return true }
        guard first == "find" || first == "search",
              words.contains("place") || words.contains("places") else { return false }
        // Named publishers and explicit dataset requests still use descriptor
        // search, even when the user is offline.
        let terms = Set(words)
        return !asksForCensus(words) && !asksForACS(words) && !namesDirectoryFeed(words) && !terms.isSuperset(of: ["natural", "earth"])
            && terms.isDisjoint(with: ["editable", "overture", "layer", "layers", "dataset", "datasets", "collection", "collections"])
    }

    static func asksForDistrictOutlines(_ words: [String]) -> Bool {
        words.contains("district") && zip(words, words.dropFirst()).contains {
            $0.0 == "building" && $0.1 == "outlines"
        }
    }

    /// Unlike ordinary station searches, the previous month needs
    /// confirmed IDs and a resolved UTC interval in a proposal.
    private static func asksForStreamflow(_ words: [String]) -> Bool {
        words.contains("streamflow") && words.indices.contains {
            words[$0...].starts(with: ["last", "month"])
        }
    }

    static func asksForAdministrativeBoundaries(_ words: [String]) -> Bool {
        let terms = Set(words)
        let named = !terms.isDisjoint(with: ["gbopen", "geoboundaries", "gadm"])
        let country = !terms.isDisjoint(with: ["us", "usa"]) || zip(words, words.dropFirst()).contains {
            ($0.0 == "united" && $0.1 == "states") || ($0.0 == "u" && $0.1 == "s")
        }
        let states = country && !terms.isDisjoint(with: ["state", "states", "adm1"])
            && !terms.isDisjoint(with: ["boundaries", "boundary", "borders"])
        // Keep the publishing and packaging request intact. A layer edit
        // or document export does not request a boundary comparison.
        guard named || states, let first = words.first,
              !asksForLibrary(words), !asksForTransfer(words),
              terms.isDisjoint(with: ["style", "rename", "opacity", "stroke", "width", "fill", "color", "colour",
                                      "delete", "hide", "export", "pdf", "svg", "png", "jpeg", "tiff", "geotiff"]) else { return false }
        if states && words.starts(with: ["u", "s"]) { return true }
        return ["us", "usa", "united", "get", "add", "fetch", "find", "compare", "download",
                "package", "use", "gadm", "gbopen", "geoboundaries", "show", "import"].contains(first)
    }

    /// A normal Find request opens descriptor search. Saved sources, transfers,
    /// Census, ACS, place names and selected grid evidence have offline inspections.
    /// A source refresh reads the selected layer's staged diff offline.
    /// A downloadable version needs the selected source and cached records.
    /// Scene quality needs the last reviewed search, never a new STAC request.
    /// Land cover change needs a comparison of the two published legends.
    /// Editable requests require a proposal that excludes display-only images.
    public static func prefersCatalogAssistant(_ draft: String) -> Bool {
        let request = RoutingRequest(text: draft)
        let text = catalogRequestText(request)
        let words = text.split { !$0.isLetter && !$0.isNumber }.map(String.init)
        // A public district request needs the selected polygon before proposing data.
        if words.first == "get", asksForDistrictOutlines(words) { return true }
        return asksForLibrary(words) || asksForTransfer(words) || asksForGebcoEvidence(words) || asksForCensus(words) || asksForACS(words) || asksForPlaces(request)
            || asksForRegion(words) || requestedRecipe(words) != nil || firmsIntent(words) != nil || asksForSourceRefresh(words) || asksForDownloadableLayer(words) || asksForOpenTopography(words) || asksForOSM(words) || asksForArcGIS(words) || asksForOutdoors(words)
            || (asksForAdministrativeBoundaries(words)
                && !Set(words).isDisjoint(with: ["commercial", "package", "publication", "redistribution", "gadm"]))
            || (asksForSwissSurvey(words) && words != ["find", "swissalti3d"])
            || (asksForAerial(words) && !Set(words).isDisjoint(with: ["sharpest", "resolution", "coverage", "bands", "nir", "cost"]))
            || (asksForScenes(words) && !qualityWords.isDisjoint(with: words))
            || (asksForLandCover(words) && !changeWords.isDisjoint(with: words))
            || ((words.contains("editable") || namesDirectoryFeed(words) || asksForStreamflow(words)) && isCatalogDataRequest(request))
    }

    /// The trusted goal names data or asks for local Catalog evidence.
    /// Quoted names and code spans are arguments. Only the host can start Add.
    public static func isCatalogDataRequest(_ request: RoutingRequest) -> Bool {
        let text = catalogRequestText(request)
        let words = text.split { !$0.isLetter && !$0.isNumber }.map(String.init)
        guard let first = words.first else { return false }
        if asksForRegion(words) || requestedRecipe(words) != nil { return true }
        if asksForAerial(words) || asksForOutdoors(words) || asksForArcGIS(words) || asksForOSM(words) || asksForAdministrativeBoundaries(words) { return true }
        if firmsIntent(words) != nil || asksForSourceRefresh(words) || asksForOpenTopography(words) || asksForSwissSurvey(words) || asksForLandCover(words) { return true }
        if asksForTransfer(words) || asksForGebcoEvidence(words) || asksForCensus(words) || asksForACS(words) { return true }
        if asksForLibrary(words) || asksForPlaces(request) || asksForDownloadableLayer(words) || asksForScenes(words) { return true }
        if first == "where", asksForSurvey(words), nonCatalogWords.isDisjoint(with: words),
           words.contains("grid") || words.contains("s1m") { return true }
        // A short watershed data phrase may omit the request verb. Limit
        // this shortcut to water features and place words to avoid edits.
        let water: Set<String> = ["river", "rivers", "stream", "streams", "lake", "lakes", "pond", "ponds"]
        if water.contains(first), words.contains("watershed"),
           Set(words).isSubset(of: water.union(["in", "this", "the", "my", "and", "for", "watershed"])) {
            return true
        }
        // "Get colors for land cover" also starts with a data retrieval verb.
        if first == "get", asksForLandCoverKey(words) { return false }
        let verbs: Set<String> = ["get", "fetch", "download"]
        let addData = first == "add" && words.dropFirst().first == "data"
        let terrain = asksForTerrain(words)
        let streamflow = asksForStreamflow(words)
        let findData = (first == "find" || first == "search") && (words.contains("editable") || namesDirectoryFeed(words) || streamflow)
        let showFlow = streamflow && words.starts(with: ["show", "streamflow"])
        guard verbs.contains(first) || addData || findData || showFlow || (first == "compare" && terrain) else { return false }
        // "Get the stroke width", "Download the map as a PNG", "Get the feature
        // count of Countries": a word naming a layer, style, output, table or
        // document operation keeps the goal on its existing route. A word with
        // a routing hint (export, png, svg, reproject, hide, …) names a
        // non-catalog row, so it is one too.
        // Area words, terrain zoom and editable delivery can qualify data.
        // Layer and table requests still go through the document checks below.
        if words.contains(where: {
            let qualifier = $0 == "visible" || $0 == "show" || $0 == "editable" || (terrain && $0 == "zoom")
            return (!qualifier && ToolPhase.hints[$0] != nil) || ToolPhase.colourWords.contains($0)
        }) {
            return false
        }
        let excluded = asksForSurvey(words) ? nonCatalogWords.subtracting(["project"]) : nonCatalogWords
        if !excluded.isDisjoint(with: words) { return false }
        // "Get the extent of Countries" reads the document; "Get roads for the
        // map extent" names an area.
        if text.contains("extent of") { return false }
        // "Download the map as an image" is an export; "Get a satellite image
        // of this valley" is data.
        if words.contains("image"), !Set(["map", "render", "canvas", "screenshot"]).isDisjoint(with: words) { return false }
        return true
    }

    /// A named place in an acquisition goal is not the open map's extent.
    /// This check runs only on the human goal. Never geocode it automatically.
    static func needsCatalogAreaReview(_ request: RoutingRequest) -> Bool {
        let words = request.text.lowercased().split { !$0.isLetter && !$0.isNumber }
        for i in words.indices where ["in", "near", "around", "within"].contains(words[i]) {
            // A selected watershed can supply the polygon for streamflow.
            // Quoted names cannot relax the map-extent confirmation.
            if words.dropFirst(i + 1).starts(with: ["this", "watershed"]) {
                let trusted = catalogRequestText(request).split { !$0.isLetter && !$0.isNumber }
                if trusted.contains("streamflow") && trusted.contains("watershed") { continue }
            }
            let after = words.dropFirst(i + 1).drop { ["the", "this", "my"].contains($0) }
            // A cost limit does not identify a geographic area. Continue
            // checking the rest of the prompt for an actual named place.
            if words[i] == "within", after.first == "budget" { continue }
            if let first = after.first,
               !["map", "current", "view", "visible", "selected", "selection", "route", "here"].contains(first) {
                return true
            }
        }
        return false
    }

    /// Layer, style, output and table/document words that are never catalog
    /// data (#362): "Get the stroke width", "Download a PDF", "Get the
    /// attributes of the selected feature", "Get the extent of Countries".
    static let nonCatalogWords: Set<String> = [
        "layer", "layers", "label", "labels", "style", "stroke", "fill", "colour", "color", "width", "opacity",
        "crs", "projection",
        "export", "png", "pdf", "svg", "tiff", "geotiff", "jpeg", "jpg", "poster", "screenshot", "render",
        "feature", "features", "attribute", "attributes", "field", "fields", "column", "columns", "row", "rows",
        "count", "table", "value", "values", "statistics", "stats", "summary",
        "revision", "history", "document", "project", "file", "package", "constraint", "constraints",
        "job", "jobs", "capability", "capabilities",
    ]
}
extension PhaseRanking {
    /// The catalog route's tools (#362): the proposal and the catalog's other
    /// offline inspections. Prioritize requested status tools within the
    /// same five slots used by the bridge and its phase-switch guard.
    static func catalogInspectionIDs(lookouts: Bool, health: Bool, library: Bool = false, transfer: Bool = false, survey: Bool = false, terrain: Bool = false, gebco: Bool = false, naturalEarth: Bool = false, census: Bool = false, acs: Bool = false, places: Bool = false, directory: Bool = false, downloadableLayer: Bool = false, scenes: Bool = false, refresh: Bool = false, cover: Bool = false, osm: Bool = false, only: String? = nil, aerial: Bool = false, firms: PhaseRouter.FirmsIntent? = nil, recipe: Bool = false) -> [String] {
        if refresh || firms != nil {
            var checks = [refresh ? "catalog.refresh_review.get" : "catalog.firms.describe", "catalog.source.list"]
            if refresh && firms != nil { checks.append("catalog.firms.describe") }
            if transfer { checks.append("catalog.transfer.get") }
            if library { checks.append("catalog.library.query") }
            if !refresh && firms == .propose { checks.append("catalog.proposal.get") }
            checks.append("host.selection.get")
            return Array(checks.prefix(PhaseRouter.maximumDomainTools))
        }
        if recipe { return ["catalog.recipe.get"] }
        if gebco { return ["catalog.gebco.describe"] }
        if places { return ["catalog.place.query"] }
        if downloadableLayer {
            // Match a current selection to the local source list before
            // looking up candidate files. No Add, service or online tools.
            return ["host.selection.get", "catalog.source.list", "catalog.directory.query"]
        }
        if let only {
            var ids = [only]
            if transfer { ids.append("catalog.transfer.get") }
            if library { ids.append("catalog.library.query") }
            return ids
        }
        var ids = ["catalog.proposal.get", "catalog.dataset.describe", "catalog.dataset.query",
                   "catalog.comparison.get", "host.selection.get"]
        if terrain && !survey {
            ids = ["catalog.terrain.get", "catalog.dataset.describe", "catalog.dataset.query", "host.selection.get"]
        }
        if naturalEarth && !terrain && !survey { ids.insert("catalog.natural_earth.get", at: 1) }
        if acs && !terrain && !survey { ids.insert("catalog.acs.describe", at: 1) }
        if census && !terrain && !survey { ids.insert("catalog.census.describe", at: 1) }
        if health { ids.insert("catalog.registry.get", at: 1) }
        if lookouts { ids.insert("catalog.lookout.describe", at: 1) }
        if library { ids.insert("catalog.library.query", at: 1) }
        if survey && !transfer && !library { ids.insert("catalog.elevation_products.query", at: 0) }
        if osm && !library { ids.insert("catalog.osm.get", at: 1) }
        if transfer { ids.insert("catalog.transfer.get", at: 1) }
        if cover && !library && !transfer { ids.insert("catalog.legend.get", at: 0) }
        if aerial && !library && !transfer { ids.insert("catalog.aerial.get", at: 0) }
        if scenes && !library && !transfer { ids.insert("catalog.scene.get", at: 1) }
        if directory && !library && !transfer { ids.insert("catalog.directory.query", at: 0) }
        return Array(ids.prefix(PhaseRouter.maximumDomainTools))
    }

    func catalogPlanTools(limit: Int, lookouts: Bool = false, health: Bool = false, library: Bool = false, transfer: Bool = false, survey: Bool = false, terrain: Bool = false, gebco: Bool = false, naturalEarth: Bool = false, census: Bool = false, acs: Bool = false, places: Bool = false, directory: Bool = false, downloadableLayer: Bool = false, scenes: Bool = false, refresh: Bool = false, cover: Bool = false, osm: Bool = false, only: String? = nil, aerial: Bool = false, firms: PhaseRouter.FirmsIntent? = nil, recipe: Bool = false) -> [ManifestTool] {
        let ids = Self.catalogInspectionIDs(lookouts: lookouts, health: health, library: library, transfer: transfer, survey: survey, terrain: terrain, gebco: gebco, naturalEarth: naturalEarth, census: census, acs: acs, places: places, directory: directory, downloadableLayer: downloadableLayer, scenes: scenes, refresh: refresh, cover: cover, osm: osm, only: only, aerial: aerial, firms: firms, recipe: recipe)
        return Array(ids.compactMap { id -> ManifestTool? in
            guard let tool = catalog.tool(named: CapabilityManifest.toolName(for: id)),
                  tool.row.isImplemented, tool.row.kind == "inspect" else { return nil }
            return tool
        }.prefix(max(0, limit)))
    }
}
extension PhaseRouter {
    /// Trusted goal intent only; quoted names and URLs are never repair commands.
    static func isLabelOverlapRequest(_ request: RoutingRequest) -> Bool {
        if request.requestedOperationIDs.contains("agent.proposal.begin_labels") { return true }
        let unquoted = request.text.lowercased()
            .replacingOccurrences(of: collaborationQuotedArguments, with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"\b[A-Za-z][A-Za-z0-9+.-]*://[^\s]+"#, with: " ", options: .regularExpression)
        let words = Set(literalIntentWords(unquoted))
        return (!words.isDisjoint(with: ["label", "labels"]) && !words.isDisjoint(with: ["overlap", "overlapping"]) && !words.isDisjoint(with: ["fix", "tidy", "reduce"]))
            || PhaseRanking.literalTokens(of: unquoted).contains("agent.proposal.begin_labels")
    }
    private static func literalIntentWords(_ text: String) -> [String] {
        text.replacingOccurrences(of: #"`[^`]*`"#, with: " ", options: .regularExpression)
            .split { !$0.isLetter && !$0.isNumber }.map(String.init)
    }
    public static func collaborationRoute(for request: RoutingRequest) -> CollaborationRoute {
        let text = request.text.lowercased().trimmingCharacters(in: .whitespacesAndNewlines)
        if PageArrangement.matches(SkillDiscovery.intent(text)) { return .proposal }
        if PageTypography.matches(SkillDiscovery.intent(text)) { return .proposal }
        let readPrefixes = ["what ", "which ", "how ", "describe ", "list ", "inspect ", "explain ", "show me "]
        // Quoted arguments are names/values, not design intent. Match whole
        // descriptive words so a layer such as Betterton cannot match better.
        let unquoted = text.replacingOccurrences(of: collaborationQuotedArguments, with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"`[^`]*`"#, with: " ", options: .regularExpression)
        let descriptive = " " + unquoted.split { !$0.isLetter && !$0.isNumber }.joined(separator: " ") + " "
        let subjective = ["title treatments", "layout variants", "two treatments", "two variants", "easier to read", "more readable", "improve", "better", "beautify", "polish", "clean up", "redesign", "looks good", "look good", "more professional", "design a", "restyle", "simplify the map", "nicer", "stand out", "clearer"]
        let style = StyleRequest(text)
        if NamePlacement.matches(SkillDiscovery.intent(text)) || style.symbols || style.typography || style.emphasis || subjective.contains(where: { descriptive.contains(" " + $0 + " ") }) { return .proposal }
        if isLabelOverlapRequest(request) { return .proposal }
        if readPrefixes.contains(where: text.hasPrefix) { return .direct }
        if text.isEmpty || !request.requestedOperationIDs.isEmpty { return .direct }
        // Identifier segments are not natural-language action words. Only the
        // actual host catalog may recognize a cited .set/_set operation.
        let words = Set(PhaseRanking.literalTokens(of: unquoted))
        let bounded: Set<String> = ["set", "rename", "hide", "show", "add", "import", "export", "download", "save", "undo", "redo", "lock", "unlock", "delete", "remove", "move", "group", "ungroup", "clear", "read", "describe", "list", "inspect", "copy", "reproject", "thinner", "thicker", "width", "opacity", "stroke", "fill"]
        if !words.isDisjoint(with: bounded.union(ToolPhase.colourWords)) { return .direct }
        return .proposal
    }
}
