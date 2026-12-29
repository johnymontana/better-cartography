// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

private func catalogTestPage(_ engine: Engine, _ text: String, offset: UInt32 = 0) throws -> CatalogSearchPage {
    let request = try CatalogJSON.encodeText(CatalogSearchRequest(text: text, area: nil, offset: offset))
    return try CatalogJSON.decode(CatalogSearchPage.self, from: try engine.catalogSearch(requestJson: request))
}

/// Check the complete offline listing, including providers added at runtime.
/// Keep page boundaries for rendering and fail fast on a missing or repeated page.
func bundledCatalogPages(_ engine: Engine) throws -> [CatalogSearchPage] {
    let first = try catalogTestPage(engine, "")
    try #require(first.offset == 0 && !first.hits.isEmpty)
    var pages = [first]
    var count = first.hits.count
    while count < Int(first.total) {
        let page = try catalogTestPage(engine, "", offset: UInt32(count))
        try #require(Int(page.offset) == count && page.total == first.total)
        try #require(!page.hits.isEmpty)
        pages.append(page)
        count += page.hits.count
    }
    try #require(count == Int(first.total))
    let ids = pages.flatMap(\.hits).map(\.datasetId)
    try #require(Set(ids).count == count)
    return pages
}

/// The Swift mirrors decode the engine's own replies (offline inspections of
/// the bundled descriptors; nothing is sent).
struct CatalogTypesTests {
    private func plan(_ engine: Engine, _ id: String, area: CatalogAreaKind = .mapExtent) throws -> CatalogAcquisitionPlan {
        let request = try CatalogJSON.encodeText(CatalogPlanRequest(datasetId: id, area: area))
        return try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: try engine.catalogPlan(requestJson: request))
    }

    @Test func pinnedLookoutReceiptDecodesAlongsideItsDescriptor() throws {
        let engine = try Engine()
        let inventory = try CatalogLookoutInventory.read(engine)
        #expect(inventory.release == "2021-08-25" && inventory.crs == "EPSG:4269")
        #expect(inventory.sourceRows == 78_144 && inventory.selectedRows == 82)
        #expect(inventory.acceptedRows == inventory.records.count && inventory.rejectedRows == 0)
        #expect(inventory.retrievedAtUtc != nil && inventory.acquiredAtUnixS == nil)
        let duplicate = inventory.records.filter { $0.name == "Porcupine Lookout" }
        #expect(duplicate.count == 2 && Set(duplicate.map(\.id)).count == 2)
        #expect(inventory.records.allSatisfy { $0.observerHeightM == nil && $0.operationalStatus == nil })
        #expect(inventory.diagnostics.contains { $0.code == "duplicate_name" })
        #expect(try plan(engine, CatalogLookoutInventory.datasetID).acquirable)
        #expect(try !plan(engine, "ffla.montana-lookouts").acquirable)
    }

    @Test func realRepliesDecode() throws {
        let engine = Engine()
        let page = try catalogTestPage(engine, "buildings")
        #expect(page.hits.first?.datasetId == "overture.buildings")
        #expect(page.hits.first?.matched.contains(CatalogMatchReason(field: "title", term: "buildings")) == true)
        #expect(!page.cachedOn.isEmpty)
        #expect(page.hits.first?.estimates.features.value == nil)
        #expect(page.hits.first?.estimates.features.reason == "no area")

        let hits = try bundledCatalogPages(engine).flatMap(\.hits)
        #expect(hits.count >= 8)
        for hit in hits {
            let descriptor = try CatalogJSON.decode(CatalogDatasetDescriptor.self,
                                                    from: try engine.catalogDescribe(datasetId: hit.datasetId))
            #expect(descriptor.id == hit.datasetId)
            #expect(descriptor.title == hit.title)
            if case .other = descriptor.geometry { Issue.record("\(hit.datasetId) geometry decoded as other") }
            if case .other = descriptor.coverage { Issue.record("\(hit.datasetId) coverage decoded as other") }
        }
        let glo = try CatalogJSON.decode(CatalogDatasetDescriptor.self, from: try engine.catalogDescribe(datasetId: "copernicus.glo-30"))
        #expect(glo.geometry == .raster(bands: 1))
        #expect(glo.elevation?.surface == .dsm && glo.elevation?.verticalReference == "EGM2008")
        #expect(glo.elevation?.nativeResolutionM == 30)
        let ne = try CatalogJSON.decode(CatalogDatasetDescriptor.self,
                                        from: try engine.catalogDescribe(datasetId: "natural-earth.ne_110m_admin_0_countries"))
        #expect(!ne.sampleRows.isEmpty && !ne.pinnedAssets.isEmpty && ne.featureCount != nil)
        if case .bounds = ne.coverage {} else { Issue.record("Natural Earth coverage should be bounds") }

        let landCover = try plan(engine, "overture.land_cover")
        #expect(!landCover.acquirable)
        if case .licenceToCheck = landCover.blockers.first {} else { Issue.record("land cover: \(landCover.blockers)") }
        #expect(landCover.area.crs == "EPSG:4326" && landCover.area.axisOrder == "lon_lat")
        let tiles = try plan(engine, "aws.terrain-tiles")
        // The whole world at z13 is more tiles than one acquisition fetches.
        if case .areaUnsupported = tiles.blockers.first {} else { Issue.record("terrain tiles: \(tiles.blockers)") }
        #expect(tiles.zoom == 13 && tiles.blockers.count == 1)
        let buildings = try plan(engine, "overture.buildings")
        #expect(buildings.acquirable && buildings.blockers.isEmpty && buildings.credential == .none)
        #expect(buildings.stages.first == .resolveRelease && buildings.stages.last == .addLayer)
        #expect(buildings.estimates.features.value == nil && buildings.estimates.features.reason?.isEmpty == false)
    }

    /// The blocker text is the engine's `Blocker::reason()`, as the CLI prints it.
    @Test func blockerReasonsMatchTheCLI() throws {
        let landCover = try plan(Engine(), "overture.land_cover")
        #expect(landCover.blockers.first?.reason.hasPrefix("licence to check: ") == true)
        #expect(CatalogBlocker.licenceToCheck(note: nil).reason == "licence to check")
        #expect(CatalogBlocker.credentialMissing(providerProfile: "opentopography").reason
                == "credential missing: a opentopography connection profile")
        #expect(CatalogBlocker.providerUnavailable(owner: "#353").reason == "provider unavailable in this build (#353)")
    }

    @Test func unknownWordsAndKindsDecodeToOther() throws {
        let geometry = try CatalogJSON.decode([CatalogGeometry].self, from: #"["points",{"raster":{"bands":3}},"tin",{"mesh":{}}]"#)
        #expect(geometry == [.points, .raster(bands: 3), .other("tin"), .other("mesh")])
        let coverage = try CatalogJSON.decode([CatalogCoverage].self,
            from: #"["global",{"bounds":{"west":1,"south":2,"east":3,"north":4}},{"described":"Alps"},"oceans"]"#)
        #expect(coverage == [.global, .bounds(.init(west: 1, south: 2, east: 3, north: 4)), .described("Alps"), .other("oceans")])
        let need = try CatalogJSON.decode([CatalogCredentialNeed].self,
            from: #"["none","account",{"api_key":{"provider_profile":"opentopo"}},"oauth"]"#)
        #expect(need == [.none, .account, .apiKey(providerProfile: "opentopo"), .other("oauth")])
        let refs = try CatalogJSON.decode([CatalogCredentialRef].self,
            from: #"[{"kind":"none"},{"kind":"required","provider_profile":"p"},{"kind":"profile","profile_id":"opentopo-main"},{"kind":"keychain_v2","x":1}]"#)
        #expect(refs == [.none, .required(providerProfile: "p"), .profile(profileId: "opentopo-main"), .other("keychain_v2")])
        let blockers = try CatalogJSON.decode([CatalogBlocker].self,
            from: #"[{"kind":"licence_to_check","note":null},{"kind":"quota_exceeded","limit":3}]"#)
        #expect(blockers == [.licenceToCheck(note: nil), .other(kind: "quota_exceeded")])
        #expect(try CatalogJSON.decode(CatalogLicenceStatus.self, from: #""restricted""#) == .other("restricted"))
        #expect(try CatalogJSON.decode(CatalogSurface.self, from: #""mixed""#) == .other("mixed"))
        #expect(try CatalogJSON.decode(CatalogStage.self, from: #""unzip""#).rawValue == "unzip")
        #expect(try CatalogJSON.decode(CatalogAreaKind.self, from: #"{"kind":"corridor","width_m":500}"#) == .other("corridor"))
        // Unknown object fields are ignored.
        let estimate = try CatalogJSON.decode(CatalogEstimate.self, from: #"{"value":5,"reason":null,"confidence":"low"}"#)
        #expect(estimate == CatalogEstimate(value: 5, reason: nil))
    }

    /// The request JSON is what the engine accepts, byte for byte stable.
    @Test func planRequestEncodesTheEngineWireShape() throws {
        let mapExtent = try CatalogJSON.encodeText(CatalogPlanRequest(datasetId: "overture.places", area: .mapExtent))
        #expect(mapExtent == #"{"area":{"kind":"map_extent"},"clip":true,"credential":{"kind":"none"},"dataset_id":"overture.places"}"#)
        let view = try CatalogJSON.encodeText(CatalogPlanRequest(
            datasetId: "overture.places", area: .currentView(extent: CatalogBbox(minX: -1, minY: -2, maxX: 3, maxY: 4)),
            clip: false, layerName: "POI"))
        #expect(view == #"{"area":{"extent":{"max_x":3,"max_y":4,"min_x":-1,"min_y":-2},"kind":"current_view"},"clip":false,"credential":{"kind":"none"},"dataset_id":"overture.places","layer_name":"POI"}"#)
        let search = try CatalogJSON.encodeText(CatalogSearchRequest(text: "roads", area: .mapExtent))
        #expect(search == #"{"area":{"kind":"map_extent"},"limit":20,"offset":0,"text":"roads"}"#)
        let engine = Engine()
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: try engine.catalogPlan(requestJson: mapExtent))
        #expect(plan.datasetId == "overture.places" && plan.clip)
    }

    @Test func displayRulesNeverHideUnknowns() {
        #expect(CatalogText.features(CatalogEstimate(value: nil, reason: "no area")) == "Unknown · no area")
        #expect(CatalogText.features(CatalogEstimate(value: nil, reason: nil)) == "Unknown · not given")
        #expect(CatalogText.features(CatalogEstimate(value: 177, reason: nil)) == "≈ 177 features")
        #expect(CatalogText.estimate(CatalogEstimate(value: 4, reason: "upper bound")) == "≈ 4 · upper bound")
        #expect(CatalogText.licence(status: .known, name: "ODbL-1.0", checkedOn: .some(nil)) == "ODbL-1.0 · not checked live")
        #expect(CatalogText.licence(status: .known, name: "ODbL-1.0", checkedOn: nil) == "ODbL-1.0")
        #expect(CatalogText.licence(status: .known, name: "ODbL-1.0", checkedOn: "2026-10-11") == "ODbL-1.0")
        #expect(CatalogText.licence(status: .check, name: nil, checkedOn: nil) == "Licence unknown · to check")
        #expect(CatalogText.licence(status: .varies, name: nil, checkedOn: nil) == "Licence varies")
        #expect(CatalogText.release(CatalogRelease(id: "latest", date: nil, pinned: false, verifiedOn: nil, note: nil))
                == "No fixed release")
        #expect(CatalogText.release(CatalogRelease(id: "v1", date: nil, pinned: true, verifiedOn: nil, note: nil))
                == "v1 (pinned) · not verified live")
        #expect(CatalogText.credential(.none) == "None · public source")
        #expect(CatalogText.credential(.required(providerProfile: "opentopography"))
                == "Requires a opentopography connection profile · not connected")
        #expect(CatalogText.credential(.profile(profileId: "opentopo-main")) == "Profile “opentopo-main” · key hidden")
        #expect(CatalogText.credentialNeed(.apiKey(providerProfile: "opentopography")) == "Requires API key")
        #expect(CatalogText.credentialNeed(.none) == nil)
        let area = CatalogArea(kind: .mapExtent, bounds: .init(west: -111, south: 43.5, east: -110.25, north: 44),
                               crs: "EPSG:4326", axisOrder: "lon_lat", sourceCrs: "EPSG:3857",
                               sourceExtent: .init(minX: 0, minY: 0, maxX: 1, maxY: 1), frozenAtRevision: 7)
        #expect(CatalogText.area(area) == "-111…-110.25, 43.5…44 · EPSG:4326 lon/lat · read in EPSG:3857 at revision 7")
        #expect(CatalogText.date("2026-10-18").contains("2026"))
    }
}
