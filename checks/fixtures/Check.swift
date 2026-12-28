import Foundation

// Only JobRecord travels as an actual UniFFI record in the host. The two
// fixtures are serde session records. Project those fields into the Swift
// records that uniffi-bindgen emitted, mirroring carto-ffi/src/jobs.rs.
// This is an offline data contract check. It does not execute the FFI ABI.
private struct SessionRecord: Decodable {
    struct Progress: Decodable {
        let stage: String
        let done: UInt64
        let total: UInt64?
    }
    struct Output: Decodable {
        let path: String
        let published: Bool
    }
    let id: String
    let kind: String
    let operationId: String?
    let idempotencyKey: String?
    let label: String
    let state: String
    let cancelRequested: Bool
    let progress: Progress?
    let outputs: [Output]
    let diagnostic: String?
    let recoveryDirectory: String?

    static func read(_ text: String) throws -> JobRecord {
        let raw = try CatalogJSON.decode(Self.self, from: text)
        precondition(raw.kind == "import")
        let state: JobState
        switch raw.state {
        case "completed": state = .completed
        case "failed": state = .failed
        default: preconditionFailure("Unexpected test job state")
        }
        let decoded = try JSONSerialization.jsonObject(with: Data(text.utf8))
        let result = (decoded as? [String: Any])?["result"]
        let resultText: String?
        if let value = result, !(value is NSNull) {
            resultText = String(decoding: try JSONSerialization.data(withJSONObject: value), as: UTF8.self)
        } else {
            resultText = nil
        }
        return JobRecord(
            id: raw.id, kind: .`import`, operationId: raw.operationId, idempotencyKey: raw.idempotencyKey,
            label: raw.label, state: state, cancelRequested: raw.cancelRequested,
            progress: raw.progress.map { JobProgress(stage: $0.stage, done: $0.done, total: $0.total) },
            outputs: raw.outputs.map { JobOutput(path: $0.path, published: $0.published) },
            resultJson: resultText, diagnostic: raw.diagnostic, recoveryDirectory: raw.recoveryDirectory
        )
    }
}

@main
struct Check {
    static func main() throws {
        precondition(CommandLine.arguments.count == 2, "Provide the directory of Rust JSON fixtures")
        let dir = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
        func fixture(_ name: String) throws -> String {
            try String(contentsOf: dir.appendingPathComponent(name + ".json"), encoding: .utf8)
        }
        func read<T: Decodable>(_ type: T.Type, _ name: String) throws -> T {
            try CatalogJSON.decode(type, from: fixture(name))
        }
        let plan = try read(CatalogAcquisitionPlan.self, "plan")
        let blocked = try read(CatalogAcquisitionPlan.self, "blocked_plan")
        guard let transfer = plan.transfer, let budget = transfer.checkpointBudget else {
            preconditionFailure("Reviewed plan omitted the transfer budget")
        }
        precondition(plan.planId.count == 64 && plan.acquirable && plan.blockers.isEmpty)
        precondition(plan.datasetId == "fixture.places" && plan.providerId == "fixture")
        precondition(plan.credential == CatalogCredentialRef.none && plan.connectionScope == nil)
        precondition(plan.rights?.processing == .allowed && plan.rights?.caching == .allowed)
        precondition(transfer.unit == "file_range" && budget.requests == 4096)
        precondition(budget.bodyBytes == 268435456 && budget.metadataBytes == 8388608)
        precondition(budget.scratchBytes == 536870912 && budget.bufferBytes == 512)
        precondition(budget.approvedChargeCents == 0)
        precondition(plan.estimates.downloadBytes.value == 1230)
        let download = CatalogText.estimate(plan.estimates.downloadBytes, unit: CatalogText.bytes)
        precondition(download.contains(CatalogText.bytes(1230)))
        precondition(plan.estimates.diskBytes.value == nil)
        let disk = CatalogText.estimate(plan.estimates.diskBytes, unit: CatalogText.bytes)
        precondition(disk.hasPrefix("Unknown") && disk.contains(plan.estimates.diskBytes.reason!))
        let planRoundTrip = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: CatalogJSON.encodeText(plan))
        precondition(planRoundTrip == plan)
        precondition(!blocked.acquirable && blocked.datasetId == "overture.land_cover")
        precondition(blocked.planId != plan.planId && blocked.transfer?.unit == "parquet_group")
        precondition(blocked.licence.status == .check && blocked.rights?.processing == .unknown)
        precondition(blocked.blockers.contains { $0.reason.hasPrefix("licence to check") })
        print("PASS  Reviewed plan, unknown estimates, zero approved cost and blocked Land Cover")
        let empty = try read(CatalogTransferStatus.self, "empty")
        let paused = try read(CatalogTransferStatus.self, "paused")
        let refused = try read(CatalogTransferStatus.self, "refused")
        let committed = try read(CatalogTransferStatus.self, "committed")
        let failed = try SessionRecord.read(fixture("failed_job"))
        let job = try SessionRecord.read(fixture("job"))
        let id = plan.planId
        precondition([empty, paused, refused, committed].allSatisfy { $0.planId == id })
        precondition(!empty.canResume && empty.attempt == nil && empty.delivery == nil)
        precondition(empty.pausedJob(for: id) == nil && empty.restartJob(for: id) == nil)
        guard let stop = paused.attempt, let done = committed.attempt else {
            preconditionFailure("Missing transfer attempts")
        }
        precondition(stop.state == "paused" && stop.jobId == failed.id && paused.delivery == nil)
        precondition(paused.canResume && paused.pausedJob(for: id) == failed.id)
        precondition(paused.restartJob(for: id) == failed.id)
        precondition(paused.pausedJob(for: blocked.planId) == nil && paused.restartJob(for: nil) == nil)
        precondition(refused.pausedJob(for: id) == failed.id && refused.delivery == nil)
        let original = try JSONSerialization.jsonObject(with: Data(fixture("paused").utf8)) as! NSDictionary
        let refusedRaw = try JSONSerialization.jsonObject(with: Data(fixture("refused").utf8)) as! NSDictionary
        precondition(original == refusedRaw, "Wrong-job refusal changed the checkpoint")
        precondition(stop.usage.observedBodyBytes == 512 && stop.usage.checkpointBytes == 512)
        precondition(stop.usage.reservedBodyBytes == 1024 && stop.usage.reusedBytes == 0)
        precondition(stop.usage.requests == 3 && stop.usage.finalDiskBytes == nil)
        precondition(!committed.canResume && committed.restartJob(for: id) == nil)
        precondition(done.state == "committed" && done.jobId == job.id && job.id != failed.id)
        let usage = done.usage
        precondition(usage.requests == 6 && usage.observedBodyBytes == 1230)
        precondition(usage.reusedBytes == stop.usage.checkpointBytes && usage.checkpointBytes == 0)
        precondition(usage.stagedBytes == 1230 && usage.reservedBodyBytes == 1742)
        precondition(usage.reservedBodyBytes - usage.observedBodyBytes == 512)
        precondition((usage.finalDiskBytes ?? 0) > 0 && usage.peakBufferBytes == budget.bufferBytes)
        precondition((usage.processPeakBytes ?? 0) > 0)
        precondition((usage.observedWireBytes ?? 0) >= usage.observedBodyBytes && usage.metadataBytes > 0)
        precondition(stop.usage.chargeCents == nil && usage.chargeCents == nil)
        print("PASS  Empty, interrupted, wrong-job refusal, resumed and committed states")
        print("PASS  \(CatalogText.count(usage.requests)) requests, \(CatalogText.bytes(usage.observedBodyBytes)) received, \(CatalogText.bytes(usage.reusedBytes)) reused, provider charge unknown")
        let stages = plan.stages.map { $0.rawValue }
        guard let failedView = NetworkJobPresentation(record: failed, stages: stages),
              let completedView = NetworkJobPresentation(record: job, stages: stages) else {
            preconditionFailure("Acquisition job missing from presentation")
        }
        precondition(failedView.state == .failed && !failedView.canCancel && !failedView.isLive)
        precondition(failedView.detail == failed.diagnostic && failed.resultJson == nil)
        precondition(failed.progress?.stage == "download" && failed.progress?.done == 512)
        precondition(failed.progress?.total == plan.estimates.downloadBytes.value)
        precondition(completedView.state == .completed && !completedView.isLive && !completedView.canCancel)
        precondition(completedView.detail == "Added to the map" && completedView.currentStageIndex == stages.count)
        print("PASS  Job presentation from both serialized terminal records")
        let layer = try read(CatalogLayerSourceReport.self, "layer")
        let result = try CatalogJSON.decode(CompletedResponse.Result.self, from: job.resultJson!)
        precondition(result.snapshot == layer.snapshot && layer.snapshot.planId == id)
        precondition(layer.snapshot.datasetId == plan.datasetId && layer.snapshot.providerId == plan.providerId)
        precondition(layer.snapshot.requestedArea == plan.area && layer.snapshot.release == plan.release)
        precondition(layer.snapshot.deliveredCount == 7 && layer.snapshot.completeness == .complete)
        precondition(layer.snapshot.resolvedAssets.first?.bytes == usage.observedBodyBytes)
        let revision = plan.area.frozenAtRevision + 1
        let role = result.snapshot.datasetId
        func verify(_ status: CatalogTransferStatus, _ planId: String, _ jobId: String,
                    _ roleId: String, _ rev: UInt64, _ seen: Set<String> = []) -> CatalogTransferStatus.Delivery? {
            status.verifiedDelivery(plan: planId, job: jobId, role: roleId, revision: rev, acceptedJobs: seen)
        }
        guard let receipt = verify(committed, id, job.id, role, revision) else {
            preconditionFailure("Completed delivery could not be verified")
        }
        precondition(receipt.snapshotId.count == 64 && receipt.layerId == layer.layerId)
        precondition(receipt.providerId == layer.snapshot.providerId)
        precondition(verify(committed, blocked.planId, job.id, role, revision) == nil)
        precondition(verify(committed, id, failed.id, role, revision) == nil)
        precondition(verify(committed, id, job.id, blocked.datasetId, revision) == nil)
        precondition(verify(committed, id, job.id, role, plan.area.frozenAtRevision) == nil)
        precondition(verify(committed, id, job.id, role, revision, [job.id]) == nil)
        precondition(verify(paused, id, failed.id, role, revision) == nil)
        print("PASS  Matching source snapshot and single-use receipt, six negative identity and replay checks")
    }
}
