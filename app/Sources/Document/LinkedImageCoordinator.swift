// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

struct LinkedImageInventory: Decodable, Equatable, Sendable {
    struct Link: Decodable, Equatable, Identifiable, Sendable {
        struct User: Decodable, Equatable, Sendable {
            let artId: String
            let pageId: String
            let name: String
        }
        let bookmark: String
        let lastHash: String
        let observedHash: String?
        let sourceName: String
        let portability: String
        let status: String
        let users: [User]
        var id: String { bookmark }
    }
    let documentId: String
    let revision: UInt64
    let instance: UInt64
    let links: [Link]

    static func read(_ engine: Engine) throws -> Self {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Self.self, from: Data(engine.assetLinks().utf8))
    }
}

/// Serialize source observations for the document. A force check reads bytes
/// again before an explicit Embed or Save As Portable, even if the volume's
/// timestamp and size are unchanged. Ordinary polling only stats known grants.
private actor LinkedImageObserver {
    private let store: LinkedImageGrantStore
    private struct LastRead {
        let instance: UInt64
        let expectedHash: String
        let permission: String
        let status: String
        let stamp: LinkedImageGrant.Stamp
    }
    private var previous: [String: LastRead] = [:]

    init(store: LinkedImageGrantStore) { self.store = store }

    func refresh(_ engine: Engine, force: Bool) throws -> LinkedImageInventory {
        let start = try LinkedImageInventory.read(engine)
        var keys = Set<String>()
        for link in start.links {
            try Task.checkCancellation()
            keys.insert(link.bookmark)
            let cached = previous[link.bookmark]
            let unchanged = !force && cached?.instance == start.instance && cached?.status == link.status
                && cached?.expectedHash == link.lastHash && cached?.permission == link.portability
            let reading = store.grant(link.bookmark, documentID: start.documentId)?.read(documentID: start.documentId, permission: link.portability,
                                                           unchanged: unchanged ? cached?.stamp : nil)
                ?? .unverified("Authorize this source on this Mac.")
            switch reading {
            case .unchanged:
                continue
            case let .read(data, stamp):
                let json = try engine.assetLinkObserve(documentId: start.documentId, instance: start.instance,
                                                       expectedRevision: start.revision, bookmark: link.bookmark,
                                                       expectedHash: link.lastHash, bytes: data)
                let decoder = JSONDecoder()
                decoder.keyDecodingStrategy = .convertFromSnakeCase
                let updated = try decoder.decode(LinkedImageInventory.self, from: Data(json.utf8))
                if let status = updated.links.first(where: { $0.bookmark == link.bookmark })?.status {
                    previous[link.bookmark] = LastRead(instance: start.instance, expectedHash: link.lastHash,
                                                       permission: link.portability, status: status, stamp: stamp)
                }
            case .missing:
                previous[link.bookmark] = nil
                if link.status != "missing" {
                    _ = try engine.assetLinkObserve(documentId: start.documentId, instance: start.instance,
                                                    expectedRevision: start.revision, bookmark: link.bookmark,
                                                    expectedHash: link.lastHash, bytes: nil)
                }
            case .unverified:
                previous[link.bookmark] = nil
                if link.status != "unverified" {
                    _ = try engine.assetLinkUnverify(documentId: start.documentId, instance: start.instance,
                                                     expectedRevision: start.revision, bookmark: link.bookmark,
                                                     expectedHash: link.lastHash)
                }
            }
        }
        previous = previous.filter { keys.contains($0.key) }
        let result = try LinkedImageInventory.read(engine)
        guard result.instance == start.instance, result.revision == start.revision else {
            throw CancellationError()
        }
        return result
    }
}

@MainActor @Observable
final class LinkedImageCoordinator {
    private weak var document: MapDocument?
    private let observer: LinkedImageObserver
    let store: LinkedImageGrantStore
    @ObservationIgnored private var monitor: Task<Void, Never>?
    private(set) var inventory: LinkedImageInventory?
    var message: String?

    init(document: MapDocument, store: LinkedImageGrantStore = .standard) {
        self.document = document
        self.store = store
        observer = LinkedImageObserver(store: store)
    }

    func start() {
        guard monitor == nil else { return }
        monitor = Task { [weak self] in
            while !Task.isCancelled {
                if let self, let doc = self.document, !doc.printInspections.isReading,
                   self.inventory?.links.isEmpty != true || self.inventory?.revision != UInt64(clamping: doc.state.revision)
                    || self.inventory?.documentId != doc.engine.documentLifecycleControl().documentId() {
                    do { _ = try await self.refresh() } catch { if !Task.isCancelled { self.message = error.localizedDescription } }
                }
                do { try await Task.sleep(for: .seconds(4)) } catch { return }
            }
        }
    }

    func stop() { monitor?.cancel(); monitor = nil }

    @discardableResult
    func refresh(force: Bool = false) async throws -> LinkedImageInventory {
        guard let document else { throw CancellationError() }
        let value = try await observer.refresh(document.engine, force: force)
        try Task.checkCancellation()
        let current = try LinkedImageInventory.read(document.engine)
        guard current == value else {
            throw CocoaError(.userCancelled)
        }
        message = nil
        if inventory != value {
            let previousLinks = inventory?.links ?? []
            inventory = value
            if previousLinks != value.links { document.state.pagesChanged() }
        }
        return value
    }
}
