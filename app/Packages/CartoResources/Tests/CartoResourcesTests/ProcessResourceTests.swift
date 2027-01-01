// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CartoResources
import Foundation
import Testing

// This target runs in its own process. Admission is installed once, before
// the first Engine, with no application or assistant modules in this graph.
struct ProcessResourceTests {
    @Test func defaultProfilePreservesMacBudgets() {
        let profile = defaultProcessResources()
        #expect(profile.pictureCacheBytes == 512 << 20)
        #expect(profile.terrainLedgerBytes == 512 << 20)
        #expect(profile.terrainSubmissionBytes == 512 << 20)
        #expect(profile.placedImageCacheBytes == 512 << 20)
        #expect(profile.rasterWindowBytes == 256 << 20)
        #expect(profile.gdalCacheMb == 512)
        #expect(profile.skiaGpuCacheBytes == 128 << 20)
        #expect(profile.terrainExportBytes == 1 << 30)
        #expect(profile.duckdbMemoryBytes == nil)
        #expect(profile.duckdbThreads == nil)
        #expect(profile.processMemoryLimitBytes == nil)
        #expect(profile.workingCopyRoot == nil)
        #expect(profile.tempRoot == nil)
        #expect(profile.journalRoot == nil)
        #expect(profile.tileCacheRoot == nil)
    }

    @Test func standaloneAdmissionDrawsTetonsRelief() throws {
        let sample = try #require(ProcessInfo.processInfo.environment["CARTO_RESOURCE_TEST_SAMPLE"],
                                  "Run make app-test to prepare the Tetons sample.")
        let files = FileManager.default
        let root = files.temporaryDirectory.appending(path: UUID().uuidString)
        let working = root.appending(path: "working")
        let scratch = root.appending(path: "scratch")
        try files.createDirectory(at: working, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        try files.createDirectory(at: scratch, withIntermediateDirectories: false)
        var resources = defaultProcessResources()
        resources.workingCopyRoot = working.path
        resources.tempRoot = scratch.path
        try configureProcessResources(profile: resources)
        let profile = ResourceProfile(id: "native-test", physicalMemoryUpperBound: nil,
                                      residentModelLimit: 0, weightsBudgetBytes: 0, kvCacheBudgetBytes: 0,
                                      declaredBudgetBytes: 1 << 30)
        let source = NativeResourceBridge(profile: profile, pressure: FakeMemoryPressureSource(),
                                          thermal: FakeThermalStateSource())
        try installProcessNativeResources(admission: source)
        let engine = Engine()
        try engine.openPackage(path: sample)
        // Both the database and managed terrain must survive purging scratch.
        let copies = try files.contentsOfDirectory(at: working, includingPropertiesForKeys: nil)
        let assets = try #require(copies.first { $0.lastPathComponent.hasPrefix("carto-terrain-assets-") })
        let terrainFiles = try files.contentsOfDirectory(atPath: assets.appending(path: "assets/terrain").path)
        #expect(!terrainFiles.isEmpty)
        let package = try #require(copies.first { $0.lastPathComponent.hasPrefix("carto-package-read-") })
        #expect(files.fileExists(atPath: package.appending(path: "data.duckdb").path))
        let relief = try #require(engine.listLayers().first { $0.kind == "terrain" && $0.visible })
        let before = source.capacityEpoch(scopeId: 0)
        let terrain = try engine.renderMapPng(width: 256, height: 192, extent: nil)
        #expect(terrain.starts(with: [137, 80, 78, 71, 13, 10, 26, 10]))
        #expect(source.capacityEpoch(scopeId: 0) > before, "The engine must acquire and release native grants.")
        try engine.setLayerVisibility(id: relief.id, visible: false)
        let vectors = try engine.renderMapPng(width: 256, height: 192, extent: nil)
        #expect(terrain != vectors, "The terrain layer must contribute to the rendered image.")
    }
}
