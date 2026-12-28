// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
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

    @Test func reviewedRiverWeightPreservesTownCorrectionsAcrossUndoAndReopen() async throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let document = try await BundledSampleLoader.makeDocument(sampleURL: sample())
        defer { document.close() }
        let engine = document.engine
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let river = try #require(engine.listLayers().first { $0.name == "Rivers" }).id
        let town = try #require(engine.listLayers().first { $0.name == "Towns" }).id
        let pins = try engine.labelOverrides(layerId: town)
        try #require(pins.contains { $0.labelOverride.position != nil })
        let features = try engine.queryTable(layerId: town, query: TableQuery(offset: 0, limit: 10, sort: nil, filter: nil))
            .rows.map(\.featureId).filter { id in !pins.contains { $0.featureId == id } }
        try #require(features.count >= 2)
        manager.beginUndoGrouping()
        let prepared = document.performEngineEdit("Correct names", onError: { Issue.record($0) }) { engine in
            _ = try engine.setLabelOverride(layerId: town, featureId: features[0],
                labelOverride: .init(position: nil, rotationDeg: nil, hidden: true, text: nil))
            return try engine.setLabelOverride(layerId: town, featureId: features[1],
                labelOverride: .init(position: nil, rotationDeg: nil, hidden: false, text: "Visitor center"))
        }
        manager.endUndoGrouping()
        try #require(prepared)
        func overrides(_ engine: Engine) throws -> JSONValue {
            let request = JSONValue.object(["layer_id": .string(town)])
            let outcome = Outcome.decode(try engine.invoke(operationId: "label.override.list", argumentsJson: request.jsonText,
                                                          expectedRevision: nil, idempotencyKey: nil))
            guard case .success(_, let result, _) = outcome else { throw CocoaError(.coderInvalidValue) }
            return result
        }
        let names = try overrides(engine)
        let townStyle = try engine.getStyle(layerId: town)
        let before = try engine.getStyle(layerId: river)
        let revision = engine.revision()
        let request: JSONValue = .object([
            "operation_id": .string("river-emphasis"), "title": .string("Stronger rivers"),
            "rationale": .string("Increase line weight without moving names."), "base_revision": .integer(Int64(revision)),
            "steps": .array([.object(["operation": .string("style.simple.set"),
                "arguments": .object(["layer_id": .string(river), "width": .number(1.1)])])])])
        let outcome = Outcome.decode(try engine.invoke(operationId: "agent.proposal.begin", argumentsJson: request.jsonText,
                                                      expectedRevision: revision, idempotencyKey: nil))
        let model = document.proposalModel
        model.accept(.init(key: .init(runID: UUID(), index: 1), operationID: "agent.proposal.begin",
                           arguments: request, expectedRevision: revision, outcome: outcome))
        // The real Tetons comparison prepares and renders both relief surfaces.
        let deadline = Date().addingTimeInterval(300)
        while model.isBusy, Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        try #require(model.canApply && model.isCardVisible)
        #expect(engine.revision() == revision)
        await model.apply()
        #expect(engine.revision() == revision + 1)
        let after = try engine.getStyle(layerId: river)
        #expect(try JSONValue.parse(after) == JSONValue.parse(before.replacingOccurrences(of: "0.8", with: "1.1")))
        #expect(try overrides(engine) == names)
        manager.undo()
        #expect(try engine.getStyle(layerId: river) == before)
        #expect(try overrides(engine) == names)
        manager.redo()
        let file = root.appendingPathComponent("Edited.bcarto")
        try await save(document, to: file)
        let reopened = Engine()
        try reopened.openPackage(path: file.path)
        #expect(try reopened.getStyle(layerId: river) == after)
        #expect(try reopened.getStyle(layerId: town) == townStyle)
        #expect(try overrides(reopened) == names)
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

    @Test func anotherReadOnlyInstallationIsAnImmutableTemplateNotAFinderCopy() async throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let original = root.appendingPathComponent("First installation.bcarto")
        try FileManager.default.copyItem(at: sample(), to: original)
        let registryDirectory = root.appendingPathComponent("IdentityRegistry")
        let identities = DocumentFileIdentityRegistry(directory: registryDirectory)
        let firstInstallation = Engine()
        try identities.read(engine: firstInstallation, from: original)
        let templateID = firstInstallation.documentId()
        let registryBefore = try Data(contentsOf: registryDirectory.appendingPathComponent("registry.json"))
        let secondInstallation = root.appendingPathComponent("Read-only installation.bcarto")
        try FileManager.default.copyItem(at: original, to: secondInstallation)
        let project = secondInstallation.appendingPathComponent("project.json")
        let before = try Data(contentsOf: project)
        // A different physical package carrying this ID ordinarily requires a
        // durable Finder-copy fork. A bundled installation must never do that.
        try FileManager.default.setAttributes([.posixPermissions: 0o444], ofItemAtPath: project.path)
        try FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: secondInstallation.path)
        defer {
            try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: secondInstallation.path)
            try? FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: project.path)
        }
        let document = try await BundledSampleLoader.makeDocument(sampleURL: secondInstallation,
                                                                 identityRegistry: identities)
        defer { document.close() }
        #expect(document.engine.documentId() != templateID)
        #expect(document.engine.parentDocumentId() == templateID)
        #expect(document.fileURL == nil && document.isDocumentEdited)
        #expect(document.engine.listLayers().count == 4)
        #expect(try Data(contentsOf: project) == before)
        #expect(try Data(contentsOf: original.appendingPathComponent("project.json")) == before)
        #expect(try Data(contentsOf: registryDirectory.appendingPathComponent("registry.json")) == registryBefore)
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
