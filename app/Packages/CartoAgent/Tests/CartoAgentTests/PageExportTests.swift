// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import ImageIO
import PDFKit
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(2)))
struct PageExportTests {
    let skill = "page-export"
    let goal = "Export this whole page as a PDF"

    @Test func pageSelectionMustStillMatchWhenThePickerReturns() {
        let attached = LayoutTarget(pageID: "front")
        #expect(attached.stillTargets("front", selection: "front"))
        #expect(!attached.stillTargets("front", selection: "back"))
        #expect(!attached.stillTargets("back", selection: "back"))
        #expect(!attached.stillTargets("front", selection: nil))
        let automatic = LayoutTarget()
        #expect(automatic.stillTargets("front", selection: nil))
        #expect(automatic.stillTargets("front", selection: "front"))
        #expect(!automatic.stillTargets("front", selection: "back"))
    }

    @Test func relayDrainsQueuedTerminalEventsBeforeRetirement() async throws {
        let fixture = try await AgentRunnerTests.harness([])
        let ids = try ConversationFixtures.seed(fixture.store)
        let document = fixture.host.documentID()
        let monitor = AgentRunMonitor(host: try fixture.host.beginRun(documentID: document), scope: .full,
            documentID: document, runID: ids.run, limits: .init(), store: fixture.store,
            conversationID: ids.conversation, initialRevision: 3, emit: { _, _ in })
        let relay = AgentJobRelay(bridge: nil)
        let (entered, started) = AsyncStream.makeStream(of: Void.self)
        let (gate, release) = AsyncStream.makeStream(of: Void.self)
        defer { release.finish(); relay.close() }
        relay.register(monitor)
        relay.setUpdated { _ in
            started.finish()
            for await _ in gate {}
        }
        let key = OperationKey(runID: ids.run, index: 1)
        relay.jobChanged(event: AgentRunnerTests.job("inline", key: key, state: .running, sequence: 1))
        for await _ in entered {}
        relay.jobChanged(event: AgentRunnerTests.job("inline", key: key, state: .completed, sequence: 2, published: true))
        #expect(monitor.snapshot.jobs.first?.state == .running)
        release.finish()
        await relay.drainEnqueued()
        #expect(monitor.snapshot.jobs.first?.state == .completed)
        relay.close()
        await relay.drainEnqueued()
        try fixture.store.endRun(ids.run, state: .completed, finalRevision: 3, transcript: nil)
    }

    private func checkExportJob(_ summary: AgentRunSummary, destination: URL) throws {
        let call = try #require(summary.toolCompletions.last { $0.operationID == "export.page.run" })
        guard case .success(_, let result, _) = call.outcome else {
            Issue.record("Missing page export receipt")
            return
        }
        let job = try #require(summary.jobs.first)
        #expect(summary.jobs.count == 1 && !summary.hasInFlightEffect)
        #expect(job.id == result["job_id"]?.stringValue && job.idempotencyKey == call.key.description)
        #expect(job.operationId == call.operationID && job.state == .completed)
        #expect(job.outputs == [JobOutput(path: destination.path, published: true)])
    }

    @Test func pageIsApprovedOnceAndTerminalOutputMatchesActualPDFAndPNG() async throws {
        let f = try PageSkillFixture()
        let page = try f.page()
        let frame = try f.frame(page)
        try f.invoke("art.text.add", .object([
            "page_id": .string(page), "content": .string("Visitor guide"), "at_pt": .array([.integer(28), .integer(24)]),
            "font": .object(["family": .string("Helvetica"), "size_pt": .integer(14)])
        ]))
        let unchanged = try f.engine.projectJson()
        let pdf = f.directory.url.appending(path: "Guide.pdf")
        let summary = try await f.run(goal, skill: skill, export: (pdf, true))
        #expect(summary.stage == .completed, "\(summary.message)")
        #expect(summary.message.contains(page) && summary.message.contains(pdf.path))
        let calls = summary.toolCompletions.filter { $0.operationID == "export.page.run" }
        #expect(calls.count == 2 && calls.first?.key == calls.last?.key)
        #expect(calls.first?.outcome.tag == "needs_approval" && calls.last?.outcome.tag == "success")
        #expect(summary.toolCompletions.last?.operationID == "job.registry.list")
        #expect(!summary.toolCompletions.contains { $0.operationID == "export.raster.run" })
        try checkExportJob(summary, destination: pdf)
        let document = try #require(PDFDocument(url: pdf))
        #expect(document.pageCount == 1)
        let sheet = try #require(document.page(at: 0))
        let size = sheet.bounds(for: .mediaBox).size
        #expect(abs(size.width - 595.276) < 0.01 && abs(size.height - 841.89) < 0.01)
        #expect(sheet.string?.contains("Visitor guide") == true)
        let png = f.directory.url.appending(path: "Guide.png")
        let raster = try await f.run("Save the selected page as PNG at 144 dpi", skill: skill, export: (png, true))
        #expect(raster.stage == .completed && raster.message.contains("144 dpi"), "\(raster.message)")
        try checkExportJob(raster, destination: png)
        let image = try #require(CGImageSourceCreateWithURL(png as CFURL, nil))
        let picture = try #require(CGImageSourceCreateImageAtIndex(image, 0, nil))
        #expect(picture.width == 1191 && picture.height == 1684)
        let props = try #require(CGImageSourceCopyPropertiesAtIndex(image, 0, nil) as? [String: Any])
        let dpi = try #require(props[kCGImagePropertyDPIWidth as String] as? NSNumber)
        #expect(abs(dpi.doubleValue - 144) < 0.1)
        #expect(try f.engine.projectJson() == unchanged)
        #expect(try f.invoke("art.frame.get", .object(["art_id": .string(frame)]))["page_id"] == .string(page))
    }

    @Test func refusalStalenessAndCancellationPreserveExistingBytes() async throws {
        let f = try PageSkillFixture()
        try f.frame(f.page())
        let url = f.directory.url.appending(path: "Existing.pdf")
        let data = Data("Existing file".utf8)
        try data.write(to: url)
        let denied = try await f.run(goal, skill: skill, export: (url, false))
        #expect(denied.stage == .cancelled)
        let cancelled = try await f.run(goal, skill: skill, replies: ["Cancel"])
        #expect(cancelled.stage == .cancelled && !cancelled.toolCompletions.contains { $0.operationID == "export.page.run" })
        let stale = try await f.run(goal, skill: skill, export: (url, true)) {
            _ = try f.invoke("page.tree.add", .object(["name": .string("Back"), "size": .string("A4")]))
        }
        #expect(stale.stage == .failed)
        #expect(try Data(contentsOf: url) == data)
        #expect(try f.invoke("job.registry.list")["jobs"]?.arrayValue?.isEmpty == true)
    }

    @Test func missingLinkedTerrainCanNeverBeReportedAsPublished() async throws {
        let f = try PageSkillFixture()
        let source = f.directory.url.appending(path: "relief.tif")
        try TerrainLineageNativeTests.elevationFixture().write(to: source)
        _ = try f.engine.setCrs(crs: "EPSG:2056")
        let terrain = try f.engine.beginTerrainImport(options: TerrainImportOptions(
            sources: [TerrainSourceSpec(location: .linkedFile(path: source.path), band: 1, assumeHorizontalCrs: "EPSG:2056",
                                        assumeVerticalUnit: .metres, attribution: "Synthetic relief")],
            copyIntoMap: false, processingCrs: "EPSG:2056", resolutionM: 10,
            mapScaleDenominator: 25_000, parentId: nil), control: TerrainOperationControl()).prepare()
        _ = try f.engine.commitPreparedTerrain(prepared: terrain, name: "Relief")
        let page = try f.page()
        try f.invoke("art.frame.add", .object([
            "page_id": .string(page), "center": .array([.integer(2_600_080), .integer(1_199_920)]),
            "scale_denominator": .integer(2_000)
        ]))
        let pdf = f.directory.url.appending(path: "Missing.pdf")
        let result = try await f.run(goal, skill: skill, export: (pdf, true)) {
            try FileManager.default.removeItem(at: source)
        }
        #expect(result.stage == .failed && !FileManager.default.fileExists(atPath: pdf.path))
        #expect(!result.message.contains("saved to"))
        #expect(Set(result.toolCompletions.filter { $0.operationID == "export.page.run" }.map(\.key)).count == 1)
    }

    @Test func incompleteAndUnknownReceiptsAreNotSuccess() throws {
        let id = UUID()
        let selection = PageDestination(runID: id, pageID: "Front", revision: 3, format: "pdf", dpi: nil)
        let delivery = PageExport.Delivery(plan: PageExport(selection: selection, size: [144, 72]), path: "/tmp/a.pdf")
        let key = OperationKey(runID: id, index: 5)
        let result = try JSONValue.parse(#"{"file":"/tmp/a.pdf","format":"pdf","page_id":"Front","job_id":"job","size_pt":[144,72],"warnings":["Font substitution"],"include_bleed":false}"#)
        func registry(_ state: String) throws -> JSONValue {
            try JSONValue.parse(#"{"jobs":[{"details_omitted":false,"record":{"state":"\#(state)","operation_id":"export.page.run","idempotency_key":"\#(key.description)","id":"job","outputs":[{"published":true,"path":"/tmp/a.pdf"}]}}]}"#)
        }
        #expect(try delivery.receipt(result, registry: registry("completed"), key: key)?.contains("Font substitution") == true)
        #expect(try delivery.receipt(result, registry: registry("unknown_effect"), key: key) == nil)
        #expect(try delivery.receipt(result, registry: registry("completed"), key: .init(runID: id, index: 6)) == nil)
        #expect(SkillDiscovery.choose("Export this view as PNG") == .playbook("export"))
        #expect(SkillDiscovery.choose("Export this whole page as a PDF") == .playbook(skill))
    }
}
