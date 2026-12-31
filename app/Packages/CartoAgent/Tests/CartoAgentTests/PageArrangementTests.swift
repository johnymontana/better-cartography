// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct PageArrangementTests {
    @Test func existingAccessoriesAreReviewedWithoutSetupOrDirectWrites() throws {
        let request = RoutingRequest(text: "Fit this legend and locator on the visitor map without hiding the route")
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let initial = bridge.nextTurnTools(phase: .control, request: request).map(\.name)
        #expect(SkillDiscovery.choose(request.text) == .playbook("page-composition"))
        #expect(bridge.turn.requiresProposal && !bridge.turn.requiresPageSetup)
        for id in ["page_tree_list", "art_tree_list", "host_selection_get", "agent_proposal_begin"] {
            #expect(initial.contains(id))
        }
        #expect(!initial.contains("art_frame_set") && !initial.contains("art_node_set"))
        for op in ["art.frame.get", "page.legend.get", "page.scale_bar.get", "page.preflight.run"] {
            let tools = bridge.router.ranking.proposalTools(for: .output, request: .init(text: op), limit: 5)
            #expect(tools.contains { $0.row.id == op })
        }
        #expect(SkillDiscovery.choose("Move the legend and inset into clear space") == .playbook("page-composition"))
        #expect(SkillDiscovery.choose("Hide 'Fit the legend and inset'") != .playbook("page-composition"))
        #expect(SkillDiscovery.choose("Add a title, legend and kilometre scale") == .playbook("map-furniture"))
    }

    @Test func placementNeedsSeparateMeasuredFramesClearMarginsAndFreshPreflight() throws {
        var review = PageArrangement()
        func inspect(_ id: String, _ result: String) throws {
            review.note(id, result: try .parse(result), at: 9)
        }
        try inspect("host.selection.get", #"{"selected_art_ids":["main"],"active_page_id":"p","revision":9}"#)
        try inspect("page.tree.list", #"[{"id":"p","margins_pt":[20,20,20,20],"size_pt":[600,800]}]"#)
        try inspect("art.tree.list", """
        [{"page_id":"p","node":{"id":"main","kind":{"type":"frame"},"visible":true},"bounds_pt":[40,60,410,680]},
         {"page_id":"p","node":{"id":"inset","kind":{"type":"frame"},"visible":true,"locked":false,"transform":[1,0,0,1,320,120]},"bounds_pt":[320,120,440,240]},
         {"page_id":"p","node":{"id":"key","kind":{"type":"legend"},"visible":true,"locked":false,"transform":[1,0,0,1,100,150]},"bounds_pt":[100,150,200,350]},
         {"page_id":"p","node":{"id":"bar","kind":{"type":"scale_bar"},"visible":true},"bounds_pt":[40,710,200,750]}]
        """)
        for (id, scale, span) in [("main", 1000, 20), ("inset", 10000, 90)] {
            try inspect("art.frame.get", """
            {"page_id":"p","crs":"UTM","scale_denominator":\(scale),"rotation_deg":0,"extent":[0,0,\(span),\(span)],
             "node":{"id":"\(id)","name":"Map","kind":{"type":"frame","clip":true},"locked":false,"visible":true}}
            """)
        }
        try inspect("page.legend.get", #"{"node":{"id":"key"},"page_id":"p","frame_id":"main","entry_count":1,"overflow":[]}"#)
        try inspect("page.scale_bar.get", #"{"node":{"id":"bar"},"page_id":"p","frame_id":"main","crs":"UTM","ground_length_m":1000,"length_pt":80}"#)
        let placement = """
        {"steps":[{"operation":"art.node.set","arguments":{"art_id":"inset","transform":[1,0,0,1,430,60]}},
                  {"operation":"art.node.set","arguments":{"art_id":"key","transform":[1,0,0,1,430,200]}}]}
        """
        #expect(!review.permits(placement, at: 9))
        try inspect("page.preflight.run", #"{"request":{"scope":{"type":"document"}},"findings":[]}"#)
        #expect(review.permits(placement, at: 9))
        #expect(!review.permits(placement, at: 10))
        for edit in [("430", "350"), ("430", "500"), ("200", "120"), ("key", "main"), ("1,0,0,1", "2,0,0,2")] {
            #expect(!review.permits(placement.replacingOccurrences(of: edit.0, with: edit.1), at: 9))
        }
        try inspect("page.preflight.run", #"{"request":{"scope":{"type":"document"}},"findings":[{"code":"TXT-01"}]}"#)
        #expect(!review.permits(placement, at: 9))
        try inspect("page.preflight.run", #"{"request":{"scope":{"type":"document"}},"findings":[]}"#)
        try inspect("page.scale_bar.get", #"{"node":{"id":"bar"},"page_id":"p","frame_id":"inset","crs":"UTM","ground_length_m":1000,"length_pt":80}"#)
        #expect(!review.permits(placement, at: 9))
    }
}
