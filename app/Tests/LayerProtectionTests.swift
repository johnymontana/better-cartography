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

    @Test func filteredTreeKeepsAncestorsAndTheActiveRename() {
        let layers = [layer("water", kind: "group", protected: true), layer("rivers", parent: "water"),
                      layer("ponds", parent: "water"), layer("lakes", locked: true)]
        let tree = LayerNode.tree(layers)
        let shown = LayerNode.matching(tree, query: "  RÏve  ", keeping: "lakes")
        #expect(shown.map(\.id) == ["water", "lakes"])
        #expect(shown.first?.children?.map(\.id) == ["rivers"])
        #expect(shown.first?.children?.first?.isAssistantProtected == true)
        #expect(shown.last?.isLocked == true)
        #expect(LayerNode.actionableIDs(shown) == ["rivers", "lakes"])
        #expect(!LayerNode.actionableIDs(shown).contains("water"))
        #expect(LayerNode.matching(tree, query: "water").first?.children?.count == 2)
        #expect(LayerNode.matching(tree, query: "absent").isEmpty)
        let renamed = LayerNode.matching(tree, query: "absent", keeping: "water")
        #expect(LayerNode.actionableIDs(renamed) == ["water", "rivers", "ponds"])
    }

    @Test func keyboardMoveUsesRealAdjacentSiblingsEvenWithAFilter() {
        let layers = [layer("water", kind: "group"), layer("rivers", parent: "water"),
                      layer("ponds", parent: "water"), layer("roads"), layer("buildings", locked: true)]
        #expect(LayerNode.neighbor(of: "rivers", in: layers, offset: 1) == "ponds")
        #expect(LayerNode.neighbor(of: "rivers", in: layers, offset: -1) == nil)
        #expect(LayerNode.neighbor(of: "ponds", in: layers, offset: 1) == nil)
        #expect(LayerNode.neighbor(of: "roads", in: layers, offset: -1) == "water")
        #expect(LayerNode.neighbor(of: "buildings", in: layers, offset: -1) == nil)
        #expect(LayerNode.neighbor(of: "missing", in: layers, offset: 1) == nil)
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
