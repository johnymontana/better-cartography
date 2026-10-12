// Better Cartography — proprietary, see app/LICENSE.
import Foundation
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
}
