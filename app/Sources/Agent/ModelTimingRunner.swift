// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Darwin
import Foundation

/// The model manager's explicit Measure action (#503): one real run of an installed,
/// verified model of the active profile on this Mac, through the app's one resource
/// coordinator, recording what it measured with the hardware and build it ran on. It
/// runs only when the user presses Measure. It reuses the selected profile's provider
/// registration and runs both generations through coordinator tracking. Stages:
///
/// - cold load: the coordinator's load of the model after unloading it, from the
///   provider's `.loadingWeights` step to `.ready` (weights read and placed in memory;
///   the OS file cache may hold them from an earlier run);
/// - shader warm-up: one coordinator-tracked token through the session
///   path, which compiles the GPU shaders; #522: the task's whole duration, not GPU
///   compile time alone;
/// - warm reply: `GenerationResult.total` of one short request on the warm model.
///
/// `prepareSelectedProviders` verifies availability before registering the selected
/// profile; an unverified snapshot is never loaded.
struct ModelTimingRunner: Sendable {
    let management: ModelManagement
    let coordinator: ResourceCoordinator

    func measure(entry: ModelCatalog.Entry) async throws -> MeasuredStageTimings {
        let selected = try await management.prepareSelectedProviders(on: coordinator)
        guard let (role, _) = selected.references.first(where: { $0.reference == entry.reference }) else {
            throw ModelManagerMessage(text: "\(entry.id) is not part of the selected profile. Select a profile that uses it, then measure it.")
        }
        let measurement: ModelMeasurement
        do {
            measurement = try await coordinator.measureModel(role: role, reference: entry.reference)
        } catch {
            // A profile change during measurement owns the next registration.
            // Never restore a stale captured provider over that selection.
            _ = try? await management.prepareSelectedProviders(on: coordinator)
            throw ModelManagerMessage(text: "\(entry.id) was not measured: \(Self.describe(error)). Nothing was recorded.")
        }
        _ = try await management.prepareSelectedProviders(on: coordinator)
        let timings = MeasuredStageTimings(repo: entry.repo, commit: entry.commit,
                                           coldLoadMs: measurement.coldLoadMs,
                                           shaderCompileMs: measurement.shaderCompileMs,
                                           warmResponseMs: measurement.warmResponseMs,
                                           host: Self.hostDetail(), appBuild: Self.appBuild)
        try await management.recordMeasuredTimings(timings)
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

    static func describe(_ error: any Error) -> String {
        if let refusal = error as? ResourceRefusal { return "\(refusal.reason)" }
        return (error as? LocalizedError)?.errorDescription ?? String(describing: error)
    }
}
