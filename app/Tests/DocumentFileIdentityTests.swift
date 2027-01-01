// Better Cartography — proprietary, see app/LICENSE.
import AppKit
@testable import CartoAgent
import CartoEngine
import Foundation
import ObjectiveC
import Testing

/// Exercise actual package files and the production identity registry. Every
/// registry and conversation store lives in a disposable test directory.
@MainActor @Suite(.serialized)
struct DocumentFileIdentityTests {
    private let type = "com.bettercartography.bcarto.project"
    private let marker = Data("<svg xmlns='http://www.w3.org/2000/svg'/>".utf8)

    private func directory() throws -> URL {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("FileIdentity-\(UUID())")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        return root
    }

    private func fixture(in root: URL) throws -> URL {
        let source = root.appendingPathComponent("places.geojson")
        try Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"A","name":"Original place"},"geometry":{"type":"Point","coordinates":[1,1]}}]}"#.utf8)
            .write(to: source)
        let svg = root.appendingPathComponent("pin.svg")
        try marker.write(to: svg)
        let engine = Engine()
        _ = try engine.importVector(path: source.path, name: "Places")
        _ = try engine.importAsset(path: svg.path)
        let package = root.appendingPathComponent("Original.bcarto")
        try engine.savePackage(path: package.path)
        return package
    }

    private func registry(in root: URL) -> DocumentFileIdentityRegistry {
        DocumentFileIdentityRegistry(directory: root.appendingPathComponent("IdentityRegistry"))
    }

    private func project(at package: URL) throws -> Data {
        try Data(contentsOf: package.appendingPathComponent("project.json"))
    }

    private func save(_ document: MapDocument, to package: URL) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: package, ofType: type, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume() }
            }
        }
    }

    @Test func finderCopyPersistsItsOwnIdentityAndHistoryRequiresExplicitImport() throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let original = try fixture(in: root)
        let identities = registry(in: root)
        let first = Engine()
        try identities.read(engine: first, from: original)
        let originalID = first.documentId()
        let originalProject = try project(at: original)
        let history = ConversationService(rootDirectory: root.appendingPathComponent("Conversations"))
        let (parentStore, _) = try history.store(for: originalID, parentDocumentID: nil,
                                                 currentRevision: first.revision(), jobs: NoJobOutcomes(),
                                                 packagePath: original.path)
        defer { parentStore.close() }
        let conversation = try parentStore.createConversation(title: "Original map conversation")
        let originalEvents = parentStore.allEvents()

        let copy = root.appendingPathComponent("Finder copy.bcarto")
        try FileManager.default.copyItem(at: original, to: copy)
        let second = Engine()
        try identities.read(engine: second, from: copy)
        let copyID = second.documentId()
        #expect(copyID != originalID)
        #expect(second.parentDocumentId() == originalID)
        #expect(first.documentId() == originalID)
        #expect(try project(at: original) == originalProject)
        #expect(first.listLayers().map(\.name) == second.listLayers().map(\.name))
        #expect(!history.hasStore(documentID: copyID), "Opening a copy must not create or inherit history")
        let (childStore, _) = try history.store(for: copyID, parentDocumentID: second.parentDocumentId(),
                                                currentRevision: second.revision(), jobs: NoJobOutcomes(),
                                                packagePath: copy.path)
        defer { childStore.close() }
        #expect(childStore.conversations().isEmpty)
        #expect(parentStore.conversations().map(\.id) == [conversation])
        #expect(parentStore.allEvents() == originalEvents)

        // A new registry object and a fresh Engine must read the durable child
        // identity, rather than mint another fork on every open.
        let reopened = Engine()
        try registry(in: root).read(engine: reopened, from: copy)
        #expect(reopened.documentId() == copyID && reopened.parentDocumentId() == originalID)
        #expect(try history.importHistory(from: originalID, into: copyID) == 1)
        #expect(childStore.conversations().map(\.id) == [conversation])
        #expect(parentStore.conversations().map(\.id) == [conversation])
        #expect(parentStore.allEvents() == originalEvents)
        #expect(try project(at: original) == originalProject)
    }

    @Test func copiedDatabaseAndAssetsCanChangeWithoutChangingOriginalBytesOrEngine() throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let original = try fixture(in: root)
        let identities = registry(in: root)
        let first = Engine()
        try identities.read(engine: first, from: original)
        let originalProject = try project(at: original)
        let originalDatabase = try Data(contentsOf: original.appendingPathComponent("data.duckdb"))
        let copy = root.appendingPathComponent("Editable copy.bcarto")
        try FileManager.default.copyItem(at: original, to: copy)
        let second = Engine()
        try identities.read(engine: second, from: copy)
        let layer = try #require(second.listLayers().first)
        let csv = root.appendingPathComponent("copy-values.csv")
        try Data("code,score\nA,9\n".utf8).write(to: csv)
        let joined = try second.joinTable(layerId: layer.id, path: csv.path, key: "code", otherKey: "code",
                                          columns: ["score"], prefix: "copy_")
        #expect(joined.matched == 1)
        #expect(try second.describeLayer(layerId: layer.id).columns.contains { $0.name == "copy_score" })
        #expect(try !first.describeLayer(layerId: layer.id).columns.contains { $0.name == "copy_score" })
        let changedMarker = Data("<svg xmlns='http://www.w3.org/2000/svg'><circle r='2'/></svg>".utf8)
        try second.setAssets(files: [AssetFile(name: "pin.svg", data: changedMarker)])
        #expect(try Data(first.assetData(name: "pin.svg")) == marker)
        #expect(try Data(second.assetData(name: "pin.svg")) == changedMarker)
        try second.savePackage(path: copy.path)
        try identities.recordPublished(documentID: second.documentId(), at: copy)
        #expect(try project(at: original) == originalProject)
        #expect(try Data(contentsOf: original.appendingPathComponent("data.duckdb")) == originalDatabase)
        #expect(try Data(contentsOf: original.appendingPathComponent("assets/pin.svg")) == marker)
        let reopened = Engine()
        try registry(in: root).read(engine: reopened, from: copy)
        #expect(reopened.documentId() == second.documentId())
        #expect(try reopened.describeLayer(layerId: layer.id).columns.contains { $0.name == "copy_score" })
        #expect(try Data(reopened.assetData(name: "pin.svg")) == changedMarker)
    }

    @Test func movingRenamingAndOpeningASymlinkKeepTheSamePhysicalDocumentIdentity() throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let original = try fixture(in: root)
        let first = Engine()
        try registry(in: root).read(engine: first, from: original)
        let id = first.documentId()
        let movedDirectory = root.appendingPathComponent("Moved")
        try FileManager.default.createDirectory(at: movedDirectory, withIntermediateDirectories: true)
        let moved = movedDirectory.appendingPathComponent("Renamed map.bcarto")
        try FileManager.default.moveItem(at: original, to: moved)
        let movedEngine = Engine()
        try registry(in: root).read(engine: movedEngine, from: moved)
        #expect(movedEngine.documentId() == id && movedEngine.parentDocumentId() == nil)
        let alias = root.appendingPathComponent("Alias.bcarto")
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: moved)
        let aliasEngine = Engine()
        try registry(in: root).read(engine: aliasEngine, from: alias)
        #expect(aliasEngine.documentId() == id && aliasEngine.parentDocumentId() == nil)
        #expect(try project(at: moved) == project(at: alias))
    }

    @Test func nativeAtomicSaveReplacementUpdatesThePublishedLocatorWithoutForking() async throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let package = try fixture(in: root)
        let document = MapDocument(identityRegistry: registry(in: root))
        defer { document.close() }
        try document.read(from: package, ofType: type)
        document.fileType = type
        document.fileURL = package
        let id = document.engine.documentId()
        let layer = try #require(document.engine.listLayers().first)
        #expect(document.performEngineEdit("Edit the original map") {
            try $0.renameLayer(id: layer.id, name: "Saved original")
        })
        let beforeFileNumber = try #require(FileManager.default.attributesOfItem(atPath: package.path)[.systemFileNumber] as? NSNumber)
        try await save(document, to: package)
        let afterFileNumber = try #require(FileManager.default.attributesOfItem(atPath: package.path)[.systemFileNumber] as? NSNumber)
        #expect(beforeFileNumber != afterFileNumber, "The test must exercise an actual atomic package replacement")
        #expect(!document.isDocumentEdited && document.engine.documentId() == id)
        let reopened = MapDocument(identityRegistry: registry(in: root))
        defer { reopened.close() }
        try reopened.read(from: package, ofType: type)
        #expect(reopened.engine.documentId() == id && reopened.engine.parentDocumentId() == nil)
        #expect(reopened.engine.listLayers().map(\.name) == ["Saved original"])
    }

    @Test func competingRegistryInstancesOpeningOneCopyAdoptOneDurableChildIdentity() async throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let original = try fixture(in: root)
        let initial = Engine()
        try registry(in: root).read(engine: initial, from: original)
        let originalID = initial.documentId()
        let originalProject = try project(at: original)
        let copy = root.appendingPathComponent("Concurrent copy.bcarto")
        try FileManager.default.copyItem(at: original, to: copy)
        let firstRegistry = registry(in: root)
        let secondRegistry = registry(in: root)
        let start = FileIdentityReadBarrier()
        let first = Task.detached {
            let engine = Engine()
            try start.arriveAndWait()
            try firstRegistry.read(engine: engine, from: copy)
            return (engine.documentId(), engine.parentDocumentId())
        }
        let second = Task.detached {
            let engine = Engine()
            try start.arriveAndWait()
            try secondRegistry.read(engine: engine, from: copy)
            return (engine.documentId(), engine.parentDocumentId())
        }
        let a = try await first.value
        let b = try await second.value
        #expect(a.0 == b.0 && a.0 != originalID)
        #expect(a.1 == originalID && b.1 == originalID)
        let reopened = Engine()
        try registry(in: root).read(engine: reopened, from: copy)
        #expect(reopened.documentId() == a.0 && reopened.parentDocumentId() == originalID)
        #expect(try project(at: original) == originalProject)
    }

    @Test func failedRegistryPublicationLeavesEditedEngineAndItsUndoHistoryUntouched() throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let package = try fixture(in: root)
        let engine = Engine()
        let source = root.appendingPathComponent("places.geojson")
        let layer = try engine.importVector(path: source.path, name: "My work")
        _ = try engine.renameLayer(id: layer.id, name: "My edited work")
        let before = try engine.projectJson()
        let id = engine.documentId()
        let revision = engine.revision()
        let blocker = root.appendingPathComponent("Registry is a file")
        try Data("preserve this file".utf8).write(to: blocker)
        let unavailable = DocumentFileIdentityRegistry(directory: blocker)
        do {
            try unavailable.read(engine: engine, from: package)
            Issue.record("A failed durable claim must fail the staged opening")
        } catch { }
        #expect(try engine.projectJson() == before)
        #expect(engine.documentId() == id && engine.revision() == revision && engine.canUndo())
        #expect(try Data(contentsOf: blocker) == Data("preserve this file".utf8))
        #expect(try engine.undo() != nil)
        #expect(engine.listLayers().map(\.name) == ["My work"])
        #expect(engine.canRedo())
    }

    @Test func actualAutosaveRecoveryKeepsLogicalIdentityAndLeavesBothPackagesUnchanged() async throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let original = try fixture(in: root)
        let originalEngine = Engine()
        try registry(in: root).read(engine: originalEngine, from: original)
        let id = originalEngine.documentId()
        InjectedIdentityMapDocument.registry.install(registry(in: root))
        defer { InjectedIdentityMapDocument.registry.install(nil) }
        let layer = try #require(originalEngine.listLayers().first)
        let recovery = root.appendingPathComponent("Autosaved contents.bcarto")
        _ = try originalEngine.renameLayer(id: layer.id, name: "Recovered changes")
        try originalEngine.savePackage(path: recovery.path)
        let originalBytes = try project(at: original)
        let recoveryBytes = try project(at: recovery)
        let type = type
        let document = try await Task.detached {
            guard let document = try openIdentitySnapshotThroughObjectiveC(InjectedIdentityMapDocument.self, logical: original,
                                                                           contents: recovery, type: type) as? InjectedIdentityMapDocument else {
                throw CocoaError(.fileReadUnknown)
            }
            return document
        }.value
        defer { document.close() }
        #expect(document.engine.documentId() == id && document.engine.parentDocumentId() == nil)
        #expect(document.fileURL == original)
        #expect(document.isDocumentEdited && !document.hasUnautosavedChanges)
        #expect(document.engine.listLayers().map(\.name) == ["Recovered changes"])
        #expect(!document.engine.canUndo())
        #expect(try project(at: original) == originalBytes)
        #expect(try project(at: recovery) == recoveryBytes)
        #expect(!document.bc_readingSnapshot, "The read context must retire when native initialization returns")
    }

    @Test func ordinaryNativeInitializerForksFinderCopyAndFirstSaveUsesItsPublishedModificationDate() async throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let original = try fixture(in: root)
        let identities = registry(in: root)
        let parent = Engine()
        try identities.read(engine: parent, from: original)
        let originalID = parent.documentId()
        let originalBytes = try project(at: original)
        let copy = root.appendingPathComponent("First native Save.bcarto")
        try FileManager.default.copyItem(at: original, to: copy)
        InjectedIdentityMapDocument.registry.install(identities)
        defer { InjectedIdentityMapDocument.registry.install(nil) }
        let type = type
        let document = try await Task.detached {
            try openIdentityContentsThroughObjectiveC(copy, type: type)
        }.value
        defer { document.close() }
        #expect(document.engine.documentId() != originalID && document.engine.parentDocumentId() == originalID)
        #expect(document.fileURL == copy)
        let publishedDate = try #require(FileManager.default.attributesOfItem(atPath: copy.path)[.modificationDate] as? Date)
        try #require(document.fileModificationDate == publishedDate,
                     "The copy's own identity publication must not look like an unrelated external edit; refuse to open a conflict alert in this test")
        let layer = try #require(document.engine.listLayers().first)
        #expect(document.performEngineEdit("Edit the freshly opened Finder copy") {
            try $0.renameLayer(id: layer.id, name: "Saved copy edit")
        })
        // Use the actual Save action: save(to:) bypasses AppKit's external-change
        // decision that originally rejected this freshly opened Finder copy.
        document.save(nil)
        let deadline = ContinuousClock.now + .seconds(10)
        while document.isDocumentEdited, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(!document.isDocumentEdited, "The first Save action must finish its native activity")
        #expect(!document.isDocumentEdited)
        let reopened = Engine()
        try identities.read(engine: reopened, from: copy)
        #expect(reopened.documentId() == document.engine.documentId())
        #expect(reopened.listLayers().map(\.name) == ["Saved copy edit"])
        #expect(try project(at: original) == originalBytes)
    }

    @Test func exactOwnPublicationDateCannotHideALaterExternalPackageReplacement() throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let original = try fixture(in: root)
        let identities = registry(in: root)
        let parent = Engine()
        try identities.read(engine: parent, from: original)
        let originalBytes = try project(at: original)
        let copy = root.appendingPathComponent("External replacement.bcarto")
        try FileManager.default.copyItem(at: original, to: copy)
        let beforeFork = try #require(FileManager.default.attributesOfItem(atPath: copy.path)[.modificationDate] as? Date)
        let engine = Engine()
        let publication = try #require(try identities.read(engine: engine, from: copy))
        let published = try #require(FileManager.default.attributesOfItem(atPath: copy.path)[.modificationDate] as? Date)
        #expect(publication.correctedModificationDate(replacing: beforeFork, at: copy) == published)
        #expect(publication.correctedModificationDate(replacing: beforeFork.addingTimeInterval(1), at: copy) == nil)
        #expect(publication.correctedModificationDate(replacing: beforeFork, at: original) == nil)

        let publishedFileNumber = try #require(FileManager.default.attributesOfItem(atPath: copy.path)[.systemFileNumber] as? NSNumber)
        try FileManager.default.setAttributes([.modificationDate: published.addingTimeInterval(2)], ofItemAtPath: copy.path)
        let changedFileNumber = try #require(FileManager.default.attributesOfItem(atPath: copy.path)[.systemFileNumber] as? NSNumber)
        #expect(changedFileNumber == publishedFileNumber, "This change keeps the exact published directory")
        #expect(publication.correctedModificationDate(replacing: beforeFork, at: copy) == nil,
                "A later external modification date must invalidate the exact own-publication proof")

        // A separate real Engine writes another generation after the fork.
        // It is an external write, never the native document's publication.
        let external = Engine()
        try external.openPackage(path: copy.path)
        let layer = try #require(external.listLayers().first)
        _ = try external.renameLayer(id: layer.id, name: "Later external edit")
        try external.savePackage(path: copy.path)
        #expect(publication.correctedModificationDate(replacing: beforeFork, at: copy) == nil)
        #expect(engine.listLayers().map(\.name) == ["Places"])
        #expect(external.listLayers().map(\.name) == ["Later external edit"])
        #expect(try project(at: original) == originalBytes)
    }

    @Test func revertingUnmigratedLegacyPackageKeepsTheOpenIdentityAndAdvancesRevision() throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let original = try fixture(in: root)
        let projectURL = original.appendingPathComponent("project.json")
        var legacy = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: projectURL)) as? [String: Any])
        legacy["schema_version"] = 4
        for key in ["document_id", "parent_document_id", "revision", "pages"] { legacy.removeValue(forKey: key) }
        let source = try JSONSerialization.data(withJSONObject: legacy, options: [.sortedKeys])
        try source.write(to: projectURL)
        // Schema 4 predates consistency stamps. Simulate that writer.
        let manifestURL = original.appendingPathComponent("manifest.json")
        var manifest = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: manifestURL)) as? [String: Any])
        manifest.removeValue(forKey: "consistency")
        try JSONSerialization.data(withJSONObject: manifest).write(to: manifestURL)
        let document = MapDocument(identityRegistry: registry(in: root))
        defer { document.close() }
        try document.read(from: original, ofType: type)
        document.fileURL = original
        document.fileType = type
        let id = document.engine.documentId()
        let layer = try #require(document.engine.listLayers().first)
        #expect(document.engine.revision() == 0)
        #expect(document.engine.documentInfo().migratedFromSchema == 4)
        #expect(document.isDocumentEdited, "A migrated identity is not on disk until a save")
        #expect(document.performEngineEdit("Unwanted current edit") {
            try $0.renameLayer(id: layer.id, name: "Unsaved legacy edit")
        })
        #expect(document.engine.revision() == 1)
        #expect(document.engine.canUndo())
        try document.revert(toContentsOf: original, ofType: type)
        #expect(document.engine.documentId() == id && document.engine.parentDocumentId() == nil)
        #expect(document.engine.revision() == 2)
        #expect(document.engine.listLayers().map(\.name) == [layer.name])
        #expect(!document.engine.canUndo() && !document.engine.canRedo())
        #expect(try Data(contentsOf: projectURL) == source, "Revert must not silently migrate the saved package")
        #expect(document.isDocumentEdited, "The reverted legacy package still needs a save")
        try document.revert(toContentsOf: original, ofType: type)
        #expect(document.engine.documentId() == id)
        #expect(document.engine.revision() == 3)
        #expect(try Data(contentsOf: projectURL) == source)
        #expect(document.isDocumentEdited)
        let registryURL = root.appendingPathComponent("IdentityRegistry/registry.json")
        let stored = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: registryURL)) as? [String: Any])
        let documents = try #require(stored["documents"] as? [String: Any])
        #expect(Set(documents.keys) == [id], "A legacy Revert must not register an unadopted migration UUID")
    }

    @Test func revertingToPrivateVersionKeepsIdentityAndDoesNotRewriteSnapshot() throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let original = try fixture(in: root)
        let identities = registry(in: root)
        let document = MapDocument(identityRegistry: identities)
        defer { document.close() }
        try document.read(from: original, ofType: type)
        document.fileURL = original
        document.fileType = type
        let id = document.engine.documentId()
        let layer = try #require(document.engine.listLayers().first)
        let versionEngine = Engine()
        try versionEngine.openPackage(path: original.path)
        _ = try versionEngine.renameLayer(id: layer.id, name: "Private saved version")
        let version = root.appendingPathComponent("Private version.bcarto")
        try versionEngine.savePackage(path: version.path)
        let originalBytes = try project(at: original)
        let versionBytes = try project(at: version)
        #expect(document.performEngineEdit("Unwanted current edit") {
            try $0.renameLayer(id: layer.id, name: "Current unsaved edit")
        })
        #expect(document.engine.canUndo())
        try document.revert(toContentsOf: version, ofType: type)
        #expect(document.engine.documentId() == id && document.engine.parentDocumentId() == nil)
        // NSDocument owns the resulting fileURL. This direct native revert test
        // does not qualify restoration through AppKit's version-browser UI.
        #expect(document.engine.listLayers().map(\.name) == ["Private saved version"])
        #expect(!document.engine.canUndo() && !document.engine.canRedo())
        #expect(!document.bc_readingSnapshot)
        #expect(try project(at: original) == originalBytes)
        #expect(try project(at: version) == versionBytes)
    }

    @Test func actualNativeRecoveryContextDistinguishesEqualDistinctAndNilLogicalURLs() async throws {
        let root = try directory()
        defer { try? FileManager.default.removeItem(at: root) }
        let contents = try fixture(in: root)
        let type = type
        let cases: [(URL?, Bool)] = [(contents, false), (root.appendingPathComponent("Logical original.bcarto"), true), (nil, true)]
        for (logical, expected) in cases {
            let probe = try await Task.detached {
                guard let document = try openIdentitySnapshotThroughObjectiveC(SnapshotContextProbeDocument.self,
                                                                               logical: logical, contents: contents,
                                                                               type: type) as? SnapshotContextProbeDocument else {
                    throw CocoaError(.fileReadUnknown)
                }
                return document
            }.value
            #expect(probe.observation.values == [expected], "Only distinct/nil recovery contents bypass normal provenance")
            #expect(!probe.bc_readingSnapshot)
            probe.close()
        }
    }
}

private final class FileIdentityReadBarrier: @unchecked Sendable {
    private let condition = NSCondition()
    private var arrived = 0

    func arriveAndWait() throws {
        condition.lock()
        defer { condition.unlock() }
        arrived += 1
        if arrived == 2 { condition.broadcast(); return }
        let deadline = Date(timeIntervalSinceNow: 5)
        while arrived < 2 {
            if !condition.wait(until: deadline), arrived < 2 { throw CocoaError(.userCancelled) }
        }
    }
}

private final class SnapshotReadObservation: @unchecked Sendable {
    private let lock = NSLock()
    private var seen: [Bool] = []
    var values: [Bool] { lock.withLock { seen } }
    func record(_ value: Bool) { lock.withLock { seen.append(value) } }
}

private final class FileIdentityRegistryInjection: @unchecked Sendable {
    private let lock = NSLock()
    private var value: DocumentFileIdentityRegistry?
    func install(_ registry: DocumentFileIdentityRegistry?) { lock.withLock { value = registry } }
    func current() -> DocumentFileIdentityRegistry {
        lock.withLock {
            guard let value else { fatalError("Install the isolated test registry before native document initialization") }
            return value
        }
    }
}

/// Override only default construction. AppKit's actual inherited initializers,
/// production MapDocument read code and publication hook remain unchanged.
private final class InjectedIdentityMapDocument: MapDocument {
    nonisolated static let registry = FileIdentityRegistryInjection()
    nonisolated init() { super.init(identityRegistry: Self.registry.current()) }
}

/// Reads the actual Objective-C superclass context from its native read callback;
/// it does not duplicate the package-fork logic or access the app's registry.
private final class SnapshotContextProbeDocument: BCSnapshotAwareDocument {
    nonisolated let observation = SnapshotReadObservation()
    nonisolated override init() { super.init() }
    nonisolated override func read(from url: URL, ofType typeName: String) throws {
        observation.record(bc_readingSnapshot)
    }
    nonisolated override class func canConcurrentlyReadDocuments(ofType typeName: String) -> Bool { true }
}

nonisolated private func openIdentitySnapshotThroughObjectiveC(
    _ documentClass: AnyClass, logical: URL?, contents: URL, type: String
) throws -> NSDocument {
    #expect(!Thread.isMainThread)
    typealias Allocate = @convention(c) (AnyClass, Selector) -> Unmanaged<AnyObject>
    typealias Initialize = @convention(c) (AnyObject, Selector, NSURL?, NSURL, NSString,
        AutoreleasingUnsafeMutablePointer<NSError?>?) -> Unmanaged<AnyObject>?
    let allocateSelector = NSSelectorFromString("alloc")
    let initializeSelector = NSSelectorFromString("initForURL:withContentsOfURL:ofType:error:")
    guard let allocateMethod = class_getClassMethod(documentClass, allocateSelector),
          let initializeMethod = class_getInstanceMethod(documentClass, initializeSelector) else {
        throw CocoaError(.fileReadUnknown)
    }
    let allocate = unsafeBitCast(method_getImplementation(allocateMethod), to: Allocate.self)
    let initialize = unsafeBitCast(method_getImplementation(initializeMethod), to: Initialize.self)
    let allocated = allocate(documentClass, allocateSelector)
    var error: NSError?
    guard let initialized = initialize(allocated.takeUnretainedValue(), initializeSelector,
                                       logical.map { $0 as NSURL }, contents as NSURL, type as NSString, &error) else {
        throw error ?? CocoaError(.fileReadUnknown) as NSError
    }
    guard let document = initialized.takeRetainedValue() as? NSDocument else { throw CocoaError(.fileReadUnknown) }
    return document
}

nonisolated private func openIdentityContentsThroughObjectiveC(_ contents: URL, type: String) throws -> InjectedIdentityMapDocument {
    #expect(!Thread.isMainThread)
    typealias Allocate = @convention(c) (AnyClass, Selector) -> Unmanaged<AnyObject>
    typealias Initialize = @convention(c) (AnyObject, Selector, NSURL, NSString,
        AutoreleasingUnsafeMutablePointer<NSError?>?) -> Unmanaged<AnyObject>?
    let allocateSelector = NSSelectorFromString("alloc")
    let initializeSelector = NSSelectorFromString("initWithContentsOfURL:ofType:error:")
    guard let allocateMethod = class_getClassMethod(InjectedIdentityMapDocument.self, allocateSelector),
          let initializeMethod = class_getInstanceMethod(InjectedIdentityMapDocument.self, initializeSelector) else {
        throw CocoaError(.fileReadUnknown)
    }
    let allocate = unsafeBitCast(method_getImplementation(allocateMethod), to: Allocate.self)
    let initialize = unsafeBitCast(method_getImplementation(initializeMethod), to: Initialize.self)
    let allocated = allocate(InjectedIdentityMapDocument.self, allocateSelector)
    var error: NSError?
    guard let initialized = initialize(allocated.takeUnretainedValue(), initializeSelector,
                                       contents as NSURL, type as NSString, &error) else {
        throw error ?? CocoaError(.fileReadUnknown) as NSError
    }
    guard let document = initialized.takeRetainedValue() as? InjectedIdentityMapDocument else {
        throw CocoaError(.fileReadUnknown)
    }
    return document
}
