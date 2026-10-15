// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Darwin
import Foundation
import FoundationModels
import os

/// The model manager's explicit Measure action (#503): one real run of an installed,
/// verified model of the active profile on this Mac, through the app's one resource
/// coordinator, recording what it measured with the hardware and build it ran on. It
/// runs only when the user presses Measure, never on its own; nothing else registers a
/// provider with the coordinator yet (no chat UI, #45), so registering here displaces
/// no other work. Stages:
///
/// - cold load: the coordinator's load of the model after unloading it, from the
///   provider's `.loadingWeights` step to `.ready` (weights read and placed in memory;
///   the OS file cache may hold them from an earlier run);
/// - shader warm-up: `warmUp()`'s duration (one generated token through the session
///   path, which compiles the GPU shaders; #522: the task's whole duration, not GPU
///   compile time alone);
/// - warm reply: `GenerationResult.total` of one short request on the warm model.
///
/// Never loads a model `ModelManagement.providers()` does not report `.available` (an
/// `.unverified` snapshot is never loaded).
struct ModelTimingRunner: Sendable {
    let management: ModelManagement
    let store: LocalModelStore
    let coordinator: ResourceCoordinator

    func measure(entry: ModelCatalog.Entry) async throws -> MeasuredStageTimings {
        let statuses = await management.providers()
        guard let status = statuses.first(where: { $0.identity.reference.repo == entry.repo }) else {
            throw ModelManagerMessage(text: "\(entry.id) is not part of the selected profile. Select a profile that uses it, then measure it.")
        }
        guard status.availability == .available else {
            throw ModelManagerMessage(text: "\(entry.id) can’t be loaded (\(Self.describe(status.availability))). Nothing was measured.")
        }
        let role = status.role
        let reference = entry.reference
        let provider = MLXModelProvider(reference: reference, role: role, store: store, catalogEntry: entry)
        // Cold: whatever this process holds of it goes first.
        await coordinator.unload(reference: reference)
        await coordinator.register(provider, role: role)

        let marks = OSAllocatedUnfairLock<[LoadProgress.Stage: ContinuousClock.Instant]>(initialState: [:])
        let lease: ModelLease
        do {
            lease = try await coordinator.acquireModel(role: role, priority: .userRequest) { step in
                let now = ContinuousClock.now
                marks.withLock { if $0[step.stage] == nil { $0[step.stage] = now } }
            }
        } catch {
            throw ModelManagerMessage(text: "\(entry.id) did not load: \(Self.describe(error)). Nothing was measured.")
        }
        let loaded = ContinuousClock.now
        let stages = marks.withLock { $0 }
        guard let weightsStart = stages[.loadingWeights] else {
            await coordinator.release(lease)
            await coordinator.unload(reference: reference)
            throw ModelManagerMessage(text: "The load of \(entry.id) was not observed from its start, so nothing was recorded. Measure again.")
        }
        let coldLoad = Self.milliseconds((stages[.ready] ?? loaded) - weightsStart)

        var shader: Double?
        let shaderStart = ContinuousClock.now
        if (try? await provider.warmUp()) != nil {
            shader = Self.milliseconds(ContinuousClock.now - shaderStart)
        }

        var warm: Double?
        if let handle = try? await coordinator.generate(
            GenerationRequest(prompt: Prompt("Reply with OK."), options: GenerationOptions(maximumResponseTokens: 8)), lease: lease),
            let result = try? await handle.result() {
            warm = Self.milliseconds(result.total)
        }
        await coordinator.release(lease)
        await coordinator.unload(reference: reference)

        guard store.installRecord(repo: entry.repo, commit: entry.commit) != nil else {
            throw ModelManagerMessage(text: "\(entry.id) was removed or lost its verification while it was measured; nothing was recorded.")
        }
        let timings = MeasuredStageTimings(repo: entry.repo, commit: entry.commit, coldLoadMs: coldLoad,
                                           shaderCompileMs: shader, warmResponseMs: warm,
                                           host: Self.hostDetail(), appBuild: Self.appBuild)
        try store.writeMeasuredTimings(timings)
        return timings
    }

    // MARK: - Host

    static var appBuild: String {
        let bundle = Bundle.main
        let version = bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "-"
        let build = bundle.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "-"
        return "\(version) (\(build))"
    }

    /// The host facts the provider probe records (`ProviderProbe.hostDetail()`), built the
    /// same way: cpu, memoryBytes, os, app.
    static func hostDetail() -> [String: String] {
        let bundle = Bundle.main
        return ["cpu": sysctlString("machdep.cpu.brand_string") ?? "-",
                "memoryBytes": sysctlInt("hw.memsize").map(String.init) ?? "-",
                "os": ProcessInfo.processInfo.operatingSystemVersionString,
                "app": "\(bundle.bundleIdentifier ?? "-") \(appBuild)"]
    }

    /// "Apple M3 Max · 64 GB · Version 27.0.1 (Build …) · com.bettercartography.app 0.2.0 (2)".
    static func hostText(_ host: [String: String]) -> String {
        let memory = host["memoryBytes"].flatMap(Int64.init).map {
            ByteCountFormatter.string(fromByteCount: $0, countStyle: .memory)
        } ?? "-"
        return [host["cpu"] ?? "-", memory, host["os"] ?? "-", host["app"] ?? "-"].joined(separator: " · ")
    }

    static func sysctlString(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0 else { return nil }
        var buffer = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buffer, &size, nil, 0) == 0 else { return nil }
        return String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }

    static func sysctlInt(_ name: String) -> Int64? {
        var value: Int64 = 0
        var size = MemoryLayout<Int64>.size
        guard sysctlbyname(name, &value, &size, nil, 0) == 0 else { return nil }
        return value
    }

    static func milliseconds(_ duration: Duration) -> Double {
        let parts = duration.components
        return Double(parts.seconds) * 1000 + Double(parts.attoseconds) / 1e15
    }

    static func describe(_ availability: ProviderAvailability) -> String {
        switch availability {
        case .available: "available"
        case .busy: "a load is in progress"
        case .unavailable(let reason):
            switch reason {
            case .unverified: "its files are not verified; verify or reinstall it"
            case .assetsMissing, .assetsIncomplete: "its files are missing; install it"
            case .deviceNotEligible, .appleIntelligenceNotEnabled, .modelNotReady, .unsupportedLocale: "\(reason)"
            }
        }
    }

    static func describe(_ error: any Error) -> String {
        if let refusal = error as? ResourceRefusal { return "\(refusal.reason)" }
        return (error as? LocalizedError)?.errorDescription ?? String(describing: error)
    }
}
