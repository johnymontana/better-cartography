// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation

/// Resolve evidence only for jobs issued by the active run. A late callback
/// cannot settle an unrelated operation or replace a known terminal result.
struct AgentTerminalEffects {
    private var remaining = Set<String>()
    private var untracked = false
    private var bindings: [String: (key: String, operation: String?)] = [:]
    private var unknown = Set<String>()
    private(set) var receipt = ""

    init(_ summary: AgentRunSummary? = nil) {
        guard let summary else { return }
        receipt = summary.message
        remaining = summary.pendingEffectKeys
        untracked = summary.hasInFlightEffect && remaining.isEmpty
        for completion in summary.toolCompletions where remaining.contains(completion.key.description) {
            if case .jobStarted(let id, _) = completion.outcome {
                bindings[id] = (completion.key.description, completion.operationID)
            }
        }
        for job in summary.jobs {
            if Self.uncertain(job) { unknown.insert(job.id) }
            if let key = job.idempotencyKey, unknown.contains(job.id) || remaining.contains(key) {
                bindings[job.id] = (key, job.operationId)
            }
        }
    }

    var warning: String? {
        if !unknown.isEmpty {
            let jobs = unknown.count == 1 ? "one job" : "\(unknown.count) jobs"
            return "Outcome unknown for \(jobs). Inspect the map and any published files before retrying."
        }
        return untracked || !remaining.isEmpty
            ? "An issued effect is still in flight; inspect its actual result before retrying." : nil
    }

    private static func uncertain(_ job: JobRecord) -> Bool {
        job.state == .unknownEffect ||
            ([.failed, .cancelled].contains(job.state) && job.outputs.contains(where: \.published))
    }

    mutating func receive(_ job: JobRecord, run: UUID) -> String? {
        guard let binding = bindings[job.id], binding.key == job.idempotencyKey,
              OperationKey(string: binding.key)?.runID == run, binding.operation == job.operationId,
              [.completed, .failed, .cancelled, .unknownEffect].contains(job.state) else { return nil }
        if Self.uncertain(job) {
            guard unknown.insert(job.id).inserted else { return nil }
            return "\(job.label) · Outcome unknown. Inspect any published files."
        }
        unknown.remove(job.id)
        remaining.remove(binding.key)
        bindings.removeValue(forKey: job.id)
        let result = "\(job.label) · \(job.state) (job \(job.id))."
        receipt = "Later result: \(result) Earlier status: \(receipt)"
        return result
    }
}
