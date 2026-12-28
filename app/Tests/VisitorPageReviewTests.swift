// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation
import Testing

struct VisitorPageReviewTests {
    @Test func titleContentIsTheOnlyEditablePartOfAProofCheckpoint() throws {
        let project = #"{"revision":3,"pages":[{"id":"p","items":[{"name":"Map title","id":"t","kind":{"type":"text","content":"Grand Teton"}},{"name":"Sources","kind":{"type":"text","content":"GNIS"}}]}],"layers":["relief"]}"#
        let inputs = try #require(VisitorPageReview.proofInputs(project, pageID: "p"))
        let revised = project.replacingOccurrences(of: "Grand Teton", with: "Visitor guide")
            .replacingOccurrences(of: "3", with: "4")
        #expect(inputs == VisitorPageReview.proofInputs(revised, pageID: "p"))
        #expect(VisitorPageReview.proofInputs(revised, pageID: "other") == nil)
        for old in ["Map title", "Visitor guide", "GNIS", "relief"] {
            let edited = revised.replacingOccurrences(of: old, with: "")
            #expect(VisitorPageReview.proofInputs(edited, pageID: "p") != inputs)
        }
    }
}
