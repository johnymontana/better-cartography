// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

/// Layout › Export… (#901): the engine judges the page range, PNG and SVG
/// take one page, Cancel keeps an existing file, an old operation's late
/// callback changes nothing, and File › Export… keeps ⇧⌘E.
@MainActor @Suite(.serialized)
struct PageExportRunnerTests {
    private func engineWithTwoPages() throws -> Engine {
        let engine = Engine()
        _ = try engine.pageAdd(specJson: #"{"size_pt": [144.0, 72.0], "name": "A"}"#)
        _ = try engine.pageAdd(specJson: #"{"size_pt": [72.0, 144.0], "name": "B"}"#)
        return engine
    }

    private func runner(_ engine: Engine) -> PageExportRunner {
        PageExportRunner(engine: engine, documentName: "Pages", directory: nil, preflight: {})
    }

    private func directory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func message(_ runner: PageExportRunner) -> String? {
        if case let .editing(message) = runner.phase { return message }
        return nil
    }

    /// Waits (at most 5 s) for the run to end.
    private func settle(_ runner: PageExportRunner) async throws {
        for _ in 0..<500 where runner.isRunning { try await Task.sleep(for: .milliseconds(10)) }
        #expect(!runner.isRunning)
    }

    @Test func proofAndDeliveryShareOneReviewAndInvalidateItWhenSettingsChange() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let model = LayoutWorkspaceModel(document: doc)
        let page = try #require(model.addPage(.a4, landscape: false))
        let check = StudioPreflight(document: doc)
        check.review.selected = "A2 Poster"
        await check.refresh()
        let original = try #require(check.review.raw)
        let sheet = PageExportRunner(engine: doc.engine, documentName: "Harbor", directory: nil, studio: check, preflight: {})
        #expect(sheet.review === check.review)
        #expect(sheet.review.raw == original)
        #expect(sheet.review.selected == "A2 Poster")
        #expect(sheet.review.report?.page_ids == [page.id])
        #expect(sheet.review.report?.settings.preset.pdfx == "x4")
        #expect(!sheet.canExport)
        let preset = try #require(sheet.review.report?.settings.preset)
        sheet.editCopy(preset)
        #expect(check.choices == sheet.choices)
        #expect(check.review.selected == nil)
        #expect(check.report == nil)
        sheet.choices.pdfx = false
        sheet.choices.pages = "1"
        await sheet.review.read(check.key)
        #expect(check.report?.settings.preset.pdfx == nil)
        #expect(check.report?.page_ids == [page.id])
        let permit = try #require(sheet.destinationAdmission)
        let dir = try directory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("proof.pdf")
        try Data("previous".utf8).write(to: url)
        sheet.choices.dpi = 150
        await sheet.destinationChosen(url, admission: permit)
        #expect(!sheet.isRunning)
        #expect(try Data(contentsOf: url) == Data("previous".utf8))
        #expect(!sheet.canExport)
        sheet.dismissed()
        #expect(!check.delivering)
    }
    @Test func aPageThatDoesNotExistIsTheEnginesRefusal() async throws {
        let engine = try engineWithTwoPages()
        let runner = runner(engine)
        await runner.loadGeometry()
        #expect(runner.pageCount == 2)
        runner.choices.pages = "9"
        runner.run(to: try directory().appendingPathComponent("out.pdf"))
        let shown = try #require(message(runner))
        #expect(shown.contains("no page 9"), "\(shown)")
        runner.choices.pages = " "
        #expect(runner.problem != nil)
    }

    @Test func pngAndSvgRefuseSeveralPages() throws {
        let runner = runner(try engineWithTwoPages())
        for format in [PageExportFormat.png, .svg] {
            runner.choices.format = format
            runner.choices.pages = "1–2"
            runner.run(to: try directory().appendingPathComponent("out.\(format.fileExtension)"))
            #expect(message(runner) == "PNG, GeoTIFF and SVG write one page per file. Choose PDF for several pages.")
        }
        runner.choices.format = .png
        runner.choices.dpi = 2401
        #expect(runner.problem != nil)
        runner.choices.dpi = 2400
        #expect(runner.problem == nil)
    }

    @Test func aPdfOfTwoPagesIsWrittenAndCancelKeepsAnExistingFile() async throws {
        let engine = try engineWithTwoPages()
        let folder = try directory()
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appendingPathComponent("out.pdf")

        let first = runner(engine)
        first.choices.pages = "2-1"
        first.run(to: url)
        try await settle(first)
        guard case let .finished(files, _) = first.phase else {
            Issue.record("expected a result, got \(first.phase)"); return
        }
        #expect(files.map(\.lastPathComponent) == ["out.pdf", "out.pdf.manifest.json"])
        #expect(try Data(contentsOf: url).starts(with: Data("%PDF-".utf8)))

        let manifestURL = folder.appendingPathComponent("out.pdf.manifest.json")
        let manifest = try Data(contentsOf: manifestURL)
        #expect(String(decoding: manifest, as: UTF8.self).contains("sha256"))
        try Data("prior".utf8).write(to: url)
        let second = runner(engine)
        second.run(to: url)
        second.cancel()
        try await settle(second)
        #expect(message(second) == "The export was cancelled; nothing was written and an existing file was preserved.")
        #expect(try Data(contentsOf: url) == Data("prior".utf8))
        let left = try FileManager.default.contentsOfDirectory(atPath: folder.path)
        #expect(left.sorted() == ["out.pdf", "out.pdf.manifest.json"])
        #expect(try Data(contentsOf: manifestURL) == manifest)
    }

    @Test func aSavedPrintPresetAcceptsOneWarningAndRechecksDocumentIdentity() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let layout = LayoutWorkspaceModel(document: document)
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        let page = try #require(layout.addPage(.a4, landscape: false))
        let added = document.performEngineEdit("Add overset note") { engine in
            _ = try engine.artAddText(pageId: page.id, specJson: #"{"at_pt":[36,45],"content":"First line\nMore text\nMore text","font":{"family":"Helvetica","size_pt":12},"frame":{"type":"area","w":180,"h":16}}"#)
            return true
        }
        manager.endUndoGrouping()
        #expect(added)
        let form = runner(engine)
        form.review.document = document
        form.review.selected = "Multipage PDF"
        let shown = form.review.current(form.choices)
        document.changed()
        #expect(form.review.current(form.choices) == shown)
        await form.review.read(shown)
        let report = try #require(form.review.report, "Review unavailable: \(form.review.error ?? "the displayed document changed")")
        let row = try #require(report.preflight.findings.firstIndex { $0.code == "TXT-01" }, "Actual findings: \(report.preflight.findings.map(\.code))")
        #expect(!form.readyForReviewedExport)
        form.review.accept(row, at: shown)
        #expect(form.readyForReviewedExport)
        let folder = try directory()
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appendingPathComponent("reviewed.pdf")
        let admission = try #require(form.destinationAdmission)
        await form.destinationChosen(file, admission: admission)
        try await settle(form)
        let companion = folder.appendingPathComponent("reviewed.pdf.manifest.json")
        let manifest = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: companion)) as? [String: Any])
        let receipts = try #require(manifest["accepted_warnings"] as? [[String: Any]])
        #expect(receipts.map { $0["code"] as? String } == ["TXT-01"])
        let original = try engine.projectJson()
        try engine.loadProjectJson(json: original)
        #expect(!form.readyForReviewedExport)
        #expect(throws: (any Error).self) {
            _ = try engine.prepareReviewedPrint(owner: form.review.owner, name: "Multipage PDF",
                                                reviewJson: form.review.raw, draftJson: nil)
        }
    }

    @Test func aPrintPresetCanSetRequiredBleedFromItsReview() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let layout = LayoutWorkspaceModel(document: document)
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        let page = try #require(layout.addPage(.a2, landscape: true))
        let added = document.performEngineEdit("Add artwork at the trim") { engine in
            _ = try engine.artAddRect(pageId: page.id, specJson: ##"{"at_pt":[0,0],"size_pt":[24,12],"fill":"#221144"}"##)
            return true
        }
        manager.endUndoGrouping()
        try #require(added)

        let form = runner(engine)
        form.review.document = document
        form.review.selected = "A2 Poster"
        let shown = form.review.current(form.choices)
        await form.review.read(shown)
        let report = try #require(form.review.report, "Review unavailable: \(form.review.error ?? "the displayed document changed")")
        let row = try #require(report.preflight.findings.firstIndex { $0.code == "BLEED-01" })
        let revision = engine.revision()
        manager.beginUndoGrouping()
        await form.review.apply(row, 0, at: shown)
        manager.endUndoGrouping()
        #expect(form.review.error == nil, "\(form.review.error ?? "")")
        #expect(engine.revision() == revision + 1)

        await form.review.read(form.review.current(form.choices))
        let refreshed = try #require(form.review.report)
        #expect(!refreshed.preflight.findings.contains { $0.code == "BLEED-01" })
    }

    @Test func aLateSavePanelCannotExportAnUnreviewedRevision() async throws {
        let engine = try engineWithTwoPages()
        let form = runner(engine)
        form.review.selected = "Multipage PDF"
        await form.review.read(form.review.current(form.choices))
        let admission = try #require(form.destinationAdmission)
        let folder = try directory()
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appendingPathComponent("reviewed.pdf")

        _ = try engine.pageAdd(specJson: #"{"size_pt":[300,300],"name":"New revision"}"#)
        let updated = form.review.current(form.choices)
        let refresh = Task { await form.review.read(updated) }
        defer { refresh.cancel() }
        for _ in 0..<50 where !form.review.loading { try await Task.sleep(for: .milliseconds(2)) }
        try #require(form.review.loading && form.review.raw == nil)
        await form.destinationChosen(file, admission: admission)
        #expect(!form.isRunning)
        #expect(message(form)?.contains("export review changed") == true)
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path).isEmpty)

        await refresh.value
        try #require(form.readyForReviewedExport)
        await form.destinationChosen(file, admission: admission)
        #expect(!form.isRunning)
        #expect(message(form)?.contains("export review changed") == true)
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path).isEmpty)
    }

    @Test func georeferencedExportDistinguishesAFrameFromItsCompletePage() async throws {
        let engine = try engineWithTwoPages()
        let page = try #require(engine.resolvePageRange(pages: "1").first)
        for name in ["Overview", "Inset"] {
            _ = try engine.artAddFrame(pageId: page,
                specJson: #"{"name":"\#(name)","size_pt":[72,54],"rotation_deg":30.0}"#)
        }
        let folder = try directory()
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appendingPathComponent("frame.tif")
        let sheet = runner(engine)
        await sheet.loadGeometry()
        sheet.choices.format = .tiff
        sheet.choices.dpi = 72
        sheet.choices.worldFile = true
        sheet.choices.pages = "1"
        sheet.run(to: url)
        try await settle(sheet)
        #expect(message(sheet)?.contains("multiple map frames") == true)
        #expect(!FileManager.default.fileExists(atPath: url.path))

        sheet.choices.frameID = try #require(sheet.frameTargets.first(where: { $0.frame_name == "Inset" })).id
        sheet.run(to: url)
        try await settle(sheet)
        guard case let .finished(files, _) = sheet.phase else {
            Issue.record("frame export failed: \(sheet.phase)"); return
        }
        #expect(Set(files.map(\.lastPathComponent)) == ["frame.tif", "frame.tfw", "frame.prj"])
        #expect(sheet.rasterFootprint?.contains("clockwise from top left") == true)
        let old = runner(engine)
        await old.loadGeometry()
        old.choices = sheet.choices
        _ = try engine.pageAdd(specJson: #"{"name":"New revision","size_pt":[72,72]}"#)
        let bytes = try Data(contentsOf: url)
        old.run(to: url)
        try await settle(old)
        #expect(message(old) != nil)
        #expect(try Data(contentsOf: url) == bytes)
    }

    @Test func aLateCallbackFromAnOldOperationChangesNothing() throws {
        let runner = runner(try engineWithTwoPages())
        runner.showProgress(done: 1, total: 2, status: "Writing staged file…", id: UUID())
        runner.prepared(id: UUID())
        runner.finish(.success(([URL(fileURLWithPath: "/tmp/x.pdf")], [])), id: UUID())
        guard case .editing(nil) = runner.phase else {
            Issue.record("a stale callback changed the phase: \(runner.phase)"); return
        }
    }

    @Test func theStagesFollowTheEnginesSteps() {
        #expect(PageExportRunner.status(format: .pdf, done: 0, total: 2) == "Rendering pages…")
        #expect(PageExportRunner.status(format: .pdf, done: 1, total: 2) == "Writing staged file…")
        #expect(PageExportRunner.status(format: .pdf, done: 2, total: 2) == "Publishing…")
        #expect(PageExportRunner.status(format: .png, done: 0, total: 3) == "Writing strip 1 of 3")
        #expect(PageExportRunner.status(format: .svg, done: 1, total: 2) == "Writing staged file…")
    }

    @Test func fileExportKeepsShiftCommandEAndLayoutExportIsCommandE() {
        _ = NSApplication.shared
        func entries(_ menu: NSMenu) -> [NSMenuItem] {
            menu.items.flatMap { [$0] + ($0.submenu.map(entries) ?? []) }
        }
        let items = entries(MainMenu.build())
        let file = items.filter { $0.action == #selector(MapDocument.exportMap(_:)) }
        #expect(file.count == 1)
        #expect(file.first?.keyEquivalent == "E" && file.first?.keyEquivalentModifierMask == [.command])
        let pages = items.filter { $0.action == #selector(MapWindowController.exportPages(_:)) }
        #expect(pages.count == 1)
        #expect(pages.first?.title == "Export…")
        #expect(pages.first?.keyEquivalent == "e" && pages.first?.keyEquivalentModifierMask == [.command])
        // ⌘E has no other owner.
        let commandE = items.filter { $0.keyEquivalent == "e" && $0.keyEquivalentModifierMask == [.command] }
        #expect(commandE.count == 1)
    }

    @Test func fileExportRoutesToTheMapWhileLayoutIsHidden() throws {
        _ = NSApplication.shared
        let items = MainMenu.build().items.compactMap(\.submenu).flatMap(\.items)
        let fileExport = try #require(items.first {
            $0.action == #selector(MapDocument.exportMap(_:)) && $0.keyEquivalent == "E"
        })
        #expect(fileExport.menu?.title == "File")

        let document = MapDocument()
        defer { document.close() }
        let suite = try #require(UserDefaults(suiteName: "901-route-\(UUID().uuidString)"))
        let controller = MapWindowController(document: document, preferences: suite)
        document.addWindowController(controller)
        // On the map: the document's rule, unchanged (no layers, nothing to export).
        #expect(controller.fileExportRoute == .map)
        #expect(controller.validateMenuItem(fileExport) == document.validateMenuItem(fileExport))
        #expect(!controller.validateMenuItem(fileExport))
        // In the layout without a page: the page sheet, with nothing to export.
        controller.showLayout()
        #expect(controller.fileExportRoute == .pages)
        #expect(!controller.validateMenuItem(fileExport))
        // With a page: enabled.
        let layout = try #require(controller.layoutWorkspace)
        _ = layout.model.addPage(.a4, landscape: false)
        #expect(controller.validateMenuItem(fileExport))
        // Back on the map: the map's export again.
        controller.showMap()
        #expect(controller.fileExportRoute == .map)
        #expect(controller.validateMenuItem(fileExport) == document.validateMenuItem(fileExport))
    }
}
