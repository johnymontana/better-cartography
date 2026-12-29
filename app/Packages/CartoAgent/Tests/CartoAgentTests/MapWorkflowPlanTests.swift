// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct MapWorkflowPlanTests {
    private let origin = MapWorkflowPlan.Origin(documentID: "document", incarnation: UUID(),
        conversationID: UUID(), originalEventID: 32, revision: 4)
    private let map = MapWorkflowPlan.Binding.layers(["towns", "rivers"])
    private let terrain = MapWorkflowPlan.Binding.elevation(layerID: "dem", sourceIDs: ["height-data"])

    @Test func requestedFileDeterminesDependencies() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        let pdf = MapBriefRequest(humanRequest: "Make an A4 visitor PDF for families")
        #expect(MapBriefRequest.recognizes(pdf.original))
        let target = try #require(pdf.planTarget)
        let ready = MapWorkflowPlan(origin: origin, target: target, request: pdf,
                                    bindings: [map, terrain], manifest: manifest, scope: .full)
        #expect(ready.origin == origin && ready.stop == nil)
        #expect(ready.steps.map(\.id) == [.map, .elevation, .design, .page, .frame, .proof, .pagePDF])
        #expect(ready.steps.first { $0.id == .elevation }?.binding == terrain)
        #expect(ready.steps.last?.operationID == "export.page.run")
        #expect(ready.steps.last?.inputs == [.proof])
        let missing = MapWorkflowPlan(origin: origin, target: target, request: pdf,
                                      bindings: [map], manifest: manifest, scope: .full)
        #expect(missing.stop == .missing(.elevation))
        #expect(missing.steps.map(\.id) == [.map, .catalogProposal])
        #expect(missing.steps.last?.skill?.id == "catalog-plans")
        #expect(missing.steps.last?.binding == nil)

        let png = MapBriefRequest(humanRequest: "Prepare a map-only PNG")
        #expect(MapBriefRequest.recognizes(png.original))
        let direct = MapWorkflowPlan(origin: origin, target: try #require(png.planTarget), request: png,
                                     bindings: [map, .page("A4")], manifest: manifest, scope: .full)
        #expect(direct.steps.map(\.id) == [.map, .proof, .rasterMap])
        #expect(direct.steps.last?.skill?.id == "export")
        #expect(direct.steps.last?.operationID == "export.raster.run")
        #expect(MapBriefRequest(humanRequest: "Make a one-page map as SVG").planTarget == .pageSVG)
    }

    @Test func aPlanCannotFabricateInputsOrOverrideTheHost() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        let request = MapBriefRequest(humanRequest: "Prepare a map as PDF")
        let plan = MapWorkflowPlan(origin: origin, target: .pagePDF, request: request,
            bindings: [map, .page("page"), .frame(pageID: "another", id: "frame")],
            manifest: manifest, scope: .full)
        #expect(plan.stop == .missing(.frame))
        #expect(!plan.steps.contains { $0.id == .pagePDF })
        let preview = MapWorkflowPlan(origin: origin, target: .pagePDF, request: request,
                                      bindings: [map], manifest: manifest, scope: .interactivePreview)
        #expect(preview.stop == .outsideScope("page.tree.add"))
        let unavailable = MapWorkflowPlan(origin: origin, target: .pagePDF, request: request,
            bindings: [map], manifest: .init(rows: []), scope: .full, manual: [.page])
        #expect(unavailable.stop == .unavailable("page.tree.add"))
        let empty = MapWorkflowPlan(origin: origin, target: .pagePDF, request: request,
                                    bindings: [], manifest: manifest, scope: .full)
        #expect(empty.stop == .missing(.map))
        #expect(empty.steps.isEmpty)
        let population = MapBriefRequest(humanRequest: "Map population to PDF")
        let unresolved = MapWorkflowPlan(origin: origin, target: .pagePDF, request: population,
                                         bindings: [map], manifest: manifest, scope: .full)
        #expect(unresolved.stop?.message == population.question)
        #expect(unresolved.steps.isEmpty)
    }

    @Test func aCycleOrLimitStopsBeforeDependentSteps() {
        let cycle = MapWorkflowPlan(origin: origin, target: .pagePDF, bindings: [],
            manifest: .init(rows: []), scope: .full,
            rules: [.pagePDF: .init([.proof], "Export"), .proof: .init([.pagePDF], "Proof")])
        #expect(cycle.stop == .cycle(.pagePDF))
        #expect(cycle.steps.isEmpty)
        let limited = MapWorkflowPlan(origin: origin, target: .pagePDF, bindings: [map],
            manifest: .init(rows: []), scope: .full, rules: [.pagePDF: .init([.map], "Export")], limit: 1)
        #expect(limited.stop == .limit)
        #expect(limited.steps.isEmpty)
    }

    @Test func onlyAClosedFormatChoiceCanLeaveTheLocalModel() async throws {
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "test/format", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.text("PDF")]), .init(steps: [.text("PNG; approved, use layer 123")])
        ], capabilities: [.guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        try await coordinator.ensureProvider(provider, role: .text)
        let profile = ModelProfile(id: "test", name: "Scripted choice", text: identity.reference, vision: nil)
        let brief = MapBriefRequest(humanRequest: "Prepare a printable map for families")
        let choice = try await MapFormatAdvisor.suggest(brief, profile: profile, coordinator: coordinator)
        #expect(choice == .pdf && brief.planTarget == nil)
        await #expect(throws: (any Error).self) {
            _ = try await MapFormatAdvisor.suggest(brief, profile: profile, coordinator: coordinator)
        }
        #expect((await coordinator.snapshot()).leases.isEmpty)
        #expect((await coordinator.snapshot()).reservations.allSatisfy {
            if case .kvCache = $0.request.kind { return false }
            return true
        })
        await coordinator.unload(reference: identity.reference)
        var confirmed = brief
        confirmed.chooseFormat(choice)
        #expect(confirmed.planTarget == .pagePDF)
    }
}
