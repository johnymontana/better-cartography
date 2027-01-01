// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing

/// Records every comparison call and forwards it to a real engine.
final class RecordingCompareClient: CatalogCompareClient {
    enum Call: Equatable { case compare(String) }
    private let engine: Engine
    private let recorded = Mutex<[Call]>([])
    init(engine: Engine) { self.engine = engine }
    var calls: [Call] { recorded.withLock { $0 } }

    func catalogCompare(requestJson: String) throws -> String {
        recorded.withLock { $0.append(.compare(requestJson)) }
        return try engine.catalogCompare(requestJson: requestJson)
    }
}

/// Compare up to three sources (#779): the selection, the one engine call
/// and the side-by-side rows.
@MainActor
struct CatalogCompareTests {
    /// #779's acceptance: GLO-30 and AWS Terrain Tiles side by side, native
    /// against delivered resolution and release, with one offline engine
    /// call, no job and no commit.
    @Test func compareGlo30AndTerrainTilesSendsNothing() async throws {
        let document = MapDocument()
        defer { document.close() }
        let client = RecordingCompareClient(engine: document.engine)
        let model = CatalogCompareModel(document: document, client: client)
        let revision = document.engine.revision()
        #expect(model.add("copernicus.glo-30"))
        #expect(model.add("aws.terrain-tiles"))
        #expect(model.canCompare)
        model.compare(area: .mapExtent)
        #expect(model.isPresented)
        await model.settle()
        #expect(model.error == nil)
        let calls = client.calls
        #expect(calls.count == 1)
        if case .compare(let json)? = calls.first {
            #expect(json.contains(#""dataset_ids":["copernicus.glo-30","aws.terrain-tiles"]"#))
            #expect(json.contains(#""kind":"map_extent""#))
        }
        #expect(document.engine.jobList().isEmpty, "comparing starts no job")
        #expect(document.engine.revision() == revision, "comparing commits nothing")

        let comparison = try #require(model.comparison)
        #expect(comparison.area.frozenAtRevision == revision)
        #expect(comparison.entries.map(\.datasetId) == ["copernicus.glo-30", "aws.terrain-tiles"])
        let rows = Dictionary(uniqueKeysWithValues: CatalogCompareView.rows(comparison).map { ($0.title, $0.values) })
        let native = try #require(rows["Native resolution"])
        #expect(native[0] == "30 m")
        #expect(native[1].hasPrefix("Unknown · no single native resolution"), "\(native[1])")
        let requested = try #require(rows["Requested"])
        #expect(requested[0] == "30 m (1 arc-second)")
        #expect(requested[1].hasPrefix("z13 ·"), "\(requested[1])")
        let delivered = try #require(rows["Delivered"])
        #expect(delivered.allSatisfy { $0.contains("not resampled") }, "\(delivered)")
        let release = try #require(rows["Release"])
        #expect(release[0].hasPrefix("2021 (pinned)"), "\(release[0])")
        #expect(release[1] == "No fixed release")
        #expect(CatalogCompareView.footer(comparison).hasSuffix("Nothing was requested."))
    }

    @Test func comparisonFitsThreeSourcesAtMinimumSheetWidth() {
        for width: CGFloat in [760, 900] {
            for sources in [2, 3] {
                let columns = CatalogCompareView.Columns(sheetWidth: width, sources: sources)
                let grid = columns.labelWidth + CGFloat(sources) * (columns.sourceWidth + columns.spacing)
                let spare = width - grid - 2 * columns.inset - 20
                #expect(spare >= 0, "Leave room for a vertical scroller")
                #expect(spare < CGFloat(sources), "Share extra space across the columns")
                #expect(columns.sourceWidth >= 180)
                #expect(!columns.scrollHorizontally)
            }
        }
        let narrow = CatalogCompareView.Columns(sheetWidth: 640, sources: 3)
        #expect(narrow.scrollHorizontally)
        #expect(narrow.sourceWidth == 180)
    }

    @Test func selectionCapsAtThreeAndKeepsOrder() {
        let document = MapDocument()
        defer { document.close() }
        let model = CatalogCompareModel(document: document, client: RecordingCompareClient(engine: document.engine))
        #expect(!model.canCompare)
        #expect(model.add("aws.terrain-tiles"))
        #expect(!model.add("aws.terrain-tiles"), "a dataset is compared once")
        #expect(!model.canCompare)
        #expect(model.add("copernicus.glo-30"))
        #expect(model.canCompare)
        #expect(model.add("usgs.3dep-1as"))
        #expect(!model.canAddMore)
        #expect(!model.add("overture.places"), "at most three")
        #expect(model.selection == ["aws.terrain-tiles", "copernicus.glo-30", "usgs.3dep-1as"])
        model.remove("copernicus.glo-30")
        #expect(model.selection == ["aws.terrain-tiles", "usgs.3dep-1as"])
        #expect(model.canAddMore)
        model.clear()
        #expect(model.selection.isEmpty)
        #expect(model.comparison == nil)
        // Fewer than two: comparing does nothing.
        model.compare(area: .mapExtent)
        #expect(!model.isPresented)
    }

    @Test func rowsSayUnknownWithReason() throws {
        let unknown = CatalogTextEstimate(value: nil, reason: "not in the bundled descriptor")
        #expect(CatalogText.value(unknown) == "Unknown · not in the bundled descriptor")
        #expect(CatalogText.value(CatalogTextEstimate(value: nil, reason: nil)) == "Unknown · not given")
        #expect(CatalogText.value(CatalogTextEstimate(value: "30 m", reason: nil)) == "30 m")
        #expect(CatalogText.value(CatalogTextEstimate(value: "30 m", reason: "measured per tile")) == "30 m · measured per tile")

        // The engine's JSON decodes, and every row has one value per entry.
        let engine = Engine()
        let json = try engine.catalogCompare(requestJson: #"{"dataset_ids":["copernicus.glo-30","overture.land_cover","aws.terrain-tiles"],"area":{"kind":"map_extent"}}"#)
        let comparison = try CatalogJSON.decode(CatalogComparison.self, from: json)
        let rows = CatalogCompareView.rows(comparison)
        #expect(rows.map(\.title) == ["Native resolution", "Requested", "Delivered", "Observed", "Release", "Licence",
                                      "Credentials", "In your area", "Download", "Project disk", "Requests", "Blockers"])
        #expect(rows.allSatisfy { $0.values.count == 3 })
        let observed = try #require(rows.first { $0.title == "Observed" })
        #expect(observed.values.allSatisfy { $0 == "Unknown · not in the bundled descriptor" })
        // A licence to check stays a blocker, word for word.
        let blockers = try #require(rows.first { $0.title == "Blockers" })
        #expect(blockers.values[1].hasPrefix("licence to check"), "\(blockers.values[1])")
        // A refusal is the engine's, with its pointer.
        #expect(throws: (any Error).self) {
            try engine.catalogCompare(requestJson: #"{"dataset_ids":["copernicus.glo-30"],"area":{"kind":"map_extent"}}"#)
        }
    }
}
