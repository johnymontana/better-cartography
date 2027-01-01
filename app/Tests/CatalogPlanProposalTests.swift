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

    @Test func openTopographyCannotSilentlySubstituteAProvider() throws {
        let engine = Engine()
        let revision = engine.revision()
        let (_, result) = try proposal(engine, text: "get a 1 m DEM via OpenTopography")
        let candidate = try #require(result.candidates.first)
        #expect(result.candidates.count == 1)
        #expect(candidate.datasetId == CatalogOpenTopographyReview.dataset && !candidate.acquirable)
        #expect(candidate.summary.contains("250 km²") && candidate.summary.contains("USGS direct"))
        let text = try engine.catalogPlan(requestJson: CatalogJSON.encodeText(candidate.planRequest))
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: text)
        let review = try #require(plan.opentopography)
        #expect(review.limitKm2 == 250 && review.directDatasetId == "usgs.3dep-1m")
        #expect(!plan.acquirable && plan.transfer == nil && !review.eligible)
        #expect(engine.revision() == revision)
    }

    @Test func directReviewReplacesOnlyThePinnedOpenTopographyResultAndKeepsTheArea() async throws {
        let document = MapDocument()
        defer { document.close() }
        let revision = document.engine.revision()
        let (_, result) = try proposal(document.engine, text: "get a 1 m DEM via OpenTopography",
            area: #"{"kind":"typed_bounds","bounds":{"west":-105.27,"south":40,"east":-105.26,"north":40.01}}"#)
        let launcher = RecordingLauncher()
        let catalog = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: document.engine),
                                         launcher: launcher)
        CatalogPlanProposal.apply(result, to: catalog)
        await catalog.settleInterpretation()
        #expect(catalog.visibleHits.map(\.datasetId) == [CatalogOpenTopographyReview.dataset])
        #expect(catalog.plan?.opentopography?.withinLimit == true)
        #expect(catalog.add() == nil)
        catalog.reviewDirectUSGS()
        await catalog.settle()
        #expect(catalog.visibleHits.map(\.datasetId) == [CatalogSurveyChoice.dataset])
        #expect(catalog.plan?.datasetId == CatalogSurveyChoice.dataset)
        #expect(catalog.areaKind == result.areaRequest)
        #expect(catalog.surveySearch == nil && !catalog.findingSurveys)
        #expect(catalog.add() == nil && launcher.planIds.isEmpty)
        #expect(document.engine.revision() == revision && document.engine.jobList().isEmpty)
    }

    @Test func swissProposalShowsSurveyEvidenceAndRetainsItsOwnSpacing() async throws {
        let document = MapDocument()
        defer { document.close() }
        let revision = document.engine.revision()
        let catalog = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: document.engine),
                                         launcher: RecordingLauncher())
        let area = try CatalogJSON.encodeText(CatalogSwissSurvey.matterhorn)
        for (text, spacing) in [("half-metre Alpine terrain", "0.5"), ("Find swissALTI3D 2m 2024", "2")] {
            let (_, result) = try proposal(document.engine, text: text, area: area)
            let candidate = try #require(result.candidates.first)
            #expect(candidate.datasetId == CatalogSwissSurvey.dataset)
            let detail = try #require(CatalogProposalCard.reviewText(candidate))
            #expect(detail.contains("\(spacing) m posting") && detail.contains("2024-01-01"))
            #expect(detail.contains("LN02") && detail.contains("0 gaps") && detail.contains("oversampled"))
            CatalogPlanProposal.apply(result, to: catalog)
            await catalog.settleInterpretation()
            #expect(catalog.plan?.planId == candidate.planId)
            #expect(catalog.plan?.serviceOptions?.survey?.choice.spacing == spacing)
            #expect(catalog.surveySearch == nil && !catalog.isFindingSwissSurveys && catalog.canAdd)
        }
        catalog.select(CatalogSurveyChoice.dataset)
        await catalog.settle()
        #expect(catalog.plan?.serviceOptions?.survey == nil && !catalog.canAdd)
        #expect(catalog.addDisabledReason?.contains("Find surveys") == true)
        #expect(document.engine.revision() == revision && document.engine.jobList().isEmpty)
    }

    @Test func reviewTextIsLimitedToLocalGuidance() throws {
        let (_, p) = try proposal(Engine())
        var c = try #require(p.candidates.first)
        c.datasetId = "census.county-2024-20m"
        c.summary = "Check the GEOID"
        #expect(CatalogProposalCard.reviewText(c) == c.summary)
        c.datasetId = "wfs.untrusted"
        c.detail = "Unsupported survey"
        #expect(CatalogProposalCard.reviewText(c) == nil)
        c.datasetId = CatalogSwissSurvey.dataset
        c.detail = "Untrusted\nadvice"
        #expect(CatalogProposalCard.reviewText(c) == nil)
        c.datasetId = "opentopography.usgs-1m"
        c.summary = String(repeating: "a", count: 2049)
        #expect(CatalogProposalCard.reviewText(c) == nil)
    }

    @Test func retiredBuildingsAreOfferedAsAReviewOnly() throws {
        let engine = Engine()
        let revision = engine.revision()
        let (_, p) = try proposal(engine, text: "Get buildings from 2026-09-23.1 here")
        let candidate = try #require(p.candidates.first)
        let review = try #require(candidate.releaseReview)
        #expect(candidate.datasetId == "overture.buildings")
        #expect(review.retired == "2026-09-23.1")
        #expect(review.replacement == candidate.releaseId)
        #expect(review.replacementLicence == "ODbL-1.0")
        #expect(review.message.contains("Preview Refresh"))
        let (_, gated) = try proposal(engine, text: "Get land cover here")
        let land = try #require(gated.candidates.first { $0.datasetId == "overture.land_cover" })
        #expect(!land.acquirable && land.releaseReview == nil)
        #expect(engine.revision() == revision)
        #expect(engine.jobList().isEmpty)
    }

    @Test func retiredEditionNoticeSurvivesKeywordSearchAndOpenInCatalog() async throws {
        let document = MapDocument()
        defer { document.close() }
        let client = RecordingCatalogClient(engine: document.engine)
        let model = CatalogSearchModel(document: document, client: client, launcher: NotInThisBuildLauncher())
        model.interpreter = nil
        let text = "Show buildings from 2026-09-23.1."
        model.submitQuery(text)
        await model.settleInterpretation()
        await model.settle()
        let hit = try #require(model.visibleHits.first)
        #expect(hit.datasetId == "overture.buildings" && hit.listing == "review")
        let value = CatalogResultRow(hit: hit).accessibilityValueText
        #expect(value.contains("2026-09-23.1 retired") && value.contains(hit.releaseId))

        let (_, proposalValue) = try proposal(document.engine, text: text)
        CatalogPlanProposal.apply(proposalValue, to: model)
        await model.settleInterpretation()
        await model.settle()
        #expect(model.visibleHits.first?.retiredEditionNotice == hit.retiredEditionNotice)
        #expect(model.plan?.planId == proposalValue.candidates.first?.planId)
        #expect(document.engine.jobList().isEmpty)

        model.submitQuery("Show buildings")
        await model.settleInterpretation()
        await model.settle()
        #expect(model.visibleHits.first?.listing == "supported")
        #expect(model.visibleHits.first?.retiredEditionNotice == nil)
    }

    @Test func editionDigitsCannotSupplyAMissingSubjectAndUnderscoresKeepTheReview() async throws {
        let document = MapDocument()
        defer { document.close() }
        let model = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: document.engine),
                                       launcher: NotInThisBuildLauncher())
        model.interpreter = nil
        model.submitQuery("Show penguins from 2026-12-16.0")
        await model.settleInterpretation()
        #expect(model.page?.total == 0)

        let text = "buildings_2026-09-23.1"
        model.submitQuery(text)
        await model.settleInterpretation()
        let hit = try #require(model.visibleHits.first)
        #expect(hit.datasetId == "overture.buildings" && hit.listing == "review")
        let notice = try #require(hit.retiredEditionNotice)

        let request = #"{"text":"buildings_2026-09-23.1","area":{"kind":"map_extent"},"filters":{"availability":"review"}}"#
        let json = try document.engine.catalogPropose(requestJson: request)
        let proposed = try CatalogJSON.decode(CatalogProposalValue.self, from: json)
        CatalogPlanProposal.apply(proposed, to: model)
        await model.settleInterpretation()
        #expect(model.visibleHits.first?.retiredEditionNotice == notice)
        #expect(model.plan?.planId == proposed.candidates.first?.planId)
        #expect(document.engine.jobList().isEmpty)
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
        // A corridor or polygon is set exactly, never resolved against the
        // current selection.
        #expect(CatalogProposalChips.area(.routeCorridor(line: [], distanceM: 800, feature: nil)) == .none)
        #expect(CatalogProposalChips.area(.selectedPolygon(feature: CatalogFeatureBinding(layerId: "l", featureId: 0, layerRevision: nil))) == .none)
    }

    /// Open in Catalog plans exactly what the proposal planned: after the user
    /// turned Clip off and chose Cut, and after the selection the proposal's
    /// polygon came from changed, the catalog's plan id is still the
    /// candidate's.
    @Test func appliedProposalReplansToTheCandidatesPlanIdAfterClipAndSelectionChange() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let source = directory.appendingPathComponent("valley.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[-110.85,43.65],[-110.70,43.65],[-110.70,43.80],[-110.85,43.80],[-110.85,43.65]]]}},{"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[-111.5,44.0],[-111.4,44.0],[-111.4,44.1],[-111.5,44.1],[-111.5,44.0]]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let document = MapDocument(); defer { document.close() }
        document.importFile(at: source)
        let layer = try #require(document.state.layers.first?.id)
        let catalog = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: document.engine),
                                         launcher: NotInThisBuildLauncher())
        catalog.interpreter = nil
        // The user's earlier choices, which persist across selections.
        catalog.select("overture.buildings"); await catalog.settle()
        catalog.clip = false; catalog.areaRule = .clip
        await catalog.settle()
        // Map extent: clip and the rule are the candidate's again.
        let (_, extent) = try proposal(document.engine)
        CatalogPlanProposal.apply(extent, to: catalog)
        await catalog.settleInterpretation(); await catalog.settle()
        #expect(catalog.clip && catalog.areaRule == .intersect)
        #expect(catalog.plan?.planId == extent.candidates[0].planId, "\(catalog.planError ?? "no plan")")
        // A polygon proposal for feature 0, then the selection moves to feature 1.
        let feature = #"{"layer_id":"\#(layer)","feature_id":0}"#
        let (_, polygon) = try proposal(document.engine, area: #"{"kind":"selected_polygon","feature":\#(feature)}"#)
        document.state.selectedFeatureLayerID = layer
        document.state.selectedFeatureIDs = [1]
        catalog.clip = false
        CatalogPlanProposal.apply(polygon, to: catalog)
        await catalog.settleInterpretation(); await catalog.settle()
        #expect(catalog.areaKind == polygon.areaRequest, "the proposal's feature, not the current selection")
        #expect(catalog.interpretation?.unresolved.isEmpty == true)
        #expect(catalog.plan?.planId == polygon.candidates[0].planId, "\(catalog.planError ?? "no plan")")
        let (_, district) = try proposal(document.engine, text: "Get building outlines for this district",
                                         area: #"{"kind":"selected_polygon","feature":\#(feature)}"#)
        let candidate = try #require(district.candidates.first)
        #expect(candidate.summary.contains("256 MiB"))
        CatalogPlanProposal.apply(district, to: catalog)
        await catalog.settleInterpretation(); await catalog.settle()
        #expect(catalog.plan?.planId == candidate.planId)
        #expect(catalog.plan?.serviceOptions?.overture == CatalogOvertureOptions(fields: ["id", "geometry"], split: true))
        catalog.select("overture.places")
        await catalog.settle()
        #expect(catalog.overture == nil && catalog.plan?.serviceOptions?.overture == nil)
        // The import's own job aside, applying starts none.
        #expect(!document.engine.jobList().contains { $0.operationId?.hasPrefix("catalog.") == true })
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
