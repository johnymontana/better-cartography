// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import ImageIO
import SwiftUI
import Synchronization
import XCTest
@testable import BetterCartography

/// Only the language model and the two file panels are scripted. Empty
/// document, delivered tools, native review, history and PNG are real.
extension Journey {
    private var vacancy: URL { skillTasks.appending(path: "data/vacancy") }

    func vacancyMap() async throws {
        let task = try JSONValue.parse(String(contentsOf: skillTasks.appending(path: "sk1136a-vacancy.yaml"), encoding: .utf8))
        let goal = try XCTUnwrap(task["turns"]?.arrayValue?.first?["text"]?.stringValue)
        let expected = try JSONValue.parse(String(contentsOf: vacancy.appending(path: "expected.json"), encoding: .utf8))
        let districts = try XCTUnwrap(expected["districts"]?.arrayValue)
        XCTAssertEqual(districts.count, 6)
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        func call(_ name: String, _ args: String = "{}") -> FakeTurn {
            FakeTurn(steps: [.toolCall(name: name, argumentsJSON: args)])
        }
        func read(_ skill: String) -> FakeTurn {
            call("read_skill", JSONValue.object(["id": .string(skill)]).jsonText)
        }
        func route(_ phase: String, _ operation: String) -> FakeTurn {
            call("switch_phase", JSONValue.object(["phase": .string(phase), "reason": .string(operation)]).jsonText)
        }
        let finish = call("finish", #"{"summary":"Check the results in the native review.","outcome":"done"}"#)
        let describe = route("document_data", "data.layer.describe")
        let layerArgs = Mutex("{}"), exportArgs = Mutex("{}")
        let (chat, window) = try await prepareReview(document, goal: goal, script: [
            read("local-intake"), call("layer_tree_list"), finish,
            read("join-attributes"), describe, call("data_layer_describe"), finish,
            read("thematic-fill"), describe, call("data_layer_describe"), finish,
            read("color-accessibility"), route("style_labels", "style.thematic.get"), call("style_thematic_get"), finish,
            read("export"), route("output", "export.terrain.check"), call("export_terrain_check"), finish,
            route("output", "export.raster.run"), call("export_raster_run"), finish
        ], resolve: { name, args in
            switch name {
            case "data_layer_describe", "style_thematic_get": layerArgs.withLock { $0 }
            case "export_raster_run": exportArgs.withLock { $0 }
            default: args
            }
        })
        defer { chat.invalidate(closing: true) }
        let progress = try XCTUnwrap(chat.rateReview, chat.unavailable ?? chat.activity)
        let review = try XCTUnwrap(chat.importReview)
        let model = try XCTUnwrap(review.present(vacancy.appending(path: "districts.geojson"), document: document, chat: chat))
        try await wait("Vacancy boundary inspection") { model.report != nil && !model.request.isLoading }
        let draft = try XCTUnwrap(model.drafts.first)
        draft.include = true
        draft.accepted = true
        // XCTest can run all three edits in one AppKit event. Close the
        // import's Undo group only after the native publication completes.
        try await nativeAsyncEdit(document) {
            let job = try XCTUnwrap(model.add())
            await job.value
        }
        XCTAssertNil(model.message)
        try await wait("Verified boundaries") { !review.layers.isEmpty && window.attachedSheet == nil }
        XCTAssertEqual(progress.step, .key, progress.message)
        let layer = progress.layer
        XCTAssertEqual(document.state.selectedLayerID, layer)
        XCTAssertTrue(progress.keys.contains("district_id"))
        layerArgs.withLock { $0 = JSONValue.object(["layer_id": .string(layer)]).jsonText }
        try await vacancyJoin(document, chat: chat, progress: progress)
        try verifyJoinedRows(document, layer: layer, expected: districts)
        let joinedRevision = engine.revision()
        let joinedLayers = try XCTUnwrap(JSONValue.parse(engine.projectJson())["layers"])
        chat.advanceRateMap(progress, document: document)
        try await wait("Vacancy fields") { !chat.busy }
        let guide = ThematicGuide(goal: try XCTUnwrap(chat.thematicReview, progress.message), chat: chat)
        XCTAssertTrue(guide.available(document))
        try await vacancyClasses(document, guide: guide)
        XCTAssertEqual(progress.step, .classified, progress.message)
        chat.advanceRateMap(progress, document: document)
        try await wait("Saved palette inspection") { !chat.busy }
        XCTAssertEqual(progress.step, .colors, progress.message)
        XCTAssertEqual(progress.shades.count, 3)
        XCTAssertEqual(progress.shades, progress.shades.sorted(by: >))
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "vacancy-grayscale")

        chat.advanceRateMap(progress, document: document)
        try await wait("Vacancy image review") { !chat.busy }
        let card = try XCTUnwrap(chat.imageReview, progress.message)
        await card.prepare(document: document, chat: chat)
        let plan = try XCTUnwrap(card.prepared, card.message ?? "No export plan")
        XCTAssertEqual(card.draft.mode, .all)
        let data = try XCTUnwrap(engine.dataExtent())
        XCTAssertEqual(plan.source, data)
        XCTAssertEqual((plan.fit.maxX - plan.fit.minX) / (plan.fit.maxY - plan.fit.minY), 1.5, accuracy: 0.00001)
        XCTAssertEqual(plan.pixelsWide, 1200)
        XCTAssertEqual(plan.pixelsHigh, 800)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, "vacancy-map-review")
        let png = evidence.appending(path: "vacancy-map.png")
        let args = try XCTUnwrap(card.arguments(png))
        exportArgs.withLock { $0 = args.jsonText }
        card.destination(png, document: document, chat: chat)
        try await wait("Vacancy PNG approval") { chat.approval != nil || !chat.busy }
        let approval = try XCTUnwrap(chat.approval, chat.unavailable ?? chat.activity)
        XCTAssertEqual(approval.arguments.jsonText, args.jsonText)
        XCTAssertFalse(FileManager.default.fileExists(atPath: png.path))
        chat.allow()
        try await wait("Vacancy PNG", timeout: .seconds(300)) { !chat.busy }
        let export = try XCTUnwrap(card.jobID, card.message ?? "No export job")
        XCTAssertEqual(engine.jobRecord(jobId: export)?.state, .completed)
        XCTAssertEqual(try JSONValue.parse(engine.pageList()), .array([]))
        XCTAssertEqual(chat.rows.compactMap(\.skillID), ["local-intake", "join-attributes", "thematic-fill", "color-accessibility", "export"])
        XCTAssertEqual(try wrongColors(png, districts: districts), [])

        let package = root.appending(path: "Vacancy.bcarto")
        try engine.savePackage(path: package.path)
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.engine.openPackage(path: package.path)
        reopened.state.refresh(from: reopened.engine)
        reopened.state.selectedLayerIDs = [layer]
        try verifyJoinedRows(reopened, layer: layer, expected: districts)
        let saved = ThematicInspectorModel(document: reopened)
        XCTAssertEqual(saved.draft.recipe.valueSql, #""vacant""#)
        XCTAssertEqual(saved.draft.denominator, #""units""#)
        XCTAssertEqual(saved.draft.recipe.units, "ratio")
        XCTAssertEqual(saved.draft.recipe.breaks, [0.10, 0.20])
        XCTAssertEqual(saved.draft.recipe.palette?.name, "Tidewater")
        XCTAssertEqual(saved.saved?.counts, [2, 1, 1])

        // Undo only the classification. Draw a deliberately wrong control
        // from those same rows at the same bounds, cuts, size and palette.
        let undo = try XCTUnwrap(document.undoManager)
        XCTAssertTrue(undo.canUndo)
        XCTAssertEqual(undo.groupingLevel, 0)
        XCTAssertEqual(undo.undoActionName, "Apply Thematic Classification")
        XCTAssertEqual(engine.revision(), joinedRevision + 1)
        undo.undo()
        XCTAssertEqual(engine.revision(), joinedRevision + 2)
        XCTAssertEqual(try JSONValue.parse(engine.projectJson())["layers"], joinedLayers)
        XCTAssertEqual(document.state.selectedLayerID, layer)
        try verifyJoinedRows(document, layer: layer, expected: districts)
        XCTAssertNil(ThematicInspectorModel(document: document).saved)
        try await vacancyClasses(document, guide: nil)
        try nativeEdit(document) {
            try engine.setViewExtent(extent: plan.fit)
            document.registerEngineUndo(actionName: "Fit raw-count control")
        }
        let control = evidence.appending(path: "vacancy-raw-count-control.png")
        try engine.renderPng(width: 1200, height: 800).write(to: control)
        XCTAssertEqual(try wrongColors(control, districts: districts), ["002", "004", "A05"])
        try log("Verified six keyed districts, 5 matches, three ordered classes, invalid and missing colors, 1200 × 800 PNG, reopen and Undo. Raw counts failed at 002, 004 and A05.")
    }

    private func vacancyJoin(_ document: MapDocument, chat: AgentChatModel, progress: AgentRateReview) async throws {
        document.state.selectedLayerIDs = []
        chat.advanceRateMap(progress, document: document, key: "district_id")
        XCTAssertFalse(chat.busy)
        XCTAssertEqual(progress.step, .key)
        document.state.selectedLayerIDs = [progress.layer]
        chat.advanceRateMap(progress, document: document, key: "district_id")
        try await wait("District key") { !chat.busy }
        let review = try XCTUnwrap(chat.joinReview, progress.message)
        let revision = document.engine.revision()
        let fields = ["vacant", "units"]
        func approval(_ file: String) throws -> JoinTableApproval {
            let csv = try ReviewedCSV(vacancy.appending(path: file))
            return JoinTableApproval(model: chat, review: review, snapshot: csv, displayName: file)
        }
        let duplicate = try approval("duplicates.csv")
        var refused = false
        XCTAssertNil(duplicate.apply(document, key: review.key, fileKey: review.key, columns: fields, prefix: nil) { _ in
            refused = true
        })
        XCTAssertTrue(refused)
        XCTAssertEqual(progress.step, .join)
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertEqual(chat.joinReview, review)
        let corrected = try approval("vacancy.csv")
        let summary = try nativeEdit(document) {
            try XCTUnwrap(corrected.apply(document, key: review.key, fileKey: review.key, columns: fields, prefix: nil) {
                XCTFail(String(describing: $0))
            })
        }
        XCTAssertEqual(summary.matched, 5)
        XCTAssertEqual(summary.unmatchedLayerRows, 1)
        XCTAssertEqual(summary.unconvertibleKeys, 0)
        XCTAssertEqual(progress.step, .joined, progress.message)
        XCTAssertEqual(document.engine.revision(), revision + 1)
    }

    private func verifyJoinedRows(_ document: MapDocument, layer: String, expected: [JSONValue]) throws {
        let args = JSONValue.object(["layer_id": .string(layer)]).jsonText
        let raw = try document.engine.invoke(operationId: "table.page.query", argumentsJson: args,
                                             expectedRevision: nil, idempotencyKey: nil)
        guard case .success(_, let table, _) = Outcome.decode(raw) else { return XCTFail("No table page") }
        XCTAssertEqual(table["total"], .integer(6))
        let columns = try XCTUnwrap(table["columns"]?.arrayValue?.map { $0["name"]?.stringValue })
        let key = try XCTUnwrap(columns.firstIndex(of: "district_id"))
        let rows = try XCTUnwrap(table["rows"]?.arrayValue)
        XCTAssertEqual(rows.count, 6)
        var keys = Set<String>()
        for row in rows {
            let cells = try XCTUnwrap(row["cells"]?.arrayValue)
            guard cells.count == columns.count else { return XCTFail("Incomplete row") }
            let id = try XCTUnwrap(cells[key].stringValue)
            XCTAssertTrue(keys.insert(id).inserted)
            let district = try XCTUnwrap(expected.first { $0["id"] == .string(id) })
            for field in ["vacant", "units"] {
                let index = try XCTUnwrap(columns.firstIndex(of: field))
                XCTAssertEqual(cells[index], district[field], id)
            }
        }
    }

    private func vacancyClasses(_ document: MapDocument, guide: ThematicGuide?) async throws {
        let inspector = ThematicInspectorModel(document: document, guide: guide)
        try await waitForFields(inspector, "Vacancy map")
        inspector.draft.recipe.valueSql = #""vacant""#
        inspector.draft.recipe.method = "manual"
        inspector.draft.recipe.classes = 3
        inspector.draft.cuts = "0.10, 0.20"
        inspector.draft.recipe.palette = try XCTUnwrap(inspector.catalog?.palettes.first { $0.name == "Tidewater" })
        if guide != nil {
            XCTAssertEqual(inspector.draft.recipe.units, "ratio")
            XCTAssertNil(inspector.preview(), "The guided rate needs a denominator")
            inspector.draft.denominator = #""units""#
            inspector.draft.recipe.units = "vacant units"
            XCTAssertNil(inspector.preview(), "A raw-count unit is wrong for a ratio")
            inspector.draft.recipe.units = "ratio"
        } else {
            inspector.draft.recipe.units = "vacant units"
            inspector.draft.denominator = ""
        }
        try await runClassificationPreview(inspector, guide == nil ? "Count control" : "Vacancy rates")
        let report = try XCTUnwrap(inspector.report, inspector.message ?? "Missing classification preview")
        XCTAssertEqual(report.summary.rows, 6)
        XCTAssertEqual(report.summary.counts, guide == nil ? [1, 0, 4] : [2, 1, 1])
        XCTAssertEqual(report.summary.nulls, 1)
        XCTAssertEqual(report.summary.zeroDenominators, guide == nil ? 0 : 1)
        XCTAssertEqual(report.zeroValues, 1)
        XCTAssertEqual(report.classes.map { $0.color.lowercased() }, ["#e6f4f2", "#4cabae", "#133d60"])
        if guide != nil {
            let panel = try await classificationWindow(inspector, "Vacancy rates")
            defer { panel.close() }
            try capture(panel, "vacancy-classes")
            let applied = try nativeEdit(document) { inspector.commit() }
            XCTAssertTrue(applied, inspector.message ?? "Failed to commit classification")
            XCTAssertTrue(inspector.verifiedBinding)
        } else {
            let applied = try nativeEdit(document) { inspector.commit() }
            XCTAssertTrue(applied, inspector.message ?? "Failed to commit raw-count control")
        }
    }

    /// Read the actual encoded pixels. The expected swatches and sample
    /// positions come from an independent fixture, never the style receipt.
    private func wrongColors(_ path: URL, districts: [JSONValue]) throws -> [String] {
        let source = try XCTUnwrap(CGImageSourceCreateWithURL(path as CFURL, nil))
        let image = try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
        XCTAssertEqual(image.width, 1200)
        XCTAssertEqual(image.height, 800)
        let srgb = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
        let pixel = try XCTUnwrap(CGContext(data: nil, width: 1, height: 1, bitsPerComponent: 8,
                                            bytesPerRow: 4, space: srgb,
                                            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        pixel.setBlendMode(.copy)
        var wrong: [String] = []
        for district in districts {
            let id = try XCTUnwrap(district["id"]?.stringValue)
            let xy = try XCTUnwrap(district["pixel"]?.arrayValue?.compactMap(\.doubleValue))
            let x = try XCTUnwrap(xy.first), y = try XCTUnwrap(xy.last)
            let crop = try XCTUnwrap(image.cropping(to: CGRect(x: x, y: y, width: 1, height: 1)))
            pixel.draw(crop, in: CGRect(x: 0, y: 0, width: 1, height: 1))
            let rgba = try XCTUnwrap(pixel.data).assumingMemoryBound(to: UInt8.self)
            let color = try XCTUnwrap(district["color"]?.stringValue)
            let hex = try XCTUnwrap(Int(color.dropFirst(), radix: 16))
            let expected = [hex >> 16, (hex >> 8) & 255, hex & 255, 255]
            if expected.indices.contains(where: { abs(Int(rgba[$0]) - expected[$0]) > 4 }) {
                wrong.append(id)
            }
        }
        return wrong
    }
}
