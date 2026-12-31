// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct MapDiagnosticsTests {
    private let skill = "map-diagnostics"
    private let goal = "Where did the rivers go?"

    @Test func diagnosticsKeepTheirOwnReviewAcrossPhaseChanges() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        _ = bridge.nextTurnTools(phase: .control, request: .init(text: goal))
        #expect(bridge.turn.mapCheck == .diagnostics && !bridge.turn.requiresProposal)
        _ = bridge.generationTools(phase: .output, request: .init(text: "Make it look better"))
        #expect(bridge.turn.mapCheck == .diagnostics && !bridge.turn.requiresProposal)
    }

    @Test func whyAndApprovalHaveDistinctEffects() async throws {
        let f = try MapCheckFixture()
        let id = try f.layer("Rivers")
        _ = try f.engine.setLayerScaleRange(id: id, minScale: 1, maxScale: 100)
        try f.select([id])
        let before = try f.engine.projectJson()
        let revision = f.engine.revision()
        let check = try await f.run(goal, skill: skill, replies: ["Keep unchanged"])
        #expect(check.stage == .completed && check.message.contains("maximum 1:100"), "\(check.message)")
        #expect(check.message.contains(id) && check.message.contains("640 × 480") && check.message.contains("unverified"))
        #expect(try f.engine.projectJson() == before)
        #expect(!check.toolCompletions.contains { $0.operationID == "layer.scale_range.set" })
        let applied = try await f.run(goal, skill: skill, replies: ["Extend visible range"])
        #expect(applied.stage == .completed && applied.message.contains("Undo"), "\(applied.message)")
        #expect(applied.toolCompletions.filter { $0.operationID == "layer.scale_range.set" }.count == 1)
        #expect(f.engine.revision() == revision + 1)
        let now = try #require(f.engine.listLayers().first)
        #expect(now.minScale == 1 && (now.maxScale ?? 0) > 100)
        _ = try f.engine.undo()
        #expect(f.engine.listLayers().first?.maxScale == 100)
    }

    @Test func hiddenAncestorAndOffscreenCoverageAreMeasured() async throws {
        let f = try MapCheckFixture()
        let id = try f.layer("Rivers")
        let group = try f.engine.groupLayers(ids: [id], name: "Hydrography")
        try f.engine.setLayerVisibility(id: group.id, visible: false)
        let revision = f.engine.revision()
        let hidden = try await f.run(goal, skill: skill)
        #expect(hidden.message.contains("Parent group Hydrography") && hidden.message.contains(group.id))
        #expect(f.engine.revision() == revision)
        try f.engine.setLayerVisibility(id: group.id, visible: true)
        try f.engine.setViewExtent(extent: .init(minX: -500_000, minY: -500_000, maxX: -400_000, maxY: -400_000))
        let before = try f.engine.projectJson()
        let away = try await f.run(goal, skill: skill)
        #expect(away.message.contains("No features intersect") && away.message.contains("Layer extent"))
        #expect(try f.engine.projectJson() == before)
    }

    @Test func renderWarningIsNotAttributedToAnUnverifiedView() async throws {
        let f = try MapCheckFixture()
        let id = try f.layer("Rivers")
        let style = #"{"generalize":false,"rules":[{"name":"Broken fill","symbol":{"layers":[{"type":"fill","color":{"sql":"no_such_preview_proof_column"}}]}}]}"#
        _ = try f.engine.setStyle(layerId: id, json: style)
        try f.invoke("render.png.render", .object(["width": .integer(32), "height": .integer(32)]))
        let revision = f.engine.revision()
        let result = try await f.run(goal, skill: skill)
        #expect(result.message.contains("Last render warnings") && result.message.contains("no_such_preview_proof_column"))
        #expect(result.message.contains("earlier view") && f.engine.revision() == revision)
    }

    @Test func duplicateLayerNamesRequireSelectionAndStaleScaleCannotBeApplied() async throws {
        let f = try MapCheckFixture()
        let id = try f.layer("Rivers")
        _ = try f.layer("Rivers")
        let dismissed = try await f.run(goal, skill: skill, replies: ["Cancel"]) {
            #expect($0.question == "Which layer disappeared?")
        }
        #expect(dismissed.message.contains("unchanged"))
        _ = try f.engine.setLayerScaleRange(id: id, minScale: 1, maxScale: 10)
        try f.select([id])
        let stale = try await f.run("Why is this layer missing?", skill: skill, replies: ["Extend visible range"]) { _ in
            try f.select([id], width: 800)
        }
        #expect(stale.stage == .failed)
        #expect(!stale.toolCompletions.contains { $0.operationID == "layer.scale_range.set" })
        let bridge = try ToolBridge(invoker: f.engine, runID: UUID())
        _ = bridge.nextTurnTools(phase: .documentData, request: .init(text: goal))
        for op in ["layer.scale_range.set", "view.extent.set", "layer.lock.set"] {
            let row = try #require(bridge.catalog.manifest.row(id: op))
            #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}") != nil)
        }
        #expect(SkillDiscovery.choose("Why is this town missing?") != .playbook(skill))
        #expect(SkillDiscovery.choose("Why are the river labels missing?") != .playbook(skill))
    }
}
