// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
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
