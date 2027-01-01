// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation
import Observation

// #362, CAT-07: the assistant's catalog plan proposal. The engine composes it
// (`Session::catalog_propose`, `catalog.proposal.get`, `carto catalog
// propose`); these types only decode and present it. The card offers Open in
// Catalog, which shows the catalog (`showCatalog()`), applies the proposal
// through #777's one mapping (`applyInterpretation`, which also puts the
// sentence in the search field) and selects the first candidate, whose plan
// the catalog then makes itself. `showCatalog(query:)` is not used: it submits
// the sentence to the keyword and local-model interpreters, whose chips would
// race the proposal's. No job starts here: Add stays the catalog's, a network
// job the user starts.

/// Codable mirror of `catalog.schema.json#/$defs/CatalogProposal`.
struct CatalogProposalValue: Codable, Equatable, Sendable {
    var naturalEarth: CatalogNaturalEarthComparison?
    var proposalId: String
    var text: String
    var words: [String]
    var unmatched: [String]
    var uncovered: [String]
    var notSearched: [String]
    var areaRequest: CatalogAreaKind
    var area: CatalogArea
    var cachedOn: String
    var candidates: [CatalogProposalCandidate]
    var filters: CatalogSearchFilters?
}

/// Codable mirror of `catalog.schema.json#/$defs/ProposalCandidate`.
struct CatalogProposalCandidate: Codable, Equatable, Identifiable, Sendable {
    var boundary: CatalogBoundaryEdition?
    var datasetId: String
    var title: String
    var providerName: String
    var geometry: CatalogGeometry
    var serviceUse: String?
    var summary: String
    var detail: String?
    var matched: [CatalogMatchReason]
    var planRequest: CatalogPlanRequest
    var planId: String
    var releaseId: String
    var releasePinned: Bool
    var licenceStatus: CatalogLicenceStatus
    var licenceName: String?
    var attribution: String?
    var credential: CatalogCredentialRef
    var destination: CatalogNetworkDisclosure
    var estimates: CatalogEstimates
    var acquirable: Bool
    var blockers: [CatalogBlocker]
    var releaseReview: CatalogOvertureReleaseReview?
    var id: String { datasetId }
}

/// The chips Open in Catalog applies: #777's interpretation of the engine's
/// proposal. Data terms are the matched words of collection names (so the data
/// chip resolves as a typed sentence's does), categories the other matched
/// words, the area the proposal's own request. Unmatched words are left out:
/// no dataset matched them, and the card names them.
enum CatalogProposalChips {
    static func interpretation(of proposal: CatalogProposalValue) -> CatalogQueryInterpretation {
        let editions = CatalogKeywordInterpreter.editions(in: proposal.text)
        let matched = Set(proposal.candidates.flatMap { $0.matched.map(\.term) })
        let words = proposal.words.filter(matched.contains)
        let data = words.filter(CatalogKeywordInterpreter.collectionWords.contains)
        let categories = words.filter { !CatalogKeywordInterpreter.collectionWords.contains($0) }
        return CatalogQueryInterpretation(
            query: proposal.text, source: .model,
            dataTerms: CatalogQueryInterpretation.terms(data, limit: CatalogQueryInterpretation.maxDataTerms),
            categories: CatalogQueryInterpretation.terms(categories, limit: CatalogQueryInterpretation.maxCategories),
            area: area(proposal.areaRequest),
            releaseHint: proposal.candidates.compactMap { $0.releaseReview?.retired }
                .first { editions.contains($0) }, unresolved: [])
    }

    /// The area hint of the proposal's area: only the map extent, which the
    /// chips rebuild exactly. Every other kind (a view snapshot, typed bounds,
    /// a place, a corridor or polygon of the feature or line the proposal was
    /// planned with) is applied with `chooseArea` directly: a hint would be
    /// resolved against the window's current selection, which may have
    /// changed since, so the catalog would plan another area.
    static func area(_ kind: CatalogAreaKind) -> CatalogAreaHint {
        kind == .mapExtent ? .mapExtent : .none
    }
}

/// The card's state: the latest proposal the engine verified for this
/// document, accepted only from an actual `catalog.proposal.get` success of
/// this document's run. Model text never creates or changes one.
@MainActor @Observable
final class CatalogPlanProposal {
    private weak var document: MapDocument?
    private(set) var proposal: CatalogProposalValue?
    private(set) var revision: UInt64?
    private(set) var runID: UUID?
    var isCardVisible = false
    private(set) var descriptions: [String: String] = [:]

    var data: WorkflowData? {
        guard let review = document?.activeChat?.workflow, review.runID == runID,
              review.catalogProposalID == proposal?.proposalId else { return nil }
        return review.data
    }
    /// Why Open in Catalog did nothing (an unfinished field), shown on the card.
    private(set) var message: String?
    @ObservationIgnored private var incarnation: String?

    init(document: MapDocument) { self.document = document }

    var hasCard: Bool { proposal != nil }
    /// The document moved on since the plans were frozen: the catalog plans
    /// again for the current revision when it opens.
    var isOutOfDate: Bool {
        guard let document, let revision else { return false }
        return UInt64(clamping: document.state.revision) != revision
    }

    /// A verified completion of this document's run; anything but a
    /// `catalog.proposal.get` success with at least one candidate is ignored.
    func accept(_ completion: AgentToolCompletion, expectedIncarnation: String) {
        guard let document, let next = Self.decode(completion) else { return }
        let lifecycle = document.engine.documentLifecycleControl()
        guard !lifecycle.isClosed(), lifecycle.incarnationId() == expectedIncarnation else { return }
        proposal = next.proposal; revision = next.revision; runID = completion.key.runID; incarnation = expectedIncarnation
        message = nil; isCardVisible = true
        descriptions = [:]
        let engine = document.engine
        let run = completion.key.runID
        let proposal = next.proposal
        Task { [weak self] in
            let lines = await Task.detached {
                var lines: [String: String] = [:]
                for candidate in proposal.candidates.prefix(3) {
                    // catalogDescribe reads bundled descriptors only. Never
                    // describe a remote service from a proposal.
                    let id = candidate.datasetId
                    guard let json = try? engine.catalogDescribe(datasetId: id),
                          let dataset = try? CatalogJSON.decode(CatalogDatasetDescriptor.self, from: json),
                          dataset.id == id, dataset.release.id == candidate.releaseId else { continue }
                    lines[id] = CatalogText.comparison(dataset, area: proposal.area.bounds)
                }
                return lines
            }.value
            guard let self, self.runID == run, self.incarnation == expectedIncarnation,
                  self.proposal == proposal else { return }
            self.descriptions = lines
        }
    }

    static func decode(_ completion: AgentToolCompletion) -> (proposal: CatalogProposalValue, revision: UInt64)? {
        var id = completion.operationID
        if id == "capability.registry.run", let nested = completion.arguments["id"]?.stringValue { id = nested }
        guard id == "catalog.proposal.get", case .success(let revision, let result, _) = completion.outcome,
              let proposal = try? CatalogJSON.decode(CatalogProposalValue.self, from: result.jsonText),
              !proposal.candidates.isEmpty else { return nil }
        return (proposal, revision)
    }

    func showCard() { if hasCard { isCardVisible = true } }
    func hideCard() { isCardVisible = false }
    func dismiss() {
        if let proposal, let runID { document?.activeChat?.workflowDeclined(proposal.proposalId, run: runID) }
        proposal = nil; runID = nil; revision = nil; message = nil; isCardVisible = false
    }

    /// The document closed or was replaced: an old proposal never opens.
    func invalidate() { dismiss(); incarnation = nil }

    /// Open in Catalog: the catalog shown with the proposal's sentence,
    /// chips and area, and its first candidate selected. `open` shows the
    /// window's catalog and says whether it is visible; `false` (an unfinished
    /// field) keeps the card. Starts no job.
    @discardableResult
    func openInCatalog(_ open: (String) -> Bool, model: () -> CatalogSearchModel?) -> Bool {
        guard let proposal, let document,
              document.engine.documentLifecycleControl().incarnationId() == incarnation else { return false }
        guard open(proposal.text), let catalog = model() else {
            message = "Finish or cancel the unfinished edit, then choose Open in Catalog again."
            return false
        }
        Self.apply(proposal, to: catalog)
        catalog.workflowSource = nil
        if let review = document.activeChat?.workflow, review.runID == runID,
           review.catalogProposalID == proposal.proposalId, review.phase == .suggested {
            catalog.workflowSource = (review.id, proposal.proposalId)
            if let data = review.data,
               let next = review.candidates.first(where: { data.needs($0.datasetID) }) {
                catalog.select(next.datasetID)
            }
        }
        message = nil; isCardVisible = false
        return true
    }

    /// The one mapping from a proposal onto the catalog (tests call it).
    static func apply(_ proposal: CatalogProposalValue, to catalog: CatalogSearchModel) {
        // Keep the exact IDs and scope, even when a named candidate comes
        // from another collection or a later page. A new query releases them.
        catalog.manualCollection = false
        catalog.collection = .suggested
        catalog.filters = proposal.filters ?? CatalogSearchFilters()
        catalog.filters.datasetIds = proposal.candidates.map(\.datasetId)
        catalog.applyInterpretation(CatalogProposalChips.interpretation(of: proposal), resolve: false)
        // Every area but the map extent is set exactly, never rebuilt from the
        // current selection or view.
        if catalog.areaKind != proposal.areaRequest { catalog.chooseArea(proposal.areaRequest) }
        // Clip and the area rule persist across selections; the catalog plans
        // what the candidate was planned with, so its plan id is the same.
        if let first = proposal.candidates.first {
            catalog.clip = first.planRequest.clip
            catalog.areaRule = first.planRequest.areaRule ?? .intersect
            catalog.select(nil)
            catalog.resetImagery()
            catalog.select(first.datasetId, water: first.planRequest.serviceOptions?.water)
            if let survey = first.planRequest.serviceOptions?.survey, first.datasetId == CatalogSwissSurvey.dataset {
                catalog.chooseSurvey(survey.choice)
            }
            catalog.setOverture(first.planRequest.serviceOptions?.overture)
        }
    }
}
