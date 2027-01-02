// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import ImageIO
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(2)))
struct OfflineReviewTests {
    private let skill = "offline-review"
    private let goal = "Can I take this map offline?"

    private func previewPixels(_ map: MapCheckFixture) throws -> Data {
        let preview = try map.invoke("render.png.render", .object(["width": .integer(192), "height": .integer(128)]))
        let encoded = try #require(preview.stringValue)
        #expect(encoded.hasPrefix("iVBORw0KGgo"))
        let png = try #require(Data(base64Encoded: encoded))
        let source = try #require(CGImageSourceCreateWithData(png as CFData, nil))
        let image = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
        #expect(image.width == 192 && image.height == 128)
        let pixels = try #require(image.dataProvider?.data)
        return pixels as Data
    }

    @Test func pinnedAndMissingSourcesRemainDistinctAcrossReopen() async throws {
        let f = try MapCheckFixture()
        let fixture = try OfflineStudy(directory: f.directory.url)
        try f.engine.openPackage(path: fixture.package.path)
        let original = try f.engine.projectJson()
        let revision = f.engine.revision()
        let history = f.engine.canUndo()
        let run = try await f.run(goal, skill: skill)
        #expect(run.stage == .completed, "\(run.message)")
        #expect(run.message.contains("Pinned source files 1") && run.message.contains("Limited coverage"), "\(run.message)")
        #expect(run.message.contains("Missing link linked-elevation.tif"))
        #expect(run.message.contains("visited tiles") && run.message.contains("relinking"))
        let ids = run.toolCompletions.map(\.operationID)
        #expect(ids.contains("terrain.source.verify") && ids.contains("terrain.source_conflict.list"))
        #expect(ids.allSatisfy {
            ["catalog.offline.describe", "catalog.source.list", "layer.tree.list", "data.derived.list", "data.raster.list",
             "view.extent.get", "host.context.get", "view.fitted_extent.get", "view.lonlat_extent.get",
             "terrain.vector_lineage.get", "terrain.source.verify", "terrain.source_conflict.list"].contains($0)
        })
        #expect(f.engine.revision() == revision && f.engine.canUndo() == history)
        #expect(try f.engine.projectJson() == original)
        #expect(!FileManager.default.fileExists(atPath: fixture.link.path))

        // render.png.render enforces network denial and a local-only resolver.
        // Only the stored feature layer is visible in the saved view.
        let reopened = try MapCheckFixture()
        try reopened.engine.openPackage(path: fixture.package.path)
        let visible = try previewPixels(reopened)
        let report = try reopened.invoke("catalog.offline.describe")
        let stored = try #require(report["layers"]?.arrayValue?.first { $0["layer_id"] == .string(fixture.placesID) })
        #expect(stored["state"]?["state"] == .string("offline"))
        #expect(stored["source_pinning"]?["state"] == .string("pinned"))
        let missing = try reopened.invoke("terrain.source.verify", .object(["layer_id": .string(fixture.terrainID)]))
        #expect(missing["ready"] == .bool(false))

        // Hide the only visible layer in the first session as a negative
        // control. The reopened map must actually draw the stored features.
        try f.engine.setLayerVisibility(id: fixture.placesID, visible: false)
        let hidden = try previewPixels(f)
        #expect(visible != hidden, "The offline preview was identical with and without the pinned layer")

        try FileManager.default.moveItem(at: fixture.detached, to: fixture.link)
        let linked = try await reopened.run(goal, skill: skill)
        #expect(linked.message.contains("Elevation inputs verified here") && linked.message.contains("linked-elevation.tif"))
        #expect(reopened.engine.revision() == revision)
    }

    @Test func unreadableReceiptsAndEmptyProjectsStayUnknown() async throws {
        let f = try MapCheckFixture()
        let empty = try await f.run(goal, skill: skill)
        #expect(empty.message.contains("unknown"))
        let fixture = try OfflineStudy(directory: f.directory.url, unreadable: true)
        try f.engine.openPackage(path: fixture.package.path)
        let before = try f.engine.projectJson()
        let check = try await f.run(goal, skill: skill)
        #expect(check.message.contains("Unknown catalog record"), "\(check.message)")
        #expect(!check.message.contains("Pinned source files"))
        #expect(try f.engine.projectJson() == before)
    }

    @Test func generatedContoursAreNotProofOfRecomputableInputs() async throws {
        let generating = try TerrainLineageNativeTests.Generated()
        let f = try MapCheckFixture(engine: generating.engine)
        let before = try f.engine.projectJson()
        let check = try await f.run("Can I rerun this analysis offline?", skill: skill)
        #expect(check.message.contains("Packaged elevation inputs verified"), "\(check.message)")
        #expect(check.message.contains("Generated features are stored"))
        #expect(check.toolCompletions.filter { $0.operationID == "terrain.vector_lineage.get" }.count == 3)
        #expect(try f.engine.projectJson() == before)
    }

    @Test func explicitAcquisitionIsNotAnAudit() {
        for request in [goal, "Will this project work without internet?", "Check offline coverage."] {
            #expect(SkillDiscovery.choose(request) == .playbook(skill))
        }
        for request in ["Download a basemap", "Pin these files", "Can I take this map offline? Download it."] {
            #expect(SkillDiscovery.choose(request) != .playbook(skill))
        }
    }
}
