// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A host handoff needs evidence from one completed, presented run. It
/// never infers an edit target or user consent from model prose.
struct SkillInspection {
    let summary: AgentRunSummary
    let read: OperationKey

    init?(_ skill: String, summary: AgentRunSummary, run: UUID) {
        guard summary.stage == .completed, !summary.hasInFlightEffect,
              let receipt = summary.skillReads.last, receipt.key.runID == run,
              receipt.identity.id == skill, receipt.observedByModel, receipt.delivery.status == .complete,
              SkillCatalog.entries.contains(where: { $0.identity == receipt.identity }) else { return nil }
        self.summary = summary
        read = receipt.key
    }

    func inspection(_ operationID: String) -> (arguments: JSONValue, result: JSONValue)? {
        guard let call = summary.toolCompletions.last(where: { $0.operationID == operationID }),
              call.key.runID == read.runID, call.key.index > read.index,
              summary.presentationObservedKeys.contains(call.key),
              case .success(let revision, let result, _) = call.outcome, revision == summary.finalRevision else { return nil }
        return (call.arguments, result)
    }
}

public struct ProjectionAdvice: Equatable, Sendable {
    public let id: UUID
    public let revision: UInt64
    public let display: String
    public let region: String?

    static func isAdvice(_ goal: String) -> Bool {
        let text = SkillDiscovery.intent(goal)
        // A human can explicitly request a playbook read followed by a
        // named operation. Leave that operation to normal engine approval.
        let command = #"^read (?:the )?projection-selection(?: skill)?,? then (?:request|invoke|call|run) [a-z]\w*(?:\.[a-z]\w*)+\b"#
        if text.range(of: command, options: .regularExpression) != nil { return false }
        let verb = text.split(whereSeparator: \.isWhitespace).first ?? ""
        return !["change", "set", "apply", "switch", "reproject", "use"].contains(verb)
    }

    public init?(summary: AgentRunSummary, run: UUID) {
        guard Self.isAdvice(summary.goal), SkillDiscovery.choose(summary.goal) == .playbook("projection-selection"),
              let evidence = SkillInspection("projection-selection", summary: summary, run: run),
              let display = evidence.inspection("projection.crs.get")?.result.stringValue, !display.isEmpty else { return nil }
        let text = SkillDiscovery.intent(summary.goal)
        if summary.toolCompletions.contains(where: { $0.operationID == "projection.crs.query" }) {
            guard let lookup = evidence.inspection("projection.crs.query"),
                  case .array(let matches) = lookup.result, !matches.isEmpty,
                  let query = lookup.arguments["query"]?.stringValue, !query.isEmpty,
                  text.contains(query.lowercased()) else { return nil }
            region = query
        } else {
            region = nil
        }
        id = run
        revision = summary.finalRevision
        self.display = display
    }
}
