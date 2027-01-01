// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct EstimateReliabilityTests {
    private let goal = "Which vacancy estimates need a warning under our survey’s published reliability rule?"
    private let skill = "estimate-reliability"
    private let rule = "Survey guide 2024 | percentage points | 90 | 90 | >= 5"
    private let confirm = "Confirm survey rule"

    private func survey(edit: (String) -> String = { $0 }) throws -> (MapCheckFixture, String) {
        let source = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../../../../evals/skills/data/survey-reliability.geojson").standardized
        let f = try MapCheckFixture()
        let id = try f.layer("Survey", data: edit(String(contentsOf: source, encoding: .utf8)))
        try f.select([id])
        return (f, id)
    }

    @Test func reportsThePublishedRuleWithoutRetrievingSurveyRows() async throws {
        let (f, _) = try survey()
        let before = try f.engine.projectJson(), undo = f.engine.canUndo(), revision = f.engine.revision()
        let summary = try await f.run(goal, skill: skill, replies: [rule, confirm]) { question in
            if question.options.contains(confirm) {
                #expect(question.question.contains("Survey guide 2024") && question.question.contains("90%"))
                #expect(question.question.contains(">= 5.0 percentage points"))
            }
        }
        #expect(summary.stage == .completed, "\(summary.message)")
        for category in ["Suppressed", "Observed zero", "Invalid denominator", "Missing", "High uncertainty", "Reliable positive"] {
            #expect(summary.message.contains("\(category) · 1"), "\(summary.message)")
        }
        #expect(summary.message.contains("Unresolved · 0") && summary.message.contains("revision \(revision)"))
        #expect(summary.message.contains("Suggested key") && summary.message.contains("Survey guide 2024"))
        #expect(!summary.message.contains("93171821"))
        #expect(summary.toolCompletions.filter { $0.operationID == "table.filter.check" }.count == 7)
        let pages = summary.toolCompletions.filter { $0.operationID == "table.page.query" }
        #expect(pages.count == 7)
        for page in pages {
            #expect(page.arguments["offset"] == .integer(6) && page.arguments["limit"] == .integer(1))
            guard case .success(_, let payload, _) = page.outcome else { Issue.record("Missing total"); continue }
            #expect(payload["rows"] == .array([]))
            #expect(!payload.jsonText.contains("93171821") && !payload.jsonText.contains("do-not-disclose-this-row"))
        }
        #expect(!summary.toolCompletions.contains { $0.operationID.hasPrefix("style.") })
        #expect(try f.engine.projectJson() == before)
        #expect(f.engine.canUndo() == undo && f.engine.revision() == revision)
    }

    @Test func strictThresholdAndBothSidesUseTheConfirmedOperator() async throws {
        let (f, _) = try survey()
        for (op, high, reliable) in [("> 5", 0, 2), ("> 4.5", 1, 1), (">= 4", 2, 0)] {
            let answer = rule.replacingOccurrences(of: ">= 5", with: op)
            let summary = try await f.run(goal, skill: skill, replies: [answer, confirm])
            #expect(summary.message.contains("High uncertainty · \(high)"))
            #expect(summary.message.contains("Reliable positive · \(reliable)"))
        }
    }

    @Test func unconfirmedOrIncompatibleRulesNeverReadCounts() async throws {
        let (f, _) = try survey()
        let before = try f.engine.projectJson(), revision = f.engine.revision(), undo = f.engine.canUndo()
        for replies in [["Rule unavailable"], [rule, "Cancel"], ["Survey guide | points | 95 | 90 | > 5"],
                        ["Survey guide | points | 90 | 90 | > 5 OR true"], ["Survey | points | 90 | 90 | > NaN"]] {
            let summary = try await f.run(goal, skill: skill, replies: replies)
            #expect(summary.message.contains("unresolved") || summary.message.contains("Cancelled"))
            #expect(!summary.toolCompletions.contains { $0.operationID.hasPrefix("table.") })
        }
        #expect(try f.engine.projectJson() == before)
        #expect(f.engine.revision() == revision && f.engine.canUndo() == undo)
    }

    @Test func useExplicitFieldsAndSkipThematicProofForUnknownFlags() async throws {
        let (f, _) = try survey {
            $0.replacingOccurrences(of: "\"estimate\"", with: "\"value\"")
                .replacingOccurrences(of: "\"suppressed\":1", with: "\"suppressed\":2")
        }
        let fields = "value | moe | denominator | suppressed"
        let result = try await f.run(goal, skill: skill, replies: [fields, rule, confirm])
        #expect(result.message.contains("Unresolved · 1") && result.message.contains("Suppressed · 0"))
        #expect(!result.toolCompletions.contains { $0.operationID == "style.thematic.preview" })
        let bad = try await f.run(goal, skill: skill, replies: ["value | value | denominator | suppressed"])
        #expect(bad.message.contains("unresolved"))
    }

    @Test func releasedRecordsCanBeCheckedWithAnUnappliedStatusPreview() async throws {
        let (f, _) = try survey { $0.replacingOccurrences(of: "\"suppressed\":1", with: "\"suppressed\":0") }
        let before = try f.engine.projectJson()
        let result = try await f.run(goal, skill: skill, replies: [rule, confirm])
        #expect(result.message.contains("class preview confirms"), "\(result.message)")
        #expect(result.toolCompletions.filter { $0.operationID == "style.thematic.preview" }.count == 1)
        #expect(try f.engine.projectJson() == before)
    }

    @Test func revisionChangesAndSDKQueriesCannotExposeRecords() async throws {
        let (f, id) = try survey()
        let result = try await f.run(goal, skill: skill, replies: [rule, confirm]) { question in
            if question.options.contains(confirm) { try f.engine.setLayerVisibility(id: id, visible: false) }
        }
        #expect(result.stage == .failed && !result.toolCompletions.contains { $0.operationID == "table.page.query" })
        let bridge = try ToolBridge(invoker: f.engine, runID: UUID())
        _ = bridge.nextTurnTools(phase: .documentData, request: .init(text: goal))
        #expect(bridge.turn.mapCheck == .reliability)
        for operation in ["table.page.query", "agent.context.list", "style.thematic.preview", "style.thematic.apply"] {
            let row = try #require(bridge.catalog.manifest.row(id: operation))
            #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}") != nil)
        }
        // A color proof request never starts the reliability check. Discovery
        // scores style-labels and color-accessibility equally for this wording
        // and asks which is meant, so assert only this skill's own boundary.
        let proof = "Check whether these colors work in grayscale."
        #expect(MapCheck.route(proof) == nil)
        #expect(SkillDiscovery.choose(proof) != .playbook(skill))
    }
}
