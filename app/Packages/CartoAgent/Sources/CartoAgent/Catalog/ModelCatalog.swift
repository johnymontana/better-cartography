// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The models the app may install (#42), shipped as a resource inside the signed app
/// bundle: `Catalog/Resources/model-catalog.json`. Every entry is pinned by Hugging Face
/// repo, commit hash and per-file SHA-256 and size (`scripts/model-catalog/pin.py` writes it
/// from the tree API and local hashes; receipts under `docs/qa/model-catalog/`). There is no
/// separate signing key in M3: the catalog is as trustworthy as the app's code signature
/// (update-channel signing is M6 #401). Entries are exactly #499's approved list.
public struct ModelCatalog: Codable, Sendable, Equatable {
    public var schemaVersion: Int
    /// ISO date (`yyyy-MM-dd`) the pins were read.
    public var pinnedAt: String
    public var entries: [Entry]
    /// Candidate pairings, one record each; `recommended` only with #509 evidence.
    public var profiles: [ModelProfile]

    public static let currentSchemaVersion = 1

    public init(schemaVersion: Int = ModelCatalog.currentSchemaVersion, pinnedAt: String, entries: [Entry], profiles: [ModelProfile]) {
        self.schemaVersion = schemaVersion
        self.pinnedAt = pinnedAt
        self.entries = entries
        self.profiles = profiles
    }

    /// One installable model at one commit.
    public struct Entry: Codable, Sendable, Equatable, Identifiable {
        /// Stable id, e.g. `qwen3-4b-instruct-2507-4bit`.
        public var id: String
        /// `kind: .mlx`, the repo, and `revision` = the pinned commit.
        public var reference: ModelReference
        public var role: ModelRole
        /// Every file the snapshot holds, with its SHA-256 and size.
        public var files: [CatalogFile]
        public var totalBytes: Int64
        public var licence: Licence
        public var quantization: String?
        /// Declared by the model's config, not measured.
        public var contextTokens: Int?
        /// Measured resident memory; nil until #509 measures it.
        public var ramEstimateBytes: Int64?
        public var notes: String?

        public init(id: String, reference: ModelReference, role: ModelRole, files: [CatalogFile], totalBytes: Int64,
                    licence: Licence, quantization: String? = nil, contextTokens: Int? = nil,
                    ramEstimateBytes: Int64? = nil, notes: String? = nil) {
            self.id = id
            self.reference = reference
            self.role = role
            self.files = files
            self.totalBytes = totalBytes
            self.licence = licence
            self.quantization = quantization
            self.contextTokens = contextTokens
            self.ramEstimateBytes = ramEstimateBytes
            self.notes = notes
        }

        public var repo: String { reference.repo }
        /// The pinned commit (never a branch name).
        public var commit: String { reference.revision ?? "" }
    }

    public struct Licence: Codable, Sendable, Equatable {
        public var spdx: String
        /// Files of the entry that state the licence.
        public var files: [String]

        public init(spdx: String, files: [String]) {
            self.spdx = spdx
            self.files = files
        }
    }

    public func entry(id: String) -> Entry? { entries.first { $0.id == id } }
    public func entry(repo: String) -> Entry? { entries.first { $0.repo == repo } }
    public func profile(id: String) -> ModelProfile? { profiles.first { $0.id == id } }

    /// Problems that make the catalog unusable; empty when it is valid.
    public func validate() -> [String] {
        var problems: [String] = []
        if schemaVersion != Self.currentSchemaVersion {
            problems.append("schema_version \(schemaVersion) is not \(Self.currentSchemaVersion)")
        }
        var ids = Set<String>()
        var repos = Set<String>()
        for entry in entries {
            if !ids.insert(entry.id).inserted { problems.append("duplicate entry id \(entry.id)") }
            if !repos.insert(entry.repo).inserted { problems.append("duplicate repo \(entry.repo)") }
            if entry.reference.kind != .mlx { problems.append("\(entry.id): kind is not mlx") }
            if !Self.isHex(entry.commit, count: 40) { problems.append("\(entry.id): revision is not a 40-hex commit") }
            if entry.files.isEmpty { problems.append("\(entry.id): no files") }
            var paths = Set<String>()
            for file in entry.files {
                if !paths.insert(file.path).inserted { problems.append("\(entry.id): duplicate file \(file.path)") }
                if !Self.isHex(file.sha256, count: 64) { problems.append("\(entry.id): \(file.path) sha256 is not 64 lowercase hex") }
                if file.bytes <= 0 { problems.append("\(entry.id): \(file.path) has no bytes") }
                if file.path.isEmpty || file.path.hasPrefix("/") || file.path.split(separator: "/").contains(where: { $0 == ".." || $0 == "." }) {
                    problems.append("\(entry.id): \(file.path) is not a relative path inside the snapshot")
                }
            }
            if entry.files.reduce(Int64(0), { $0 + $1.bytes }) != entry.totalBytes {
                problems.append("\(entry.id): total_bytes is not the sum of its files")
            }
            if entry.licence.spdx.isEmpty { problems.append("\(entry.id): licence has no SPDX id") }
            for file in entry.licence.files where !paths.contains(file) {
                problems.append("\(entry.id): licence file \(file) is not one of its files")
            }
        }
        var profileIDs = Set<String>()
        for profile in profiles {
            if !profileIDs.insert(profile.id).inserted { problems.append("duplicate profile id \(profile.id)") }
            for (role, reference) in [(ModelRole.text, Optional(profile.text)), (.vision, profile.vision)] {
                guard let reference else { continue }
                if reference.kind == .system {
                    if reference.repo != ModelProfile.systemRepo {
                        problems.append("profile \(profile.id): system reference is not \(ModelProfile.systemRepo)")
                    }
                } else if let entry = entry(repo: reference.repo) {
                    if entry.reference != reference {
                        problems.append("profile \(profile.id): \(reference.repo) is not pinned to the entry's commit")
                    }
                    if role == .vision, entry.role != .vision {
                        problems.append("profile \(profile.id): \(entry.id) is not a vision model")
                    }
                } else {
                    problems.append("profile \(profile.id): \(reference.repo) is not a catalog entry")
                }
            }
            if profile.recommended, profile.evidence?.isEmpty ?? true {
                problems.append("profile \(profile.id): recommended without evidence")
            }
            if let limits = profile.runLimits, !limits.isValid {
                problems.append("profile \(profile.id): run_limits are invalid")
            }
        }
        return problems
    }

    static func isHex(_ text: String, count: Int) -> Bool {
        text.count == count && text.allSatisfy { ("0" ... "9").contains($0) || ("a" ... "f").contains($0) }
    }

    // MARK: - Reading

    /// The catalog shipped in this build. Throws when the resource is absent, does not
    /// decode or does not validate.
    public static func shipped() throws -> ModelCatalog {
        guard let url = Bundle.module.url(forResource: "model-catalog", withExtension: "json", subdirectory: "Resources")
            ?? Bundle.module.url(forResource: "model-catalog", withExtension: "json") else {
            throw CatalogError.resourceMissing
        }
        return try load(from: url)
    }

    public static func load(from url: URL) throws -> ModelCatalog {
        let catalog = try decoder().decode(ModelCatalog.self, from: Data(contentsOf: url))
        let problems = catalog.validate()
        guard problems.isEmpty else { throw CatalogError.invalid(problems) }
        return catalog
    }

    /// snake_case JSON, as the resource and the receipts are written.
    public static func decoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }

    public static func encoder() -> JSONEncoder {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }
}

/// One file of a catalog entry.
public struct CatalogFile: Codable, Sendable, Hashable {
    /// Relative to the snapshot directory.
    public var path: String
    /// 64 lowercase hex characters.
    public var sha256: String
    public var bytes: Int64

    public init(path: String, sha256: String, bytes: Int64) {
        self.path = path
        self.sha256 = sha256
        self.bytes = bytes
    }
}

public enum CatalogError: Error, Sendable, Equatable {
    case resourceMissing
    case invalid([String])
}
