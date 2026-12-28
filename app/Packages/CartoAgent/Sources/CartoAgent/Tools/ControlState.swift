// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// A `switch_phase` call: the phase the next turn presents, the routing request its
/// tools were ranked for and the tool names the `switch_phase` answer promised (#564).
/// `ToolBridge.generationTools(for:)` presents exactly `toolNames`.
public struct PhaseSwitch: Sendable, Equatable {
    public let phase: ToolPhase
    public let reason: String
    public let request: RoutingRequest
    /// `ControlToolName.all` then the ranked domain tool names, as the answer listed them.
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
    public internal(set) var pageDestination: PageDestination?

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

    public init(summary: String, outcome: CompletionKind) {
        self.summary = summary
        self.outcome = outcome
    }
}

/// What the control tools recorded for the run loop (#329) to act on after a turn.
public final class ControlState: Sendable {
    private let state = Mutex(State())

    struct State {
        var phaseSwitch: PhaseSwitch?
        var pendingQuestion: PendingQuestion?
        var completion: Completion?
    }

    public init() {}

    /// The last `switch_phase` since the previous take, cleared by taking it.
    public func takePhaseSwitch() -> PhaseSwitch? {
        state.withLock { state in
            defer { state.phaseSwitch = nil }
            return state.phaseSwitch
        }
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

    func record(_ phaseSwitch: PhaseSwitch) { state.withLock { $0.phaseSwitch = phaseSwitch } }
    func record(_ question: PendingQuestion) { state.withLock { $0.pendingQuestion = question } }
    func record(_ completion: Completion) { state.withLock { $0.completion = completion } }
}
