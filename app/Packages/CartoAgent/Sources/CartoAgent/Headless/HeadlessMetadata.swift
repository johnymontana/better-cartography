// Better Cartography — proprietary, see app/LICENSE.
import CryptoKit
import Darwin
import Foundation
import Metal

/// Reproducibility facts, independent of generated prose. Hardware always names
/// the actual host; forcing a smaller resource policy never changes its RAM.
public enum HeadlessMetadata {
    public static func make(configuration: HeadlessConfiguration, profile: ModelProfile,
                            actualModels: [ModelIdentity], limits: JSONValue,
                            executable: URL? = Bundle.main.executableURL,
                            catalog: ModelCatalog) throws -> JSONValue {
        let references = profile.references.map(\.reference)
        let entries = catalog.entries.filter { references.contains($0.reference) }
        var result: [String: JSONValue] = [
            "schema_version": .integer(1),
            "provider_kind": .string(configuration.providerKind),
            "capability_scope": .string(configuration.capabilityScope.name),
            "skill_guidance": .bool(configuration.skillGuidance),
            "configuration_sha256": .string(configuration.configurationSHA256),
            "qualification": .string(configuration.providerKind == "mock" ? "mock-only" : "unqualified-local-attempt"),
            "profile": try value(profile), "actual_models": try value(actualModels),
            "catalog_pins": try value(entries), "resource_policy": try value(configuration.resourceProfile),
            "limits": limits, "seed": .null, "cold_warm": .string("fresh-process; later turns may be warm"),
            "hardware": .object([
                "physical_memory_bytes": .integer(Int64(clamping: ProcessInfo.processInfo.physicalMemory)),
                "processor_count": .integer(Int64(ProcessInfo.processInfo.processorCount)),
                "operating_system": .string(ProcessInfo.processInfo.operatingSystemVersionString),
                "architecture": .string(architecture),
                "model": sysctlString("hw.model").map(JSONValue.string) ?? .null,
                "cpu_name": sysctlString("machdep.cpu.brand_string").map(JSONValue.string) ?? .null,
                "gpu_name": MTLCreateSystemDefaultDevice().map { .string($0.name) } ?? .null,
            ]),
            "sixteen_gb_reference_qualified": .bool(false),
        ]
        if let executable {
            result["runner_sha256"] = .string(try sha256(executable))
            let debugLibrary = executable.deletingLastPathComponent().appending(path: executable.lastPathComponent + ".debug.dylib")
            if FileManager.default.fileExists(atPath: debugLibrary.path) {
                result["runner_debug_library_sha256"] = .string(try sha256(debugLibrary))
            }
        }
        return .object(result)
    }

    private static var architecture: String {
        #if arch(arm64)
        "arm64"
        #elseif arch(x86_64)
        "x86_64"
        #else
        "unknown"
        #endif
    }

    /// Same read-only kernel facts as the existing provider probe, with a bound
    /// before allocation. Missing facts remain null rather than invented labels.
    private static func sysctlString(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0, size <= 4_096 else { return nil }
        var bytes = [UInt8](repeating: 0, count: size)
        let status = bytes.withUnsafeMutableBytes { sysctlbyname(name, $0.baseAddress, &size, nil, 0) }
        guard status == 0, size > 0, size <= bytes.count else { return nil }
        let contents = bytes.prefix(size).prefix { $0 != 0 }
        return String(bytes: contents, encoding: .utf8)
    }

    private static func value<T: Encodable>(_ value: T) throws -> JSONValue {
        let data = try ModelCatalog.encoder().encode(value)
        return try JSONDecoder().decode(JSONValue.self, from: data)
    }

    /// Bound physical scratch and total executable size before recording a hash.
    public static func sha256(_ url: URL) throws -> String {
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        var hash = SHA256(), count = 0
        while let data = try file.read(upToCount: 64 * 1_024), !data.isEmpty {
            count += data.count
            guard count <= 2 << 30 else { throw HeadlessMetadataError.executableTooLarge }
            hash.update(data: data)
        }
        return hash.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

public enum HeadlessMetadataError: Error, Sendable { case executableTooLarge }
