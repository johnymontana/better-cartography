// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A check starts only from the complete human goal and a delivered bundled
/// playbook. The model cannot grant authority by naming a skill or operation.
enum MapCheck: String, Sendable {
    case comparison = "map-comparison"
    case reliability = "estimate-reliability"
    case sensitivity = "analysis-sensitivity"
    case diagnostics = "map-diagnostics"
    case refresh = "derived-refresh"
    case compatibility = "source-compatibility"
    case offline = "offline-review"

    static func route(_ goal: String) -> Self? {
        if MapComparison.matches(goal) { return .comparison }
        if EstimateReliability.matches(goal) { return .reliability }
        if SourceCompatibility.matches(goal) { return .compatibility }
        if AnalysisSensitivity.matches(goal) { return .sensitivity }
        if OfflineReview.matches(goal) { return .offline }
        if MapDiagnostics.target(goal) != nil { return .diagnostics }
        if DerivedRefresh.matches(goal) { return .refresh }
        return nil
    }

    func allows(_ id: String) -> Bool {
        switch self {
        case .comparison: id == "style.thematic.apply"
        case .reliability:
            ["host.selection.get", "layer.tree.list", "data.layer.describe", "table.filter.check",
             "table.page.query", "style.thematic.preview"].contains(id)
        case .compatibility: false
        case .sensitivity: false
        case .offline: id == "terrain.source.verify"
        case .diagnostics: id == "layer.scale_range.set"
        case .refresh: id == "data.derived.apply"
        }
    }

    struct Review: Sendable {
        let revision: UInt64
        let question: PendingQuestion
        var comparison: MapComparison.Plan?
        var reliability: EstimateReliability.Plan?
        var sensitivity: AnalysisSensitivity.Plan?
        var diagnostics: MapDiagnostics.Plan?
        var compatibility: SourceCompatibility.Plan?
        var refresh: DerivedRefresh.Plan?
    }

    enum Result: Sendable {
        case sensitivity(AnalysisSensitivity.Offer)
        case done(String)
        case blocked(String)
        case ask(Review)
        case approval(Approval)
    }

    /// An assistant run's classification change stops at the engine's own
    /// approval even after the host's question. The exact reviewed request
    /// waits for the ordinary Allow or Deny. Nothing is granted for the person.
    struct Approval: Sendable {
        let action: Action
        let summary: @Sendable (UInt64) -> String

        func matches(_ call: AgentToolCompletion, runID: UUID) -> Bool {
            call.key.runID == runID && call.operationID == action.id && call.expectedRevision == action.revision
                && call.arguments.jsonText == action.arguments.jsonText
        }

        /// The verified report for the approved call, or nil when it did not
        /// make exactly the reviewed change.
        func applied(_ call: AgentToolCompletion, runID: UUID, outcome: Outcome) -> String? {
            guard matches(call, runID: runID), case .success(let revision, .bool(true), _) = outcome,
                  revision == action.revision + 1 else { return nil }
            return summary(revision)
        }
    }

    struct Block: Error {
        let message: String
        init(_ message: String) { self.message = message }
    }

    struct Action: Sendable {
        let id: String
        let revision: UInt64
        let arguments: JSONValue
        fileprivate init(_ id: String, revision: UInt64, arguments: JSONValue) {
            self.id = id
            self.revision = revision
            self.arguments = arguments
        }
    }

    struct Session {
        let bridge: ToolBridge
        let monitor: AgentRunMonitor
        var revision: UInt64

        func read(_ id: String, _ args: JSONValue = .object([:])) throws -> JSONValue {
            guard let tool = bridge.catalog.tool(named: CapabilityManifest.toolName(for: id)),
                  tool.row.kind == "inspect", tool.row.isImplemented, revision == monitor.currentRevision(),
                  monitor.reserveWorkflowCall() else { throw Block("The map moved, a read is unavailable or the check reached its limit.") }
            // Survey data can include suppressed values. Only the host can
            // issue this workflow's exact, revision-bound aggregate reads.
            let result = bridge.turn.mapCheck == .reliability
                ? bridge.turn.withReviewedAction(Action(id, revision: revision, arguments: args)) {
                    tool.run(argumentsJSON: args.jsonText, expectedRevision: nil)
                }
                : tool.run(argumentsJSON: args.jsonText, expectedRevision: nil)
            guard case .success(let current, let value, _) = result.outcome, current == revision else {
                throw Block("\(id) returned \(result.outcome.tag). The check is incomplete.")
            }
            return value
        }

        /// This specific job hashes the recorded local inputs inline. Its result
        /// cannot authorize acquisition, a replacement source or a model edit.
        func verifyTerrain(_ layer: String) throws -> JSONValue {
            let id = "terrain.source.verify"
            guard bridge.turn.mapCheck == .offline,
                  let tool = bridge.catalog.tool(named: CapabilityManifest.toolName(for: id)),
                  tool.row.kind == "job", tool.row.effect == "inspect", tool.row.isImplemented,
                  revision == monitor.currentRevision(), monitor.reserveWorkflowCall() else {
                throw Block("The local elevation inputs could not be checked.")
            }
            let args = JSONValue.object(["layer_id": .string(layer)])
            let result = bridge.turn.withReviewedAction(Action(id, revision: revision, arguments: args)) {
                tool.run(argumentsJSON: args.jsonText, expectedRevision: revision)
            }
            guard case .success(let current, let value, _) = result.outcome, current == revision else {
                throw Block("Verify the local elevation inputs before going offline.")
            }
            return value
        }

        mutating func edit(_ id: String, _ args: JSONValue) throws -> JSONValue {
            guard case .applied(let value) = try submit(id, args) else {
                throw Block("\(id) returned needs_approval. Check History before trying again.")
            }
            return value
        }

        enum Submission {
            case applied(JSONValue)
            case approval(Action)
        }

        /// `edit` for a change the engine may hold for the person's approval.
        mutating func submit(_ id: String, _ args: JSONValue) throws -> Submission {
            guard let tool = bridge.catalog.tool(named: CapabilityManifest.toolName(for: id)),
                  tool.row.kind == "action", tool.row.isImplemented, revision == monitor.currentRevision(),
                  monitor.reserveWorkflowCall() else { throw Block("The reviewed change is no longer available.") }
            let action = Action(id, revision: revision, arguments: args)
            let result = bridge.turn.withReviewedAction(action) {
                tool.run(argumentsJSON: args.jsonText, expectedRevision: revision)
            }
            if case .needsApproval = result.outcome { return .approval(action) }
            guard case .success(let current, let value, _) = result.outcome, current == revision + 1 else {
                throw Block("\(id) returned \(result.outcome.tag). Check History before trying again.")
            }
            revision = current
            return .applied(value)
        }
    }

    func run(goal: String, bridge: ToolBridge, monitor: AgentRunMonitor, review: Review?, reply: String) async -> Result {
        await bridge.turn.withActionSlot { revision in
            var session = Session(bridge: bridge, monitor: monitor, revision: revision)
            do {
                guard bridge.turn.mapCheck == self, review == nil || review?.revision == revision,
                      monitor.currentRevision() == revision else { throw Block("The map changed. Start a new check.") }
                let result: Result
                switch self {
                case .comparison:
                    result = try MapComparison.inspect(plan: review?.comparison, reply: reply, session: &session)
                case .reliability:
                    result = try EstimateReliability.inspect(plan: review?.reliability, reply: reply, session: session)
                case .compatibility:
                    result = try SourceCompatibility.inspect(goal, plan: review?.compatibility, reply: reply, session: session)
                case .sensitivity:
                    result = try AnalysisSensitivity.inspect(goal, plan: review?.sensitivity, reply: reply, session: session)
                case .offline:
                    result = try OfflineReview.inspect(session)
                case .refresh:
                    result = try DerivedRefresh.inspect(plan: review?.refresh, reply: reply, session: &session)
                case .diagnostics:
                    result = try MapDiagnostics.inspect(goal, plan: review?.diagnostics, reply: reply, session: &session)
                }
                guard monitor.currentRevision() == session.revision else { throw Block("The map changed. Start a new check.") }
                return result
            } catch {
                let reason = (error as? Block)?.message ?? "The check could not be verified."
                return .blocked(reason + (session.revision > revision ? " A change remains. Use Undo to revert it." : ""))
            }
        }
    }
}
