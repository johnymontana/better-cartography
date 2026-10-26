// Better Cartography — proprietary, see app/LICENSE.
import CryptoKit
import Darwin
import Foundation

enum BundledSkillError: Error, LocalizedError, Sendable {
    case invalid(String)
    var errorDescription: String? {
        switch self { case .invalid(let reason): "Bundled skills are unavailable: \(reason). Restore the application's bundled skills resources." }
    }
}

/// An immutable snapshot of the fixed product catalog. No model path is accepted.
public struct BundledSkillLibrary: Sendable {
    static let ids = ["projection-selection", "style-labels", "export", "catalog-plans"]
    private struct Record: Sendable { let bytes: Data; let skill: BundledSkill }
    private let records: [String: Record]

    public init(directory: URL, manifest: CapabilityManifest) throws {
        let root = open(directory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW)
        guard root >= 0 else { throw BundledSkillError.invalid("cannot open the trusted resource folder") }
        defer { close(root) }
        var records: [String: Record] = [:]
        for id in Self.ids {
            let fd = openat(root, id + ".md", O_RDONLY | O_NOFOLLOW | O_NONBLOCK)
            guard fd >= 0 else { throw BundledSkillError.invalid("missing or unsafe \(id).md") }
            let data: Data
            do {
                defer { close(fd) }
                var info = stat()
                guard fstat(fd, &info) == 0, info.st_mode & mode_t(S_IFMT) == mode_t(S_IFREG),
                      info.st_size >= 0, info.st_size <= ResultDelivery.resultLimit else {
                    throw BundledSkillError.invalid("\(id).md is not a bounded regular file")
                }
                var bytes = [UInt8](repeating: 0, count: ResultDelivery.resultLimit + 1)
                var count = 0
                while count < bytes.count {
                    let n = bytes.withUnsafeMutableBytes { buffer in
                        Darwin.read(fd, buffer.baseAddress?.advanced(by: count), buffer.count - count)
                    }
                    if n < 0 && errno == EINTR { continue }
                    guard n >= 0 else { throw BundledSkillError.invalid("cannot read \(id).md") }
                    if n == 0 { break }
                    count += n
                }
                guard count <= ResultDelivery.resultLimit else { throw BundledSkillError.invalid("\(id).md exceeds its byte bound") }
                data = Data(bytes.prefix(count))
            }
            records[id] = Record(bytes: data, skill: try Self.parse(data, id: id, manifest: manifest))
        }
        self.records = records
    }

    public func read(id: String) throws -> BundledSkill {
        guard let record = records[id] else { throw BundledSkillError.invalid("unknown skill ID") }
        return record.skill
    }

    /// Deliberately not general YAML: three exact keys and a JSON string/array.
    private static func parse(_ data: Data, id: String, manifest: CapabilityManifest) throws -> BundledSkill {
        guard let file = String(data: data, encoding: .utf8), file.hasPrefix("---\n"),
              let end = file.range(of: "\n---\n", range: file.index(file.startIndex, offsetBy: 4)..<file.endIndex) else {
            throw BundledSkillError.invalid("invalid UTF-8 or front matter in \(id).md")
        }
        var fields: [String: String] = [:]
        for line in file[file.index(file.startIndex, offsetBy: 4)..<end.lowerBound].split(separator: "\n", omittingEmptySubsequences: false) {
            let parts = line.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
            guard parts.count == 2 else { throw BundledSkillError.invalid("invalid front matter line") }
            let key = parts[0].trimmingCharacters(in: .whitespaces)
            guard ["id", "version", "tools"].contains(key), fields[key] == nil else {
                throw BundledSkillError.invalid("unknown or repeated front matter field")
            }
            fields[key] = parts[1].trimmingCharacters(in: .whitespaces)
        }
        guard fields.count == 3, fields["id"] == id,
              let rawVersion = fields["version"], let version = try? JSONDecoder().decode(String.self, from: Data(rawVersion.utf8)),
              let rawTools = fields["tools"], let tools = try? JSONDecoder().decode([String].self, from: Data(rawTools.utf8)),
              Set(tools).count == tools.count, !tools.isEmpty,
              tools.allSatisfy({ manifest.row(id: $0)?.isImplemented == true }) else {
            throw BundledSkillError.invalid("invalid identity or unimplemented tools in \(id).md")
        }
        let identity = SkillIdentity(id: id, version: version,
            sha256: SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined())
        let text = String(file[end.upperBound...])
        guard identity.isValid, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw BundledSkillError.invalid("invalid version or empty body in \(id).md")
        }
        return BundledSkill(identity: identity, tools: tools, text: text)
    }

}
