// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

struct LinkedImageGrantTests {
    @Test func aSecondChangedDigestInvalidatesTheDisplayedPreflightEvidence() throws {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        func inventory(_ digest: String) throws -> LinkedImageInventory {
            let link: [String: Any] = ["bookmark": "grant", "last_hash": "accepted", "observed_hash": digest,
                                       "source_name": "lookout.png", "portability": "unknown", "status": "changed", "users": []]
            let value: [String: Any] = ["document_id": "map", "instance": 1, "revision": 4, "links": [link]]
            return try decoder.decode(LinkedImageInventory.self, from: JSONSerialization.data(withJSONObject: value))
        }
        let first = try inventory("first replacement")
        let next = try inventory("second replacement")
        #expect(first.revision == next.revision)
        #expect(first.links.first?.status == next.links.first?.status)
        #expect(first.links != next.links)
    }

    @Test func revokedSecurityScopeCannotUseAnAmbientReadableFile() throws {
        let source = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let bytes = Data([1, 2, 3])
        try bytes.write(to: source)
        defer { try? FileManager.default.removeItem(at: source) }
        #expect(try Data(contentsOf: source) == bytes)
        let check = try LinkedImageGrant.readResolved(source, securityScoped: true, startAccess: { _ in false })
        if case .unverified = check {} else {
            Issue.record("Revoked security-scoped access must require reauthorization.")
        }
    }

    @Test func aGrantOnlyFollowsAnExplicitDocumentCopy() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let source = directory.appendingPathComponent("Osborne.png")
        let bytes = Data([1, 2, 3])
        try bytes.write(to: source)
        let store = LinkedImageGrantStore(directory: directory.appendingPathComponent("grants"))
        let original = UUID().uuidString
        let copy = UUID().uuidString
        let grant = try LinkedImageGrant(url: source, portability: "restricted", documentID: original)
        let token = try store.register(grant)

        #expect(store.grant(token, documentID: copy) == nil)
        #expect(store.grant("../" + token, documentID: original) == nil)
        try store.copyGrants([token], from: UUID().uuidString, to: copy)
        #expect(store.grant(token, documentID: copy) == nil)
        try store.copyGrants([token], from: original, to: copy)
        let fork = try #require(store.grant(token, documentID: copy))
        if case .unverified = fork.read(documentID: copy, permission: "permitted") {} else {
            Issue.record("Editing a document's portability must not extend the account grant.")
        }
        guard case let .read(data, stamp) = fork.read(documentID: copy, permission: "restricted") else {
            Issue.record("The copied document could not resolve its explicitly granted source.")
            return
        }
        #expect(data == bytes)
        if case .unchanged = fork.read(documentID: copy, permission: "restricted", unchanged: stamp) {} else {
            Issue.record("An unchanged original should not be reread during polling.")
        }
        let moved = directory.appendingPathComponent("moved.png")
        try FileManager.default.moveItem(at: source, to: moved)
        if case .missing = fork.read(documentID: copy, permission: "restricted") {} else {
            Issue.record("Moving the source must require an explicit relink.")
        }
        #expect(store.grant(token, documentID: original) != nil)
    }
}
