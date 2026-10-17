// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor
struct AgentComposerTests {
    @Test func presentationFocusAndHideDoNotChangeDocumentOrHostSelection() throws {
        let engine = Engine()
        let state = DocumentState(); state.refresh(from: engine)
        let before = try engine.projectJson()
        let presentation = AgentComposerPresentation()
        #expect(presentation.isPresented && presentation.focusRequest == 0)
        presentation.showAndFocus()
        #expect(presentation.isPresented && presentation.focusRequest == 1)
        presentation.hide()
        #expect(!presentation.isPresented)
        presentation.showAndFocus()
        #expect(presentation.focusRequest == 2)
        #expect(try engine.projectJson() == before)
        #expect(engine.hostContextJson() == nil)
    }

    @Test func captureIsImmutableNativeInputAndNeverPublishesByItself() throws {
        let (engine, state, first, second, directory) = try fixture()
        defer { try? FileManager.default.removeItem(at: directory) }
        state.selectedLayerIDs = [first]
        state.selectedFeatureLayerID = first; state.selectedFeatureIDs = [0]
        state.selectedLabel = SelectedLabel(layerID: first, featureID: 0)
        let before = try engine.projectJson()
        let captured = try AgentChatSubmissionContext.capture(source: .currentSelection, state: state,
                                                              lifecycle: engine.documentLifecycleControl())
        state.selectedLayerIDs = [second]
        state.selectedFeatureLayerID = second; state.selectedFeatureIDs = []
        state.selectedLabel = nil
        #expect(captured.selectedLayerIDs == [first])
        #expect(captured.selectedFeatureIDs == [.init(layerID: first, featureID: 0)])
        #expect(captured.selectedLabelIDs == [.init(layerID: first, featureID: 0)])
        #expect(captured.title.contains("First"))
        #expect(engine.hostContextJson() == nil && engine.revision() == UInt64(state.revision))
        #expect(try engine.projectJson() == before)
        let excluded = try AgentChatSubmissionContext.capture(source: .noSelection, state: state,
                                                              lifecycle: engine.documentLifecycleControl())
        #expect(excluded.selectedLayerIDs.isEmpty && excluded.selectedFeatureIDs.isEmpty && excluded.selectedLabelIDs.isEmpty)
        #expect(excluded.requestID != captured.requestID)
        #expect(state.selectedLayerIDs == [second])
        #expect(engine.hostContextJson() == nil)
    }

    @Test func proposalTargetsUseOnlyOriginalIDsAndRejectAmbiguousInput() throws {
        let (engine, state, first, second, directory) = try fixture()
        defer { try? FileManager.default.removeItem(at: directory) }
        state.selectedLayerIDs = [second]
        state.selectedFeatureLayerID = second; state.selectedFeatureIDs = [0]
        state.selectedLabel = SelectedLabel(layerID: second, featureID: 0)
        let context = try AgentChatSubmissionContext.capture(source: .proposalTargets([first]), state: state,
                                                             lifecycle: engine.documentLifecycleControl())
        #expect(context.selectedLayerIDs == [first])
        #expect(context.selectedFeatureIDs.isEmpty && context.selectedLabelIDs.isEmpty)
        #expect(context.documentID == engine.documentId())
        for targets in [[], [first, first], [""]] {
            do {
                _ = try AgentChatSubmissionContext.capture(source: .proposalTargets(targets), state: state,
                                                           lifecycle: engine.documentLifecycleControl())
                Issue.record("Ambiguous original targets must not become the current selection")
            } catch { }
        }
        #expect(state.selectedLayerIDs == [second] && engine.hostContextJson() == nil)
    }

    private func fixture() throws -> (Engine, DocumentState, String, String, URL) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = directory.appendingPathComponent("point.geojson")
        try Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#.utf8).write(to: file)
        let engine = Engine()
        let first = try engine.importVector(path: file.path, name: "First")
        let second = try engine.importVector(path: file.path, name: "Second")
        let state = DocumentState(); state.refresh(from: engine)
        return (engine, state, first.id, second.id, directory)
    }
}
