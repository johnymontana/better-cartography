// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import FoundationModels

/// The agent's view of the layer list: every layer in drawing order, with its
/// kind, visibility and group. Wraps `Engine.listLayers()`; read-only, so it
/// records no undo step (ADR 0004).
struct ListLayersTool: Tool {
    let engine: Engine

    let name = "listLayers"
    let description = "List the map's layers in drawing order, with each layer's kind, visibility and group."

    @Generable
    struct Arguments {}

    @Generable
    struct Layer {
        @Guide(description: "The layer's name as shown in the layer list")
        var name: String
        @Guide(description: "vector, raster or group")
        var kind: String
        var visible: Bool
        @Guide(description: "The name of the group the layer is in; absent at the top level")
        var group: String?
    }

    @Generable
    struct LayerList {
        var layers: [Layer]
    }

    func call(arguments: Arguments) async throws -> LayerList {
        let summaries = engine.listLayers()
        let names = Dictionary(uniqueKeysWithValues: summaries.map { ($0.id, $0.name) })
        return LayerList(layers: summaries.map { layer in
            Layer(name: layer.name, kind: layer.kind, visible: layer.visible,
                  group: layer.parentId.flatMap { names[$0] })
        })
    }
}
