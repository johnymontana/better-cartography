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

    /// Replay the Swift presentation of the two Collection 1 review fixtures
    /// in stac_imagery/review.rs. No test evidence enters the engine cache.
    @Test func collectionOneMaskAndStyledPreviewRenderOffline() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let before = engine.revision()
        let id = CatalogStac.sentinelC1ID
        let july = "2026-07-01T00:00:00Z/2026-07-31T23:59:59Z"
        let metadata = #"""
        {"dataset_id":"\#(id)","search_id":"July","requests":2,"candidates":[
          {"item_id":"earlier","datetime":"2026-07-02T12:00:00Z","cloud_cover":2,
           "assets":[{"key":"scl","role":"info","href":"https://example.invalid/earlier/SCL.tif"}]},
          {"item_id":"later","datetime":"2026-07-22T12:00:00Z","cloud_cover":78,
           "assets":[{"key":"scl","role":"info","href":"https://example.invalid/later/SCL.tif"}]},
          {"item_id":"missing","cloud_cover":0}]}
        """#
        let client = RecordingCatalogClient(engine: engine, sceneReply: metadata, pixelReply: { request in
            let fields: String
            switch (request.itemId, request.purpose) {
            case ("earlier", .mask):
                fields = #""coverage":{"observed":4,"inside":4,"clear":1,"clear_percent":25}"#
            case ("later", .mask):
                fields = #""coverage":{"observed":4,"inside":4,"clear":3,"clear_percent":75}"#
            case ("later", .preview):
                // The two RGBA samples from sentinel_c1_preview_uses_export_scaling_before_stretch.
                fields = #"""
                "preview_png":"iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAAD0lEQVR4nGMIZVj1nwEIAAuoAf9S7KHMAAAAAElFTkSuQmCC",
                "band_ranges":[[0.1,0.1],[0,0],[0.2,0.2]]
                """#
            default:
                throw EngineError.Failed(message: "Unexpected scene or pixel request.")
            }
            return #"{"request":\#(try CatalogJSON.encodeText(request)),"bytes_read":32,\#(fields)}"#
        })
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: client, launcher: launcher)
        model.select(id)
        model.chooseTypedBounds(.init(west: -105.3, south: 40, east: -105.28, north: 40.02))
        await model.settle()
        model.setSceneDates(july)
        await model.settle()
        model.findScenes()
        await model.settle()
        let search = try #require(model.sceneSearch)
        #expect(search.candidates.allSatisfy { $0.coverage == nil })
        let token = try #require(search.searchId)
        #expect(client.pixelRequests.isEmpty)
        let reads = [
            CatalogSceneRead(searchId: token, itemId: "earlier", purpose: .mask, area: model.areaKind),
            CatalogSceneRead(searchId: token, itemId: "later", purpose: .mask, area: model.areaKind),
            CatalogSceneRead(searchId: token, itemId: "later", purpose: .preview, area: model.areaKind)
        ]
        for request in reads {
            model.readScene(request)
            await model.settle()
            #expect(model.sceneSearchError == nil)
        }
        #expect(client.pixelRequests == reads)
        let rows = try #require(model.sceneSearch?.candidates)
        #expect(rows.map(\.itemId) == ["later", "earlier", "missing"])
        #expect(rows.map { $0.coverage?.clearPercent } == [75, 25, nil])
        let later = try #require(rows.first)
        let preview = try #require(model.scenePreviews[later.itemId])
        let png = try #require(preview.previewPng)
        let bytes = try #require(Data(base64Encoded: png))
        let image = try #require(NSBitmapImageRep(data: bytes))
        #expect(image.pixelsWide == 2 && image.pixelsHigh == 1)
        #expect(preview.bandRanges == [[0.1, 0.1], [0, 0], [0.2, 0.2]])
        func review(_ result: CatalogSceneReadResult?) -> some View {
            VStack(alignment: .leading) {
                ForEach(rows) { row in
                    CatalogSceneRow(candidate: row, position: nil, toggle: {})
                    CatalogSceneActions(candidate: row, preview: row.itemId == result?.request.itemId ? result : nil,
                                        request: { _ in Issue.record("Unexpected pixel read") }, use: {})
                }
            }
        }
        let masks = try render(review(nil), width: 420, name: "sentinel-mask-fixture")
        let styled = try render(review(preview), width: 420, name: "sentinel-rgb-fixture")
        #expect(styled.bounds.height > masks.bounds.height)
        #expect(!model.canAdd && model.scenePreviews.count == 1)
        model.setStretch(.fixed(min: 0, max: 0.3))
        model.setScenes([later.itemId])
        await model.settle()
        let imagery = try #require(model.plan?.serviceOptions?.imagery)
        #expect(imagery.datetime == july && imagery.scenes == [later.itemId])
        #expect(imagery.stretch == .fixed(min: 0, max: 0.3))
        model.findScenes()
        model.cancelSceneSearch()
        await model.settle()
        #expect(!model.canAdd && model.scenePreviews.isEmpty && client.pixelRequests == reads)
        #expect(try engine.catalogSceneEvidence(offset: 0).contains(#""scenes":[]"#))
        #expect(launcher.planIds.isEmpty && engine.jobList().isEmpty && engine.revision() == before)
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
