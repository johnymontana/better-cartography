// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Testing

@MainActor
struct StudioSceneFeatureTests {
    @Test func aDraftRequiresAStableKeyAndKnownMetres() {
        var draft = SceneFeatureInput(source: "terrain", column: "ROWID", key: "123")
        #expect(draft.addition == nil)
        draft.column = "peak_id"
        draft.mode = "relative"
        for bad in ["", "1 ft", "inf", "nan", "100001"] {
            draft.metres = bad
            #expect(draft.addition == nil)
        }
        draft.metres = "15.5"
        #expect(draft.addition != nil)
        draft.mode = "bridge"
        #expect(draft.addition == nil)
    }
}
