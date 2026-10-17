// Better Cartography — proprietary, see app/LICENSE.
import CryptoKit
import Foundation
@testable import CartoAgent

/// A fake model on local disk and its catalog entry, for installer tests. No network,
/// no Metal: the files are bytes with the names an MLX snapshot needs.
struct InstallFixture {
    let directory: TemporaryDirectory
    let source: URL
    let store: LocalModelStore
    let entry: ModelCatalog.Entry

    static let repo = "test-org/fake-model-4bit"
    static let commitA = String(repeating: "a", count: 40)
    static let commitB = String(repeating: "b", count: 40)
    /// config.json, tokenizer.json, a nested template, the weights (3 MiB) and README.md.
    static let paths = ["config.json", "tokenizer.json", "templates/chat.jinja", "model.safetensors", "README.md"]

    init(repo: String = InstallFixture.repo, commit: String = InstallFixture.commitA, id: String = "fake-model-4bit",
         role: ModelRole = .text, seed: UInt8 = 1, sharing other: InstallFixture? = nil) throws {
        directory = try other?.directory ?? TemporaryDirectory()
        source = directory.url.appending(path: "source-\(id)-\(commit.prefix(4))-\(seed)", directoryHint: .isDirectory)
        store = LocalModelStore(rootDirectory: directory.url.appending(path: "Models", directoryHint: .isDirectory))
        var files: [CatalogFile] = []
        let paths = Self.paths + (role == .vision ? ["preprocessor_config.json"] : [])
        for (index, path) in paths.enumerated() {
            let count = path == "model.safetensors" ? 3 << 20 : 100 + index * 37
            // The weights depend on `seed`; the small files do not, so two commits share blobs.
            let fill = path == "model.safetensors" ? seed : UInt8(index + 1)
            let data = Data((0 ..< count).map { UInt8(truncatingIfNeeded: $0) &+ fill })
            let url = source.appending(path: path)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: url)
            files.append(CatalogFile(path: path, sha256: Self.sha256(data), bytes: Int64(count)))
        }
        entry = ModelCatalog.Entry(id: id, reference: ModelReference(kind: .mlx, repo: repo, revision: commit), role: role,
                                   files: files, totalBytes: files.reduce(0) { $0 + $1.bytes },
                                   licence: .init(spdx: "Apache-2.0", files: ["README.md"]))
    }

    static func sha256(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    func transport(_ plan: FakeTransport.Plan = .init()) -> FakeTransport {
        FakeTransport(root: source, plan: plan)
    }

    func installer(_ transport: any ModelTransport, available: Int64 = .max) -> ModelInstaller {
        ModelInstaller(store: store, transport: transport, availableBytes: { _ in available })
    }

    var consent: InstallConsent { InstallConsent(for: entry) }
    var repoDirectory: URL { store.repoDirectory(repo: entry.repo) }
    var snapshot: URL { store.snapshotDirectory(repo: entry.repo, commit: entry.commit) }
    var staging: URL { store.stagingDirectory(repo: entry.repo, commit: entry.commit) }

    func exists(_ url: URL) -> Bool { FileManager.default.fileExists(atPath: url.path) }

    /// Every event of an install, in order.
    static func events(_ handle: InstallHandle) async -> [InstallEvent] {
        var events: [InstallEvent] = []
        for await event in handle.events { events.append(event) }
        return events
    }
}

extension InstallEvent {
    var installedRecord: InstallRecord? {
        if case .installed(let record) = self { record } else { nil }
    }

    var failure: InstallError? {
        if case .failed(let error) = self { error } else { nil }
    }
}
