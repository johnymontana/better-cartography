// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Foundation
import Testing

/// The catalog plan card's model (#362): it accepts only the engine's verified
/// proposal, maps it onto #777's chips, and Open in Catalog starts no job.
@MainActor @Suite(.serialized)
struct CatalogPlanProposalTests {
    static let text = "Get trails and huts for this valley"

    private func proposal(_ engine: Engine, text: String = text, area: String = #"{"kind":"map_extent"}"#) throws -> (String, CatalogProposalValue) {
        let request = JSONValue.object(["text": .string(text), "area": try JSONValue.parse(area)]).jsonText
        let json = try engine.catalogPropose(requestJson: request)
        return (json, try CatalogJSON.decode(CatalogProposalValue.self, from: json))
    }

    private func completion(_ operation: String, _ outcome: Outcome) -> AgentToolCompletion {
        AgentToolCompletion(key: OperationKey(runID: UUID(), index: 1), operationID: operation,
                            arguments: .object([:]), expectedRevision: nil, outcome: outcome)
    }

    /// The engine's JSON decodes into the mirror, field for field, and the
    /// chips are the matched words with the proposal's area.
    @Test func proposalDecodesAndMapsOntoTheChips() throws {
        let engine = Engine()
        let (json, value) = try proposal(engine)
        #expect(value.words == ["trails", "huts", "valley"] && value.unmatched == ["valley"])
        #expect(value.candidates.map(\.datasetId) == ["overture.places", "overture.transportation"])
        #expect(try JSONValue.parse(json)["proposal_id"] == .string(value.proposalId))
        // Each decoded plan request, sent as the catalog sends a plan, gives the
        // candidate's plan id (the encoder omits defaults the engine writes out).
        for candidate in value.candidates {
            let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self,
                from: engine.catalogPlan(requestJson: CatalogJSON.encodeText(candidate.planRequest)))
            #expect(plan.planId == candidate.planId, "\(candidate.datasetId)")
        }
        let chips = CatalogProposalChips.interpretation(of: value)
        #expect(chips.query == Self.text && chips.source == .model)
        #expect(chips.dataTerms.isEmpty && chips.categories == ["trails", "huts"])
        #expect(chips.area == .mapExtent)
        // A collection word becomes the data term; a view snapshot is set exactly.
        let (_, places) = try proposal(engine, text: "Get places in the current view",
            area: #"{"kind":"current_view","extent":{"min_x":-1000,"min_y":-1000,"max_x":1000,"max_y":1000}}"#)
        let placeChips = CatalogProposalChips.interpretation(of: places)
        #expect(placeChips.dataTerms == ["places"] && placeChips.area == .none)
        #expect(CatalogProposalChips.area(.routeCorridor(line: [], distanceM: 800, feature: nil)) == .routeCorridor(distanceM: 800))
    }

    /// Only a success of catalog.proposal.get with a candidate opens the card:
    /// other operations, refusals and an empty proposal do not.
    @Test func onlyAVerifiedProposalWithCandidatesOpensTheCard() throws {
        let document = MapDocument(); defer { document.close() }
        let (json, _) = try proposal(document.engine)
        let result = try JSONValue.parse(json)
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        let card = document.catalogPlanProposal
        card.accept(completion("catalog.dataset.query", .success(revision: 0, result: result, summary: "")), expectedIncarnation: incarnation)
        card.accept(completion("catalog.proposal.get", .validationError([])), expectedIncarnation: incarnation)
        let (emptyJSON, _) = try proposal(document.engine, text: "get the data for this map")
        card.accept(completion("catalog.proposal.get", .success(revision: 0, result: try JSONValue.parse(emptyJSON), summary: "")),
                    expectedIncarnation: incarnation)
        card.accept(completion("catalog.proposal.get", .success(revision: 0, result: result, summary: "")), expectedIncarnation: "other")
        #expect(!card.hasCard)
        card.accept(completion("catalog.proposal.get", .success(revision: 0, result: result, summary: "")), expectedIncarnation: incarnation)
        #expect(card.hasCard && card.isCardVisible)
        card.hideCard(); #expect(card.hasCard && !card.isCardVisible)
        card.showCard(); #expect(card.isCardVisible)
        card.dismiss(); #expect(!card.hasCard && !card.isCardVisible)
    }

    /// A refused switch (an unfinished field) keeps the card, says why, sends
    /// nothing to the catalog and starts no job.
    @Test func refusedOpenKeepsTheCardAndStartsNoJob() throws {
        _ = NSApplication.shared
        let document = MapDocument(); defer { document.close() }
        let suite = "362-refused-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let catalog = try #require(controller.catalogWorkspace?.model)
        let (json, _) = try proposal(document.engine)
        let card = document.catalogPlanProposal
        card.accept(completion("catalog.proposal.get", .success(revision: 0, result: try JSONValue.parse(json), summary: "")),
                    expectedIncarnation: document.engine.documentLifecycleControl().incarnationId())
        let layers = try #require(controller.layersContext)
        let rename = UUID(); layers.setPending(rename, true)
        #expect(!controller.openCatalogPlan(card))
        #expect(!controller.isCatalogVisible && card.hasCard && card.isCardVisible && card.message != nil)
        #expect(catalog.query.isEmpty && catalog.interpretation == nil && catalog.selectedDatasetId == nil)
        #expect(document.engine.jobList().isEmpty)
        layers.setPending(rename, false)
    }
}
