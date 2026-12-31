// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct RouteProfileTests {
    private func group<T>(_ manager: UndoManager, _ action: () -> T) -> T {
        manager.beginUndoGrouping()
        defer { manager.endUndoGrouping() }
        return action()
    }

    @Test func localizedNumbersAreStrict() {
        let comma = Locale(identifier: "fr_FR")
        #expect(RouteProfileModel.numericValue("1,5", locale: comma) == 1.5)
        #expect(RouteProfileModel.numericValue("1,5 mm", locale: comma) == nil)
        #expect(RouteProfileModel.numericValue("1,5,1", locale: comma) == nil)
        #expect(RouteProfileModel.numericValue("nan", locale: comma) == nil)
    }

    @Test func previewRefreshAndDetachLinkedProfileWithNativeHistory() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let dem = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let route = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: route) }
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"caf\u00e9"},
        "geometry":{"type":"LineString","coordinates":[[10.015,50.075],[10.065,50.075]]}}]}
        """#.utf8).write(to: route)
        let vector = group(manager) {
            document.performEngineEdit("Import", changesSchema: true, onError: { Issue.record($0) }) { engine in
                _ = try engine.importVector(path: route.path, name: "Segment")
                return true
            }
        }
        try #require(vector)
        let raster = group(manager) {
            document.performEngineEdit("Import", changesSchema: true, onError: { Issue.record($0) }) { engine in
                _ = try engine.importRaster(path: dem.path, name: "Elevation")
                return true
            }
        }
        try #require(raster)
        let defaults = try #require(UserDefaults(suiteName: "profile-\(UUID().uuidString)"))
        let layout = LayoutWorkspaceModel(document: document, defaults: defaults)
        let added = group(manager) { layout.addPage(.a4, landscape: false) }
        let page = try #require(added)
        let model = RouteProfileModel(layout: layout, pageID: page.id)
        let revision = document.engine.revision()
        model.request.source.keyColumn = "code"
        model.request.source.key = "absent"
        model.request.source.missingUnit = "metres"
        await model.preview()
        #expect(model.errorMessage != nil && !model.canApply)
        model.request.source.key = "caf\u{00e9}"
        model.request.chart.showTotals = true
        await model.preview()
        let sample = try #require(model.review, "\(model.errorMessage ?? "No sample")")
        #expect(sample.positions.count == sample.report.metrics.positions)
        #expect(sample.positions.first?.elevationM == 101)
        #expect(sample.report.metrics.lengthM > 3_500 && sample.report.metrics.lengthM < 3_600)
        #expect(document.engine.revision() == revision)
        model.request.source.key = "cafe\u{0301}"
        #expect(!model.canApply && model.review == nil)
        model.request.source.key = "caf\u{00e9}"
        await model.preview()
        try #require(model.canApply)
        model.request.chart.title = "High route"
        #expect(!model.canApply)
        await model.preview()
        model.stop()
        #expect(!model.canApply)
        await model.preview()
        model.editNumber("50x", field: "Interval", path: \.source.intervalM)
        #expect(!model.canPreview && !model.canApply && model.review == nil)
        model.editNumber("50", field: "Interval", path: \.source.intervalM)
        await model.preview()
        let applied = group(manager) { model.apply() }
        try #require(applied, "\(model.errorMessage ?? "Cannot insert")")
        #expect(manager.undoActionName == "Add Route Profile")
        let item = try #require(layout.selection.items.first)
        #expect(item.kind == .group)
        let refresh = RouteProfileModel(layout: layout, pageID: page.id)
        #expect(refresh.saved?.group == item.id)
        #expect(refresh.request.chart.title == "High route")
        refresh.request.chart.units = "imperial"
        refresh.request.chart.sizePt = [420, 208]
        await refresh.preview()
        #expect(refresh.review?.report.metrics.lengthM == sample.report.metrics.lengthM)
        let stale = RouteProfileModel(layout: layout, pageID: page.id)
        await stale.preview()
        try #require(stale.canApply)
        let unchanged = document.engine.revision()
        layout.setSelection([])
        #expect(!stale.canApply && !stale.apply() && !stale.detach())
        #expect(stale.errorMessage != nil && document.engine.revision() == unchanged)
        layout.setSelection([item.id])
        let changed = group(manager) { refresh.apply() }
        try #require(changed, "\(refresh.errorMessage ?? "Cannot refresh")")
        #expect(layout.selection.items.first?.id == item.id)
        #expect(manager.undoActionName == "Refresh Route Profile")
        let detach = RouteProfileModel(layout: layout, pageID: page.id)
        let detached = group(manager) { detach.detach() }
        try #require(detached)
        #expect(layout.pageItems.contains { $0.id == item.id })
        #expect(throws: (any Error).self) { try document.engine.describeRouteProfile(artId: item.id) }
        manager.undo()
        let status = try document.engine.describeRouteProfile(artId: item.id)
        let saved = try CatalogJSON.decode(RouteProfileModel.Saved.self, from: status)
        #expect(saved.request.chart.units == "imperial")
        manager.redo()
        #expect(throws: (any Error).self) { try document.engine.describeRouteProfile(artId: item.id) }
    }

    @Test func guidedProfileNeedsAnExactKeyAndRoomAndDoesNotBridgeParts() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let dem = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let route = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: route) }
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"walk"},
        "geometry":{"type":"MultiLineString","coordinates":[[[10.015,50.075],[10.025,50.075]],
        [[10.055,50.075],[10.065,50.075]]]}}]}
        """#.utf8).write(to: route)
        let vector = document.performEngineEdit("Route", changesSchema: true, onError: { Issue.record($0) }) { engine in
            _ = try engine.importVector(path: route.path, name: "Walk")
            return true
        }
        let raster = document.performEngineEdit("DEM", changesSchema: true, onError: { Issue.record($0) }) { engine in
            _ = try engine.importRaster(path: dem.path, name: "DEM")
            return true
        }
        try #require(vector && raster)
        let layout = LayoutWorkspaceModel(document: document)
        let page = try #require(layout.addPage(.a4, landscape: false))
        let layers = Set(document.state.layers.map(\.id))
        let model = RouteProfileModel(layout: layout, pageID: page.id, reviewedLayers: layers, refresh: false)
        #expect(!model.canPreview && model.request.source.key.isEmpty)
        model.request.source.keyColumn = "code"
        model.request.source.key = "walk"
        model.request.source.missingUnit = "metres"
        model.request.chart.showTotals = true
        model.request.chart.sizePt[0] = page.width
        #expect(!model.canPreview && model.placementProblem != nil)
        model.request.chart.sizePt[0] = 360
        await model.preview()
        let sample = try #require(model.review, "\(model.errorMessage ?? "No sample")")
        let metrics = sample.report.metrics
        #expect(metrics.segments == 2 && metrics.lengthM > 1400 && metrics.lengthM < 1450)
        let endpoints = try #require(zip(sample.positions, sample.positions.dropFirst()).first { $0.segment != $1.segment })
        #expect(endpoints.0.distanceM == endpoints.1.distanceM)
        #expect(endpoints.0.elevationM == 102 && endpoints.1.elevationM == 105)
        #expect(metrics.ascentM == 2)
        model.request.source.intervalM = 25
        #expect(!model.canApply && model.review == nil)
    }
}
