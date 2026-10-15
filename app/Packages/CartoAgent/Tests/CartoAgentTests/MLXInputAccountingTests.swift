// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import MLXLMCommon
import Testing
@testable import CartoAgent

/// The actual shipped pin, not #499's revision-nil subject. No weights are
/// loaded by this fixture; processor preparation still requires its opt-in gate.
enum PinnedTextAccountingFixture {
    static let entry = try? ModelCatalog.shipped().entry(id: "qwen3-4b-instruct-2507-4bit")
    static let installed = entry.flatMap { try? LocalModelStore().installedSnapshot(for: $0.reference) }
}

@Suite(.serialized)
struct MLXInputAccountingTests {
    @Test func exactCountingRequiresSelectedCatalogPinAndLoadedTokenizerSnapshot() throws {
        let entry = try #require(PinnedTextAccountingFixture.entry)
        let installed = InstalledModel(reference: entry.reference, commit: entry.commit,
            directory: URL(fileURLWithPath: "/unused-metadata-fixture"), files: [], bytes: 0)
        func accepts(_ reference: ModelReference, _ selected: ModelCatalog.Entry?, _ snapshot: InstalledModel?, role: ModelRole = .text) -> Bool {
            MLXInputAccounting.supports(role: role, reference: reference, catalogEntry: selected, installed: snapshot)
        }
        #expect(entry.reference.revision != nil && accepts(entry.reference, entry, installed))
        #expect(!accepts(TestSubjects.text, entry, installed), "Unpinned subject must remain estimated")
        #expect(!accepts(entry.reference, nil, installed) && !accepts(entry.reference, entry, nil))
        #expect(!accepts(entry.reference, entry, installed, role: .vision))
        var wrong = installed
        wrong.commit = String(repeating: "0", count: 40)
        #expect(!accepts(entry.reference, entry, wrong))
        wrong = installed; wrong.reference = TestSubjects.text
        #expect(!accepts(entry.reference, entry, wrong))
        var unknown = entry
        unknown.reference.repo = "unknown/model"
        wrong = installed; wrong.reference = unknown.reference
        #expect(!accepts(unknown.reference, unknown, wrong))
        unknown = entry; unknown.role = .vision
        #expect(!accepts(entry.reference, unknown, installed))
        var otherRevision = entry.reference
        otherRevision.revision = String(repeating: "1", count: 40)
        #expect(!accepts(otherRevision, entry, installed))
    }

    @Test(.enabled(if: PinnedTextAccountingFixture.installed != nil, "Actual pinned local tokenizer required; no approximate substitute"))
    func actualPinnedSDKContinuationCountsExactlyAndUnsupportedInputsStayUnqualified() async throws {
        let entry = try #require(PinnedTextAccountingFixture.entry)
        let installed = try #require(PinnedTextAccountingFixture.installed)
        let tokenizer = try await TransformersTokenizerLoader().load(from: installed.directory)
        var request = try await TokenizerLiteralNullTests.actualSDKContinuation()
        func estimate(_ request: LanguageModelExecutorGenerationRequest, reference: ModelReference) throws -> TokenEstimate? {
            try MLXInputAccounting.estimate(request, role: .text, reference: reference,
                catalogEntry: entry, installed: installed, tokenizer: tokenizer)
        }
        let input = try #require(try MLXInputAccounting.input(GenerationInputContext.countingTranscript(request)))
        let actual = try tokenizer.applyChatTemplate(messages: input.messages, tools: input.tools, additionalContext: nil)
        let count = try #require(try estimate(request, reference: entry.reference))
        #expect(count.method == .modelTemplate && count.tokens == actual.count)
        #expect(try estimate(request, reference: TestSubjects.text) == nil)
        var wrong = entry.reference; wrong.revision = String(repeating: "0", count: 40)
        #expect(try estimate(request, reference: wrong) == nil)
        request.schema = Bool.generationSchema
        #expect(try estimate(request, reference: entry.reference) == nil)
        request.schema = nil; request.contextOptions.reasoningLevel = .light
        #expect(try estimate(request, reference: entry.reference) == nil)
        request.contextOptions.reasoningLevel = nil; request.transcript = try Fixtures.conversation()
        #expect(request.transcript.contains(where: \.hasAttachment))
        #expect(try estimate(request, reference: entry.reference) == nil)
    }
}
