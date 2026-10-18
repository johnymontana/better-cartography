// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

struct ModelCatalogTests {
    static let text = "mlx-community/Qwen3-4B-Instruct-2507-4bit"
    static let vision = "mlx-community/Qwen3-VL-4B-Instruct-4bit"
    static let thirtyB = "mlx-community/Qwen3-30B-A3B-Instruct-2507-4bit"

    /// The repository checkout, from this file's path.
    static var repositoryRoot: URL {
        URL(filePath: #filePath).deletingLastPathComponent() // CartoAgentTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // CartoAgent
            .deletingLastPathComponent() // Packages
            .deletingLastPathComponent() // app
            .deletingLastPathComponent()
    }

    @Test func theShippedCatalogDecodesAndValidates() throws {
        let catalog = try ModelCatalog.shipped()
        #expect(catalog.validate() == [])
        #expect(catalog.schemaVersion == 1)
    }

    /// #499's shipped pair plus #731's Qwen3-30B-A3B text model, pinned at the commits
    /// docs/m3-status.md records.
    @Test func theCatalogHoldsTheShippedPairAndTheThirtyBAtTheRecordedCommits() throws {
        let catalog = try ModelCatalog.shipped()
        #expect(catalog.entries.map(\.repo) == [Self.text, Self.vision, Self.thirtyB])
        #expect(catalog.entries.map(\.role) == [.text, .vision, .text])
        let status = try String(contentsOf: Self.repositoryRoot.appending(path: "docs/m3-status.md"), encoding: .utf8)
        for entry in catalog.entries {
            let rows = status.split(separator: "\n").filter { $0.contains("`\(entry.repo)`") && $0.contains("|") }
            #expect(!rows.isEmpty, "\(entry.repo) is not in docs/m3-status.md")
            #expect(rows.allSatisfy { $0.contains("`\(entry.commit)`") }, "\(entry.repo): docs/m3-status.md records another commit")
            #expect(entry.licence.spdx == "Apache-2.0")
            // The weights, the configs, the tokenizer and the chat template are pinned.
            let paths = Set(entry.files.map(\.path))
            #expect(paths.isSuperset(of: ["config.json", "tokenizer.json", "tokenizer_config.json", "chat_template.jinja"]))
            #expect(paths.contains("model.safetensors") || paths.contains("model.safetensors.index.json"))
        }
    }

    @Test func noProfileIsRecommendedBeforeQualification() throws {
        let catalog = try ModelCatalog.shipped()
        let profile = try #require(catalog.profile(id: ModelProfile.defaultID))
        #expect(profile.text.repo == Self.text)
        #expect(profile.vision?.repo == Self.vision)
        #expect(catalog.profiles.allSatisfy { !$0.recommended && $0.evidence == nil })
    }

    /// Owner decision on #731: the shipping pair's context budget is 32k tokens (the
    /// model declares 262144), not the runner's 4096-token fallback. The synthesized
    /// decoding requires every field, so `shipped()` succeeding means the resource
    /// spells them all out. Apple's system model keeps the fallback.
    @Test func theShippingPairDeclaresA32kContextBudget() throws {
        let catalog = try ModelCatalog.shipped()
        let limits = try #require(catalog.profile(id: ModelProfile.defaultID)?.runLimits)
        #expect(limits == AgentRunLimits(toolCalls: 20, repairsPerOperation: 2, visualCritiques: 3, activeSeconds: 120,
                                         kvCacheBytes: 3_758_096_384, contextTokens: 32_768, reservedOutputTokens: 2048))
        #expect(limits.isValid)
        let declared = try #require(catalog.entries.first { $0.repo == Self.text }?.contextTokens)
        #expect(limits.contextTokens <= declared)
        #expect(catalog.profile(id: ModelProfile.systemID)?.runLimits == nil)
    }

    /// #731: the second text profile pairs the 30B with the shipped vision model, keeps
    /// the same 32k budget, is not recommended and does not become the default.
    @Test func theThirtyBPairIsASecondNonDefaultProfile() throws {
        let catalog = try ModelCatalog.shipped()
        let profile = try #require(catalog.profile(id: "qwen3-30b-pair"))
        #expect(profile.text.repo == Self.thirtyB && profile.vision?.repo == Self.vision)
        #expect(!profile.recommended && profile.evidence == nil)
        #expect(profile.runLimits == AgentRunLimits(toolCalls: 20, repairsPerOperation: 2, visualCritiques: 3, activeSeconds: 120,
                                                    kvCacheBytes: 3_758_096_384, contextTokens: 32_768, reservedOutputTokens: 2048))
        let entry = try #require(catalog.entry(repo: Self.thirtyB))
        #expect(entry.id == "qwen3-30b-a3b-instruct-2507-4bit" && entry.quantization == "4bit-g64")
        #expect(entry.contextTokens == 262_144)
        #expect(entry.files.filter { $0.path.hasSuffix(".safetensors") }.count == 4)
        #expect(ModelProfile.defaultID == "qwen3-4b-pair")
    }

    @Test func anExplicitSystemProfileRequiresNoInstalledVisionOrWeights() async throws {
        let catalog = try ModelCatalog.shipped()
        let system = try #require(catalog.profile(id: ModelProfile.systemID))
        #expect(system.text == ModelProfile.system && system.vision == nil)
        #expect(system.references.count == 1 && !system.recommended && system.evidence == nil)
        let fixture = try InstallFixture()
        let management = ModelManagement(store: fixture.store, catalog: catalog,
            installer: ModelInstaller(store: fixture.store, transport: fixture.transport()), unload: { _ in })
        #expect(await management.profile().id == ModelProfile.defaultID)
        let selected = try await management.setProfile(id: ModelProfile.systemID)
        #expect(selected == system)
        #expect(try ProfileStore(url: fixture.store.profileURL).load() == system)
        #expect(try FileManager.default.contentsOfDirectory(atPath: fixture.store.rootDirectory.path) == ["profile.json"])
    }

    @Test func validationNamesEachProblem() throws {
        var catalog = try ModelCatalog.shipped()
        catalog.entries[0].reference.revision = "main"
        catalog.entries[0].files[0].sha256 = "ABC"
        catalog.entries[1].id = catalog.entries[0].id
        catalog.entries[1].totalBytes += 1
        catalog.profiles.append(ModelProfile(id: "bad", name: "Bad", text: ModelReference(kind: .mlx, repo: "x/y"), vision: nil,
                                             recommended: true, runLimits: AgentRunLimits(contextTokens: 512, reservedOutputTokens: 512)))
        let problems = catalog.validate().joined(separator: "\n")
        #expect(problems.contains("revision is not a 40-hex commit"))
        #expect(problems.contains("sha256 is not 64 lowercase hex"))
        #expect(problems.contains("duplicate entry id"))
        #expect(problems.contains("total_bytes is not the sum"))
        #expect(problems.contains("x/y is not a catalog entry"))
        #expect(problems.contains("recommended without evidence"))
        #expect(problems.contains("profile bad: run_limits are invalid"))
        #expect(problems.contains("is not pinned to the entry's commit"))
    }

    @Test func theResourceRoundTripsThroughTheSnakeCaseCoding() throws {
        let catalog = try ModelCatalog.shipped()
        let data = try ModelCatalog.encoder().encode(catalog)
        let text = try #require(String(data: data, encoding: .utf8))
        #expect(text.contains("\"total_bytes\""))
        #expect(text.contains("\"pinned_at\""))
        #expect(try ModelCatalog.decoder().decode(ModelCatalog.self, from: data) == catalog)
    }
}
