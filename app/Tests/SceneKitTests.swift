// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct SceneKitTests {
    @Test func geographicSharingIsSeparateAndNeverRestoresHeightImplicitly() {
        var options = SceneKitOptions.localOnly
        #expect(!options.geographic && !options.height && !options.camera && !options.annotations)
        #expect(!options.normals && !options.occlusion)
        #expect(options.locationDisclosure.contains("Public credits"))
        options.shareLocation(true)
        #expect(options.geographic && !options.height)
        options.height = true
        options.normals = true
        options.shareLocation(false)
        #expect(!options.geographic && !options.height && options.normals)
        options.shareLocation(true)
        #expect(!options.height)
    }

    @Test func changingAnyChoiceRevokesReview() {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let kit = SceneKitModel(inspector: doc.engine)
        let paths: [WritableKeyPath<SceneKitOptions, Bool>] = [
            \.normals, \.occlusion, \.camera, \.annotations, \.geographic, \.height
        ]
        for key in paths {
            kit.approval = SceneTransferApproval(fingerprint: "test", layers: [])
            kit.options[keyPath: key].toggle()
            #expect(kit.approval == nil)
        }
    }

    @Test func aClosedInspectorCannotShowALateResultOrPublish() async throws {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let kit = SceneKitModel(inspector: doc.engine)
        let missing = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        let check = try #require(kit.verify(missing))
        #expect(kit.waiting && kit.inspecting)
        #expect(kit.verify(missing) == nil)
        kit.close()
        await check.value
        #expect(!kit.waiting && kit.error == nil && kit.report == nil)
        kit.approval = SceneTransferApproval(fingerprint: "test", layers: [])
        #expect(kit.export(to: missing) == nil)
        #expect(!FileManager.default.fileExists(atPath: missing.path))
    }
}
