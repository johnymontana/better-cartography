// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import struct MLXLMCommon.RejectedToolCall
import struct MLXLMCommon.RejectedToolCallError
import Testing
@testable import CartoAgent

/// Mapped errors name a kind only: no description, associated value or content.
struct ProviderErrorMappingTests {
    struct Leaky: LocalizedError {
        let payload = #"{"layers":[{"name":"Secret Lake"}]}"#
        var errorDescription: String? { "decoding failed near \(payload)" }
    }

    @Test func anUnknownErrorIsNamedByTypeNotDescription() {
        let mapped = ProviderError(Leaky())
        guard case .generationFailed(let message) = mapped else {
            Issue.record("expected generationFailed, got \(mapped)")
            return
        }
        #expect(message.hasPrefix("Leaky"))
        #expect(!message.contains("Secret Lake"))
        #expect(!message.contains("decoding failed"))
    }

    @Test func sessionErrorsMapByCaseName() {
        #expect(ProviderError(LanguageModelSession.Error.concurrentRequests) == .generationFailed("session.concurrentRequests"))
        #expect(ProviderError(LanguageModelSession.Error.transcriptMutationWhileResponding)
            == .generationFailed("session.transcriptMutationWhileResponding"))
    }

    @Test func rejectedToolCallsRetainOnlyTheirFixedReasonAndNeverModelFields() {
        for reason in RejectedToolCall.Reason.allCases {
            let rejected = RejectedToolCall(reason: reason, format: .json,
                toolName: "PRIVATE_TOOL", callID: "PRIVATE_ID", rawText: "PRIVATE_ARGUMENTS", detail: "PRIVATE_DETAIL")
            let mapped = ProviderError(RejectedToolCallError(rejected))
            #expect(mapped == .generationFailed("tool_call_rejected.\(reason.rawValue)"))
            #expect(!String(describing: mapped).contains("PRIVATE_"))
        }
    }

    @Test(arguments: RejectedToolCall.Reason.allCases)
    func actualSDKErrorStreamPreservesOnlyTheRejectionReason(reason: RejectedToolCall.Reason) async throws {
        let tool = CountingTool()
        let provider = Fixtures.textProvider([FakeTurn(steps: [.observeRequest { _ in
            throw RejectedToolCallError(RejectedToolCall(reason: reason, format: .json,
                toolName: "PRIVATE_TOOL", callID: "PRIVATE_ID", rawText: "PRIVATE_ARGUMENTS", detail: "PRIVATE_DETAIL"))
        }])])
        let handle = provider.generate(GenerationRequest(prompt: Prompt("Owned rejection mapping probe"), tools: [tool]))
        let events = await Fixtures.events(handle)
        guard case .failed(let mapped) = try #require(events.last) else {
            Issue.record("Expected the actual SDK stream to fail before tool invocation"); return
        }
        let expected = ProviderError.generationFailed("tool_call_rejected.\(reason.rawValue)")
        #expect(mapped == expected && !String(describing: mapped).contains("PRIVATE_"))
        #expect(tool.counter.count == 0 && handle.committedToolCalls.isEmpty)
        do { _ = try await handle.result(); Issue.record("Expected the actual terminal error") }
        catch { #expect(error as? ProviderError == expected) }
    }

    @Test func providerErrorsPassThrough() {
        #expect(ProviderError(ProviderError.contextExceeded) == .contextExceeded)
    }
}
