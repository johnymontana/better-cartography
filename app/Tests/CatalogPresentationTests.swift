// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import Testing

/// Hostless renders of the catalog views from real engine replies (and one
/// fixture plan for a credential profile no bundled dataset needs). They do
/// not qualify live VoiceOver: they assert the labels and values handed to it.
@MainActor @Suite(.serialized)
struct CatalogPresentationTests {
    @discardableResult private func render<V: View>(_ view: V, width: CGFloat, name: String) throws -> NSView {
        _ = NSApplication.shared
        let host = NSHostingView(rootView: view.frame(width: width).padding(16)
            .background(Color(nsColor: .windowBackgroundColor)))
        host.appearance = NSAppearance(named: .aqua)
        host.setFrameSize(host.fittingSize)
        let window = NSWindow(contentRect: host.bounds, styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.close() }
        #expect(!window.isVisible)
        host.layoutSubtreeIfNeeded(); window.displayIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        #expect(host.bounds.height > 32 && host.bounds.height < 4_000, "\(name) must have a finite useful height")
        if let directory = ProcessInfo.processInfo.environment["CARTO_DESIGN_SYSTEM_RENDER_DIR"],
           let data = bitmap.representation(using: .png, properties: [:]) {
            let root = URL(fileURLWithPath: directory, isDirectory: true)
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
            try data.write(to: root.appendingPathComponent("catalog-\(name).png"))
        }
        return host
    }

    @Test func areaAndTransferActionsWrapBesideTheInspector() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: document.engine),
                                       launcher: launcher)
        model.chooseArea(.typedBounds(bounds: .init(west: 13.39, south: 52.51, east: 13.40, north: 52.52)))
        model.select("overture.buildings")
        await model.settle()
        let plan = try #require(model.plan)
        // Minimum detail width, actual split from the Mac capture and a wide detail pane.
        let minimum = try render(CatalogActionBar(model: model), width: 360, name: "actions-minimum")
        let split = try render(CatalogActionBar(model: model), width: 554, name: "actions-split")
        let wide = try render(CatalogActionBar(model: model), width: 1440, name: "actions-wide")
        #expect(minimum.bounds.height >= split.bounds.height)
        #expect(minimum.bounds.height > wide.bounds.height)
        #expect(model.plan?.planId == plan.planId)
        #expect(launcher.planIds.isEmpty)
    }

    @Test func waterBeforeAddIsLocalAndNeedsConfirmedStations() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: document.engine),
                                       launcher: launcher)
        model.chooseArea(.typedBounds(bounds: .init(west: -105.18, south: 40.05, east: -105.17, north: 40.06)))
        model.browse(.water)
        await model.settle()
        let sites = try #require(model.plan)
        #expect(sites.datasetId == CatalogWater.stations)
        let review = try #require(sites.water)
        #expect(review.collections.dropFirst(20).first == "coordinate-accuracy-codes")
        #expect(review.stationIds.isEmpty)
        try render(CatalogWaterSection(model: model, plan: sites, review: review), width: 360, name: "water-minimum")
        let selection = CatalogWaterSelection(stationIds: ["USGS-00000001"], parameterCode: "00060",
                                              start: "2024-05-01", end: "2024-05-03")
        model.chooseWater(selection)
        await model.settle()
        #expect(model.plan?.serviceOptions?.water == selection)
        #expect(!model.canAdd)
        #expect(model.add() == nil)
        model.chooseArea(.typedBounds(bounds: .init(west: -105.19, south: 40.05, east: -105.17, north: 40.06)))
        await model.settle()
        #expect(model.plan?.serviceOptions?.water == nil)
        #expect(launcher.planIds.isEmpty)
    }

    private func page(_ text: String) throws -> CatalogSearchPage {
        let engine = Engine()
        return try CatalogJSON.decode(CatalogSearchPage.self,
            from: try engine.catalogSearch(requestJson: CatalogJSON.encodeText(CatalogSearchRequest(text: text, area: nil))))
    }

    @Test func resultRowsSpeakProviderGeometryLicenceEstimateAndMatch() throws {
        let pages = try bundledCatalogPages(Engine())
        let hits = pages.flatMap(\.hits)
        let buildings = try #require(try page("buildings").hits.first)
        let row = CatalogResultRow(hit: buildings)
        #expect(row.accessibilityLabelText == "Buildings, Overture Maps Foundation")
        #expect(row.accessibilityValueText
                == "Polygons; licence known, ODbL-1.0; Unknown · no area; matched title buildings, product buildings, keywords buildings")
        #expect(row.licenceText == "ODbL-1.0")
        #expect(row.matchedLines == ["Matched title: buildings", "Matched product: buildings", "Matched keywords: buildings"])
        _ = try render(row, width: 320, name: "row-buildings")
        let landCover = try #require(hits.first { $0.datasetId == "overture.land_cover" })
        #expect(CatalogResultRow(hit: landCover).accessibilityValueText.contains("licence unknown, to check"))
        #expect(CatalogResultRow(hit: landCover).licenceText == "Licence unknown · to check")
        let tiles = try #require(hits.first { $0.datasetId == "aws.terrain-tiles" })
        #expect(CatalogResultRow(hit: tiles).accessibilityValueText.contains("Mixed open sources"))
        #expect(CatalogResultRow(hit: tiles).accessibilityValueText.hasPrefix("Raster · 1 band"))
        for page in pages {
            let list = VStack(alignment: .leading) {
                ForEach(page.hits) { CatalogResultRow(hit: $0); Divider() }
            }
            _ = try render(list, width: 320, name: "rows-\(page.offset)")
        }
    }

    /// Board 14: AWS Terrain Tiles says it has no fixed release, gives the
    /// resolution per zoom, and its plan at z13 counts tiles and bytes.
    /// (The view is 7.6–7.7° E, 45.95–46.05° N in the default Web Mercator map.)
    @Test func terrainTilesCardSaysNoFixedReleaseAndPlansAtZ13() throws {
        let engine = Engine()
        let descriptor = try CatalogJSON.decode(CatalogDatasetDescriptor.self,
            from: try engine.catalogDescribe(datasetId: "aws.terrain-tiles"))
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: try engine.catalogPlan(
            requestJson: CatalogJSON.encodeText(CatalogPlanRequest(datasetId: "aws.terrain-tiles", area: .currentView(
                extent: CatalogBbox(minX: 846_028, minY: 5_772_340, maxX: 857_160, maxY: 5_788_365))))))
        let text = CatalogDescriptorFacts.facts(descriptor, plan: plan, cachedOn: plan.cachedOn)
            .map { "\($0.title): \($0.value)" }.joined(separator: "\n")
        #expect(text.contains("Release: No fixed release"))
        #expect(text.contains("Resolution by zoom: z10 152.87 m · z11 76.44 m · z12 38.22 m · z13 19.11 m"))
        #expect(plan.zoom == 13)
        #expect(plan.acquirable)
        let lines = CatalogPlanForm.lines(plan, attributionRequired: descriptor.attributionRequired)
        #expect(lines.contains("Release: No fixed release"))
        #expect(lines.contains("Zoom: z13"))
        #expect(plan.estimates.requests.value == 20)
        #expect(plan.estimates.downloadBytes.value == 20 * 262_144)
        _ = try render(CatalogDescriptorFacts(descriptor: descriptor, plan: plan, cachedOn: plan.cachedOn,
                                              preview: nil, areaKind: .mapExtent),
                       width: 520, name: "detail-terrain-tiles")
    }

    @Test func detailShowsElevationFactsForCopernicus() throws {
        let engine = Engine()
        let descriptor = try CatalogJSON.decode(CatalogDatasetDescriptor.self, from: try engine.catalogDescribe(datasetId: "copernicus.glo-30"))
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: try engine.catalogPlan(
            requestJson: CatalogJSON.encodeText(CatalogPlanRequest(datasetId: "copernicus.glo-30", area: .mapExtent))))
        _ = try render(CatalogDescriptorFacts(descriptor: descriptor, plan: plan, cachedOn: plan.cachedOn,
                                              preview: nil, areaKind: .mapExtent),
                       width: 520, name: "detail-glo30")
        let text = CatalogDescriptorFacts.facts(descriptor, plan: plan, cachedOn: plan.cachedOn)
            .map { "\($0.title): \($0.value)" }.joined(separator: "\n") + "\n" + descriptor.sourceLocation
        #expect(text.contains("Surface model (DSM): includes buildings and trees"))
        #expect(text.contains("metres · EGM2008"))
        #expect(text.contains("30 m"))
        // #353 verified the release live; the area's tiles come from the
        // bundled index, not a feature count.
        #expect(text.contains("Release: 2021 (pinned)\n"))
        #expect(!text.contains("not verified live"))
        let tiles = try #require(plan.estimates.tiles)
        #expect(text.contains("In your area: \(CatalogText.tiles(tiles))"))
        #expect(CatalogText.tiles(tiles).contains("1° tiles the 2021 release has in the area"))
        #expect(text.contains("s3://copernicus-dem-30m/"))
        // Download bytes stay unknown: only the job's HEADs measure them.
        #expect(text.contains("Download: Unknown · tile sizes vary with the terrain"))
        #expect(!text.contains("14.8"))
        let ne = try CatalogJSON.decode(CatalogDatasetDescriptor.self,
            from: try engine.catalogDescribe(datasetId: "natural-earth.ne_110m_admin_0_countries"))
        let nePlan = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: try engine.catalogPlan(
            requestJson: CatalogJSON.encodeText(CatalogPlanRequest(datasetId: ne.id, area: .mapExtent))))
        _ = try render(CatalogDescriptorFacts(descriptor: ne, plan: nePlan, cachedOn: nePlan.cachedOn,
                                              preview: nil, areaKind: .mapExtent),
                       width: 520, name: "detail-ne110m")
        let neText = CatalogDescriptorFacts.facts(ne, plan: nePlan, cachedOn: nePlan.cachedOn)
            .map { "\($0.title): \($0.value)" }.joined(separator: "\n")
        #expect(!ne.sampleRows.isEmpty)
        #expect(CatalogDescriptorFacts.sampleTitle(ne) == "Sample Rows · shipped with the descriptor (\(ne.release.id))")
        #expect(CatalogDescriptorFacts.sampleKeys(ne).first == ne.columns.map(\.name).first { ne.sampleRows[0][$0] != nil })
        #expect(neText.contains("In your area: \(CatalogText.features(nePlan.estimates.features))"))
        #expect(nePlan.estimates.features.value != nil || nePlan.estimates.features.reason?.isEmpty == false)
    }

    @Test func planInspectorShowsAProfileNameNeverASecret() throws {
        let engine = Engine()
        var plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: try engine.catalogPlan(
            requestJson: CatalogJSON.encodeText(CatalogPlanRequest(datasetId: "overture.buildings", area: .mapExtent))))
        _ = try render(CatalogPlanForm(plan: plan, layerName: .constant(nil), attributionRequired: true),
                       width: 340, name: "plan-buildings")
        let text = CatalogPlanForm.lines(plan, attributionRequired: true).joined(separator: "\n")
        #expect(text.contains("overturemaps-us-west-2.s3.us-west-2.amazonaws.com"))
        #expect(text.contains("None · public source"))
        #expect(text.contains("EPSG:4326 lon/lat"))
        #expect(text.contains("Unknown · Overture publishes no per-area counts"))
        #expect(text.contains("Required on the map"))

        // Fixture: no bundled dataset needs a credential (board 15 lives in #338).
        plan.credential = .profile(profileId: "opentopo-main")
        plan.blockers = [.credentialMissing(providerProfile: "opentopography")]
        plan.acquirable = false
        _ = try render(CatalogPlanForm(plan: plan, layerName: .constant(nil), attributionRequired: true),
                       width: 340, name: "plan-credential-fixture")
        let fixtureText = CatalogPlanForm.lines(plan, attributionRequired: true).joined(separator: "\n")
        #expect(fixtureText.contains("Profile “opentopo-main” · key hidden"))
        #expect(fixtureText.contains("credential missing: a opentopography connection profile"))
        for secret in ["api_key=", "apikey=", "token=", "Bearer ", "secret"] {
            #expect(!fixtureText.localizedCaseInsensitiveContains(secret))
        }
    }

    /// #353: a tiled source's plan leads its estimates with the tile count
    /// (board 14's "1 tile"); an untiled one has no Tiles row, and an
    /// unknown estimate keeps its reason.
    @Test func estimateRowsShowTilesForATiledSource() throws {
        let engine = Engine()
        _ = try engine.setCrs(crs: "EPSG:4326")
        try engine.setViewExtent(extent: ViewExtent(minX: 7.52, minY: 46.10, maxX: 7.62, maxY: 46.22))
        let glo = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: try engine.catalogPlan(
            requestJson: CatalogJSON.encodeText(CatalogPlanRequest(datasetId: "copernicus.glo-30", area: .mapExtent))))
        let rows = CatalogPlanForm.estimateRows(glo)
        #expect(rows.map(\.title) == ["Tiles", "Features", "Download", "Project disk", "Requests", "Requested area"])
        #expect(rows[0].value.hasPrefix("1 tile · 1° tiles the 2021 release has in the area"))
        #expect(rows[2].value.hasPrefix("Unknown · tile sizes vary with the terrain"))
        #expect(rows[4].value.hasPrefix("Unknown · one HEAD per tile"))
        // #778: a DEM is cropped to the area's envelope, not intersected or
        // cut as features, and has no area rule.
        let gloDescriptor = try CatalogJSON.decode(CatalogDatasetDescriptor.self,
                                                   from: try engine.catalogDescribe(datasetId: "copernicus.glo-30"))
        #expect(CatalogAreaChoices.isRaster(gloDescriptor))
        let gloLines = CatalogPlanForm.lines(glo, attributionRequired: true,
                                             isRaster: CatalogAreaChoices.isRaster(gloDescriptor))
        #expect(gloLines.contains("Result: Cropped to the area's envelope, managed copy"))
        #expect(!gloLines.contains { $0.hasPrefix("Area rule:") })
        _ = try render(CatalogPlanForm(plan: glo, layerName: .constant(nil), attributionRequired: true),
                       width: 340, name: "plan-glo30")
        let ne = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: try engine.catalogPlan(
            requestJson: CatalogJSON.encodeText(CatalogPlanRequest(
                datasetId: "natural-earth.ne_110m_admin_0_countries", area: .mapExtent))))
        #expect(ne.estimates.tiles == nil)
        #expect(CatalogPlanForm.estimateRows(ne).map(\.title) == ["Features", "Download", "Project disk", "Requests", "Requested area"])
        // A plan from before #353 has no tiles field and still decodes.
        var json = try JSONSerialization.jsonObject(with: Data(try engine.catalogPlan(
            requestJson: CatalogJSON.encodeText(CatalogPlanRequest(datasetId: "copernicus.glo-30", area: .mapExtent))).utf8))
            as? [String: Any] ?? [:]
        var estimates = json["estimates"] as? [String: Any] ?? [:]
        estimates.removeValue(forKey: "tiles")
        json["estimates"] = estimates
        let old = try CatalogJSON.decode(CatalogAcquisitionPlan.self,
            from: String(decoding: try JSONSerialization.data(withJSONObject: json), as: UTF8.self))
        #expect(old.estimates.tiles == nil)
        #expect(CatalogText.inArea(old.estimates) == CatalogText.features(old.estimates.features))
    }

    @Test func footerSaysDescriptorsCachedWithTheBundleDate() throws {
        let cachedOn = try page("").cachedOn
        let footer = CatalogFooter(cachedOn: cachedOn)
        #expect(footer.text == "Descriptors cached · \(CatalogText.date(cachedOn))")
        #expect(footer.text.hasPrefix("Descriptors cached · ") && !footer.text.contains("…"))
    }
}
