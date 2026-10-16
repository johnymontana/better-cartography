// Better Cartography — proprietary, see app/LICENSE.
import Foundation

func modelJSON<T: Encodable>(_ value: T) throws -> JSONValue {
    let encoder = JSONEncoder()
    encoder.dateEncodingStrategy = .iso8601
    return try JSONDecoder().decode(JSONValue.self, from: encoder.encode(value))
}
func modelCatalogStatusJSON(_ status: ModelManagement.CatalogStatus) throws -> JSONValue {
    let state: JSONValue
    switch status.state {
    case .missing: state = .object(["state": .string("missing")])
    case .installing(let progress):
        state = .object([
            "state": .string("installing"), "bytes_done": .integer(progress.bytesDone),
            "bytes_total": .integer(progress.bytesTotal),
        ])
    case .installedUnverified(let model):
        state = .object([
            "state": .string("installed_unverified"), "commit": .string(model.commit),
            "files": .array(model.files.map(JSONValue.string)), "bytes": .integer(model.bytes),
        ])
    case .verified(let record): state = try .object(["state": .string("verified"), "record": modelJSON(record)])
    }
    return try .object(["entry": modelJSON(status.entry), "state": state])
}
func modelProviderJSON(_ provider: ModelManagement.ProviderStatus) throws -> JSONValue {
    var availability: [String: JSONValue]
    switch provider.availability {
    case .available: availability = ["state": .string("available")]
    case .busy: availability = ["state": .string("busy")]
    case .unavailable(let reason):
        availability = ["state": .string("unavailable")]
        switch reason {
        case .deviceNotEligible: availability["reason"] = .string("device_not_eligible")
        case .appleIntelligenceNotEnabled: availability["reason"] = .string("apple_intelligence_not_enabled")
        case .modelNotReady: availability["reason"] = .string("model_not_ready")
        case .unsupportedLocale: availability["reason"] = .string("unsupported_locale")
        case .assetsMissing(let repo, let path):
            availability.merge([
                "reason": .string("assets_missing"), "repo": .string(repo), "expected_path": .string(path),
            ]) { _, new in new }
        case .assetsIncomplete(let repo, let missing):
            availability.merge([
                "reason": .string("assets_incomplete"), "repo": .string(repo),
                "missing": .array(missing.map(JSONValue.string)),
            ]) { _, new in new }
        case .unverified(let repo):
            availability.merge(["reason": .string("unverified"), "repo": .string(repo)]) { _, new in new }
        }
    }
    return try .object([
        "role": modelJSON(provider.role), "identity": modelJSON(provider.identity),
        "availability": .object(availability), "report": modelJSON(provider.report),
    ])
}
func modelVerificationJSON(_ report: ModelManagement.VerificationReport) throws -> JSONValue {
    try .object([
        "entry_id": .string(report.entryID), "commit": .string(report.commit), "all_ok": .bool(report.allOK),
        "duration_ms": .number(report.durationMs),
        "files": .array(
            report.files.map {
                .object([
                    "path": .string($0.path), "ok": .bool($0.ok),
                    "actual_sha256": $0.actualSha256.map(JSONValue.string) ?? .null,
                ])
            }),
        "record": report.record.map { try modelJSON($0) } ?? .null,
    ])
}
