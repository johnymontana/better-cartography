// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Synchronization

// Test hooks (#41): a `LanguageModel` that replays a script through the real
// `LanguageModelSession`, so tests exercise the same session, tool-calling,
// transcript and cancellation paths as the real providers. Production code never
// references these types, and nothing they produce is reported as a measurement.

/// One model turn: what a single `respond` call streams.
public struct FakeTurn: Sendable {
    public enum Step: Sendable {
        /// A visible response fragment.
        case text(String)
        /// A tool call; the session runs the tool and asks the model again.
        case toolCall(name: String, argumentsJSON: String)
        /// Test scripts may consume actual prior tool-result keys/IDs. This keeps
        /// evidence-sensitive fixtures on the real SDK path without guessing a
        /// run UUID or bypassing the production runner's plan/witness checks.
        case toolCallWithArguments(name: String, arguments: @Sendable (Transcript) throws -> String)
        /// Capture the actual SDK request before any scripted output, including
        /// definitions/schema/options. Tests only; no inference or authority.
        case observeRequest(@Sendable (LanguageModelExecutorGenerationRequest) throws -> Void)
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
    let cursor: FakeScriptCursor

    public init(script: [FakeTurn], capabilities: [LanguageModelCapabilities.Capability], fragmentDelay: Duration = .zero) {
        self.capabilities = LanguageModelCapabilities(capabilities)
        self.executorConfiguration = FakeExecutor.Configuration(id: UUID())
        self.fragmentDelay = fragmentDelay
        self.cursor = FakeScriptCursor(script)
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
                await channel.send(.toolCalls(action: .toolCall(
                    id: "fake-call-\(index)-\(call)", name: name, action: .appendArguments(json, tokenCount: 1))))
                call += 1
            case .toolCallWithArguments(let name, let arguments):
                let json = try arguments(request.transcript)
                await channel.send(.toolCalls(action: .toolCall(
                    id: "fake-call-\(index)-\(call)", name: name, action: .appendArguments(json, tokenCount: 1))))
                call += 1
            case .observeRequest(let observe):
                try observe(request)
            case .delay(let duration):
                try await Task.sleep(for: duration)
            }
            if model.fragmentDelay > .zero { try await Task.sleep(for: model.fragmentDelay) }
        }
        try Task.checkCancellation()
    }
}
