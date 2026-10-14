// Better Cartography — proprietary, see app/LICENSE.
#if DEBUG
import Foundation

/// Repeatable native QA only. One existing decoder, no alternate admission policy
/// and no writes to the user's model store or preferences. Absent from Release.
public enum DebugResourceProfileFixture {
    public enum FixtureError: Error, LocalizedError, Sendable {
        case invalid(String)
        public var errorDescription: String? {
            switch self { case .invalid(let message): "The Debug resource profile fixture is invalid: " + message }
        }
    }
    public static func load(arguments: [String], bundleValue: Any?) throws -> ResourceProfile? {
        let option = "-AgentResourceProfileFixture"
        let matches = arguments.indices.filter { arguments[$0] == option }
        let path: String
        if let index = matches.first {
            guard matches.count == 1, index + 1 < arguments.count, !arguments[index + 1].hasPrefix("-") else {
                throw FixtureError.invalid("provide one temporary JSON path after \(option)")
            }
            path = arguments[index + 1]
        } else {
            guard let bundleValue else { return nil }
            guard let value = bundleValue as? String else { throw FixtureError.invalid("bundle fixture path must be text") }
            path = value
        }
        guard path.hasPrefix("/"), !path.isEmpty else { throw FixtureError.invalid("use an absolute temporary JSON path") }
        let url = URL(fileURLWithPath: path).standardizedFileURL.resolvingSymlinksInPath()
        let roots = [URL(fileURLWithPath: "/private/tmp"), FileManager.default.temporaryDirectory]
            .map { $0.standardizedFileURL.resolvingSymlinksInPath().path + "/" }
        guard roots.contains(where: url.path.hasPrefix), url.pathExtension.lowercased() == "json" else {
            throw FixtureError.invalid("the JSON must be inside a temporary directory")
        }
        guard let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= 64 * 1024,
              let profile = try? ResourceProfileStore(url: url).load() else {
            throw FixtureError.invalid("the file is missing, too large, or cannot be decoded")
        }
        guard ResourceProfile.builtIn.contains(where: { $0.id == profile.id }),
              (1...2).contains(profile.residentModelLimit), profile.weightsBudgetBytes >= 0,
              profile.kvCacheBudgetBytes >= 0, profile.declaredBudgetBytes > 0,
              profile.weightsBudgetBytes <= profile.declaredBudgetBytes,
              profile.kvCacheBudgetBytes <= profile.declaredBudgetBytes,
              profile.engineTerrainLedgerBytes == 512 << 20 else {
            throw FixtureError.invalid("use a known profile with valid declared budgets and the existing native terrain bound")
        }
        return profile
    }
}
#endif
