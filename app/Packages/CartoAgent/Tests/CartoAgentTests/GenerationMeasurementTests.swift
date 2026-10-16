// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct GenerationMeasurementTests {
    @Test func completedStreamKeepsActualTimingAndSDKReportedUsage() async throws {
        let provider = Fixtures.textProvider([FakeTurn(steps: [.text("Done.")])])
        let handle = provider.generate(GenerationRequest(prompt: Prompt("Continue.")))
        let result = try await handle.result()
        let measured = try #require(handle.measurement)
        #expect(measured.generationID == handle.id)
        #expect(measured.terminal == .completed)
        #expect(measured.snapshotCount > 0)
        #expect(measured.firstVisibleOutputMilliseconds == result.firstVisibleOutput?.milliseconds)
        #expect(measured.totalMilliseconds >= result.total.milliseconds)
        #expect(measured.lastSDKUsage == result.usage)
        let decoded = try JSONDecoder().decode(GenerationMeasurement.self, from: JSONEncoder().encode(measured))
        #expect(decoded == measured)
    }

    @Test func missingSDKUsageStaysExplicitlyUnknown() async throws {
        // An explicit control with no reported counts; it estimates nothing.
        let handle = GenerationHandle.start { handle in
            handle.recordMeasurement(firstVisibleOutput: nil, total: .milliseconds(5),
                                     snapshotCount: 0, lastSDKUsage: nil)
            return GenerationResult(transcript: Transcript(entries: []), text: "", total: .milliseconds(5))
        }
        _ = try await handle.result()
        let measured = try #require(handle.measurement)
        #expect(measured.lastSDKUsage == nil)
        let json = try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(measured))
        #expect(json["last_sdk_usage"] == .null)
        #expect(json["first_visible_output_ms"] == .null)
    }

    @Test func toolBoundaryRetainsReportedPartialCountsBeforeTheFailedEvent() async throws {
        // This control supplies counts explicitly; it makes no real-model claim.
        let reported = GenerationUsage(inputTokens: 17, outputTokens: 4)
        let handle = GenerationHandle.start { handle in
            defer {
                handle.recordMeasurement(firstVisibleOutput: nil, total: .milliseconds(12),
                                         snapshotCount: 3, lastSDKUsage: reported)
            }
            throw ProviderError.generationFailed("runner.turn_boundary")
        }
        var atTerminal: GenerationMeasurement?
        for await event in handle.events {
            if case .failed = event { atTerminal = handle.measurement }
        }
        let measured = try #require(atTerminal)
        #expect(measured.terminal == .failed)
        #expect(measured.lastSDKUsage == reported)
        #expect(measured.snapshotCount == 3)
        #expect(measured.firstVisibleOutputMilliseconds == nil)
        #expect(measured.totalMilliseconds == 12)
        await #expect(throws: ProviderError.generationFailed("runner.turn_boundary")) { try await handle.result() }
        #expect(handle.measurement == measured)
    }

    @Test func cancelledStreamRetainsItsLastSnapshotAndOneImmutableTerminalMeasurement() async throws {
        let provider = Fixtures.textProvider([FakeTurn(steps: (0..<100).map { .text("word\($0) ") })],
                                             fragmentDelay: .milliseconds(5))
        let handle = provider.generate(GenerationRequest(prompt: Prompt("Continue.")))
        var atTerminal: GenerationMeasurement?
        var terminalEvents = 0
        for await event in handle.events {
            switch event {
            case .partialText: handle.cancel()
            case .canceled:
                terminalEvents += 1
                atTerminal = handle.measurement
            default: break
            }
        }
        let measured = try #require(atTerminal)
        #expect(terminalEvents == 1)
        #expect(measured.terminal == .cancelled)
        #expect(measured.snapshotCount > 0)
        #expect(measured.firstVisibleOutputMilliseconds != nil)
        #expect((measured.lastSDKUsage?.outputTokens ?? 0) > 0,
                "Retain the SDK's reported scripted counts; the provider identity remains mock")
        await #expect(throws: CancellationError.self) { try await handle.result() }
        #expect(handle.measurement == measured)
    }

    @Test func preflightRefusalHasNoSessionStreamMeasurement() async {
        let model = FakeLanguageModel(script: [], capabilities: [.guidedGeneration])
        let provider = FakeModelProvider(model: model, identity: Fixtures.textIdentity)
        let handle = provider.generate(GenerationRequest(prompt: Prompt("Count."), tools: [CountingTool()]))
        _ = await Fixtures.events(handle)
        #expect(handle.measurement == nil)
        #expect(model.turnsPlayed == 0)
    }
}
