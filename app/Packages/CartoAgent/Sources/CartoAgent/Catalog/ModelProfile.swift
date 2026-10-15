// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The models the agent uses, one record per text/vision pairing (#499 disposition): a
/// single-model profile is a catalog edit (`vision` nil, or the same reference in both
/// roles), not a code change. Candidate profiles come from the catalog; none is
/// `recommended` until #509 records evidence on named hardware.
public struct ModelProfile: Codable, Sendable, Equatable, Identifiable {
    public var id: String
    public var name: String
    /// Pinned: `revision` is the catalog commit, or `kind: .system` for Apple's model.
    public var text: ModelReference
    public var vision: ModelReference?
    public var recommended: Bool
    /// Where the recommendation's evidence is recorded; nil while unqualified.
    public var evidence: String?
    /// Optional for backwards-compatible catalog/profile decoding. Nil uses the
    /// documented runner defaults; hardware qualification may set measured limits.
    public var runLimits: AgentRunLimits?

    /// The default candidate pairing's id in the shipped catalog.
    public static let defaultID = "qwen3-4b-pair"
    /// Explicit text-only choice; availability remains an OS prerequisite.
    public static let systemID = "apple-system-local"
    /// `ModelReference(kind: .system, repo: systemRepo)` names `SystemLanguageModel.default`.
    public static let systemRepo = "apple.system.default"
    public static let system = ModelReference(kind: .system, repo: systemRepo)

    public init(id: String, name: String, text: ModelReference, vision: ModelReference?, recommended: Bool = false,
                evidence: String? = nil, runLimits: AgentRunLimits? = nil) {
        self.id = id
        self.name = name
        self.text = text
        self.vision = vision
        self.recommended = recommended
        self.evidence = evidence
        self.runLimits = runLimits
    }

    /// The references by role, text first.
    public var references: [(role: ModelRole, reference: ModelReference)] {
        [(ModelRole.text, text)] + (vision.map { [(ModelRole.vision, $0)] } ?? [])
    }
}

/// The selected profile, `<Models>/profile.json`. App-wide state, not a document edit.
/// Written atomically (a temporary file renamed over the old one), so a crash leaves
/// the previous profile or the new one, never a torn file.
public struct ProfileStore: Sendable {
    public let url: URL

    public init(url: URL) {
        self.url = url
    }

    /// nil when no profile was ever chosen.
    public func load() throws -> ModelProfile? {
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        return try ModelCatalog.decoder().decode(ModelProfile.self, from: Data(contentsOf: url))
    }

    public func save(_ profile: ModelProfile) throws {
        let directory = url.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try AtomicFile.write(ModelCatalog.encoder().encode(profile), to: url)
    }
}

/// Whole-file replacement by `rename(2)` of a sibling temporary file.
enum AtomicFile {
    static func write(_ data: Data, to url: URL) throws {
        let temporary = url.deletingLastPathComponent()
            .appending(path: ".\(url.lastPathComponent).\(UUID().uuidString).tmp")
        do {
            try data.write(to: temporary)
            guard rename(temporary.path, url.path) == 0 else {
                throw CocoaError(.fileWriteUnknown, userInfo: [NSFilePathErrorKey: url.path,
                                                               NSUnderlyingErrorKey: POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)])
            }
        } catch {
            try? FileManager.default.removeItem(at: temporary)
            throw error
        }
    }
}
