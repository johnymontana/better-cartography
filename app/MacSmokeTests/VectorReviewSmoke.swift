// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import XCTest
@testable import BetterCartography

extension Journey {
    /// Scripted actions can share one AppKit event. Give each synchronous
    /// native edit its own Undo group and release the history admission
    /// before an agent is asked to publish a reviewed change.
    func nativeEdit<T>(_ document: MapDocument, _ edit: () throws -> T) throws -> T {
        let undo = try XCTUnwrap(document.undoManager)
        XCTAssertEqual(undo.groupingLevel, 0, "An earlier edit still owns the document's Undo group")
        let previous = undo.groupsByEvent
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        defer {
            undo.endUndoGrouping()
            undo.groupsByEvent = previous
        }
        return try edit()
    }

    func vectorDocument(_ tag: String, _ inputs: [(name: String, features: String)], epsg: Int? = nil) throws -> MapDocument {
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        for input in inputs {
            let file = root.appending(path: "\(tag)-\(input.name).geojson")
            let crs = epsg.map { #""crs":{"type":"name","properties":{"name":"EPSG:\#($0)"}},"# } ?? ""
            let json = #"{"type":"FeatureCollection",\#(crs)"features":[\#(input.features)]}"#
            try Data(json.utf8).write(to: file, options: .withoutOverwriting)
            try nativeEdit(document) {
                _ = try document.engine.importVector(path: file.path, name: input.name)
                document.registerEngineUndo(actionName: "Import \(input.name)", changesSchema: true)
            }
        }
        document.state.refresh(from: document.engine)
        document.makeWindowControllers()
        let window = try XCTUnwrap(document.windowControllers.first?.window)
        window.setContentSize(NSSize(width: 1320, height: 1000))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        return document
    }

    func vectorReads(_ source: String) -> [FakeTurn] {
        [analysisTurn("host_selection_get"), analysisTurn("layer_tree_list"),
         analysisTurn("data_layer_describe", #"{"layer_id":"\#(source)"}"#)]
    }

    func vectorPreview(_ request: String) -> [FakeTurn] {
        ["data.derived.describe", "data.derived.preview"].flatMap { name in
            [analysisTurn("switch_phase", #"{"phase":"document_data","reason":"\#(name)"}"#),
             analysisTurn(name.replacingOccurrences(of: ".", with: "_"), #"{"request":\#(request)}"#)]
        }
    }

    func reviewProcess(_ document: MapDocument, goal: String, skill: String, source: String,
                       key: String = "code", other: String? = nil, operation: String, keys: [String]? = nil,
                       suggest: Bool = false, name: String, open: Bool = false) async throws -> SpatialReview {
        document.state.selectedLayerIDs = [source]
        var calls = vectorReads(source)
        if let other {
            calls.append(analysisTurn("data_layer_describe", #"{"layer_id":"\#(other)"}"#))
        }
        if suggest {
            calls.append(analysisTurn("data_projection_describe", #"{"layer_id":"\#(source)","key_column":"\#(key)"}"#))
        }
        if keys != nil {
            calls.append(analysisTurn("switch_phase", #"{"phase":"document_data","reason":"table.page.query"}"#))
            calls.append(analysisTurn("table_page_query", #"{"layer_id":"\#(source)","limit":2}"#))
        }
        let selection = try keys.map { #""keys":\#(String(decoding: try JSONEncoder().encode($0), as: UTF8.self)),"# } ?? ""
        let request = #"{"source":"\#(source)","key_column":"\#(key)","name":"Derived",\#(selection)"process":{"processing_epsg":3857,"operation":\#(operation)}}"#
        return try await inspectSpatial(document, goal: goal, skill: skill, calls: calls + vectorPreview(request),
                                        captureName: name, open: open)
    }

    func nativePreview(_ document: MapDocument, name: String) async throws -> DerivedVectorRecipeModel {
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let form = try XCTUnwrap(controller.processingWorkspace?.derived)
        try await wait("Native recipe sources") { !form.listing.isLoading }
        let revision = document.engine.revision()
        let estimate = try XCTUnwrap(form.estimate(), form.listingError ?? "Missing estimate")
        await estimate.value
        let preview = try XCTUnwrap(form.run(), form.notice ?? "Missing preview")
        await preview.value
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertTrue(form.canApply, form.notice ?? "Unusable preview")
        try await Task.sleep(for: .milliseconds(350))
        try capture(XCTUnwrap(controller.window), name)
        return form
    }

    func checkFeatures() async throws {
        let parcels = #"""
        {"type":"Feature","properties":{"code":"a"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}},
        {"type":"Feature","properties":{"code":"b"},"geometry":{"type":"Polygon","coordinates":[[[0.98,0],[2,0],[2,1],[0.98,1],[0.98,0]]]}}
        """#
        let bow = #"{"type":"Feature","properties":{"code":"bow","label":"Crossed"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[2,2],[2,0],[0,2],[0,0]]]}}"#
        let document = try vectorDocument("geometry", [("Parcels", parcels), ("Defects", bow)])
        defer { document.close() }
        let engine = document.engine
        let source = try XCTUnwrap(engine.listLayers().first { $0.name == "Parcels" }).id
        document.state.selectedLayerIDs = [source]
        func check(_ id: String) -> FakeTurn {
            analysisTurn("data_geometry_check", #"{"request":{"source":"\#(id)","key_column":"code","coverage_tolerance":0}}"#)
        }
        let inspection = try await inspectSpatial(document, goal: "Why do these parcels overlap?", skill: "geometry-check",
            calls: vectorReads(source) + [check(source)], captureName: "geometry-coverage")
        XCTAssertTrue(inspection.detail.contains("overlap"))
        let defects = try XCTUnwrap(engine.listLayers().first { $0.name == "Defects" }).id
        document.state.selectedLayerIDs = [defects]
        let spec = #"{"source":"\#(defects)","key_column":"code","name":"Repaired","keys":["bow"],"repair":true}"#
        _ = try await inspectSpatial(document, goal: "Repair invalid geometry for key bow in a separate copy",
            skill: "geometry-check", calls: vectorReads(defects) + [check(defects)] + vectorPreview(spec),
            captureName: "geometry-repair", open: true)
        let form = try await nativePreview(document, name: "geometry-preview")
        XCTAssertEqual(form.preview?.repair?.changes.first?.after?.pieces, 2)
        XCTAssertEqual(form.preview?.request.keys, ["bow"])
        let before = engine.revision()
        let applied = try nativeEdit(document) { form.apply() }
        XCTAssertTrue(applied)
        XCTAssertEqual(engine.listLayers().count, 3)
        document.undoManager?.undo()
        try await wait("Undo repaired copy") { engine.revision() == before + 2 }
        XCTAssertEqual(Set(engine.listLayers().map(\.id)), [source, defects])
    }

    func overlayFeatures() async throws {
        let trail = #"{"type":"Feature","properties":{"code":"t"},"geometry":{"type":"LineString","coordinates":[[-1,5],[16,5]]}}"#
        let parks = #"""
        {"type":"Feature","properties":{"code":"a","name":"West"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}},
        {"type":"Feature","properties":{"code":"b","name":"East"},"geometry":{"type":"Polygon","coordinates":[[[5,0],[15,0],[15,10],[5,10],[5,0]]]}}
        """#
        let document = try vectorDocument("overlay", [("Trails", trail), ("Parks", parks)], epsg: 3857)
        defer { document.close() }
        let layers = document.engine.listLayers()
        let source = try XCTUnwrap(layers.first { $0.name == "Trails" }).id
        let mask = try XCTUnwrap(layers.first { $0.name == "Parks" }).id
        let other = #"{"layer":"\#(mask)","key_column":"code"}"#
        let clip = try await reviewProcess(document, goal: "Keep trail segments in parks", skill: "study-area-overlay",
            source: source, other: mask, operation: #"{"kind":"clip","other":\#(other)}"#, name: "overlay-clip")
        XCTAssertTrue(clip.title.contains("1 row"))
        XCTAssertFalse(clip.detail.contains("park_name"))
        _ = try await reviewProcess(document, goal: "Also keep each park’s name", skill: "study-area-overlay",
            source: source, other: mask, operation: #"{"kind":"intersect","other":\#(other),"prefix":"park_"}"#,
            name: "overlay-intersect", open: true)
        let form = try await nativePreview(document, name: "overlay-preview")
        XCTAssertEqual(form.preview?.rows, 2)
        XCTAssertTrue(try XCTUnwrap(form.preview?.process).fields.contains { $0.name == "park_name" })
        XCTAssertEqual(document.engine.listLayers().count, 2)
    }

    func checkAddedArea(_ document: MapDocument, form: DerivedVectorRecipeModel, squareMetres: Double) async throws {
        let engine = document.engine
        let sources = Set(engine.listLayers().map(\.id)), before = engine.revision()
        let undo = try XCTUnwrap(document.undoManager)
        let added = try nativeEdit(document) { form.apply() }
        XCTAssertTrue(added)
        let id = try XCTUnwrap(document.state.selectedLayerID)
        XCTAssertFalse(sources.contains(id))
        // Processed features have stable IDs derived from their keys. The
        // first row's position is unrelated to its measurement identity.
        let result = try engine.queryTable(layerId: id, query: .init(offset: 0, limit: 1, sort: nil, filter: nil))
        XCTAssertEqual(result.total, 1)
        let feature = try XCTUnwrap(result.rows.first).featureId
        let request = #"{"source":{"type":"feature","layer_id":"\#(id)","feature_id":\#(feature)},"policy":{"method":"planar","processing_crs":"EPSG:3857","tolerance_m":0.01,"vertical_unit":"unknown"}}"#
        let record = try JSONValue.parse(engine.inspectMeasurement(requestJson: request))
        XCTAssertEqual(record["recipe"]?["source"]?["layer_id"], .string(id))
        XCTAssertEqual(record["recipe"]?["source"]?["feature_id"], .integer(feature))
        XCTAssertEqual(try XCTUnwrap(record["area_m2"]?.doubleValue), squareMetres, accuracy: 0.01)
        undo.undo()
        try await wait("Undo prepared vector layer") { engine.revision() == before + 2 }
        XCTAssertEqual(Set(engine.listLayers().map(\.id)), sources)
    }

    func aggregateFeatures() async throws {
        let counties = #"""
        {"type":"Feature","properties":{"code":"a","region":"North"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}},
        {"type":"Feature","properties":{"code":"b","region":"North"},"geometry":{"type":"Polygon","coordinates":[[[5,0],[15,0],[15,10],[5,10],[5,0]]]}}
        """#
        let document = try vectorDocument("regions", [("Counties", counties), ("Additional", counties)], epsg: 3857)
        defer { document.close() }
        let layers = document.engine.listLayers()
        let source = try XCTUnwrap(layers.first { $0.name == "Counties" }).id
        let other = try XCTUnwrap(layers.first { $0.name == "Additional" }).id
        let merge = try await reviewProcess(document, goal: "Append these two county layers", skill: "aggregate-regions",
            source: source, other: other, operation: #"{"kind":"merge","other":{"layer":"\#(other)","key_column":"code"}}"#,
            name: "regions-merge")
        XCTAssertTrue(merge.title.contains("4 rows"))
        let op = #"{"kind":"dissolve","group_by":["region"],"aggregates":[{"function":"count","output":"members"}]}"#
        _ = try await reviewProcess(document, goal: "Combine these counties into their regions", skill: "aggregate-regions",
            source: source, operation: op, name: "regions-dissolve", open: true)
        let form = try await nativePreview(document, name: "regions-preview")
        XCTAssertEqual(form.preview?.rows, 1)
        let fields = try XCTUnwrap(form.preview?.process?.fields).map(\.name)
        XCTAssertTrue(fields.contains("members"))
        XCTAssertFalse(fields.contains("code"))
        try await checkAddedArea(document, form: form, squareMetres: 150)
    }

    func bufferFeatures() async throws {
        let trails = #"""
        {"type":"Feature","properties":{"code":"A","radius_ft":1000},"geometry":{"type":"LineString","coordinates":[[50000,100000],[51000,100000]]}},
        {"type":"Feature","properties":{"code":"B","radius_ft":1000},"geometry":{"type":"LineString","coordinates":[[50000,100250],[51000,100250]]}}
        """#
        for dissolve in [false, true] {
            let name = dissolve ? "buffer-feet" : "buffer-trail"
            let document = try vectorDocument(name, [("Trails", trails)], epsg: 3857)
            defer { document.close() }
            let source = try XCTUnwrap(document.engine.listLayers().first).id
            if !dissolve {
                document.state.selectedFeatureLayerID = source
                document.state.selectedFeatureIDs = [0]
            }
            let radius = dissolve ? #"{"type":"field","field":"radius_ft"}"# : #"{"type":"fixed","value":500}"#
            let unit = dissolve ? "feet" : "metres"
            let op = #"{"kind":"buffer","settings":{"radius":\#(radius),"unit":"\#(unit)","cap":"flat","join":"round","mitre_limit":5,"segments":16,"dissolve":\#(dissolve),"allow_erosion":false}}"#
            let goal = dissolve ? "Dissolve the trail buffers using the radius field in international feet" :
                "Show the land within 500 metres of this trail"
            let offer = try await reviewProcess(document, goal: goal, skill: "distance-buffer", source: source,
                operation: op, keys: dissolve ? nil : ["A"], suggest: true, name: name, open: true)
            if !dissolve { XCTAssertEqual(offer.selectedRows, [0]) }
            let form = try await nativePreview(document, name: name + "-preview")
            XCTAssertEqual(form.preview?.rows, 1)
            XCTAssertEqual(form.preview?.process?.distance?.collapsedKeys, [])
            // Flat ends keep the 1,000 m length. The two axes are 250 m apart.
            let width = dissolve ? (2 * 1000 * 0.3048 + 250) : 1000.0
            try await checkAddedArea(document, form: form, squareMetres: 1000 * width)
        }
    }

    private func compareNearestLimits() async throws {
        func records(_ name: String) throws -> String {
            let path = skillTasks.appending(path: "data/sensitivity-" + name + ".geojson")
            let data = try JSONValue.parse(String(contentsOf: path, encoding: .utf8))
            return try XCTUnwrap(data["features"]?.arrayValue).map(\.jsonText).joined(separator: ",")
        }
        let document = try vectorDocument("reach", [("Clinics", records("clinics")), ("Stops", records("stops"))], epsg: 32631)
        defer { document.close() }
        let engine = document.engine
        let inputs = Set(engine.listLayers().map(\.id))
        let primary = try XCTUnwrap(engine.listLayers().first { $0.name == "Clinics" }).id
        document.state.selectedLayerIDs = [primary]
        let review = try await inspectSpatial(document,
            goal: "Which clinics fall within reach of a bus stop if I change the straight-line limit from 500 to 800 metres?",
            skill: "analysis-sensitivity", calls: [], captureName: "analysis-sensitivity", open: true,
            replies: ["Compare both", "Review second"])
        XCTAssertTrue(review.detail.contains("New · C501") && review.detail.contains("Excluded · C801"))
        XCTAssertEqual(review.request?["process"]?["operation"]?["maximum"]?.doubleValue, 800)
        let form = try await nativePreview(document, name: "sensitivity-preview")
        XCTAssertEqual(form.preview?.process?.distance?.unmatched, 1)
        let revision = engine.revision()
        try nativeEdit(document) { XCTAssertTrue(form.apply()) }
        XCTAssertEqual(engine.revision(), revision + 1)
        XCTAssertEqual(engine.listLayers().count, 3)
        document.undoManager?.undo()
        try await wait("Undo one sensitivity result") { engine.revision() == revision + 2 }
        XCTAssertEqual(Set(engine.listLayers().map(\.id)), inputs)
    }

    func relateFeatures() async throws {
        try await compareNearestLimits()
        let sites = #"""
        {"type":"Feature","properties":{"point_id":"inside"},"geometry":{"type":"Point","coordinates":[1,1]}},
        {"type":"Feature","properties":{"point_id":"edge"},"geometry":{"type":"Point","coordinates":[10,5]}},
        {"type":"Feature","properties":{"point_id":"corner"},"geometry":{"type":"Point","coordinates":[0,0]}},
        {"type":"Feature","properties":{"point_id":"outside"},"geometry":{"type":"Point","coordinates":[16,5]}},
        {"type":"Feature","properties":{"point_id":"tie"},"geometry":{"type":"Point","coordinates":[7.5,5]}}
        """#
        let zones = #"""
        {"type":"Feature","properties":{"area_id":"A","value":12},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}},
        {"type":"Feature","properties":{"area_id":"B","value":null},"geometry":{"type":"Polygon","coordinates":[[[5,0],[15,0],[15,10],[5,10],[5,0]]]}}
        """#
        let document = try vectorDocument("join", [("Sites", sites), ("Zones", zones)], epsg: 3857)
        defer { document.close() }
        let layers = document.engine.listLayers()
        let primary = try XCTUnwrap(layers.first { $0.name == "Sites" }).id
        let other = try XCTUnwrap(layers.first { $0.name == "Zones" }).id
        let target = #"{"layer":"\#(other)","key_column":"area_id"}"#
        let within = #"{"kind":"by_location","other":\#(target),"predicate":"within","output":{"mode":"extract"}}"#
        let first = try await reviewProcess(document, goal: "Select sites strictly inside zones", skill: "spatial-relationships",
            source: primary, key: "point_id", other: other, operation: within, name: "join-within")
        XCTAssertTrue(first.detail.contains("4 pairs"))
        XCTAssertFalse(first.detail.contains("corner"))
        let covered = #"{"kind":"by_location","other":\#(target),"predicate":"covered_by","output":{"mode":"summary","keep_unmatched":true,"aggregates":[{"field":"value","function":"sum","output":"zone_sum"}]}}"#
        _ = try await reviewProcess(document, goal: "Summarize the zone values for sites covered by zones including their boundaries",
            skill: "spatial-relationships", source: primary, key: "point_id", other: other, operation: covered,
            name: "join-covered", open: true)
        let form = try await nativePreview(document, name: "join-preview")
        let report = try XCTUnwrap(form.preview?.process?.location)
        XCTAssertEqual(report.pairs, 6)
        XCTAssertEqual(report.selectedKeys, ["corner", "edge", "inside", "tie"])
        XCTAssertEqual(report.nulls.first?.excluded, 2)
        form.selectMatches()
        XCTAssertEqual(document.state.selectedFeatureIDs, Set(report.selectedRowIds))
        XCTAssertTrue(form.apply())
        let result = try XCTUnwrap(document.state.selectedLayerID)
        let filter = "point_id = 'outside' AND bc_match_count = 0 AND zone_sum IS NULL"
        let page = try document.engine.queryTable(layerId: result, query: .init(offset: 0, limit: 5, sort: nil, filter: filter))
        XCTAssertEqual(page.total, 1)
    }
}
