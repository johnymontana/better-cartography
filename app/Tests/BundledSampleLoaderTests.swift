// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Observation
import Synchronization
import Testing

private final class BundledSampleTestBundle: NSObject {}

@MainActor @Suite(.serialized)
struct BundledSampleLoaderTests {
    private let type = "com.bettercartography.bcarto.project"

    private func directory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("BundledSample-\(UUID())")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func sample() throws -> URL {
        try #require(Bundle(for: BundledSampleTestBundle.self)
            .url(forResource: "Tetons", withExtension: "bcarto", subdirectory: "Samples"),
            "The real packaged Tetons resource is required; a missing sample is not a passing test")
    }

    private func save(_ document: MapDocument, to url: URL) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: url, ofType: type, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume() }
            }
        }
    }

    @Test func realSampleOpensAsIndependentUntitledDocumentsAndSavesAfterItsTemplateIsRemoved() async throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let resource = try sample()
        let template = root.appendingPathComponent("Tetons.bcarto")
        try FileManager.default.copyItem(at: resource, to: template)
        let original = try Data(contentsOf: template.appendingPathComponent("project.json"))
        let source = Engine()
        try source.openPackage(path: template.path)
        let templateID = source.documentId()
        let first = try await BundledSampleLoader.makeDocument(sampleURL: template)
        defer { first.close() }
        let second = try await BundledSampleLoader.makeDocument(sampleURL: template)
        defer { second.close() }
        let firstID = first.engine.documentId()
        let secondID = second.engine.documentId()
        #expect(firstID != templateID && secondID != templateID && firstID != secondID)
        #expect(first.engine.parentDocumentId() == templateID && second.engine.parentDocumentId() == templateID)
        #expect(first.fileURL == nil && second.fileURL == nil)
        #expect(first.isDocumentEdited && first.hasUnautosavedChanges)
        #expect(second.isDocumentEdited && second.hasUnautosavedChanges)
        #expect(first.windowControllers.isEmpty && second.windowControllers.isEmpty)
        #expect(!first.engine.documentLifecycleControl().isClosed())
        let layers = first.engine.listLayers()
        #expect(Set(layers.map(\.name)) == Set(["Relief", "Lakes", "Rivers", "Towns"]))
        #expect(layers.filter { $0.kind == "terrain" }.count == 1)
        let towns = try #require(layers.first { $0.name == "Towns" })
        let secondBefore = try second.engine.projectJson()
        #expect(first.performEngineEdit("Rename sample layer") {
            try $0.renameLayer(id: towns.id, name: "My Towns")
        })
        #expect(try second.engine.projectJson() == secondBefore)
        #expect(try Data(contentsOf: template.appendingPathComponent("project.json")) == original)
        #expect(try Data(contentsOf: resource.appendingPathComponent("project.json")) == original)

        // The original package must no longer be needed by either document's
        // database or managed terrain leases. Save uses the real NSDocument path.
        try FileManager.default.removeItem(at: template)
        let destination = root.appendingPathComponent("My Tetons.bcarto")
        let chat = first.chatModel
        chat.composer = "Keep my draft"
        let nameChanged = Mutex(false)
        withObservationTracking { _ = chat.documentName } onChange: {
            nameChanged.withLock { $0 = true }
        }
        try await save(first, to: destination)
        #expect(nameChanged.withLock { $0 })
        #expect(chat.documentName == first.displayName && chat.documentName != "Untitled")
        #expect(chat.documentID == firstID && chat.composer == "Keep my draft")
        #expect(first.fileURL == destination && first.engine.documentId() == firstID)
        #expect(!first.isDocumentEdited)
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: destination, ofType: type)
        #expect(reopened.engine.documentId() == firstID)
        #expect(reopened.engine.listLayers().contains { $0.name == "My Towns" })
        #expect(reopened.engine.listLayers().contains { $0.kind == "terrain" })
        let assets = destination.appendingPathComponent("assets/terrain")
        #expect(!((try FileManager.default.contentsOfDirectory(atPath: assets.path)).isEmpty))
        #expect(try second.engine.projectJson() == secondBefore)
    }

    @Test func missingOrDamagedSampleReportsRecoveryWithoutChangingAnExistingDocument() async throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let existing = MapDocument()
        defer { existing.close() }
        try existing.engine.newProject(name: "My existing map")
        existing.markDocumentNonUndoableChange()
        let before = try existing.engine.projectJson()
        let existingID = existing.engine.documentId()
        let registered = NSDocumentController.shared.documents.map(ObjectIdentifier.init)
        let damaged = root.appendingPathComponent("Damaged.bcarto")
        try FileManager.default.createDirectory(at: damaged, withIntermediateDirectories: true)
        try Data("invalid project".utf8).write(to: damaged.appendingPathComponent("project.json"))
        for url in [root.appendingPathComponent("Missing.bcarto"), damaged] {
            do {
                let unexpected = try await BundledSampleLoader.makeDocument(sampleURL: url)
                unexpected.close()
                Issue.record("A missing or damaged sample must not be presented as a loaded map")
            } catch {
                let native = error as NSError
                #expect(native.localizedDescription == "The Tetons sample could not be opened.")
                #expect(native.localizedRecoverySuggestion?.contains("New Map or Open Map") == true)
            }
        }
        #expect(try existing.engine.projectJson() == before)
        #expect(existing.engine.documentId() == existingID && existing.isDocumentEdited)
        #expect(!existing.engine.documentLifecycleControl().isClosed())
        #expect(NSDocumentController.shared.documents.map(ObjectIdentifier.init) == registered)
    }
}
