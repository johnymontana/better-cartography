// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor
struct EffectsInspectorTests {
    private struct Identity: Decodable { let id: String }
    private struct Artwork: Decodable { let node: Identity }
    private struct Reader: Decodable { let schema_version: Int }

    @Test func layerAndArtworkTargetsPreserveEffectsAndRejectRetiredDrafts() throws {
        let engine = Engine()
        try engine.newProject(name: "Coast")
        let id = UUID().uuidString
        var project = try #require(JSONSerialization.jsonObject(with: Data(engine.projectJson().utf8)) as? [String: Any])
        project["layers"] = [["type": "group", "id": id, "name": "Land", "children": []] as [String: Any]]
        try engine.loadProjectJson(json: String(decoding: JSONSerialization.data(withJSONObject: project), as: UTF8.self))

        let decoder = JSONDecoder()
        let pageRecord = try engine.pageAdd(specJson: #"{"size_pt":[200,200]}"#)
        let page = try decoder.decode(Identity.self, from: Data(pageRecord.utf8))
        let rect = try engine.artAddRect(
            pageId: page.id, specJson: ##"{"name":"Shore","size_pt":[22,22],"at_pt":[10,10],"fill":"#416754"}"##)
        let art = try decoder.decode(Artwork.self, from: Data(rect.utf8))
        let targets: [EffectsTarget] = [.layer(id), .artwork(art.node.id)]
        let add = #"{"op":"add","spec":{"kind":"inner_glow","size_pt":8,"choke":0.35,"opacity":0.7,"blend":"multiply"}}"#
        let owner = engine.documentLifecycleControl()

        func submit(_ target: EffectsTarget, at revision: UInt64) throws -> Bool {
            let admission = try owner.beginNativeEdit()
            defer { admission.finish() }
            return try target.apply(add, engine: engine, revision: revision, admission: admission)
        }
        func readerVersion() throws -> Int {
            try decoder.decode(Reader.self, from: Data(engine.projectJson().utf8)).schema_version
        }

        for target in targets {
            #expect(try target.read(engine).effects.isEmpty)
            let revision = engine.revision()
            #expect(try submit(target, at: revision))
            let row = try #require(target.read(engine).effects.first)
            #expect(row.enabled && row.kind.type == "inner_glow")
            #expect(row.kind.size_pt == 8 && row.kind.choke == 0.35)
            #expect(row.kind.opacity == 0.7 && row.kind.blend == "multiply")
            #expect(try readerVersion() == 11)
            let changed = engine.revision()
            #expect(throws: (any Error).self) { try submit(target, at: revision) }
            #expect(engine.revision() == changed)
            _ = try engine.undo()
            #expect(try target.read(engine).effects.isEmpty)
            #expect(try readerVersion() == 6)
        }

        let revision = engine.revision()
        let admission = try owner.beginNativeEdit()
        defer { admission.finish() }
        owner.invalidate()
        for target in targets {
            #expect(throws: (any Error).self) {
                try target.apply(add, engine: engine, revision: revision, admission: admission)
            }
        }
        #expect(engine.revision() == revision)
    }
}
