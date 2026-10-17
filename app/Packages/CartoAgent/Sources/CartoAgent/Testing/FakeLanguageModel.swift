// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Synchronization

// Test hooks (#41): a `LanguageModel` that replays a script through the real
// `LanguageModelSession`, so tests exercise the same session, tool-calling,
// transcript and cancellation paths as the real providers. Production code never
// references these types, and nothing they produce is reported as a measurement.

public typealias FakeToolArgumentsResolver = @Sendable (_ toolName: String, _ argumentsJSON: String) async throws -> String

/// One model turn: what a single `respond` call streams.
public struct FakeTurn: Sendable {
    public enum Step: Sendable {
        /// A visible response fragment.
        case text(String)
        /// A tool call; the session runs the tool and asks the model again.
        case toolCall(name: String, argumentsJSON: String)
        /// Explicit mock-only SDK identity, never an engine operation key.
        case toolCallWithID(name: String, argumentsJSON: String, callID: String)
        case delay(Duration)
    }

    public var steps: [Step]

    public init(steps: [Step]) {
        self.steps = steps
    }
}

/// Replays `script` one turn per `respond` call, honouring cancellation between
/// fragments.
public struct FakeLanguageModel: FoundationModels.LanguageModel {
    public typealias Executor = FakeExecutor

    public let capabilities: LanguageModelCapabilities
    public let executorConfiguration: FakeExecutor.Configuration
    public let fragmentDelay: Duration
    let resolveToolArguments: FakeToolArgumentsResolver?
    let cursor: FakeScriptCursor

    public init(script: [FakeTurn], capabilities: [LanguageModelCapabilities.Capability], fragmentDelay: Duration = .zero, resolveToolArguments: FakeToolArgumentsResolver? = nil) {
        self.capabilities = LanguageModelCapabilities(capabilities)
        self.executorConfiguration = FakeExecutor.Configuration(id: UUID())
        self.fragmentDelay = fragmentDelay
        self.cursor = FakeScriptCursor(script)
        self.resolveToolArguments = resolveToolArguments
    }

    /// How many turns were requested so far.
    public var turnsPlayed: Int { cursor.played }
}

final class FakeScriptCursor: Sendable {
    private let state: Mutex<(turns: [FakeTurn], played: Int)>

    init(_ turns: [FakeTurn]) { state = Mutex((turns, 0)) }

    /// The next turn and its index; nil once the script is used up.
    func next() -> (FakeTurn, Int)? {
        state.withLock { state in
            guard state.played < state.turns.count else { return nil }
            defer { state.played += 1 }
            return (state.turns[state.played], state.played)
        }
    }

    var played: Int { state.withLock { $0.played } }
}

public struct FakeExecutor: LanguageModelExecutor {
    public typealias Model = FakeLanguageModel

    public struct Configuration: Hashable, Sendable {
        let id: UUID
    }

    public init(configuration: Configuration) {}

    public func respond(to request: LanguageModelExecutorGenerationRequest, model: FakeLanguageModel,
                        streamingInto channel: LanguageModelExecutorGenerationChannel) async throws {
        guard let (turn, index) = model.cursor.next() else { return }
        var call = 0
        for step in turn.steps {
            try Task.checkCancellation()
            switch step {
            case .text(let text):
                await channel.send(.response(action: .appendText(text, tokenCount: 1)))
            case .toolCall(let name, let json):
                let arguments = try await model.resolveToolArguments?(name, json) ?? json
                try Task.checkCancellation()
                await channel.send(.toolCalls(action: .toolCall(
                    id: "fake-call-\(index)-\(call)", name: name, action: .appendArguments(arguments, tokenCount: 1))))
                call += 1
            case .toolCallWithID(let name, let json, let callID):
                let arguments = try await model.resolveToolArguments?(name, json) ?? json
                try Task.checkCancellation()
                await channel.send(.toolCalls(action: .toolCall(
                    id: callID, name: name, action: .appendArguments(arguments, tokenCount: 1))))
                call += 1
            case .delay(let duration):
                try await Task.sleep(for: duration)
            }
            if model.fragmentDelay > .zero { try await Task.sleep(for: model.fragmentDelay) }
        }
        try Task.checkCancellation()
    }
}
