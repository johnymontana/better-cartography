// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// A single optional preference from the selected local model. No tools,
/// document text, prior transcript or ability to supply an identifier.
public enum MapFormatAdvisor {
    public static func suggest(_ brief: MapBriefRequest, profile: ModelProfile,
                               coordinator: ResourceCoordinator) async throws -> MapBriefRequest.Format {
        let limits = profile.runLimits ?? AgentRunLimits()
        guard limits.isValid, limits.reservedOutputTokens > 0, limits.activeSeconds > 0 else {
            throw ProviderError.contextExceeded
        }
        try Task.checkCancellation()
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        var reservation: Reservation?
        do {
            try Task.checkCancellation()
            guard lease.identity.reference == profile.text else { throw ProviderError.notLoaded }
            reservation = try await coordinator.reserve(.init(kind: .kvCache(.text), bytes: limits.kvCacheBytes,
                                                               priority: .userRequest, label: "Map format suggestion"))
            try Task.checkCancellation()
            let prompt = [brief.original, brief.purpose, brief.audience, brief.medium, brief.constraints]
                .map { String($0.prefix(320)) }.joined(separator: "\n")
            let request = GenerationRequest(
                instructions: "Recommend one file format for this cartographer’s request. PDF for a printed page, PNG for a screen image, SVG for editable vector drawing. Reply with only PDF, PNG or SVG.",
                prompt: Prompt(prompt), tools: [],
                options: GenerationOptions(maximumResponseTokens: min(8, limits.reservedOutputTokens)),
                contextBudget: ContextBudget(contextTokens: limits.contextTokens, reservedOutputTokens: limits.reservedOutputTokens))
            let generation = try await coordinator.generate(request, lease: lease)
            let timeout = Task {
                do { try await Task.sleep(for: .seconds(min(20, limits.activeSeconds))) }
                catch { return }
                generation.cancel()
            }
            defer { timeout.cancel() }
            let result = try await withTaskCancellationHandler {
                try await generation.result()
            } onCancel: {
                generation.cancel()
            }
            try Task.checkCancellation()
            let answer = result.text.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
            guard result.toolCallNames.isEmpty, let format = MapBriefRequest.Format(rawValue: answer) else {
                throw ProviderError.generationFailed("No supported format was suggested.")
            }
            if let reservation { await coordinator.release(reservation) }
            await coordinator.release(lease)
            return format
        } catch {
            if let reservation { await coordinator.release(reservation) }
            await coordinator.release(lease)
            throw error
        }
    }
}
