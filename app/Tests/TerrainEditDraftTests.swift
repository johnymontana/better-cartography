// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import CartoEngine
import Testing

@MainActor
struct TerrainEditDraftTests {
    @Test func invalidFirstKeystrokeRegistersBeforeSaveAndRemainsCorrectable() throws {
        var registered = false
        var candidate = 25_000.0
        var saved: [Double] = []
        let draft = TerrainEditDraft(register: { registered = true }, validate: {}, preview: {},
                                     commit: { saved.append(candidate) }, cancel: {})
        draft.number("scale", title: "Map scale", text: "-") { candidate = $0 }
        #expect(registered)
        #expect(throws: (any Error).self) { try draft.accept() }
        #expect(saved.isEmpty)
        #expect(draft.numberText("scale", value: candidate) == "-")
        #expect(draft.focusRequest == "scale")
        draft.number("scale", title: "Map scale", text: "50000") { candidate = $0 }
        try draft.accept()
        try draft.accept()
        #expect(saved == [50_000])
        #expect(!draft.isDirty)
    }

    @Test func rapidCurveGesturePreviewsLatestAndCommitsOnceOnImmediateSave() async throws {
        var candidate = 0.0
        var previews: [Double] = []
        var commits: [Double] = []
        let draft = TerrainEditDraft(delay: .milliseconds(1), register: {}, validate: {},
                                     preview: { previews.append(candidate) },
                                     commit: { commits.append(candidate) }, cancel: {})
        draft.begin()
        for value in [0.1, 0.3, 0.6] { draft.change("curve") { candidate = value } }
        await draft.waitForPreview()
        #expect(previews == [0.6])
        draft.change("curve") { candidate = 0.7 }
        try draft.accept()
        await draft.waitForPreview()
        #expect(commits == [0.7])
        #expect(previews == [0.6])
    }

    @Test func escapeCancelsScheduledPreviewWithoutCommit() async {
        var previews = 0
        var commits = 0
        var cancellations = 0
        let draft = TerrainEditDraft(delay: .milliseconds(1), register: {}, validate: {},
                                     preview: { previews += 1 }, commit: { commits += 1 },
                                     cancel: { cancellations += 1 })
        draft.change("altitude") {}
        draft.discard()
        await draft.waitForPreview()
        #expect(previews == 0 && commits == 0 && cancellations == 1)
        #expect(!draft.isDirty)
    }

    @Test func rejectedEngineCandidateDoesNotAcceptOtherInvalidFields() throws {
        var accepted = 0
        let draft = TerrainEditDraft(register: {}, validate: {}, preview: {},
                                     commit: { accepted += 1 }, cancel: {})
        draft.number("altitude", title: "Altitude", text: "90") { _ in
            throw TerrainDraftError.message("The layer is locked.")
        }
        draft.number("gamma", title: "Gamma", text: "nan") { _ in }
        draft.number("altitude", title: "Altitude", text: "45") { _ in }
        #expect(throws: (any Error).self) { try draft.accept() }
        #expect(accepted == 0)
        #expect(draft.errors["gamma"] != nil)
    }

    @Test func dismissedErrorRefocusesOnlyTheSameRejectedDraftOnce() throws {
        var previews = 0
        var commits = 0
        let draft = TerrainEditDraft(register: {}, validate: {}, preview: { previews += 1 },
                                     commit: { commits += 1 }, cancel: {})
        draft.number("altitude", title: "Altitude", text: "-") { _ in }
        #expect(!draft.restoreRejectedFocusAfterSheet(), "Typing invalid text alone must not arm sheet focus")
        #expect(throws: (any Error).self) { try draft.validate() }
        let rejectedSerial = draft.focusSerial
        #expect(draft.restoreRejectedFocusAfterSheet())
        #expect(draft.focusRequest == "altitude")
        #expect(draft.focusSerial == rejectedSerial + 1)
        #expect(!draft.restoreRejectedFocusAfterSheet())
        #expect(draft.numberText("altitude", value: 45) == "-")
        #expect(draft.isDirty)
        #expect(previews == 0 && commits == 0)

        #expect(throws: (any Error).self) { try draft.validate() }
        draft.number("altitude", title: "Altitude", text: "--") { _ in }
        #expect(!draft.restoreRejectedFocusAfterSheet(), "A different invalid draft must not consume the old focus request")
        #expect(throws: (any Error).self) { try draft.validate() }
        draft.number("altitude", title: "Altitude", text: "35") { _ in }
        #expect(!draft.restoreRejectedFocusAfterSheet())
        draft.discard()
        #expect(!draft.restoreRejectedFocusAfterSheet())

        draft.number("altitude", title: "Altitude", text: "-") { _ in }
        #expect(throws: (any Error).self) { try draft.validate() }
        draft.discard()
        #expect(!draft.restoreRejectedFocusAfterSheet(), "Closing/discarding the editor clears its request")
        #expect(previews == 0 && commits == 0)
    }

    @Test func engineRejectionKeepsDetailedMessageAndCorrectableDraftWithoutDuplicateWrapper() {
        let message = "terrain parameter is outside its supported range\nPoint 2 input must be less than Point 3 input."
        let engineError = EngineError.Failed(message: message)
        var commits = 0
        let draft = TerrainEditDraft(register: {}, validate: {}, preview: {},
                                     commit: { commits += 1 }, cancel: {})
        draft.number("point2.input", title: "Point 2 input", text: "1") { _ in throw engineError }
        #expect(draft.errors["point2.input"] == message)
        do {
            try draft.accept()
            Issue.record("An invalid engine parameter must remain rejected")
        } catch {
            // The same error reaches both the document operation and the draft
            // list. Presentation includes it once, preserving complete details.
            let displayed = TerrainEditorError.distinctMessages([TerrainEditorError.message(error)]
                + draft.errors.keys.sorted().compactMap { draft.errors[$0] })
            #expect(displayed == [message])
        }
        #expect(draft.isDirty && commits == 0)
        #expect(draft.numberText("point2.input", value: 0.5) == "1")
        #expect(draft.focusRequest == "point2.input")

        let presented = TerrainEditorError.presentable(engineError) as NSError
        #expect(presented.localizedDescription == message)
        #expect(presented.userInfo[NSUnderlyingErrorKey] as? EngineError == engineError)
        let cancelled = CocoaError(.userCancelled) as NSError
        #expect(TerrainEditorError.presentable(cancelled) as NSError === cancelled)
        #expect(TerrainEditorError.distinctMessages([message, "A different source diagnostic", message])
            == [message, "A different source diagnostic"])
    }
}
