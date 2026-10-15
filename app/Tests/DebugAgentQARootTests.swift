// Better Cartography — proprietary, see app/LICENSE.
#if DEBUG
import Foundation
import Testing

struct DebugAgentQARootTests {
    private func directory() throws -> URL {
        let root = FileManager.default.temporaryDirectory.appending(path: "ChatQA45-\(UUID())", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false,
                                                 attributes: [.posixPermissions: 0o700])
        return root.resolvingSymlinksInPath().standardizedFileURL
    }

    @Test func explicitOwnedRootHasSeparateRealStoresAndBothNativeEntryPointsUseOneLoader() throws {
        let root = try directory(); defer { try? FileManager.default.removeItem(at: root) }
        #expect(try DebugAgentQARoot.load(arguments: ["app"], bundleValue: nil) == nil)
        let metadata = try #require(try DebugAgentQARoot.load(arguments: ["app"], bundleValue: root.path))
        let argument = try DebugAgentQARoot.load(arguments: ["app", "--agent-qa-root", root.path], bundleValue: "/invalid/unread")
        #expect(metadata == root && argument == metadata)
        for name in ["Models", "Conversations"] {
            let attributes = try FileManager.default.attributesOfItem(atPath: root.appending(path: name).path)
            #expect((attributes[.posixPermissions] as? NSNumber)?.intValue == 0o700)
            #expect(attributes[.type] as? FileAttributeType == .typeDirectory)
        }
        #expect(try FileManager.default.contentsOfDirectory(atPath: root.appending(path: "Models").path).isEmpty,
                "The fixture never picks a profile or records a first-run answer")
    }

    @Test func invalidRootOrMetadataFailsRatherThanUsingDefaultUserStorage() throws {
        let root = try directory(); defer { try? FileManager.default.removeItem(at: root) }
        let invalid: [([String], Any?)] = [
            (["app", "--agent-qa-root"], nil),
            (["app", "--agent-qa-root", root.path, "--agent-qa-root", root.path], nil),
            (["app"], NSNumber(value: 42)), (["app"], "relative/path"),
            (["app"], NSHomeDirectory()),
            (["app"], root.appending(path: "absent").path),
        ]
        for (arguments, metadata) in invalid {
            #expect(throws: DebugAgentQARoot.FixtureError.self) {
                try DebugAgentQARoot.load(arguments: arguments, bundleValue: metadata)
            }
        }
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: root.path)
        #expect(throws: DebugAgentQARoot.FixtureError.self) {
            try DebugAgentQARoot.load(arguments: ["app"], bundleValue: root.path)
        }
    }

    @Test func storeDirectoryCannotRedirectTheFixtureIntoUserStorage() throws {
        let root = try directory(); let target = try directory()
        defer { try? FileManager.default.removeItem(at: root); try? FileManager.default.removeItem(at: target) }
        try FileManager.default.createSymbolicLink(at: root.appending(path: "Models"), withDestinationURL: target)
        #expect(throws: DebugAgentQARoot.FixtureError.self) {
            try DebugAgentQARoot.load(arguments: ["app"], bundleValue: root.path)
        }
        #expect(try FileManager.default.contentsOfDirectory(atPath: target.path).isEmpty)
    }
}
#endif
