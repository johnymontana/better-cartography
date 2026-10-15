// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Testing
@testable import CartoAgent

@Suite struct EngineJobOutcomesTests {
    @Test func cancellingAndUnknownEffectsRemainDistinctFromCompletion() {
        for (state, expected) in [(JobState.cancelling, "cancelling"), (.unknownEffect, "unknown_effect"), (.completed, "completed")] {
            let record = JobRecord(id: "actual-job", kind: .export, operationId: "export.raster.run", idempotencyKey: nil,
                                   label: "Observed export", state: state, cancelRequested: state == .cancelling, progress: nil,
                                   outputs: [JobOutput(path: "/private/output.png", published: true), JobOutput(path: "/private/stage.png", published: false)],
                                   resultJson: nil, diagnostic: nil, recoveryDirectory: nil)
            let value = EngineJobOutcomeSource.observed(record)
            #expect(value.state == expected)
            #expect(value.outputs == ["/private/output.png"])
            #expect(value.capabilityID == "export.raster.run")
            #expect(value.recordedAt == nil)
        }
    }

    @Test func anAbsentActualJobCannotBecomeAnInventedTerminalAnswer() {
        let source = EngineJobOutcomeSource(engine: Engine())
        #expect(source.outcome(forJob: "missing-job") == nil)
    }
}
