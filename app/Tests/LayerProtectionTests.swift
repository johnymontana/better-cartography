// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Testing

/// #508: protection from the assistant follows the layer tree like a lock, but it
/// is not a lock: the user's controls stay enabled. Display only; the engine decides.
@MainActor
struct LayerProtectionTests {
    private func layer(_ id: String, parent: String? = nil, kind: String = "vector",
                       locked: Bool = false, protected: Bool = false) -> LayerSummary {
        LayerSummary(attribution: nil, id: id, name: id.capitalized, kind: kind, visible: true,
                     depth: parent == nil ? 0 : 1, parentId: parent, opacity: 1, blend: "normal",
                     locked: locked, assistantProtected: protected, minScale: nil, maxScale: nil, source: nil)
    }

    @Test func aProtectedGroupProtectsItsChildrenWithoutLockingThem() {
        let layers = [layer("water", kind: "group", protected: true), layer("rivers", parent: "water"),
                      layer("towns", locked: true), layer("lakes")]
        let nodes = LayerNode.tree(layers)
        let water = nodes[0]
        #expect(water.isAssistantProtected && !water.inProtectedGroup && !water.isLocked)
        let rivers = water.children?.first
        #expect(rivers?.isAssistantProtected == true && rivers?.inProtectedGroup == true)
        #expect(rivers?.isLocked == false, "protection is not a lock")
        #expect(nodes[1].isLocked && !nodes[1].isAssistantProtected, "a lock is not protection")
        #expect(!nodes[2].isAssistantProtected)

        let state = DocumentState()
        state.layers = layers
        #expect(state.isProtectedFromAssistant("water") && state.isProtectedFromAssistant("rivers"))
        #expect(!state.isLocked("rivers"))
        #expect(!state.isProtectedFromAssistant("towns") && state.isLocked("towns"))
        #expect(!state.isProtectedFromAssistant("lakes") && !state.isProtectedFromAssistant("missing"))
    }
}
