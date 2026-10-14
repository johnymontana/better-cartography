// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

/// The offline bundle recipe (#503, `scripts/model-catalog/bundle.py`) and the importer
/// (#42, `OfflineBundleImporter`) agree: a bundle the script writes from a verified store
/// imports as verified with `source == .offlineBundle`, a flipped byte in it fails the
/// hash check, and a manifest listing a file the catalog does not is refused before any
/// copy. Runs the real script with a local Python; skipped when none is installed.
struct BundleRecipeRoundTripTests {
    static let repoRoot = URL(filePath: #filePath).deletingLastPathComponent()  // CartoAgentTests
        .deletingLastPathComponent().deletingLastPathComponent()  // Tests, CartoAgent
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()  // Packages, app, repo
    static let script = repoRoot.appending(path: "scripts/model-catalog/bundle.py")

    static var python: URL? {
        ["/opt/homebrew/bin/python3", "/usr/local/bin/python3", "/usr/bin/python3"]
            .map { URL(filePath: $0) }
            .first { FileManager.default.isExecutableFile(atPath: $0.path) }
    }

    struct Built {
        let fixture: InstallFixture
        let catalog: ModelCatalog
        let bundle: URL
        /// An empty store to import into, with its own management facade.
        let target: ModelManagement
        let targetStore: LocalModelStore
    }

    /// A verified install in the fixture's store, then `bundle.py` over it.
    static func build() async throws -> Built? {
        guard let python, FileManager.default.fileExists(atPath: script.path) else { return nil }
        let fixture = try InstallFixture()
        let events = await InstallFixture.events(fixture.installer(fixture.transport()).install(fixture.entry, consent: fixture.consent))
        _ = try #require(events.last?.installedRecord, "\(events)")

        let catalog = ModelCatalog(pinnedAt: "2026-10-13", entries: [fixture.entry], profiles: [])
        let catalogURL = fixture.directory.url.appending(path: "catalog.json")
        try ModelCatalog.encoder().encode(catalog).write(to: catalogURL)
        let notices = fixture.directory.url.appending(path: "notices", directoryHint: .isDirectory)
        let entryNotices = notices.appending(path: fixture.entry.id, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: entryNotices, withIntermediateDirectories: true)
        try Data("Apache License 2.0 (fixture)\n".utf8).write(to: entryNotices.appending(path: "LICENSE"))
        try Data("Fixture notice\n".utf8).write(to: entryNotices.appending(path: "NOTICE"))
        let bundle = fixture.directory.url.appending(path: "Better-Cartography-test-models", directoryHint: .isDirectory)

        let process = Process()
        process.executableURL = python
        process.arguments = ["-I", script.path, "--catalog", catalogURL.path, "--models", fixture.store.rootDirectory.path,
                             "--notices", notices.path, "--notice-pins", "none", "--output", bundle.path]
        let errors = Pipe()
        process.standardError = errors
        process.standardOutput = Pipe()
        try process.run()
        process.waitUntilExit()
        let stderr = String(decoding: errors.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        try #require(process.terminationStatus == 0, "bundle.py failed: \(stderr)")

        let targetStore = LocalModelStore(rootDirectory: fixture.directory.url.appending(path: "Imported", directoryHint: .isDirectory))
        let target = ModelManagement(store: targetStore, catalog: catalog,
                                     installer: ModelInstaller(store: targetStore, transport: fixture.transport(),
                                                               availableBytes: { _ in .max }),
                                     unload: { _ in })
        return Built(fixture: fixture, catalog: catalog, bundle: bundle, target: target, targetStore: targetStore)
    }

    @Test func aBundleTheRecipeWritesImportsVerified() async throws {
        guard let built = try await Self.build() else { return }
        let entry = built.fixture.entry
        // The layout the importer reads, plus the notices and checksums the recipe adds.
        let manifestURL = built.bundle.appending(path: OfflineBundleImporter.manifestName)
        let manifest = try ModelCatalog.decoder().decode(OfflineBundleImporter.Manifest.self, from: Data(contentsOf: manifestURL))
        #expect(manifest == OfflineBundleImporter.manifest(for: [entry], catalogPinnedAt: "2026-10-13"))
        for name in ["LICENSE", "NOTICE"] {
            #expect(FileManager.default.fileExists(atPath: built.bundle.appending(path: "notices/\(entry.id)/\(name)").path))
        }
        let sums = try String(contentsOf: built.bundle.appending(path: "SHA256SUMS"), encoding: .utf8)
        #expect(sums.contains("  \(OfflineBundleImporter.manifestName)\n"))
        for file in entry.files {
            #expect(sums.contains("\(file.sha256)  models--test-org--fake-model-4bit/\(entry.commit)/\(file.path)\n"))
        }

        let handle = try await built.target.importBundle(at: built.bundle, consent: InstallConsent(for: entry))
        let events = await InstallFixture.events(handle)
        let record = try #require(events.last?.installedRecord, "\(events)")
        #expect(record.source == .offlineBundle(path: built.bundle.path))
        #expect(built.targetStore.installState(for: entry) == .verified(record))
    }

    @Test func aFlippedByteInTheBundleFailsTheHashCheck() async throws {
        guard let built = try await Self.build() else { return }
        let entry = built.fixture.entry
        let weights = DirectoryTransport.entryDirectory(in: built.bundle, repo: entry.repo, commit: entry.commit)
            .appending(path: "model.safetensors")
        var data = try Data(contentsOf: weights)
        data[1000] ^= 0x01
        try data.write(to: weights)
        let events = await InstallFixture.events(try await built.target.importBundle(at: built.bundle, consent: InstallConsent(for: entry)))
        guard case .hashMismatch(let file, _, _) = try #require(events.last?.failure, "\(events)") else {
            Issue.record("expected a hash mismatch, got \(String(describing: events.last))")
            return
        }
        #expect(file == "model.safetensors")
        // Nothing went live; the files that did verify stay staged for a retry.
        #expect(!built.targetStore.installState(for: entry).isVerified)
        #expect(!FileManager.default.fileExists(atPath: built.targetStore.snapshotDirectory(repo: entry.repo, commit: entry.commit).path))
    }

    @Test func aManifestListingAFileTheCatalogDoesNotIsRefusedBeforeCopying() async throws {
        guard let built = try await Self.build() else { return }
        let entry = built.fixture.entry
        let manifestURL = built.bundle.appending(path: OfflineBundleImporter.manifestName)
        var manifest = try ModelCatalog.decoder().decode(OfflineBundleImporter.Manifest.self, from: Data(contentsOf: manifestURL))
        manifest.entries[0].files.append(CatalogFile(path: "extra.bin", sha256: String(repeating: "0", count: 64), bytes: 1))
        try ModelCatalog.encoder().encode(manifest).write(to: manifestURL)
        await #expect(throws: InstallError.bundleMismatch(file: "extra.bin")) {
            try await built.target.importBundle(at: built.bundle, consent: InstallConsent(for: entry))
        }
        #expect(!FileManager.default.fileExists(atPath: built.targetStore.stagingDirectory(repo: entry.repo, commit: entry.commit).path))
    }
}
