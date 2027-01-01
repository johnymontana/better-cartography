// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor @Suite(.serialized)
struct StudioActivityTests {
    private func record(_ id: String, _ state: JobState, network: Bool = false) -> JobRecord {
        JobRecord(id: id, kind: network ? .import : .terrain,
                  operationId: network ? "catalog.acquisition.run" : "terrain.contours",
                  idempotencyKey: nil, label: network ? "Adding Places" : "Contours",
                  state: state, cancelRequested: state == .cancelling,
                  progress: JobProgress(stage: network ? "download" : "compute", done: 30, total: network ? nil : 120),
                  outputs: [], resultJson: nil, diagnostic: nil, recoveryDirectory: nil)
    }

    @Test func concurrentAndLateResults() throws {
        let map = MapDocument()
        defer { map.close() }
        let jobs = map.studioActivity
        jobs.receive(record("a", .running), sequence: 2)
        jobs.receive(record("b", .running, network: true), sequence: 3)
        #expect(jobs.active.map(\.id) == ["a", "b"])
        #expect(jobs.active.first?.fraction == 0.25)
        #expect(jobs.active.last?.fraction == nil)
        jobs.receive(record("b", .cancelling, network: true), sequence: 5)
        jobs.receive(record("b", .running, network: true), sequence: 4)
        #expect(jobs.active.last?.canStop == false)
        #expect(jobs.active.last?.detail.contains("nothing") == false)
        jobs.receive(record("b", .completed, network: true), sequence: 6)
        jobs.receive(record("b", .running, network: true), sequence: 7)
        #expect(jobs.recent.first?.detail == "Added to the map")
        #expect(jobs.active.map(\.id) == ["a"])
        jobs.receive(record("a", .unknownEffect), sequence: 8)
        #expect(jobs.active.isEmpty)
        #expect(jobs.recent.first?.needsReview == true)
        #expect(jobs.recent.first?.canStop == false)
    }

    @Test func coalescedSnapshotRetiresOnlyTheEvictedJob() throws {
        let map = MapDocument()
        defer { map.close() }
        let jobs = map.studioActivity
        let request = CatalogPlanRequest(datasetId: CatalogLookoutInventory.datasetID, area: .mapExtent)
        let json = try map.engine.catalogPlan(requestJson: CatalogJSON.encodeText(request))
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: json)
        map.catalogJobs.remember(id: "lost", offer: .init(plan: plan, raster: false, attributionRequired: nil, fees: nil))
        jobs.remember(.source("a"), for: "lost")
        jobs.remember(.source("b"), for: "other")
        func snapshot(_ sequence: UInt64, _ records: [JobRecord]) -> JobAdmissionSnapshot {
            .init(registryId: "first", sequence: sequence, closed: false,
                  jobs: records.map { .init(job: $0, held: false) })
        }
        let other = record("other", .running)
        let first = snapshot(4, [other, record("lost", .cancelling, network: true)])
        jobs.reconcile(first)
        jobs.reconcile(snapshot(3, []))
        #expect(map.catalogJobs.live?.id == "lost")

        // Same retention class as the missed import, all completed between reads.
        let newer = (0..<64).map { record("done-\($0)", .completed, network: true) }
        jobs.reconcile(snapshot(200, [other] + newer))
        jobs.reconcile(first)
        #expect(jobs.active.map(\.id) == ["other"])
        #expect(jobs.review(for: "lost") == nil)
        #expect(jobs.review(for: "other") != nil)
        #expect(map.catalogJobs.live == nil)
        #expect(map.catalogJobs.last?.id == "done-63")
        #expect(map.catalogJobs.terminalStates["lost"] == .unknownEffect)
        #expect(map.catalogJobs.transfers["lost"] == nil)
        #expect(map.catalogJobs.notice(for: plan)?.contains("Unknown transfer outcome") == true)
    }

    @Test func replacementRegistryCannotDetermineThePriorOutcome() {
        let map = MapDocument()
        defer { map.close() }
        let jobs = map.studioActivity
        let entry = JobAdmissionEntry(job: record("old", .running, network: true), held: false)
        jobs.reconcile(.init(registryId: "first", sequence: 1, closed: false, jobs: [entry]))
        jobs.reconcile(.init(registryId: "second", sequence: 99, closed: false, jobs: []))
        #expect(jobs.active.isEmpty && jobs.recent.isEmpty)
        #expect(map.catalogJobs.terminalStates["old"] == nil)
        #expect(map.catalogJobs.live == nil && map.catalogJobs.last == nil)
    }

    @Test func lateStopPartialRolesAndPublishedOutputRemainVisible() {
        var transfer = record("transfer", .completed, network: true)
        let owner = UUID()
        let late = StudioJob(transfer, owner: owner, stopSent: true)
        #expect(late.needsReview && late.detail.contains("Stop arrived too late"))
        #expect(late.state == .completed)
        transfer.operationId = "catalog.recipe.run"
        transfer.resultJson = #"{"partial":true,"group_name":"Roads","roles":[{"role":"water","status":"missing","duplicate_ids":[]}]}"#
        let partial = StudioJob(transfer, owner: owner)
        #expect(partial.needsReview && partial.detail.contains("water (missing)"))
        transfer.operationId = "terrain.offline.run"
        transfer.resultJson = nil
        #expect(StudioJob(transfer, owner: owner).network)
        var output = record("output", .unknownEffect)
        output.kind = .export
        output.outputs = [.init(path: "map.pdf", published: true), .init(path: "draft.tmp", published: false)]
        output.recoveryDirectory = "recovery"
        let job = StudioJob(output, owner: owner)
        #expect(job.published == ["map.pdf"])
        #expect(job.recoveryDirectory == "recovery")
    }

    @Test func catalogActivityUsesTheSourceOfTheExactJob() throws {
        let map = MapDocument()
        defer { map.close() }
        let request = CatalogPlanRequest(datasetId: "gebco.2026-surface-tid", area: CatalogGebco.solent)
        let json = try map.engine.catalogPlan(requestJson: CatalogJSON.encodeText(request))
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: json)
        let jobs = map.studioActivity
        map.catalogJobs.rememberLaunch("solent", plan: plan)
        jobs.receive(record("remote", .running, network: true), sequence: 1)
        jobs.receive(record("solent", .running, network: true), sequence: 2)
        let remote = try #require(jobs.active.first { $0.id == "remote" })
        let local = try #require(jobs.active.first { $0.id == "solent" })
        #expect(remote.network && remote.category == "Network")
        #expect(local.catalogJob && !local.network && local.category == "Offline")
        #expect(local.detail == "Reading bundled cells" && local.fraction == nil)
        jobs.receive(record("solent", .failed, network: true), sequence: 3)
        #expect(jobs.recent.first?.detail.hasPrefix("Import failed") == true)
        #expect(!jobs.stop(local))

        var restored = record("pbf", .completed, network: true)
        restored.resultJson = #"{"snapshot":{"dataset_id":"osm-local.trails","provider_id":"osm-local","plan_id":"verified"}}"#
        jobs.receive(restored, sequence: 4)
        let receipt = try #require(jobs.recent.first)
        #expect(receipt.id == "pbf" && receipt.category == "Local files")
        #expect(receipt.catalogJob && !receipt.network && receipt.detail == "Added to the map")
    }

    @Test func savedBasemapActivityRequiresEveryIncludedRoleToBeLocal() throws {
        let map = MapDocument()
        defer { map.close() }
        _ = try map.engine.setCrs(crs: "EPSG:4326")
        try map.engine.setViewExtent(extent: ViewExtent(minX: -110.85, minY: 43.65, maxX: -110.65, maxY: 43.85))
        let json = try map.engine.catalogRecipePlan(
            requestJson: #"{"recipe_id":"world-reference","area":{"kind":"map_extent"}}"#)
        var plan = try CatalogJSON.decode(CatalogRecipePlan.self, from: json)
        let jobs = map.studioActivity
        for index in plan.roles.indices {
            let input = try #require(plan.roles[index].plan)
            plan.roles[index].plan = nil
            if plan.roles[index].required {
                plan.roles[index].local = .init(layerId: "saved-\(index)", planId: input.planId, offline: true)
            } else {
                plan.roles[index].choice = .init(kind: "omit")
            }
            if index == 0 { map.catalogJobs.rememberRecipeLaunch("mixed", plan: plan) }
        }
        map.catalogJobs.rememberRecipeLaunch("saved", plan: plan)
        #expect(map.catalogJobs.source(for: record("saved", .running, network: true)) == .network)
        var mixed = record("mixed", .running, network: true)
        mixed.operationId = NetworkJobPresentation.recipeOperationID
        jobs.receive(mixed, sequence: 1)
        #expect(jobs.active.first?.network == true)
        var saved = record("saved", .running, network: true)
        saved.operationId = NetworkJobPresentation.recipeOperationID
        saved.progress = JobProgress(stage: "add_group", done: 0, total: 1)
        jobs.receive(saved, sequence: 2)
        let grouped = try #require(jobs.active.first { $0.id == saved.id })
        #expect(grouped.category == "Saved layers" && grouped.catalogJob && !grouped.network)
        #expect(grouped.detail == "Adding group to the map" && grouped.fraction == nil)
        saved.state = .failed
        jobs.receive(saved, sequence: 3)
        #expect(jobs.recent.first?.detail.contains("saved layers") == true)
        #expect(!jobs.stop(grouped))
    }

    @Test func retiredActionsCannotStopAnotherJob() {
        let map = MapDocument()
        let other = MapDocument()
        defer { map.close(); other.close() }
        let jobs = map.studioActivity
        jobs.receive(record("a", .queued), sequence: 1)
        guard let old = jobs.active.first else { Issue.record("Missing job"); return }
        jobs.receive(record("a", .cancelled), sequence: 2)
        jobs.receive(record("b", .running), sequence: 3)
        other.studioActivity.receive(record("a", .running), sequence: 1)
        #expect(!jobs.stop(old))
        #expect(!other.studioActivity.stop(old))
        jobs.detach()
        #expect(jobs.active.isEmpty && jobs.recent.isEmpty)
        #expect(other.studioActivity.active.first?.canStop == true)
    }
}
