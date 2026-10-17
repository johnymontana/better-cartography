// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Where installed model weights live (#41 defines it; #42 installs and verifies
/// into it). The layout under `rootDirectory` is the Hugging Face cache layout, so
/// the app, the debug probe's test preparation and #42 share one store:
///
///     <root>/models--<org>--<name>/refs/<ref>               (a commit hash)
///     <root>/models--<org>--<name>/snapshots/<commit>/      config.json, tokenizer*.json,
///                                                           *.safetensors, model.safetensors.index.json
///
/// Reading the store never downloads and never contacts the network.
public protocol ModelStore: Sendable {
    /// Default `~/Library/Application Support/Better Cartography/Models`.
    var rootDirectory: URL { get }
    /// The complete installed snapshot of `reference`, or `.assetsMissing` /
    /// `.assetsIncomplete` saying what is absent.
    func installedSnapshot(for reference: ModelReference) throws(ProviderError) -> InstalledModel
    /// The snapshot directory of `repo` at `refs/main` when installed, else a path
    /// under the root that does not exist (for `MLXLanguageModel.weightsLocation`,
    /// whose availability then reports `.modelNotDownloaded`).
    func weightsDirectory(repo: String) -> URL
}

extension ModelStore {
    /// The same resolved snapshot with the files required by its explicit role.
    /// This is a query, not installation or hash verification; existing store
    /// witnesses remain unchanged and every caller shares the runtime validator.
    public func installedSnapshot(for reference: ModelReference, role: ModelRole) throws(ProviderError) -> InstalledModel {
        let installed = try installedSnapshot(for: reference)
        let missing = LocalModelStore.missingFiles(in: installed.directory, listing: installed.files, role: role)
        guard missing.isEmpty else { throw .assetsIncomplete(repo: reference.repo, missing: missing) }
        return installed
    }
}

/// A complete snapshot on disk.
public struct InstalledModel: Sendable, Equatable {
    public var reference: ModelReference
    public var commit: String
    public var directory: URL
    /// File names in the snapshot, sorted.
    public var files: [String]
    /// Bytes of the files the snapshot links to.
    public var bytes: Int64

    public init(reference: ModelReference, commit: String, directory: URL, files: [String], bytes: Int64) {
        self.reference = reference
        self.commit = commit
        self.directory = directory
        self.files = files
        self.bytes = bytes
    }
}
