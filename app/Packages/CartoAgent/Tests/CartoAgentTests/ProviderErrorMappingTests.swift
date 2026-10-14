// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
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

    @Test func providerErrorsPassThrough() {
        #expect(ProviderError(ProviderError.contextExceeded) == .contextExceeded)
    }
}
