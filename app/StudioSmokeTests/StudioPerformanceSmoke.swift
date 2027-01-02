// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import MetalKit
import SwiftUI
import XCTest
@testable import BetterCartography

/// One cold application visit followed by nine reopens. Run on an idle Mac
/// with the same seeded sample and screen. Do not clear the system file cache.
extension StudioSmokeTests {
    // XCTest can keep AppKit's deferred tracking and focus updates in its
    // outer pool for the whole async test. Pump the main run loop inside a
    // pool per visit so those references drain before measuring teardown.
    @MainActor
    private func studioVisit<T>(_ work: @escaping @MainActor () async throws -> T) throws -> T {
        try autoreleasepool {
            let finished = expectation(description: "Complete Studio visit")
            var result: Result<T, Error>?
            let visit = Task { @MainActor in
                defer { finished.fulfill() }
                do {
                    result = .success(try await work())
                } catch {
                    result = .failure(error)
                }
            }
            defer { visit.cancel() }
            wait(for: [finished], timeout: 900)
            return try XCTUnwrap(result).get()
        }
    }

    @MainActor
    func testStudioPerformance() throws {
        let root = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let type = "com.bettercartography.bcarto.project"
        let file = root.appending(path: "Performance.bcarto")
        // Activate the XCTest host before creating the first window.
        // Activating with the initial document partially constructed keeps
        // its SwiftUI roots in the launch autorelease pool for the test.
        let title = try studioVisit {
            try await StudioSample.activateHost()
            try await Task.sleep(for: .milliseconds(500))
            return try await self.performanceSheet(file: file)
        }
        var samples: [[String: Double]] = []
        let visits = NSHashTable<AnyObject>.weakObjects()
        for cycle in 1...10 {
            var row = try studioVisit {
                try await self.exerciseStudioCycle(cycle, root: root, file: file, type: type, title: title, visits: visits)
            }
            // Check live objects separately from the process allocator's
            // high-water mark. Leave one run-loop turn for window teardown.
            try studioVisit { try await Task.sleep(for: .milliseconds(250)) }
            // A snapshot of the weak table temporarily owns every survivor.
            // Release it before the next visit, even in a long XCTest event.
            row["liveAfterClose"] = autoreleasepool { Double(visits.allObjects.count) }
            samples.append(row)
            let bytes = try JSONEncoder().encode(samples)
            try bytes.write(to: root.appending(path: "cycles.json"), options: .atomic)
            print("Studio cycle", cycle, row)
        }
        XCTAssertEqual(samples.count, 10)
        try studioVisit { try await Task.sleep(for: .seconds(1)) }
        XCTAssertTrue(visits.allObjects.isEmpty, "Closed projects retained: \(visits.allObjects.map { String(describing: Swift.type(of: $0)) })")
    }

    @MainActor
    private func performanceSheet(file: URL) async throws -> String {
        let doc = MapDocument()
        defer { doc.close() }
        let page = try JSONValue.parse(doc.engine.pageAdd(specJson: #"{"size_pt":[595,842]}"#))
        let pageID = try XCTUnwrap(page["id"]?.stringValue)
        let heading = try doc.engine.artAddText(pageId: pageID, specJson: #"{"at_pt":[36,91],"name":"Heading","content":"Harbor Inlet","font":{"family":"Georgia","size_pt":18}}"#)
        let id = try XCTUnwrap(JSONValue.parse(heading)["node"]?["id"]?.stringValue)
        _ = try doc.engine.artAddRect(pageId: pageID, specJson: ##"{"at_pt":[36,140],"size_pt":[490,600],"fill":"#648d88"}"##)
        try doc.engine.savePackage(path: file.path)
        return id
    }

    @MainActor
    private func exerciseStudioCycle(_ cycle: Int, root: URL, file: URL, type: String, title: String,
                                     visits: NSHashTable<AnyObject>) async throws -> [String: Double] {
        let clock = ContinuousClock()
        func elapsed(_ date: ContinuousClock.Instant) -> Double {
            let interval = date.duration(to: clock.now).components
            return Double(interval.seconds) * 1000 + Double(interval.attoseconds) / 1e15
        }
        var result: [String: Double] = [:]
        func sampleMemory() throws {
            var info = mach_task_basic_info()
            var count = mach_msg_type_number_t(MemoryLayout.size(ofValue: info) / MemoryLayout<integer_t>.stride)
            let status = withUnsafeMutablePointer(to: &info) { pointer in
                pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                    task_info(mach_task_self_, task_flavor_t(MACH_TASK_BASIC_INFO), $0, &count)
                }
            }
            guard status == KERN_SUCCESS else { throw CocoaError(.fileReadUnknown) }
            result["rssMiB"] = Double(info.resident_size) / 1048576
            result["peakMiB"] = Double(info.resident_size_max) / 1048576
        }
        func wait(_ label: String, _ condition: () -> Bool) async throws {
            let start = clock.now
            while !condition() {
                if elapsed(start) > 90_000 {
                    XCTFail("Timeout at \(label), cycle \(cycle)")
                    throw CocoaError(.userCancelled)
                }
                try await Task.sleep(for: .milliseconds(5))
            }
        }
        let open = CACurrentMediaTime()
        let terrain = try await BundledSampleLoader.makeDocument()
        defer { autoreleasepool { terrain.close() } }
        // Mirror AppKit's per-event pools. XCTest can keep an autoreleased
        // window controller (and its document and renderer) until the entire
        // async test returns, well past the close being measured here.
        let (primary, canvas, renderer) = try autoreleasepool {
            NSDocumentController.shared.addDocument(terrain)
            terrain.makeWindowControllers()
            let host = try XCTUnwrap(terrain.windowControllers.first as? MapWindowController)
            let window = try XCTUnwrap(host.window)
            let view = try XCTUnwrap(host.canvas?.view as? MapCanvasView)
            visits.add(host)
            return (window, view, try XCTUnwrap(view.delegate as? MapCanvasRenderer))
        }
        var textureTime: CFTimeInterval?
        var useful: CFTimeInterval?
        var presentations: [(submitted: CFTimeInterval, visible: CFTimeInterval)] = []
        renderer.captureSettledTexture = { _, _ in
            if textureTime == nil, !terrain.engine.lastFrameWasStale(), !terrain.engine.placedLabels().isEmpty {
                textureTime = CACurrentMediaTime()
            }
        }
        renderer.capturePresentation = { submitted, visible in
            presentations.append((submitted, visible))
            if useful == nil, let textureTime, submitted >= textureTime { useful = visible }
        }
        defer { renderer.captureSettledTexture = nil; renderer.capturePresentation = nil }
        autoreleasepool {
            terrain.showWindows()
            primary.makeKeyAndOrderFront(nil)
            primary.setFrame(NSRect(origin: primary.frame.origin, size: CGSize(width: 1100, height: 760)), display: true)
            canvas.needsDisplay = true
        }
        // A submitted drawable can be dropped by the compositor. If that
        // happens on the first useful texture, request another presentation
        // of the same scene. Count the delay up to Metal presentation.
        var lastRedraw: CFTimeInterval = 0
        var repeats = 0
        try await wait("first settled image") {
            if useful != nil { return true }
            if let textureTime, CACurrentMediaTime() - max(textureTime, lastRedraw) > 0.25 {
                if repeats == 0 {
                    print("Retrying presentation", cycle, primary.occlusionState.contains(.visible), presentations.count)
                }
                repeats += 1
                lastRedraw = CACurrentMediaTime()
                canvas.needsDisplay = true
            }
            return false
        }
        result["redraws"] = Double(repeats)
        result["imageMs"] = (try XCTUnwrap(useful) - open) * 1000
        var frames: [Double] = []
        let panStart = CACurrentMediaTime()
        for step in 0..<12 {
            autoreleasepool {
                if step == 4 || step == 8 {
                    let width: CGFloat = step == 4 ? 900 : 1100
                    primary.setFrame(NSRect(origin: primary.frame.origin, size: CGSize(width: width, height: 760)), display: true)
                }
                canvas.onPan?(step.isMultiple(of: 2) ? 6 : -4, 1)
                let start = clock.now
                canvas.draw()
                frames.append(elapsed(start))
            }
            try await Task.sleep(for: .milliseconds(16))
        }
        let panEnd = CACurrentMediaTime()
        autoreleasepool { canvas.onGestureEnd?() }
        for (i, ms) in frames.enumerated() { result["frameMs\(i)"] = ms }
        let settleStart = clock.now
        try await wait("settled relief") {
            guard let reports = try? terrain.engine.terrainRenderStatus() else { return false }
            return reports.contains { $0.stage == .ready && $0.displayedQuality == .final && !$0.compatibleFallback }
        }
        result["terrainMs"] = elapsed(settleStart)
        let times = presentations.filter { (panStart...panEnd).contains($0.submitted) }.map { $0.visible }.sorted()
        XCTAssertGreaterThan(times.count, 1)
        result["inputMs"] = (try XCTUnwrap(times.first) - panStart) * 1000
        // Include resize hitches. No trimming stalls or long frames.
        for (index, pair) in zip(times, times.dropFirst()).enumerated() {
            result["presentMs\(index)"] = (pair.1 - pair.0) * 1000
        }
        renderer.capturePresentation = nil
        renderer.captureSettledTexture = nil
        let doc = MapDocument()
        defer { autoreleasepool { doc.close() } }
        try doc.read(from: file, ofType: type)
        doc.fileType = type
        doc.fileURL = file
        let (host, window) = try autoreleasepool {
            NSDocumentController.shared.addDocument(doc)
            doc.makeWindowControllers()
            doc.showWindows()
            let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
            let window = try XCTUnwrap(host.window)
            window.makeKeyAndOrderFront(nil)
            return (host, window)
        }
        for object in [terrain, terrain.engine, renderer, doc, doc.engine, host] as [AnyObject] { visits.add(object) }
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: "", output: root)
        try await ui.resize(1100, 760)
        host.showLayout()
        let model = try XCTUnwrap(host.layoutWorkspace?.model)
        try await wait("layout") { model.pages.first != nil }
        let page = try XCTUnwrap(model.pages.first)
        model.selectItems([title])
        let revision = doc.engine.revision()
        let original = try doc.engine.artList(pageId: page.id)
        let preview = model.titlePreview
        try await wait("selected heading") { model.selectedText?.id == title }
        let target = try XCTUnwrap(ProofTitleTarget(model: model, pageID: page.id))
        let begin = clock.now
        XCTAssertTrue(host.switchStudio(to: .proof))
        let proof = try XCTUnwrap(host.studio.review)
        proof.comparing = true
        await preview.compareTitle(target, pair: ProofTitlePair())
        let operation = try XCTUnwrap(preview.record?.operationID, preview.message ?? "")
        proof.detail = true
        try await wait("first detail") { proof.candidateVisible(operation, "A") }
        result["reviewMs"] = elapsed(begin)
        let first = try XCTUnwrap(proof.displayedDetail?.crop)
        for (index, choice) in ["B", "A", "B", "A"].enumerated() {
            // Give SwiftUI a frame to finish the previous onChange before
            // the next input. Measure from the actual selection as before.
            try await Task.sleep(for: .milliseconds(35))
            let flip = clock.now
            preview.selectedVariant = choice
            try await wait("flip") { proof.candidateVisible(operation, choice) }
            result["flipMs\(index)"] = elapsed(flip)
            XCTAssertEqual(proof.displayedDetail?.crop, first)
        }
        if cycle == 1 { try await ui.capture("performance-linked") }
        await preview.discard()
        proof.comparing = false
        // Use the production inspection barrier to keep a real autosave
        // pending until preflight starts, even on fast local storage.
        doc.printInspections.begin()
        var held = true
        defer { if held { doc.printInspections.finish() } }
        var saved: Result<Void, Error>?
        doc.save(to: file, ofType: type, for: .autosaveInPlaceOperation) { error in
            saved = error.map { .failure($0) } ?? .success(())
        }
        let printStart = clock.now
        proof.printReview = true
        proof.showPreflight = true
        try await wait("review active") { proof.check?.review.loading == true || proof.check?.report != nil }
        XCTAssertNil(saved)
        held = false
        doc.printInspections.finish()
        try await wait("preflight and autosave") { saved != nil && proof.check?.report != nil }
        try XCTUnwrap(saved).get()
        result["printMs"] = elapsed(printStart)
        host.exportMap(nil)
        try await wait("delivery") { window.attachedSheet != nil }
        let sheet = try XCTUnwrap(window.attachedSheet?.contentViewController as? NSHostingController<PageExportSheet>)
        let runner = sheet.rootView.runner
        runner.editCopy(try XCTUnwrap(proof.check?.report).settings.preset)
        runner.choices.pdfx = false
        try await wait("delivery inspection") { runner.canExport }
        let url = root.appending(path: "Existing.pdf")
        let old = Data("previous".utf8)
        try old.write(to: url)
        let admission = try XCTUnwrap(runner.destinationAdmission)
        await runner.destinationChosen(url, admission: admission)
        guard case .running(_, _, true) = runner.phase else {
            XCTFail("Export did not enable Cancel")
            throw CocoaError(.userCancelled)
        }
        let stop = clock.now
        runner.cancel()
        try await wait("cancel") { !runner.isRunning }
        result["stopMs"] = elapsed(stop)
        guard case .editing(let message) = runner.phase else {
            XCTFail("Stop did not return to the editor")
            throw CocoaError(.userCancelled)
        }
        XCTAssertEqual(message, PageExportRunner.cancelledMessage)
        XCTAssertEqual(try Data(contentsOf: url), old)
        runner.done()
        try await wait("return") { window.attachedSheet == nil }
        XCTAssertEqual(doc.engine.revision(), revision)
        XCTAssertEqual(try doc.engine.artList(pageId: page.id), original)
        try sampleMemory()
        return result
    }
}

// Verify real AppKit teardown without retaining the objects being measured.
extension StudioSmokeTests {
    @MainActor
    func testStudioRetirement() async throws {
        try await StudioSample.activateHost()
        // AppKit may keep closed windows in an event's autorelease pool.
        // Retain the windows explicitly to exercise that path deterministically.
        var windows: [NSWindow] = []
        let probes = NSMapTable<AnyObject, NSString>.weakToStrongObjects()
        func mark(_ object: AnyObject?, _ label: String) {
            if let object { probes.setObject(label as NSString, forKey: object) }
        }
        func openAndClose(_ visit: Int) throws {
            let doc = MapDocument()
            NSDocumentController.shared.addDocument(doc)
            defer { if visit != 4 { doc.close() } }
            doc.makeWindowControllers()
            doc.showWindows()
            let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
            let window = try XCTUnwrap(host.window)
            let canvas = try XCTUnwrap(host.canvas)
            let model = try XCTUnwrap(host.layoutWorkspace?.model)
            if visit != 4 { _ = try XCTUnwrap(model.addPage(.a4, landscape: false)) }
            if visit == 3 { host.showProcessing() }
            if visit == 2 {
                host.showLayout()
                XCTAssertTrue(host.switchStudio(to: .proof))
            }
            window.displayIfNeeded()
            mark(host.processingWorkspace, "processing")
            mark(doc.chatModel, "chat")
            mark(doc, "document \(visit)")
            mark(host, "controller")
            windows.append(window)
            mark(window.contentViewController, "shell")
            mark(window.contentViewController?.view, "root")
            mark(host.catalogWorkspace?.mapCenter, "center")
            mark(canvas.parent?.parent, "split")
            mark(canvas.parent, "map")
            mark(canvas, "canvas")
            mark(canvas.view, "view")
            mark((canvas.view as? MapCanvasView)?.delegate, "renderer")
            mark(host.studio.review, "review")
            mark(doc.engine, "engine")
            if visit == 4 {
                XCTAssertFalse(doc.isDocumentEdited)
                window.performClose(nil)
            }
        }
        for visit in 1...4 {
            try autoreleasepool { try openAndClose(visit) }
            try await Task.sleep(for: .milliseconds(450))
        }
        func survivors() -> [String] {
            probes.keyEnumerator().allObjects.compactMap { probes.object(forKey: $0 as AnyObject) as String? }.sorted()
        }
        let deadline = ContinuousClock.now + .seconds(6)
        while !survivors().isEmpty && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTAssertEqual(survivors(), [])
        for window in windows {
            XCTAssertFalse(window.isVisible)
            XCTAssertNil(window.contentViewController)
            XCTAssertNil(window.toolbar)
        }
    }
}
