// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// The one engine call the comparison makes (#779): an offline inspection
/// that sends nothing, starts no job and commits nothing. A protocol of its
/// own, so `CatalogEngineClient` and its test doubles stay as they are.
protocol CatalogCompareClient: Sendable {
    func catalogCompare(requestJson: String) throws -> String
}

extension Engine: CatalogCompareClient {}

/// Compare up to three catalog results side by side (#779, CAT-01): the
/// datasets chosen in the results list, in the order chosen, and the
/// engine's comparison of them for the catalog's area. The model adds no
/// catalog logic: every value comes from `Engine.catalogCompare`. It has no
/// Add and no launcher; comparing never starts a fetch.
@MainActor @Observable
final class CatalogCompareModel {
    static let maxSources = 3

    let document: MapDocument
    @ObservationIgnored private let client: any CatalogCompareClient

    /// The datasets to compare, in column order.
    private(set) var selection: [String] = []
    private(set) var comparison: CatalogComparison?
    private var elevation: [String: (CatalogRelease, CatalogElevationFacts)] = [:]

    func verticalReference(_ entry: CatalogComparisonEntry) -> String {
        guard let (release, facts) = elevation[entry.datasetId], entry.release == release else {
            return entry.geometry.isRaster ? "Unknown · no matching elevation facts" : "No elevation facts"
        }
        return "\(facts.verticalReference) · \(facts.verticalUnit)"
    }
    private(set) var error: String?
    private(set) var isComparing = false
    /// Whether the comparison sheet is shown.
    var isPresented = false

    @ObservationIgnored private var sequence: UInt64 = 0
    @ObservationIgnored private var inFlight: Task<Void, Never>?

    init(document: MapDocument, client: any CatalogCompareClient) {
        self.document = document; self.client = client
    }

    var canAddMore: Bool { selection.count < Self.maxSources }
    var canCompare: Bool { (2...Self.maxSources).contains(selection.count) && !isComparing }

    /// Add a dataset as the next column; `false` when it is already there
    /// or three are chosen.
    @discardableResult
    func add(_ datasetId: String, source: CatalogDatasetDescriptor? = nil) -> Bool {
        guard canAddMore, !selection.contains(datasetId) else { return false }
        invalidate()
        if let source, source.id == datasetId, let details = source.elevation {
            elevation[datasetId] = (source.release, details)
        }
        selection.append(datasetId)
        return true
    }

    /// A comparison belongs to one ordered selection and one frozen area.
    /// A reply completing underneath another action cannot reopen the sheet.
    func invalidate() {
        sequence &+= 1
        inFlight?.cancel()
        comparison = nil
        error = nil
        isComparing = false
        isPresented = false
    }

    func remove(_ datasetId: String) {
        guard selection.contains(datasetId) else { return }
        invalidate()
        elevation[datasetId] = nil
        selection.removeAll { $0 == datasetId }
    }

    func clear() {
        invalidate()
        elevation = [:]
        selection = []
    }

    /// Compare the chosen datasets for `area` and show the sheet. One
    /// offline engine call, off the main actor; a later call supersedes it.
    func compare(area: CatalogAreaKind) {
        guard (2...Self.maxSources).contains(selection.count) else { return }
        sequence &+= 1
        let sequence = sequence
        let request = CatalogCompareRequest(datasetIds: selection, area: area)
        let client = client
        comparison = nil
        isComparing = true
        error = nil
        isPresented = true
        inFlight = Task { @MainActor [weak self] in
            let reply: Result<CatalogComparison, Error>
            do {
                let json = try CatalogJSON.encodeText(request)
                let text = try await Task.detached { try client.catalogCompare(requestJson: json) }.value
                reply = .success(try CatalogJSON.decode(CatalogComparison.self, from: text))
            } catch { reply = .failure(error) }
            guard let self, sequence == self.sequence, self.selection == request.datasetIds else { return }
            self.isComparing = false
            switch reply {
            case .success(let comparison): self.comparison = comparison
            case .failure(let error): self.comparison = nil; self.error = CatalogText.message(error)
            }
        }
    }

    /// Wait until the comparison started last has applied its reply.
    func settle() async {
        await inFlight?.value
    }
}
