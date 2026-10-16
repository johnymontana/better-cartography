// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// Immutable host presentation setting, never a model argument or permission.
/// The inventory/maximum stays five; a smaller window remains reachable through
/// the existing inspection/phase controls on subsequent outer generations.
public enum DomainToolWindow: Int, Sendable, CaseIterable {
    case one = 1, two, three, four, five
}

/// Runner-selected callable presentation, never a permission or intent guess.
/// Schema inspection retains the complete scoped catalog in either presentation.
enum DomainToolEligibility: Sendable {
    case inspections, all

    func includes(_ row: CapabilityRow) -> Bool {
        switch self {
        case .all: true
        // The generic gateway can wrap effects; direct inspection tools remain
        // available without presenting an effect-capable escape from planning.
        case .inspections: row.kind == "inspect" && row.id != "capability.registry.run"
        }
    }
}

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
/// the phase's domains and its pinned `defaults`; in order: explicitly requested
/// operation ids; tool names or ids cited in the text; rows a request word names directly
/// (`ToolPhase.hints`); rows whose id and summary share the most informative request
/// words (words most of the phase's rows share, and filler, are ignored); implemented
/// defaults, then other implemented rows; the remaining defaults; then the other rows in
/// manifest order. At most `PhaseRouter.maximumDomainTools`.
public struct PhaseRanking: Sendable {
    public let catalog: ToolCatalog

    public init(catalog: ToolCatalog) {
        self.catalog = catalog
    }

    /// The rows a phase may present.
    public func candidates(for phase: ToolPhase) -> [CapabilityRow] {
        let pinned = Set(phase.defaults)
        return catalog.manifest.rows.filter { row in
            ToolPhase.phase(forDomain: row.domain) == phase || phase.domains.contains(row.domain) || pinned.contains(row.id)
        }
    }

    /// The same literal manifest references used by ranking, never inferred intent.
    func explicitlyNamedOperationIDs(for phase: ToolPhase, text: String) -> [String] {
        let lower = text.lowercased()
        return candidates(for: phase).filter { lower.contains($0.toolName) || lower.contains($0.id) }.map(\.id)
    }

    public func domainTools(for phase: ToolPhase, request: RoutingRequest,
                            limit: Int = PhaseRouter.maximumDomainTools) -> [ManifestTool] {
        domainTools(for: phase, request: request, limit: limit, eligibility: .all)
    }

    func domainTools(for phase: ToolPhase, request: RoutingRequest, limit: Int,
                     eligibility: DomainToolEligibility) -> [ManifestTool] {
        // Filter before ranking/limiting so hidden effects cannot consume the
        // domain slots and crowd out reads needed to ground a complete plan.
        let rows = candidates(for: phase).filter { eligibility.includes($0) }
        guard !rows.isEmpty else { return [] }
        let ids = Set(rows.map(\.id))
        let text = request.text.lowercased()
        let words = Self.words(of: text).subtracting(Self.filler)
        var ranked: [String] = []
        func add(_ candidates: [String]) {
            for id in candidates where ids.contains(id) && !ranked.contains(id) { ranked.append(id) }
        }
        add(rows.map(\.id).filter { request.requestedOperationIDs.contains($0) })
        add(explicitlyNamedOperationIDs(for: phase, text: text))
        var hinted = words.sorted().flatMap { ToolPhase.hints[$0] ?? [] }
        if !words.isDisjoint(with: ToolPhase.colourWords) { hinted.append("layer.style.set") }
        add(hinted)
        let rowWords = rows.map { Self.words(of: $0.id.replacingOccurrences(of: ".", with: " ") + " " + $0.summary) }
        let common = max(2, rows.count / 4)
        let informative = words.filter { word in rowWords.filter { Self.matches(word, $0) }.count <= common }
        let scored = zip(rows, rowWords).map { row, words in
            (row.id, informative.filter { Self.matches($0, words) }.count)
        }.filter { $0.1 > 0 }
        add(scored.enumerated().sorted { ($0.element.1, -$0.offset) > ($1.element.1, -$1.offset) }.map(\.element.0))
        let implemented = Set(rows.filter(\.isImplemented).map(\.id))
        add(phase.defaults.filter { implemented.contains($0) })
        add(rows.filter(\.isImplemented).map(\.id))
        add(phase.defaults)
        add(rows.map(\.id))
        return ranked.prefix(limit).compactMap { catalog.tool(named: CapabilityManifest.toolName(for: $0)) }
    }

    /// Lower-case words of at least three letters.
    static func words(of text: String) -> Set<String> {
        Set(text.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init).filter { $0.count >= 3 })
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

/// Presents each turn the five control tools and one to five domain tools of a phase
/// (#502, PLAN §4.9): between 6 and 10 tools, however large the manifest grows. A request
/// that spans domains is planned as several phases, so no capability it names is lost to
/// the first phase's routing; `switch_phase` moves between them.
public struct PhaseRouter: Sendable {
    public static let maximumTools = 10
    public static let maximumDomainTools = maximumTools - ControlToolName.all.count

    public let ranking: PhaseRanking
    /// The five control tools, in `ControlToolName.all` order.
    public let controlTools: [any Tool]
    public let domainWindow: DomainToolWindow

    public init(catalog: ToolCatalog, controlTools: [any Tool], domainWindow: DomainToolWindow = .two) {
        self.ranking = PhaseRanking(catalog: catalog)
        self.controlTools = controlTools
        self.domainWindow = domainWindow
    }

    /// The control tools, then the phase's domain tools for the request.
    public func tools(for phase: ToolPhase, request: RoutingRequest) -> [any Tool] {
        controlTools + domainTools(for: phase, request: request).map { $0 as any Tool }
    }

    func tools(for phase: ToolPhase, request: RoutingRequest,
               eligibility: DomainToolEligibility) -> [any Tool] {
        controlTools + ranking.domainTools(for: phase, request: request,
            limit: min(domainWindow.rawValue, Self.maximumTools - controlTools.count),
            eligibility: eligibility).map { $0 as any Tool }
    }

    public func domainTools(for phase: ToolPhase, request: RoutingRequest) -> [ManifestTool] {
        ranking.domainTools(for: phase, request: request, limit: min(domainWindow.rawValue, Self.maximumTools - controlTools.count))
    }

    /// Every phase the text points at, in `ToolPhase.allCases` order: by its vocabulary,
    /// by a cited tool name or id, or by a hint word. Never empty: a request that names no
    /// domain plans `document_data`.
    public func plan(for text: String) -> [ToolPhase] {
        let lower = text.lowercased()
        let words = PhaseRanking.words(of: lower)
        var phases: Set<ToolPhase> = []
        for phase in ToolPhase.allCases where !words.isDisjoint(with: phase.vocabulary) {
            phases.insert(phase)
        }
        for row in ranking.catalog.manifest.rows where lower.contains(row.toolName) || lower.contains(row.id) {
            phases.formUnion(Self.phases(of: row.id, domain: row.domain))
        }
        for word in words {
            for id in ToolPhase.hints[word] ?? [] {
                if let row = ranking.catalog.manifest.row(id: id) { phases.formUnion(Self.phases(of: id, domain: row.domain)) }
            }
        }
        let ordered = ToolPhase.allCases.filter { phases.contains($0) }
        return ordered.isEmpty ? [.documentData] : ordered
    }

    /// The phase of a row's domain and every phase that pins it as a default.
    static func phases(of id: String, domain: String) -> Set<ToolPhase> {
        Set([ToolPhase.phase(forDomain: domain)] + ToolPhase.allCases.filter { $0.defaults.contains(id) })
    }

    /// The phase to start a turn in: a pending `switch_phase` decides elsewhere (#329);
    /// otherwise the first planned phase, or the previous one when the text names none.
    public func initialPhase(for request: RoutingRequest) -> ToolPhase {
        let words = PhaseRanking.words(of: request.text)
        let named = ToolPhase.allCases.contains { !words.isDisjoint(with: $0.vocabulary) }
        if !named, let previous = request.previousPhase { return previous }
        return plan(for: request.text).first ?? .documentData
    }
}
