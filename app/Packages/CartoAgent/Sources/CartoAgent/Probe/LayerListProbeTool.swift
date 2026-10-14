// Better Cartography — proprietary, see app/LICENSE.
// Debug builds only: used by `ProviderProbe` alone.
#if DEBUG
import CartoEngine
import FoundationModels

/// The probe's typed read: the layer list with ids. It replaces the #4 spike's
/// `ListLayersTool` (which dropped the ids) for integration evidence only; the
/// production tools are derived at runtime from the capability manifest (#502),
/// which retires this type. Read-only, so it records no undo step.
struct LayerListProbeTool: Tool {
    let engine: Engine

    let name = "listLayers"
    let description = "List the map's layers in drawing order, with each layer's id, name, kind, visibility and parent group id."

    @Generable
    struct Arguments {}

    @Generable
    struct Layer: Equatable {
        @Guide(description: "The layer's id, exactly as listed")
        var id: String
        @Guide(description: "The layer's name as shown in the layer list")
        var name: String
        @Guide(description: "vector, raster, terrain or group")
        var kind: String
        var visible: Bool
        @Guide(description: "The id of the group the layer is in; absent at the top level")
        var parentId: String?
    }

    @Generable
    struct LayerList: Equatable {
        var layers: [Layer]
    }

    static func layers(of engine: Engine) -> LayerList {
        LayerList(layers: engine.listLayers().map { layer in
            Layer(id: layer.id, name: layer.name, kind: layer.kind, visible: layer.visible, parentId: layer.parentId)
        })
    }

    func call(arguments: Arguments) async throws -> LayerList {
        Self.layers(of: engine)
    }
}
#endif
