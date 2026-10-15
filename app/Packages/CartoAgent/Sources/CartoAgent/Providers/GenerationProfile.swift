// Better Cartography — proprietary, see app/LICENSE.
import FoundationModels

/// Trusted runtime hooks for a real DynamicProfile session. They are never tools or
/// model arguments. The runner uses the call hook for admission/budgets and the output
/// hook for transcript correlation; actual completion still comes from engine invoke.
public struct GenerationProfile: Sendable {
    /// Each actual SDK executor request, including internal tool continuations.
    /// Trusted admission only: the request is forwarded unchanged after return.
    public var willGenerate: @Sendable (LanguageModelExecutorGenerationRequest) async throws -> Void
    public var willCall: @Sendable (Transcript.ToolCall) throws -> Void
    public var didOutput: @Sendable (Transcript.ToolCall, Transcript.ToolOutput) throws -> Void

    public init(willGenerate: @escaping @Sendable (LanguageModelExecutorGenerationRequest) async throws -> Void = { _ in },
                willCall: @escaping @Sendable (Transcript.ToolCall) throws -> Void = { _ in },
                didOutput: @escaping @Sendable (Transcript.ToolCall, Transcript.ToolOutput) throws -> Void = { _, _ in }) {
        self.willGenerate = willGenerate
        self.willCall = willCall
        self.didOutput = didOutput
    }
}
