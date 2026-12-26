import Foundation
import Testing
@testable import CartoAgent

struct ProposalPresentationTests {
    @Test func bulkComparisonImagesStayOutOfModelContext() {
        let payload: JSONValue = .object(["record": .object(["operation_id": .string("proposal-1")]),
            "before_png_base64": .string(String(repeating: "A", count: 200_000)),
            "alternative_png_base64": .string(String(repeating: "C", count: 200_000)),
            "after_png_base64": .string(String(repeating: "B", count: 200_000)),
            "width": .number(640), "warnings": .array([.string("Actual warning")]), "other": .string("Preserved")])
        let actual = Outcome.success(revision: 4, result: payload, summary: "Proposal not applied")
        let shown = OutcomeRepresentation(operationID: "agent.proposal.preview", toolName: "agent_proposal_preview", outcome: actual)
        #expect(shown.outcome == actual)
        #expect(shown.text.contains("proposal-1"))
        #expect(shown.text.contains("Actual warning"))
        #expect(shown.text.contains("Preserved"))
        #expect(!shown.text.contains("before_png_base64"))
        #expect(!shown.text.contains("after_png_base64"))
        #expect(!shown.text.contains("alternative_png_base64"))
        #expect(shown.text.utf8.count < 2048)
        let failed = OutcomeRepresentation(operationID: "agent.proposal.preview", toolName: "agent_proposal_preview", outcome: .staleRevision(expected: 4, actual: 5))
        #expect(failed.text.contains("stale_revision"))
        #expect(failed.text.contains("actual: 5"))
    }
}
