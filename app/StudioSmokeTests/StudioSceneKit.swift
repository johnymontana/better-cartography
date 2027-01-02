// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Exercise local-only and separately authorized geographic kits using
    /// the bundled USGS sample. Inspection runs against a blank document.
    @MainActor
    func checkSceneKit(_ sample: StudioSample, model: StudioSceneModel, scene: String, view: String) async throws {
        let (profile, lakes, rivers) = try prepareSampleModel(sample, model: model, scene: scene, view: view)
        let engine = sample.document.engine
        let revision = engine.revision()
        let source = SceneKitSource(model: model, scene: try XCTUnwrap(model.selected), profile: profile,
                                    revision: revision, owner: engine.documentLifecycleControl())
        XCTAssertTrue(source.current && source.water && source.routes)
        let blank = MapDocument()
        defer { blank.close() }
        var previous: SceneTransferApproval?
        var localModel: (digest: String, bounds: [Double])?
        let id = profile.profileId
        var invalid = SceneKitOptions.localOnly
        invalid.height = true
        XCTAssertThrowsError(try engine.validateSceneKit(sceneId: scene, profileId: id,
                                                         expectedRevision: revision, options: invalid))
        for geographic in [false, true] {
            let kit = SceneKitModel(source: source)
            let folder = sample.output.appending(path: geographic ? "Geographic Kit" : "Artist Kit",
                                                 directoryHint: .isDirectory)
            kit.options = SceneKitOptions(geographic: geographic, height: geographic, normals: true,
                                          occlusion: true, camera: true, annotations: true)
            let options = kit.options
            let checked = try engine.validateSceneKit(sceneId: scene, profileId: id,
                                                       expectedRevision: revision, options: options)
            XCTAssertEqual(checked.fingerprint, profile.fingerprint)
            let plan = try engine.sceneKitPlan(sceneId: scene, profileId: id, expectedRevision: revision, options: options)
            let approval = try sampleTransferApproval(plan, lakes: lakes, rivers: rivers)
            _ = try engine.checkSceneKitTransfer(sceneId: scene, profileId: id, expectedRevision: revision,
                                                  options: options, approval: approval)
            if let previous {
                let preview = SceneKitModel(source: source)
                preview.options = options
                try await capturePublishingSheet(SceneKitSheet(kit: preview), sample: sample,
                                                  filename: "studio-scene-kit-options.png")
                kit.approval = previous
                await kit.export(to: folder)?.value
                XCTAssertNotNil(kit.error, "Local-only approval must not authorize location disclosure.")
            } else {
                kit.approval = approval
                let pending = try XCTUnwrap(kit.export(to: folder))
                kit.stop()
                await pending.value
                XCTAssertFalse(kit.waiting || kit.stopping || kit.savedBeforeStop)
            }
            XCTAssertNil(kit.report)
            XCTAssertNil(kit.approval)
            XCTAssertFalse(FileManager.default.fileExists(atPath: folder.path))
            kit.approval = approval
            previous = approval
            await kit.export(to: folder)?.value
            let report = try XCTUnwrap(kit.report, kit.error ?? "Missing kit report")
            XCTAssertEqual(report.options, options)
            XCTAssertEqual(report.width, 768)
            XCTAssertEqual(report.height, 512)
            XCTAssertEqual(report.spacingM, 30)
            XCTAssertEqual(report.heightFactor, 1)
            XCTAssertEqual(report.vertices, 393_216)
            XCTAssertEqual(report.triangles, 783_874)
            XCTAssertEqual(report.routes, 1)
            XCTAssertTrue(report.water)
            XCTAssertFalse(report.omissions.isEmpty)
            var expected: Set<String> = ["manifest.json", "terrain.glb", "tint.png", "validity.png",
                "water.png", "routes.json", "normals.png", "occlusion.png", "annotations.json", "camera.json"]
            if geographic { expected.insert("height.tif") }
            XCTAssertEqual(Set(report.files.map(\.name)), expected)
            XCTAssertEqual(Set(try FileManager.default.contentsOfDirectory(atPath: folder.path)), expected)
            let manifest = try Data(contentsOf: folder.appending(path: "manifest.json"))
            let metadata = try XCTUnwrap(try JSONSerialization.jsonObject(with: manifest) as? [String: Any])
            XCTAssertEqual(metadata["geographic"] != nil, geographic)
            XCTAssertEqual(report.files.first { $0.name == "manifest.json" }?.sha256, report.manifestSha256)
            let terrain = try XCTUnwrap(report.files.first { $0.name == "terrain.glb" })
            let bounds = try cameraRelativeBounds(in: folder)
            if let localModel {
                // The registered kit uses the saved 3,005 m pivot. The local
                // kit uses the first sample instead, without moving the view.
                XCTAssertNotEqual(terrain.sha256, localModel.digest)
                for (a, b) in zip(bounds, localModel.bounds) {
                    XCTAssertEqual(a, b, accuracy: 0.001)
                }
            } else {
                localModel = (terrain.sha256, bounds)
            }
            let inspector = SceneKitModel(inspector: blank.engine)
            await inspector.verify(folder)?.value
            XCTAssertEqual(inspector.report, report, inspector.error ?? "Kit inspection mismatch")
            if geographic {
                try await capturePublishingSheet(SceneKitSheet(kit: inspector), sample: sample,
                                                  filename: "studio-scene-kit.png")
            } else {
                try await checkDamagedKit(folder, inspector: inspector)
            }
            XCTAssertEqual(engine.revision(), revision)
        }
        XCTAssertFalse(blank.isDocumentEdited)
    }

    private func cameraRelativeBounds(in folder: URL) throws -> [Double] {
        let camera = try Data(contentsOf: folder.appending(path: "camera.json"))
        let pose = try XCTUnwrap(try JSONSerialization.jsonObject(with: camera) as? [String: Any])
        let target = try XCTUnwrap(pose["target_xyz_m"] as? [Double])
        let glb = try Data(contentsOf: folder.appending(path: "terrain.glb"), options: .mappedIfSafe)
        guard glb.count >= 20 else { throw CocoaError(.fileReadCorruptFile) }
        let length = glb.withUnsafeBytes { UInt32(littleEndian: $0.loadUnaligned(fromByteOffset: 12, as: UInt32.self)) }
        guard Int(length) <= glb.count - 20 else { throw CocoaError(.fileReadCorruptFile) }
        let header = try JSONSerialization.jsonObject(with: glb[20..<(20 + Int(length))])
        let root = try XCTUnwrap(header as? [String: Any])
        let position = try XCTUnwrap((root["accessors"] as? [[String: Any]])?.first)
        return try ["min", "max"].flatMap { key -> [Double] in
            let point = try XCTUnwrap(position[key] as? [Double])
            guard target.count == 3, point.count == 3 else { throw CocoaError(.fileReadCorruptFile) }
            return zip(point, target).map { $0 - $1 }
        }
    }

    @MainActor
    private func checkDamagedKit(_ original: URL, inspector: SceneKitModel) async throws {
        let files = FileManager.default
        let copy = original.deletingLastPathComponent().appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try files.copyItem(at: original, to: copy)
        defer { try? files.removeItem(at: copy) }
        let mask = copy.appending(path: "validity.png")
        var bytes = try Data(contentsOf: mask)
        try files.removeItem(at: mask)
        await inspector.verify(copy)?.value
        XCTAssertNil(inspector.report)
        XCTAssertTrue(inspector.error?.contains("validity.png") == true, inspector.error ?? "Missing mask was accepted")
        let first = try XCTUnwrap(bytes.indices.first)
        bytes[first] ^= 1
        try bytes.write(to: mask, options: .withoutOverwriting)
        try files.setAttributes([.posixPermissions: 0o600], ofItemAtPath: mask.path)
        await inspector.verify(copy)?.value
        XCTAssertNil(inspector.report)
        XCTAssertTrue(inspector.error?.contains("validity.png") == true, inspector.error ?? "Changed mask was accepted")
    }
}
