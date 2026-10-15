// Better Cartography — proprietary, see app/LICENSE.
import FoundationModels

/// Trusted runtime hooks for a real DynamicProfile session. They are never tools or
/// model arguments. The runner uses the call hook for admission/budgets and the output
/// hook for transcript correlation; actual completion still comes from engine invoke.
public struct GenerationProfile: Sendable {
    public var willCall: @Sendable (Transcript.ToolCall) throws -> Void
    public var didOutput: @Sendable (Transcript.ToolCall, Transcript.ToolOutput) throws -> Void

    public init(willCall: @escaping @Sendable (Transcript.ToolCall) throws -> Void = { _ in },
                didOutput: @escaping @Sendable (Transcript.ToolCall, Transcript.ToolOutput) throws -> Void = { _, _ in }) {
        self.willCall = willCall
        self.didOutput = didOutput
    }
}
