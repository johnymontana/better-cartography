// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import MLXFoundationModels
import Testing
@testable import CartoAgent

struct AvailabilityMappingTests {
    @Test func systemReasonsMapOneToOne() {
        #expect(SystemModelProvider.map(.available) == .available)
        #expect(SystemModelProvider.map(.unavailable(.deviceNotEligible)) == .unavailable(.deviceNotEligible))
        #expect(SystemModelProvider.map(.unavailable(.appleIntelligenceNotEnabled)) == .unavailable(.appleIntelligenceNotEnabled))
        #expect(SystemModelProvider.map(.unavailable(.modelNotReady)) == .unavailable(.modelNotReady))
    }

    @Test func mlxStatesMapToProviderTerms() {
        let missing = ProviderAvailability.unavailable(.assetsMissing(repo: "r", expectedPath: "/p"))
        #expect(MLXModelProvider.map(.available, repo: "r", expectedPath: "/p") == .available)
        #expect(MLXModelProvider.map(.downloading, repo: "r", expectedPath: "/p") == .busy)
        #expect(MLXModelProvider.map(.unavailable(.deviceNotCapable), repo: "r", expectedPath: "/p") == .unavailable(.deviceNotEligible))
        #expect(MLXModelProvider.map(.unavailable(.modelNotDownloaded), repo: "r", expectedPath: "/p") == missing)
        #expect(MLXModelProvider.map(.unavailable(.downloadFailed), repo: "r", expectedPath: "/p") == missing)
    }

    @Test func declaredCapabilitiesFollowTheRole() {
        #expect(MLXModelProvider.capabilities(for: .text) == [.guidedGeneration, .toolCalling])
        #expect(MLXModelProvider.capabilities(for: .vision) == [.guidedGeneration, .toolCalling, .vision])
    }

    @Test func anEmptyStoreIsUnavailableAndNeverLoads() async throws {
        let root = try TemporaryDirectory()
        let store = LocalModelStore(rootDirectory: root.url)
        let provider = MLXModelProvider(reference: TestSubjects.text, role: .text, store: store)
        let expected = store.repoDirectory(repo: TestSubjects.text.repo).path
        #expect(await provider.availability() == .unavailable(.assetsMissing(repo: TestSubjects.text.repo, expectedPath: expected)))
        await #expect(throws: ProviderError.assetsMissing(repo: TestSubjects.text.repo, expectedPath: expected)) {
            try await provider.load { _ in }
        }
        #expect(provider.identity.resolvedCommit == nil)
        #expect(provider.identity.runtime == "mlx-swift-lm 3.32.3")
        #expect(await provider.capabilityReport().measured == nil)
        // Nothing appeared in the store: no download was attempted.
        #expect(try FileManager.default.contentsOfDirectory(atPath: root.url.path).isEmpty)
    }

    @Test func generatingBeforeLoadIsNotLoaded() async throws {
        let root = try TemporaryDirectory()
        let provider = MLXModelProvider(reference: TestSubjects.vision, role: .vision, store: LocalModelStore(rootDirectory: root.url))
        let handle = provider.generate(GenerationRequest(prompt: Prompt("Hi")))
        await #expect(throws: ProviderError.notLoaded) { try await handle.result() }
    }

    @Test func theRefusingDownloaderNeverFetches() async throws {
        let root = try TemporaryDirectory()
        let store = LocalModelStore(rootDirectory: root.url)
        await #expect(throws: ProviderError.assetsMissing(repo: "org/x", expectedPath: store.weightsDirectory(repo: "org/x").path)) {
            try await RefusingDownloader(store: store).download(id: "org/x", revision: nil, matching: ["*"], useLatest: false) { _ in }
        }
    }

    @Test func testSubjectsAreTheNumber499Disposition() {
        #expect(TestSubjects.text.repo == "mlx-community/Qwen3-4B-Instruct-2507-4bit")
        #expect(TestSubjects.vision.repo == "mlx-community/Qwen3-VL-4B-Instruct-4bit")
        #expect(TestSubjects.system == ModelReference(kind: .system, repo: "apple.system.default"))
    }
}
