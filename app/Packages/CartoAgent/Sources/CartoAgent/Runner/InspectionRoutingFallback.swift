// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// At most two operation names for callable presentation, never retained facts,
/// effect admission, authorization or evidence of a read in the next user run.
enum InspectionRoutingFallback {
    static func isEligible(_ row: CapabilityRow) -> Bool {
        row.isImplemented && row.kind == "inspect" && row.effect == "inspect"
            && ToolPhase.phase(forDomain: row.domain) != .control
    }

    static func operationIDs(from summary: AgentRunSummary?, manifest: CapabilityManifest) -> [String] {
        guard let summary, summary.stage == .completed, !summary.hasInFlightEffect,
              summary.jobs.allSatisfy({ $0.state == .completed }) else { return [] }
        var seenKeys = Set<OperationKey>()
        var result: [String] = []
        for completion in summary.toolCompletions.reversed() {
            // Replays can produce several outcomes for one key; only the last
            // actual outcome may seed presentation. Registry wrappers are not
            // carried even when their resolved inner operation is a read.
            guard seenKeys.insert(completion.key).inserted,
                  let row = ReadAnswerCompletion.successfulSubstantiveInspection(completion, manifest: manifest),
                  completion.operationID == row.id, isEligible(row), !result.contains(row.id) else { continue }
            result.append(row.id)
            if result.count == 2 { break }
        }
        return result
    }
}
