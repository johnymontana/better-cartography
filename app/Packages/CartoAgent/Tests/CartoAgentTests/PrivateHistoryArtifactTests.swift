// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
struct PrivateHistoryArtifactTests {
    @Test(arguments: [false, true])
    func aCompletePrivateCandidatePrecedesAdmissionAndAtomicPublication(existing: Bool) throws {
        let directory = try TemporaryDirectory()
        let destination = directory.url.appendingPathComponent("owned-history.json")
        let original = Data("old public destination".utf8), body = Data("complete synthetic transcript".utf8)
        if existing {
            try original.write(to: destination)
            try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: destination.path)
        }
        let count = try PrivateHistoryArtifact.write(body, to: destination, admitPublication: {
            let staged = ((try? FileManager.default.contentsOfDirectory(at: directory.url, includingPropertiesForKeys: nil)) ?? [])
                .filter { $0.lastPathComponent.hasPrefix(".history-export-") }
            #expect(staged.count == 1)
            if let root = staged.first {
                #expect(ConversationFixtures.posixMode(root) == 0o700)
                let candidate = root.appendingPathComponent("artifact")
                #expect(ConversationFixtures.posixMode(candidate) == 0o600)
                #expect((try? Data(contentsOf: candidate)) == body)
            }
            #expect((try? Data(contentsOf: destination)) == (existing ? original : nil))
            return true
        })
        #expect(count == Int64(body.count))
        #expect(try Data(contentsOf: destination) == body)
        #expect(ConversationFixtures.posixMode(destination) == 0o600)
        #expect(try FileManager.default.contentsOfDirectory(atPath: directory.url.path) == [destination.lastPathComponent])
    }

    @Test func stopAndFailedRenamePreserveTheOriginalDestinationAndRemovePrivateStaging() throws {
        let directory = try TemporaryDirectory()
        let destination = directory.url.appendingPathComponent("kept.json")
        let original = Data("keep this file".utf8)
        try original.write(to: destination)
        #expect(throws: ConversationStoreError.publicationRefused) {
            try PrivateHistoryArtifact.write(Data("not published".utf8), to: destination, admitPublication: { false })
        }
        #expect(try Data(contentsOf: destination) == original)
        let refused = directory.url.appendingPathComponent("directory-target", isDirectory: true)
        try FileManager.default.createDirectory(at: refused, withIntermediateDirectories: false)
        let marker = refused.appendingPathComponent("marker")
        try original.write(to: marker)
        #expect(throws: ConversationStoreError.self) {
            try PrivateHistoryArtifact.write(Data("cannot replace a directory".utf8), to: refused, admitPublication: { true })
        }
        #expect(try Data(contentsOf: marker) == original)
        #expect(try FileManager.default.contentsOfDirectory(atPath: directory.url.path).allSatisfy { !$0.hasPrefix(".history-export-") })
    }

    @Test func bothExportsRefusePrivateSourcePathsAndReturnTheirActualPublishedByteCounts() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, ConversationFixtures.documentID())
        let fixture = try ConversationFixtures.seed(store)
        let alias = directory.url.appendingPathComponent("private-alias", isDirectory: true)
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: service.rootDirectory)
        let before = try Data(contentsOf: store.fileURL)
        for url in [store.fileURL, alias.appendingPathComponent(store.fileURL.lastPathComponent)] {
            #expect(throws: ConversationStoreError.protectedExportDestination) {
                try service.exportHistory(documentID: store.documentID, conversationID: fixture.conversation, to: url)
            }
            #expect(throws: ConversationStoreError.protectedExportDestination) {
                try DiagnosticsExport.write(service: service, documentID: store.documentID, host: [:], to: url)
            }
        }
        #expect(try Data(contentsOf: store.fileURL) == before)
        let history = directory.url.appendingPathComponent("full-history.json")
        let historyBytes = try service.exportHistory(documentID: store.documentID, conversationID: fixture.conversation, to: history)
        #expect(historyBytes == Int64(try Data(contentsOf: history).count))
        #expect(ConversationFixtures.posixMode(history) == 0o600)
        let diagnostics = directory.url.appendingPathComponent("diagnostics.jsonl")
        let diagnosticBytes = try DiagnosticsExport.write(service: service, documentID: store.documentID, host: [:], to: diagnostics)
        #expect(diagnosticBytes == Int64(try Data(contentsOf: diagnostics).count))
        #expect(ConversationFixtures.posixMode(diagnostics) == 0o600)
    }
    @Test func caseAliasesShareActualOwnersAndCannotOverwritePrivateSourceEvidence() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, ConversationFixtures.documentID())
        let conversation = try store.createConversation(title: "Actual case alias")
        let caseAlias = directory.url.appendingPathComponent("cOnVeRsAtIoNs", isDirectory: true)
        // There is no such alias on a case-sensitive volume.
        guard FileManager.default.fileExists(atPath: caseAlias.path) else { return }
        let other = ConversationService(rootDirectory: caseAlias)
        var lease: HistoryActivityLease? = try store.retainActivity(conversationID: conversation)
        #expect(throws: ConversationStoreError.protectedHistory) { try other.remove(documentID: store.documentID) }
        #expect(store.isCurrent && lease != nil)
        let target = caseAlias.appendingPathComponent(store.fileURL.lastPathComponent)
        let before = try Data(contentsOf: store.fileURL)
        #expect(throws: ConversationStoreError.protectedExportDestination) {
            try service.exportHistory(documentID: store.documentID, conversationID: conversation, to: target)
        }
        #expect(throws: ConversationStoreError.protectedExportDestination) {
            try DiagnosticsExport.write(service: service, documentID: store.documentID, host: [:], to: target)
        }
        #expect(try Data(contentsOf: store.fileURL) == before)
        lease = nil
        try other.remove(documentID: store.documentID)
        #expect(!store.isCurrent && !service.hasStore(documentID: store.documentID))
    }

}
