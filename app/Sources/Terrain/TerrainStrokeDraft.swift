// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Observation

/// Pointer/request ordering only. Rust owns the stroke, geometry, resources,
/// readiness validation and command. A ready older prefix is never Save-ready.
@MainActor
@Observable
final class TerrainStrokeDraft {
    private(set) var isPending = false
    private(set) var isDrawing = false
    private(set) var isPreparing = false
    private(set) var revision: UInt64 = 0
    private var readyRevision: UInt64?

    func begin() {
        revision &+= 1
        isPending = true
        isDrawing = true
        isPreparing = false
        readyRevision = nil
    }

    func changed() {
        guard isPending else { return }
        revision &+= 1
        readyRevision = nil
    }

    func released() { isDrawing = false }

    func preparing() -> UInt64 {
        isPreparing = true
        readyRevision = nil
        return revision
    }

    @discardableResult
    func completed(_ revision: UInt64) -> Bool {
        guard isPending, self.revision == revision else { return false }
        isPreparing = false
        readyRevision = revision
        return true
    }

    func failed(_ revision: UInt64) {
        guard self.revision == revision else { return }
        isPreparing = false
        readyRevision = nil
    }

    func validate() throws {
        guard isPending, !isDrawing else {
            throw TerrainDraftError.message("Finish the brush stroke or choose Cancel Stroke before saving.")
        }
        guard !isPreparing, readyRevision == revision else {
            throw TerrainDraftError.message("The latest brush stroke is not ready. Wait for preparation, or choose Retry Stroke or Cancel Stroke.")
        }
    }

    func clear() {
        revision &+= 1
        isPending = false
        isDrawing = false
        isPreparing = false
        readyRevision = nil
    }
}
