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
        manager.endUndoGrouping()
        #expect(added)
        let id = try #require(artID)
        let review = document.printReview
        review.request.profile = "proof"
        await review.refresh(document, for: review.key(document))
        let shown = try #require(review.result)
        let index = try #require(shown.report.findings.firstIndex { $0.code == "TXT-01" })
        let raw = try document.engine.preflightRun(requestJson: review.request.json)
        #expect(try JSONValue.parse(shown.json) == JSONValue.parse(raw))
        model.locatePreflight(shown.report.findings[index].target)
        #expect(document.state.selectedArtIDs == [id])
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
        await review.refresh(document, for: review.key(document))
        let restored = try #require(review.result)
        #expect(restored.report.findings.contains { $0.code == "TXT-01" })
        #expect(restored.report.accepted.isEmpty)
    }
}
