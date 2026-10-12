// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import CartoEngine
import Testing
import SwiftUI

@MainActor
struct TerrainEditDraftTests {
    @Test func retiredNumberBindingCannotChangeRetainedSpellingOrNewDraft() throws {
        var candidate = 370.0
        var retained: String?
        var saved: [Double] = []
        let draft = TerrainEditDraft(register: {}, validate: {}, preview: {},
                                     commit: { saved.append(candidate) }, cancel: {})
        func binding(_ field: TerrainDraftFieldCallbacks) -> Binding<String> {
            TerrainNumberControl.editingBinding(text: Binding(
                get: { draft.numberText("radius", value: candidate) },
                set: { raw in
                    field.perform { draft.number("radius", title: "Radius", text: raw) { candidate = $0 } }
                }), retained: Binding(get: { retained }, set: { retained = $0 }), field: field)
        }
        let oldField = draft.fieldCallbacks()
        let old = binding(oldField)
        old.wrappedValue = "3"
        try draft.accept()
        #expect(saved == [3] && retained == "3" && !draft.isDirty)
        // The old callback still shares the native control's retained state.
        // It must not change that state before its outer model guard refuses.
        old.wrappedValue = "-"
        #expect(retained == "3" && old.wrappedValue == "3" && !draft.isDirty)
        let fresh = binding(draft.fieldCallbacks())
        fresh.wrappedValue = "380"
        old.wrappedValue = "999"
        #expect(retained == "380" && candidate == 380 && draft.isDirty)
        try oldField.perform { try draft.accept() }
        #expect(saved == [3] && draft.isDirty)
        try draft.accept()
        #expect(saved == [3, 380] && retained == "380")
        fresh.wrappedValue = "-"
        #expect(retained == "380" && !draft.isDirty && draft.errors.isEmpty)
        let cancelled = binding(draft.fieldCallbacks())
        cancelled.wrappedValue = "-"
        draft.discard()
        retained = nil // Explicit native identity replacement discards its state.
        cancelled.wrappedValue = "-"
        #expect(retained == nil && !draft.isDirty && draft.errors.isEmpty)
    }

    @Test func retiredNativeFieldCannotRestoreInvalidTextOrAcceptNewDraft() throws {
        var registered = 0
        var candidate = 300.0
        var saved: [Double] = []
        let draft = TerrainEditDraft(register: { registered += 1 }, validate: {}, preview: {},
                                     commit: { saved.append(candidate) }, cancel: { candidate = 300 })
        let oldField = draft.fieldCallbacks()
        // These closures use the same captured-lifetime guard as the actual
        // SwiftUI binding setter and focus-loss callback, not a fresh lease at
        // delivery time. AppKit may deliver them after Escape/Cancel Edit.
        let oldText: (String) -> Void = { text in
            oldField.perform { draft.number("radius", title: "radius m", text: text) { candidate = $0 } }
        }
        oldText("-")
        #expect(draft.isDirty && registered == 1)
        draft.discard()
        #expect(draft.numberText("radius", value: candidate) == "300.0")
        #expect(!draft.isDirty && draft.errors.isEmpty)
        let afterCancel = registered
        oldText("-")
        try oldField.perform { try draft.accept() }
        #expect(registered == afterCancel && !draft.isDirty && draft.errors.isEmpty)
        #expect(saved.isEmpty)
        try draft.accept() // Done after cancellation is a clean no-op.

        let newField = draft.fieldCallbacks()
        #expect(newField.revision != oldField.revision)
        newField.perform { draft.number("radius", title: "radius m", text: "320") { candidate = $0 } }
        try oldField.perform { try draft.accept() }
        #expect(saved.isEmpty && draft.isDirty, "Old blur must not accept a newer edit")
        try newField.perform { try draft.accept() }
        #expect(saved == [320] && !draft.isDirty)
        oldText("-")
        newField.perform { draft.number("radius", title: "radius m", text: "-") { candidate = $0 } }
        #expect(!draft.isDirty && draft.errors.isEmpty, "Successful acceptance retires its fields too")

        let nextField = draft.fieldCallbacks()
        nextField.perform { draft.number("radius", title: "radius m", text: "-") { candidate = $0 } }
        #expect(draft.isDirty, "A genuinely new invalid keystroke must still register")
        #expect(throws: (any Error).self) { try draft.accept() }
        #expect(saved == [320])
    }

    @Test func acceptanceRetiresCallbacksWithoutReplacingNativeField() throws {
        var candidate = 300.0
        var saved: [Double] = []
        let draft = TerrainEditDraft(register: {}, validate: {}, preview: {},
                                     commit: { saved.append(candidate) }, cancel: {})
        let first = draft.fieldCallbacks()
        first.perform { draft.number("radius", title: "Radius", text: "320") { candidate = $0 } }
        try first.perform { try draft.accept() }
        let refreshed = draft.fieldCallbacks()
        #expect(refreshed.revision != first.revision)
        #expect(refreshed.nativeRevision == first.nativeRevision,
                "Accept must not replace the field that just received Tab/Return focus")
        first.perform { draft.number("radius", title: "Radius", text: "-") { candidate = $0 } }
        #expect(!draft.isDirty && draft.errors.isEmpty)
        // SwiftUI refreshes the callbacks of the existing native field. That
        // binding can begin a new edit without replacing the focused control.
        refreshed.perform { draft.number("radius", title: "Radius", text: "340") { candidate = $0 } }
        try first.perform { try draft.accept() }
        #expect(draft.isDirty && saved == [320])
        try refreshed.perform { try draft.accept() }
        #expect(saved == [320, 340])
        let accepted = draft.fieldCallbacks()
        #expect(accepted.nativeRevision == first.nativeRevision)

        accepted.perform { draft.number("radius", title: "Radius", text: "-") { candidate = $0 } }
        draft.discard()
        let cancelled = draft.fieldCallbacks()
        #expect(cancelled.revision != accepted.revision)
        #expect(cancelled.nativeRevision != accepted.nativeRevision,
                "Cancel must discard the native editor's obsolete buffered text")
        #expect(!draft.isDirty && draft.errors.isEmpty)
        draft.clear() // The explicit reload/reset path has the same guarantee.
        #expect(draft.fieldCallbacks().nativeRevision != cancelled.nativeRevision)
    }

    @Test func discardRetiresFieldBeforeRestorationCallbacks() {
        var lateRestore: (() -> Void)?
        var registrations = 0
        let draft = TerrainEditDraft(register: { registrations += 1 }, validate: {}, preview: {},
                                     commit: {}, cancel: { lateRestore?() })
        let field = draft.fieldCallbacks()
        lateRestore = {
            field.perform { draft.number("scale", title: "Map scale", text: "-") { _ in } }
        }
        draft.number("scale", title: "Map scale", text: "-") { _ in }
        draft.discard()
        #expect(registrations == 1, "Restoring the view must not revive a retired field")
        #expect(!draft.isDirty && draft.errors.isEmpty)
        lateRestore = nil
    }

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
