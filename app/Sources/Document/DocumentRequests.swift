// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A document does not retain sheets or workers. Closing/replacing it still
/// cancels every registered preparation, including native I/O cancellation.
@MainActor
final class DocumentRequests {
    private struct Entry {
        weak var request: MetadataRequest?
    }
    private var entries: [Entry] = []
    private(set) var isClosed = false

    @discardableResult
    func register(_ request: MetadataRequest) -> Bool {
        guard !isClosed else { request.cancel(); return false }
        entries.removeAll { $0.request == nil || $0.request === request }
        entries.append(Entry(request: request))
        return true
    }

    func cancelAll() {
        let requests = entries.compactMap(\.request)
        entries.removeAll()
        for request in requests { request.cancel() }
    }

    func close() {
        isClosed = true
        cancelAll()
    }
}
