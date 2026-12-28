// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct PageTypographyTests {
    @Test func reservedForTitleComparisons() throws {
        let request = RoutingRequest(text: "Try two title treatments without moving the map")
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let names = bridge.nextTurnTools(phase: .control, request: request).map(\.name)
        #expect(names.contains("agent_proposal_begin") && names.contains("art_text_get"))
        #expect(!names.contains("art_text_set") && !names.contains("agent_proposal_apply"))
        for id in ["host.selection.get", "art.text_layout.get", "art.font_report.get", "page.preflight.run"] {
            let tools = bridge.router.ranking.proposalTools(for: .output, request: .init(text: id), limit: 5)
            #expect(tools.contains { $0.row.id == id })
        }
        let begin = try #require(bridge.catalog.tool(named: "agent_proposal_begin"))
        #expect(bridge.turn.collaborationRefusal(row: begin.row, argumentsJSON: "{}")?.tag == "denied")
        for text in ["Show me two type sizes for the selected title", "Compare page title styles"] {
            #expect(SkillDiscovery.choose(text) == .playbook("page-typography"))
            #expect(PhaseRouter.collaborationRoute(for: .init(text: text)) == .proposal)
        }
        for text in ["Try two title treatments. Show 30 pt and blue.", "Inspect the selected title",
                     "Hide 'Compare page title styles'", "Increase the town label size."] {
            #expect(SkillDiscovery.choose(text) != .playbook("page-typography"))
        }
    }

    @Test func bothVariantsMustUseTheSelectedInspectedTextAtOneRevision() throws {
        var review = PageTypography()
        func inspect(_ operation: String, _ result: String) throws {
            review.note(operation, arguments: #"{"art_id":"t"}"#, result: try .parse(result), at: 7)
        }
        let pair = """
        {"steps":[{"operation":"art.text.set","arguments":{"art_id":"t","font":{"size_pt":26}}}],
        "alternative_steps":[{"operation":"art.text.set","arguments":{"art_id":"t","font":{"size_pt":30}}}]}
        """
        try inspect("page.tree.list", #"[{"id":"p"}]"#)
        try inspect("host.selection.get", #"{"selected_art_ids":["t"],"active_page_id":"p"}"#)
        try inspect("art.tree.list", #"[{"page_id":"p","node":{"id":"t","name":"Header","kind":{"type":"text"},"visible":true,"locked":false}}]"#)
        try inspect("art.text.get", #"{"node":{"id":"t"}}"#)
        try inspect("art.font_report.get", #"{"truncated_fonts":0,"fonts":[{"missing_glyphs":0,"substituted":false}]}"#)
        try inspect("art.text_layout.get", #"{"overset":true,"substituted":false,"resolved_family":"Helvetica"}"#)
        #expect(!review.permits(pair, at: 7))
        try inspect("art.text_layout.get", #"{"overset":false,"substituted":false,"resolved_family":"Helvetica"}"#)
        #expect(review.permits(pair, at: 7))
        #expect(!review.permits(pair, at: 8))
        for change in [("30", "26"), ("art.text.set", "art.node.set"), ("size_pt", "tracking_pt"),
                       ("alternative_steps", "absent"), (#""font":"#, #""content":"Changed","font":"#)] {
            #expect(!review.permits(pair.replacingOccurrences(of: change.0, with: change.1), at: 7))
        }
        try inspect("host.selection.get", #"{"selected_art_ids":["caption"],"active_page_id":"p"}"#)
        #expect(!review.permits(pair, at: 7))
        try inspect("host.selection.get", #"{"selected_art_ids":["t"],"active_page_id":"p"}"#)
        try inspect("art.font_report.get", #"{"truncated_fonts":0,"fonts":[{"missing_glyphs":1,"substituted":false}]}"#)
        #expect(!review.permits(pair, at: 7))
    }
}
