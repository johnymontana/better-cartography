// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@MainActor
struct MapWorkflowReviewTests {
    private func suggestion(_ engine: Engine, goal: String, dataset: String) throws -> MapWorkflowReview {
        let request = JSONValue.object(["text": .string(goal), "area": .object(["kind": .string("map_extent")]),
                                        "dataset_ids": .array([.string(dataset)])])
        let json = try engine.catalogPropose(requestJson: request.jsonText)
        let answer = Outcome.success(revision: engine.revision(), result: try JSONValue.parse(json), summary: "Suggested")
        let run = UUID()
        let call = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "catalog.proposal.get",
                                       arguments: .object([:]), expectedRevision: nil, outcome: answer)
        let summary = AgentRunSummary(goal: goal, stage: .completed, toolCompletions: [call],
            message: "", finalRevision: engine.revision(), catalogPlan: .init(operationID: call.operationID,
                arguments: call.arguments, outcome: call.outcome), userEventID: 1)
        return try #require(MapWorkflowReview(summary: summary, runID: run, documentID: engine.documentId(),
                                              incarnation: UUID(), conversationID: UUID()))
    }

    @Test func revisedTerrainBudgetEndsOnlyTheMatchingSuggestion() throws {
        let engine = Engine()
        _ = try engine.setCrs(crs: "EPSG:4326")
        try engine.setViewExtent(extent: .init(minX: 7.52, minY: 46.10, maxX: 7.62, maxY: 46.22))
        let dataset = "aws.terrain-tiles"
        let original = try suggestion(engine, goal: "Get AWS terrain tiles for this map", dataset: dataset)
        let proposal = try #require(original.catalogProposalID)
        let request = try CatalogJSON.encodeText(CatalogPlanRequest(datasetId: dataset, area: .mapExtent))
        let exact = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: engine.catalogPlan(requestJson: request))
        let revised = try CatalogJSON.decode(CatalogAcquisitionPlan.self,
            from: engine.catalogTerrainPlan(requestJson: request, maxDownloadBytes: 33_554_432))
        #expect(revised.acquirable && revised.planId != exact.planId)
        let unrelated = try CatalogJSON.decode(CatalogAcquisitionPlan.self,
            from: engine.catalogTerrainPlan(requestJson: CatalogJSON.encodeText(
                CatalogPlanRequest(datasetId: "copernicus.glo-30", area: .mapExtent)), maxDownloadBytes: 33_554_432))
        #expect(unrelated.acquirable)
        var flow = original
        flow.added(proposalID: "other", plan: revised, jobID: "wrong-proposal")
        flow.added(proposalID: proposal, plan: unrelated, jobID: "other-source")
        flow.added(proposalID: proposal, plan: revised, jobID: "")
        #expect(flow == original)
        flow.added(proposalID: proposal, plan: revised, jobID: "revised")
        #expect(flow.phase == .blocked && flow.reason?.contains("Check the Add job in Catalog") == true)
        #expect(flow.acquisitionJobID == nil && flow.planID == nil && flow.layers.isEmpty)
        flow.added(proposalID: proposal, plan: exact, jobID: "late")
        #expect(flow.phase == .blocked && flow.acquisitionJobID == nil)

        var matching = original
        matching.added(proposalID: proposal, plan: exact, jobID: "exact")
        matching.added(proposalID: proposal, plan: revised, jobID: "revised")
        #expect(matching.phase == .adding && matching.acquisitionJobID == "exact")
        #expect(matching.planID == exact.planId && engine.jobList().isEmpty)
    }

    @Test func reopenedStepsStayOutOfUserPrompts() {
        let conversation = UUID(), run = UUID()
        let goal = ConversationEvent(conversationID: conversation, runID: run, kind: .goalSet, text: "Prepare the next step")
        let marker = ConversationEvent(conversationID: conversation, runID: run, kind: .runStarted, text: "Fresh review")
        let step = ConversationEvent(conversationID: conversation, runID: run, kind: .workflowStep, text: "Review the map")
        #expect(AgentChatModel.historyRows([goal]).first?.kind == .user)
        #expect(!AgentChatModel.historyRows([marker, goal]).contains { $0.kind == .user })
        let rows = AgentChatModel.historyRows([goal, step])
        #expect(rows.count == 1)
        #expect(rows.first?.kind == .status && rows.first?.text == "Review the map")
    }

    @Test func unrelatedJobAndMissingLayerCannotAdvanceACatalogPlan() throws {
        let engine = Engine()
        _ = try engine.setCrs(crs: "EPSG:4326")
        try engine.setViewExtent(extent: .init(minX: 10, minY: 50, maxX: 10.2, maxY: 50.1))
        try engine.setCatalogFixtureBaseUrl(url: "http://127.0.0.1:1")
        var flow = try suggestion(engine, goal: "Get fixture places", dataset: "fixture.places")
        let candidate = try #require(flow.candidates.first)
        let proposal = try #require(flow.catalogProposalID)
        let request = CatalogPlanRequest(datasetId: candidate.datasetID, area: .mapExtent)
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self,
            from: engine.catalogPlan(requestJson: CatalogJSON.encodeText(request)))
        #expect(plan.planId == candidate.planID && plan.transfer?.checkpointBudget != nil)
        var changed = plan
        changed.planId = "changed"
        changed.transfer?.checkpointBudget = nil
        flow.added(proposalID: proposal, plan: changed, jobID: "other")
        #expect(flow.phase == .suggested && flow.acquisitionTransfer == nil)
        flow.added(proposalID: proposal, plan: plan, jobID: "add")
        changed.planId = candidate.planID
        flow.added(proposalID: proposal, plan: changed, jobID: "other")
        #expect(flow.acquisitionJobID == "add" && flow.acquisitionTransfer == plan.transfer)
        func job(_ id: String) -> JobRecord {
            .init(id: id, kind: .import, operationId: "catalog.acquisition.run", idempotencyKey: candidate.planID,
                label: "Added", state: .completed, cancelRequested: false, progress: nil, outputs: [],
                resultJson: #"{"layer_id":"00000000-0000-0000-0000-000000000001"}"#, diagnostic: nil, recoveryDirectory: nil)
        }
        flow.acquired(job("other"), engine: engine)
        #expect(flow.phase == .adding && flow.layers.isEmpty)
        flow.acquired(job("add"), engine: engine)
        #expect(flow.phase == .blocked && flow.layers.isEmpty)
        #expect(engine.jobList().isEmpty)
    }

    @Test func generatedProseAndUndeliveredPreviewCannotSupplyReview() throws {
        let run = UUID()
        let key = OperationKey(runID: run, index: 1)
        let prose = AgentRunSummary(goal: "Design", stage: .completed, toolCompletions: [],
            message: "", finalRevision: 8, finishSummary: "Applied the style and approved export.", userEventID: 2)
        #expect(MapWorkflowReview(summary: prose, runID: run, documentID: "map", incarnation: UUID(),
                                  conversationID: UUID()) == nil)
        let huge = String(repeating: "x", count: ResultDelivery.resultLimit + 1)
        let answer = Outcome.success(revision: 8, result: .object([
            "operation_id": .string("p"), "title": .string("Review"), "base_revision": .integer(8),
            "document_id": .string("map"), "state": .string("previewing"), "rationale": .string("Compare."),
            "before_png_base64": .string(huge), "after_png_base64": .string(huge),
            "steps": .array([.object(["operation": .string("layer.opacity.set"), "layer_id": .string("layer"),
                                       "path": .string("/layers/layer"), "before": .integer(1), "after": .number(0.5)])])
        ]), summary: "")
        let delivery = ResultDelivery(outcome: answer)
        #expect(delivery.status == .refused)
        let call = AgentToolCompletion(key: key, operationID: "agent.proposal.begin", arguments: .object([:]),
                                       expectedRevision: 8, outcome: answer)
        let summary = AgentRunSummary(goal: "Design", stage: .completed, toolCompletions: [call],
            message: "", finalRevision: 8, resultDeliveries: [key: delivery],
            stagedProposal: .init(operationID: call.operationID, arguments: call.arguments, outcome: call.outcome),
            userEventID: 2)
        var flow = try #require(MapWorkflowReview(summary: summary, runID: run, documentID: "map",
                                                incarnation: UUID(), conversationID: UUID()))
        flow.reviewed()
        flow.begin(.png(revision: 8, path: "/no-permission.png"))
        #expect(flow.phase == .waitingForApply)
        #expect(summary.presentationObservedKeys.isEmpty && flow.exportJobID == nil)
        flow.cancel()
        flow.applied(proposalID: "p", run: run, updatedRevision: 9)
        #expect(flow.phase == .cancelled)
    }
}

extension MapWorkflowReviewTests {
    private func appliedReview() throws -> MapWorkflowReview {
        let plan = MapWorkflowPlan(origin: .init(documentID: "map", incarnation: UUID(),
            conversationID: UUID(), originalEventID: 8, revision: 3), target: .rasterMap,
            request: .init(humanRequest: "Make a visitor PNG without terrain"), bindings: [.layers(["river"])],
            manifest: try CapabilityManifest(json: Engine().capabilitiesJson()), scope: .full)
        var review = try #require(MapWorkflowReview(plan: plan))
        let run = UUID()
        let step = WorkflowRunStep.design(revision: 3)
        review.begin(step)
        review.bind(run: run)
        let outcome = Outcome.success(revision: 3, result: try JSONValue.parse(
            #"{"document_id":"map","operation_id":"p","title":"River","base_revision":3,"state":"previewing","rationale":"Compare","steps":[{"operation":"layer.opacity.set","path":"/layers/river","layer_id":"river","before":1,"after":0.7}]}"#), summary: "")
        let call = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "agent.proposal.begin",
                                      arguments: .object([:]), expectedRevision: 3, outcome: outcome)
        let summary = AgentRunSummary(goal: "Design", stage: .completed, toolCompletions: [call], message: "",
            finalRevision: 3, stagedProposal: .init(operationID: call.operationID, arguments: call.arguments, outcome: outcome))
        review.ended(summary, run: run, step: step, approved: nil)
        review.applied(proposalID: "p", run: run, updatedRevision: 4)
        review.reviewed()
        try #require(review.phase == .reviewed)
        return review
    }

    @Test func titleNeedsNewProofAndChangedAreaNeedsCoverageWithoutOverwritingManualLabels() throws {
        var review = try appliedReview()
        let old = WorkflowInputs(documentID: "map", revision: 4, area: "view", sources: "river", design: "before")
        let reopened = UUID()
        review.changeTitle("River trail")
        #expect(review.needsCheck && review.phase == .applied)
        #expect(review.checkpoint(at: 4).contains("Recheck"))
        review.revalidate(previous: old, current: old, incarnation: reopened, hasLiveProposal: false)
        #expect(!review.needsCheck && review.phase == .applied && review.layers == ["river"])
        #expect(review.origin.incarnation == reopened && review.origin.originalEventID == 8)
        review.reviewed()
        var changed = review
        let smaller = WorkflowInputs(documentID: "map", revision: 5, area: "new", sources: "river", design: "before")
        changed.revalidate(previous: old, current: smaller, incarnation: reopened, hasLiveProposal: false)
        #expect(changed.phase == .coverage && changed.layers == ["river"])
        #expect(changed.checkpoint(at: 5).contains("coverage"))
        let manual = WorkflowInputs(documentID: "map", revision: 5, area: "view", sources: "river", design: "manual")
        var edit = review
        edit.revalidate(previous: old, current: manual, incarnation: reopened, hasLiveProposal: false)
        #expect(edit.phase == .currentDesign)
        #expect(edit.checkpoint(at: 5).contains("manual edits"))
        #expect(edit.needsRecheck(at: 6))
        edit.keepCurrentDesign()
        #expect(edit.phase == .applied && edit.designProposalID == nil)
        for lost in [
            WorkflowInputs(documentID: "other", revision: 4, area: "view", sources: "river", design: "before"),
            WorkflowInputs(documentID: "map", revision: 5, area: "view", sources: "changed", design: "before"),
            WorkflowInputs(documentID: "map", revision: 2, area: "view", sources: "river", design: "before")
        ] {
            var invalid = review
            invalid.revalidate(previous: old, current: lost, incarnation: reopened, hasLiveProposal: false)
            #expect(invalid.phase == .blocked)
        }
    }

    @Test func stopSettlesTheExactExportAndNeverSavesPathOrApproval() throws {
        var review = try appliedReview()
        let run = UUID()
        let key = OperationKey(runID: run, index: 4)
        let path = "/private/sensitive.png"
        review.begin(.png(revision: 4, path: path))
        review.bind(run: run)
        review.trackExport(.init(key: key, operationID: "export.raster.run", arguments: .object(["path": .string(path)]),
            expectedRevision: 4, outcome: .needsApproval(approvalID: "private-grant", effect: "file", scope: path)))
        let checkpoint = WorkflowCheckpoint(version: 1, review: review, scope: "full", inputs: nil)
        let data = try JSONEncoder().encode(checkpoint)
        let json = String(decoding: data, as: UTF8.self)
        #expect(!json.contains("sensitive.png") && !json.contains("private-grant"))
        #expect(try JSONDecoder().decode(WorkflowCheckpoint.self, from: data) == checkpoint)
        review.requestStop()
        func job(_ state: JobState, _ published: Bool, key: OperationKey) -> JobRecord {
            .init(id: "export", kind: .export, operationId: "export.raster.run", idempotencyKey: key.description,
                  label: "PNG", state: state, cancelRequested: true, progress: nil,
                  outputs: [.init(path: path, published: published)], resultJson: nil,
                  diagnostic: nil, recoveryDirectory: nil)
        }
        review.observeExport(job(.completed, true, key: .init(runID: UUID(), index: 4)))
        #expect(review.phase == .exporting && review.exportJobID == nil)
        var early = review
        early.observeExport(job(.cancelled, false, key: key))
        #expect(early.phase == .cancelled)
        var unknown = review
        unknown.settleExport(nil)
        #expect(unknown.phase == .blocked && unknown.publicationUnknown)
        review.observeExport(job(.completed, true, key: key))
        review.observeExport(job(.cancelled, false, key: key))
        #expect(review.phase == .exported && review.exportJobID == "export")
    }
}

extension MapWorkflowReviewTests {
    @Test func recheckingReadsManualLabelsAndUndoWithoutWriting() throws {
        let url = FileManager.default.temporaryDirectory.appending(path: "workflow-label-\(UUID()).geojson")
        defer { try? FileManager.default.removeItem(at: url) }
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[10,20]}}]}"#
            .write(to: url, atomically: true, encoding: .utf8)
        let engine = Engine()
        let layer = try engine.importVector(path: url.path, name: "River").id
        let feature = try #require(engine.queryTable(layerId: layer,
            query: TableQuery(offset: 0, limit: 1, sort: nil, filter: nil)).rows.first).featureId
        let before = try WorkflowInputs.read(engine, layers: [layer])
        _ = try engine.setLabelOverride(layerId: layer, featureId: feature,
            labelOverride: LabelOverride(position: MapPoint(x: 20, y: 20), rotationDeg: nil, hidden: false, text: "My label"))
        let manual = try WorkflowInputs.read(engine, layers: [layer])
        #expect(manual.sources == before.sources && manual.design != before.design)
        #expect(try engine.labelOverrides(layerId: layer).first?.labelOverride.text == "My label")
        #expect(try engine.undo() != nil)
        let undone = try WorkflowInputs.read(engine, layers: [layer])
        #expect(undone.sources == before.sources && undone.design == before.design)
        #expect(undone.revision > manual.revision)
        #expect(try engine.undo() != nil)
        #expect(throws: (any Error).self) { try WorkflowInputs.read(engine, layers: [layer]) }
    }
}

extension MapWorkflowReviewTests {
    @Test func trustedDataNeedsAGroundedArea() throws {
        let request = try #require(WorkflowData.Request("Get trails and elevation for this valley"))
        #expect(request.roles == [.trails, .elevation] && request.area == .view)
        #expect(WorkflowData.Request("Get elevation for the selected polygon")?.area == .polygon)
        #expect(WorkflowData.Request("Get trails near Springfield")?.area == .clarify)
        #expect(WorkflowData.Request("Get elevation for this valley in Atlantis")?.area == .clarify)
        #expect(WorkflowData.Request("Get trails")?.area == .clarify)
        #expect(WorkflowData.Request("Rename the layer “Get trails for this map”") == nil)
        #expect(WorkflowData.Request("Explain where to get trails") == nil)
        #expect(WorkflowData.Request("In my sources, find trails") == nil)
        #expect(WorkflowData.Request("Get trails in my sources") == nil)
        #expect(WorkflowData.Request("Get elevation for the interrupted download status") == nil)
        #expect(WorkflowData.Request(request.confirmedGoal)?.roles == request.roles)
    }

    @Test func frozenSourcesMustMatchAreaRoleAndReportedCoverage() throws {
        var source = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: LayerSourceTextTests.reportJSON).snapshot
        let data = WorkflowData(requested: [.trails, .elevation], revision: 1,
                                area: source.requestedArea.kind, crs: source.requestedArea.sourceCrs)
        #expect(!data.accepts(source, role: .trails))
        source.datasetId = "overture.transportation"
        #expect(data.accepts(source, role: .trails))
        #expect(!data.accepts(source, role: .elevation))
        source.completeness = .partial(missing: "Northern edge")
        #expect(!data.accepts(source, role: .trails))
        source.completeness = .unknown(reason: "No coverage check")
        #expect(!data.accepts(source, role: .trails))
        source.completeness = .complete
        source.requestedArea.sourceExtent.minX -= 1
        #expect(!data.accepts(source, role: .trails))
        #expect(data.bindings.isEmpty)
    }

    @Test func partialPlanRequiresTheChosenAddAndKeepsUnmatchedRoles() throws {
        let engine = Engine()
        _ = try engine.setCrs(crs: "EPSG:4326")
        try engine.setViewExtent(extent: .init(minX: -110.8, minY: 43.7, maxX: -110.7, maxY: 43.8))
        let goal = "Get trails and elevation for this valley"
        let json = try engine.catalogPropose(requestJson:
            #"{"text":"\#(goal)","area":{"kind":"map_extent"}}"#)
        let proposal = try CatalogJSON.decode(CatalogProposalValue.self, from: json)
        let candidate = try #require(proposal.candidates.first { $0.datasetId == "overture.transportation" })
        #expect(proposal.unmatched.contains("valley"))
        #expect(proposal.candidates.contains { WorkflowData.role(for: $0.datasetId) == .elevation })
        let dataset = try CatalogJSON.decode(CatalogDatasetDescriptor.self, from: engine.catalogDescribe(datasetId: candidate.datasetId))
        let comparison = CatalogText.comparison(dataset, area: proposal.area.bounds)
        let date = try #require(dataset.release.date)
        #expect(comparison.contains("Global") && comparison.contains(date))
        let run = UUID()
        let answer = Outcome.success(revision: engine.revision(), result: try JSONValue.parse(json), summary: "Suggested")
        let call = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "catalog.proposal.get",
                                       arguments: .object([:]), expectedRevision: engine.revision(), outcome: answer)
        let summary = AgentRunSummary(goal: goal, stage: .completed, toolCompletions: [call],
            message: "", finalRevision: engine.revision(), catalogPlan: .init(operationID: call.operationID,
                arguments: call.arguments, outcome: call.outcome), userEventID: 1)
        let area = proposal.area
        let data = WorkflowData(requested: [.trails, .elevation], revision: engine.revision(),
            area: .currentView(extent: area.sourceExtent), crs: area.sourceCrs,
            bindings: [.init(role: .elevation, layerID: "existing", jobID: nil, planID: nil)])
        var flow = try #require(MapWorkflowReview(summary: summary, runID: run, documentID: engine.documentId(),
                                                incarnation: UUID(), conversationID: UUID(), data: data))
        #expect(flow.phase == .suggested && flow.data?.missing == [.trails])
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self,
            from: engine.catalogPlan(requestJson: CatalogJSON.encodeText(candidate.planRequest)))
        #expect(plan.planId == candidate.planId && plan.acquirable && plan.blockers.isEmpty)
        var other = plan
        other.area.sourceExtent.minY -= 1
        flow.added(proposalID: proposal.proposalId, plan: other, jobID: "other-area")
        #expect(flow.phase == .suggested)
        var declined = flow
        declined.block("Declined")
        declined.added(proposalID: proposal.proposalId, plan: plan, jobID: "other")
        #expect(declined.phase == .blocked && declined.acquisitionJobID == nil)
        flow.added(proposalID: proposal.proposalId, plan: plan, jobID: "chosen")
        #expect(flow.phase == .adding && flow.layers == ["existing"])
        func failed(_ id: String) -> JobRecord {
            .init(id: id, kind: .import, operationId: "catalog.acquisition.run", idempotencyKey: candidate.planId,
                label: "Unavailable", state: .failed, cancelRequested: false, progress: nil, outputs: [],
                resultJson: nil, diagnostic: nil, recoveryDirectory: nil)
        }
        flow.acquired(failed("unrelated"), engine: engine)
        #expect(flow.phase == .adding)
        flow.acquired(failed("chosen"), engine: engine)
        #expect(flow.phase == .blocked && flow.data?.missing == [.trails])
        #expect(engine.jobList().isEmpty)
    }
}
