// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor
struct StudioPreflightTests {
    @Test func reviewTracksExactObjectAndWithdrawsObsoleteReceipts() async throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document)
        let undo = try #require(document.undoManager)
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        let first = try #require(model.addPage(.a4, landscape: false))
        let last = try #require(model.addPage(.a4, landscape: false))
        for page in [first, last] {
            let added = document.performEngineEdit("Place overset label") { engine in
                _ = try engine.artAddText(pageId: page.id, specJson: #"{"at_pt":[36,45],"content":"First line\nMore text\nMore text","font":{"family":"Helvetica","size_pt":12},"frame":{"type":"area","w":180,"h":16}}"#)
                return true
            }
            try #require(added)
        }
        undo.endUndoGrouping()
        let check = StudioPreflight(document: document)
        await check.refresh()
        let report = try #require(check.report)
        #expect(report.page_ids == [first.id, last.id])
        let rows = report.preflight.findings.indices.filter { report.preflight.findings[$0].code == "TXT-01" }
        try #require(rows.count == 2)
        let index = rows[1]
        let target = report.preflight.findings[index].target
        check.select(index)
        check.review.accept(index, at: check.key)
        #expect(check.report?.isAccepted(index) == true)
        let approved = try #require(check.review.raw)
        let export = PageExportRunner(engine: document.engine, documentName: "Notes", directory: nil,
                                      studio: check, preflight: {})
        #expect(export.review.raw == approved)
        #expect(export.review.report?.isAccepted(index) == true)
        let originalChoices = check.choices
        let preset = export.review.selected
        export.editCopy(try #require(check.report?.settings.preset))
        export.choices.format = .tiff
        export.dismissed()
        #expect(check.choices == originalChoices)
        #expect(check.review.selected == preset)
        #expect(check.report?.isAccepted(index) == true)
        let copy = PageExportRunner(engine: document.engine, documentName: "Notes", directory: nil,
                                    studio: check, preflight: {})
        copy.editCopy(try #require(check.report?.settings.preset))
        copy.choices.pages = "2"
        await copy.review.read(check.key)
        copy.dismissed()
        await check.refresh()
        #expect(check.index == 0)
        #expect(check.finding?.target == target)
        model.locatePreflight(target)
        #expect(model.selectedPage?.id == target.pageID)
        let selected = try #require(target.artID)
        #expect(document.state.selectedArtIDs == [selected])
        check.review.selected = "A2 Poster"
        #expect(check.report == nil)
        await check.refresh()
        #expect(check.finding?.target == target)
        #expect(check.report?.isAccepted(check.index) == false)
        check.review.selected = "Multipage PDF"
        await check.refresh()
        let row = check.index
        #expect(check.finding?.target == target)
        let old = check.key
        undo.beginUndoGrouping()
        await check.review.apply(row, 0, at: old)
        undo.endUndoGrouping()
        #expect(check.key != old)
        #expect(check.report == nil)
        await check.refresh()
        #expect(check.finding?.target != target)
        undo.undo()
        #expect(check.report == nil)
        await check.refresh()
        #expect(check.report?.preflight.findings.contains(where: { $0.target == target && $0.code == "TXT-01" }) == true)
    }
}
