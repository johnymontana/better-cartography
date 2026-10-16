// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// Runner-selected presentation only. An admitted plan and its engine authority
/// remain in the monitor; neither a tool argument nor history sets this value.
enum GoalPlanPresentation: Sendable, Equatable {
    case needsPlan
    case frozen(epoch: Int)

    var domainEligibility: DomainToolEligibility {
        self == .needsPlan ? .inspections : .all
    }
}

/// A `switch_phase` call: the phase the next turn presents, the routing request its
/// tools were ranked for and the tool names the `switch_phase` answer promised (#564).
/// For a proposed plan, the names are conditional on runner admission; otherwise
/// the next window uses the current runner-selected eligibility.
public struct PhaseSwitch: Sendable, Equatable {
    public let phase: ToolPhase
    public let reason: String
    public let request: RoutingRequest
    /// Controls then ranked domain names; a plan-bearing switch promises these
    /// only if the runner admits that plan before the next generation.
    public let toolNames: [String]

    public init(phase: ToolPhase, reason: String, request: RoutingRequest, toolNames: [String]) {
        self.phase = phase
        self.reason = reason
        self.request = request
        self.toolNames = toolNames
    }
}

/// An `ask_user` call. Showing it is #508's (question UI) and #329's (the run loop).
public struct PendingQuestion: Sendable, Equatable {
    public let question: String
    public let field: String?
    public let options: [String]

    public init(question: String, field: String? = nil, options: [String] = []) {
        self.question = question
        self.field = field
        self.options = options
    }
}

public enum CompletionKind: String, Sendable, CaseIterable {
    case done, blocked, refused
}

/// A `finish` call.
public struct Completion: Sendable, Equatable {
    public let summary: String
    public let outcome: CompletionKind
    public let witnessesJSON: String?

    public init(summary: String, outcome: CompletionKind, witnessesJSON: String? = nil) {
        self.summary = summary
        self.outcome = outcome
        self.witnessesJSON = witnessesJSON
    }
}

/// What the control tools recorded for the run loop (#329) to act on after a turn.
public final class ControlState: Sendable {
    private let state = Mutex(State())

    /// The actual callable set of the current SDK turn. This is a routing fact,
    /// never a grant: the immutable catalog and engine binding still decide scope.
    struct ActiveTools: Sendable {
        let phase: ToolPhase
        let request: RoutingRequest
        let names: Set<String>
    }

    struct State {
        var activeTools: ActiveTools?
        var phaseSwitch: PhaseSwitch?
        var pendingQuestion: PendingQuestion?
        var completion: Completion?
        var pendingPlanJSON: String?
    }

    public init() {}

    /// The last `switch_phase` since the previous take, cleared by taking it.
    public func takePhaseSwitch() -> PhaseSwitch? {
        state.withLock { state in
            defer { state.phaseSwitch = nil }
            return state.phaseSwitch
        }
    }

    var activeTools: ActiveTools? { state.withLock { $0.activeTools } }

    func configure(phase: ToolPhase, request: RoutingRequest, toolNames: [String]) {
        state.withLock { $0.activeTools = ActiveTools(phase: phase, request: request, names: Set(toolNames)) }
    }

    public var pendingQuestion: PendingQuestion? { state.withLock { $0.pendingQuestion } }
    public var pendingPhaseSwitch: PhaseSwitch? { state.withLock { $0.phaseSwitch } }

    /// The pending question, cleared: the run loop took it to the user.
    public func takePendingQuestion() -> PendingQuestion? {
        state.withLock { state in
            defer { state.pendingQuestion = nil }
            return state.pendingQuestion
        }
    }

    public var completion: Completion? { state.withLock { $0.completion } }

    func proposePlan(_ json: String) { state.withLock { $0.pendingPlanJSON = json } }
    func takeProposedPlan() -> String? {
        state.withLock { value in defer { value.pendingPlanJSON = nil }; return value.pendingPlanJSON }
    }
    func takeCompletion() -> Completion? {
        state.withLock { value in defer { value.completion = nil }; return value.completion }
    }

    func record(_ phaseSwitch: PhaseSwitch) { state.withLock { $0.phaseSwitch = phaseSwitch } }
    func record(_ question: PendingQuestion) { state.withLock { $0.pendingQuestion = question } }
    func record(_ completion: Completion) { state.withLock { $0.completion = completion } }
}
