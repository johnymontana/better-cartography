// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor
struct CanvasSelectionRevisionTests {
    @Test func delayedReceiptDoesNotInvalidateAnAlreadyRefreshedSelection() {
        let document = MapDocument()
        defer { document.close() }
        let state = document.state
        state.selectedLayerIDs = ["rivers"]
        state.selectedFeatureLayerID = "rivers"
        state.selectedFeatureIDs = [8]
        let r = UInt64(clamping: state.revision)
        func dataEdit(at revision: UInt64) -> NativeHistoryReceipt {
            .init(documentId: "map", incarnationId: "one", sequence: revision, revision: revision,
                origin: .manual, kind: .apply, label: "Import", operationId: nil, document: [.tree],
                layers: [.init(id: "rivers", revision: revision, facets: [.data, .tree])],
                stackChange: .unchanged, stepId: nil, undoDepth: 0, redoDepth: 0, integrityFailure: false)
        }
        document.nativeHistoryDidReconcile(dataEdit(at: r))
        #expect(state.selectedFeatureLayerID == "rivers" && state.selectedFeatureIDs == [8])
        document.nativeHistoryDidReconcile(dataEdit(at: r + 1))
        #expect(state.selectedFeatureLayerID == nil && state.selectedFeatureIDs.isEmpty)
    }
}
