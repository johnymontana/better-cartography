// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct PrintPreflightTests {
    @Test func oversetCanBeLocatedAcceptedExpandedAndUndone() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        let model = LayoutWorkspaceModel(document: document)
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        let page = try #require(model.addPage(.a4, landscape: false))
        var artID: String?
        let added = document.performEngineEdit("Add note") { engine in
            let spec = #"{"at_pt":[60,60],"content":"First line\nSecond line\nThird line","font":{"family":"Helvetica","size_pt":12},"frame":{"type":"area","w":160,"h":15}}"#
            let row = try JSONValue.parse(engine.artAddText(pageId: page.id, specJson: spec))
            artID = row["node"]?["id"]?.stringValue
            return true
        }
        #expect(added)
        let id = try #require(artID)
        #expect(model.group([id]))
        let group = try #require(document.state.selectedArtIDs.first)
        let other = try #require(model.addPage(.letter, landscape: true))
        manager.endUndoGrouping()
        #expect(model.selectedPage?.id == other.id)
        let review = document.printReview
        review.request.profile = "proof"
        await review.refresh(document, for: review.key(document))
        let shown = try #require(review.result)
        let index = try #require(shown.report.findings.firstIndex { $0.code == "TXT-01" })
        let raw = try document.engine.preflightRun(requestJson: review.request.json)
        #expect(try JSONValue.parse(shown.json) == JSONValue.parse(raw))
        model.drag = LayoutDrag(kind: .marquee(base: []), start: .zero, bounds: nil, threshold: 2)
        model.locatePreflight(shown.report.findings[index].target)
        #expect(model.drag != nil && model.selectedPage?.id == other.id)
        await review.apply(row: index, choice: 0, from: shown, in: document, canApply: { model.preflightCanChangeSelection })
        #expect(document.engine.revision() == shown.report.revision)
        model.drag = nil
        // A second window may own marked text even when this model has no text draft.
        let writer = LayoutWorkspaceModel(document: document)
        let draft = LayoutTextDraft(pageID: other.id, owner: document.engine.documentLifecycleControl(),
                                    anchor: .zero, box: nil)
        writer.textDraft = draft
        writer.updateText(draft, content: "山", composing: true, selected: NSRange(location: 1, length: 0))
        #expect(model.textDraft == nil && document.inspectorEdits.hasPendingEdits)
        model.locatePreflight(shown.report.findings[index].target)
        await review.apply(row: index, choice: 0, from: shown, in: document)
        #expect(model.selectedPage?.id == other.id && writer.textDraft === draft)
        #expect(draft.composing && draft.content == "山" && document.engine.revision() == shown.report.revision)
        writer.dismissText()
        model.locatePreflight(shown.report.findings[index].target)
        #expect(model.selectedPage?.id == page.id)
        #expect(document.state.selectedArtIDs == [id])
        #expect(model.expandedItemGroups.contains(group))
        #expect(model.isolatedGroupID == group)
        #expect(model.preflightReveal?.id == id)
        await review.accept(index, from: shown, in: document)
        await review.refresh(document, for: review.key(document))
        let accepted = try #require(review.result)
        #expect(accepted.report.isAccepted(accepted.report.findings[index]))
        #expect(accepted.report.revision == shown.report.revision)
        manager.beginUndoGrouping()
        await review.apply(row: index, choice: 0, from: accepted, in: document)
        manager.endUndoGrouping()
        #expect(manager.undoActionName == "Expand the text box")
        await review.refresh(document, for: review.key(document))
        let after = try #require(review.result)
        #expect(!after.report.findings.contains { $0.code == "TXT-01" })
        await review.apply(row: index, choice: 0, from: accepted, in: document)
        #expect(document.engine.revision() == after.report.revision)
        manager.undo()
        // AppKit has applied the step. The inspector's revision changes when
        // the document publishes its asynchronous history refresh.
        try await document.synchronizeAgentContext(attachSelection: false)
        await review.refresh(document, for: review.key(document))
        let restored = try #require(review.result)
        #expect(restored.report.revision == document.engine.revision())
        #expect(restored.report.revision > after.report.revision)
        #expect(restored.report.findings.contains { $0.code == "TXT-01" })
        #expect(restored.report.accepted.isEmpty)
    }
}
