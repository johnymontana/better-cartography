// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

/// The two app-wide records the model manager window adds (#503): measured stage timings
/// next to the install record, and the first-run setup choice.
struct MeasuredTimingsStoreTests {
    @Test func timingsRoundTripAtTheirCommitAndAreAbsentElsewhere() throws {
        let directory = try TemporaryDirectory()
        let store = LocalModelStore(rootDirectory: directory.url)
        let repo = "test-org/fake-model-4bit"
        let commit = String(repeating: "a", count: 40)
        #expect(store.measuredTimings(repo: repo, commit: commit) == nil)

        let timings = MeasuredStageTimings(repo: repo, commit: commit, coldLoadMs: 1234.5, shaderCompileMs: 310,
                                           warmResponseMs: nil,
                                           host: ["cpu": "Apple M3 Max", "memoryBytes": "68719476736", "os": "Version 27.0.1", "app": "x 0.2.0 (2)"],
                                           appBuild: "0.2.0 (2)")
        try store.writeMeasuredTimings(timings)
        #expect(store.measuredTimingsURL(repo: repo, commit: commit).path
            == store.repoDirectory(repo: repo).appending(path: "measured/\(commit).json").path)
        #expect(store.measuredTimings(repo: repo, commit: commit) == timings)
        #expect(store.measuredTimings(repo: repo, commit: String(repeating: "b", count: 40)) == nil)

        // snake_case on disk, like the install record beside it; nil stays null-free.
        let text = try String(contentsOf: store.measuredTimingsURL(repo: repo, commit: commit), encoding: .utf8)
        #expect(text.contains("\"cold_load_ms\""))
        #expect(text.contains("\"measured_at\""))
        #expect(!text.contains("warm_response_ms"))

        try store.removeMeasuredTimings(repo: repo, commit: commit)
        #expect(store.measuredTimings(repo: repo, commit: commit) == nil)
        try store.removeMeasuredTimings(repo: repo, commit: commit)  // absent is fine
    }

    @Test func aDamagedTimingsFileReadsAsNotMeasured() throws {
        let directory = try TemporaryDirectory()
        let store = LocalModelStore(rootDirectory: directory.url)
        let url = store.measuredTimingsURL(repo: "o/n", commit: String(repeating: "c", count: 40))
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("{".utf8).write(to: url)
        #expect(store.measuredTimings(repo: "o/n", commit: String(repeating: "c", count: 40)) == nil)
    }
}

struct ModelSetupStoreTests {
    @Test func firstRunIsAnAbsentFileAndEveryChoiceRoundTrips() throws {
        let directory = try TemporaryDirectory()
        let models = LocalModelStore(rootDirectory: directory.url.appending(path: "Models", directoryHint: .isDirectory))
        #expect(models.setupURL.lastPathComponent == "setup.json")
        #expect(models.setupURL.deletingLastPathComponent().path == models.rootDirectory.path)
        let store = ModelSetupStore(url: models.setupURL)
        #expect(try store.load() == nil)

        for kind in [ModelSetupChoice.Kind.none, .system, .profile(id: "qwen3-4b-pair")] {
            let choice = ModelSetupChoice(kind: kind, appBuild: "0.2.0 (2)")
            try store.save(choice)
            #expect(try store.load() == choice)
        }
        let text = try String(contentsOf: models.setupURL, encoding: .utf8)
        #expect(text.contains("\"kind\" : \"profile\""))
        #expect(text.contains("\"profile_id\" : \"qwen3-4b-pair\""))
    }

    @Test func anUnreadableChoiceThrowsInsteadOfLookingLikeAFirstRun() throws {
        let directory = try TemporaryDirectory()
        let url = directory.url.appending(path: "setup.json")
        try Data(#"{"kind":"cloud","decided_at":"2026-10-14T00:00:00Z","app_build":"x"}"#.utf8).write(to: url)
        #expect(throws: DecodingError.self) { try ModelSetupStore(url: url).load() }
    }
}
