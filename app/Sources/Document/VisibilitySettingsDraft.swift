// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Presentation of one engine inspection. Only the four sightline fields
/// enter the mutation; the engine retains source identity and policy.
struct VisibilitySettingsDraft {
    private struct Inspection: Decodable {
        let documentRevision: UInt64
        let saved: Bool
        let calculationAvailable: Bool
        let regionEstimates: [RegionEstimate?]
        let settings: Settings
    }

    struct RegionEstimate: Decodable {
        enum Status: String, Decodable { case estimated, unrepresentable }
        struct Grid: Decodable {
            let width: UInt64
            let height: UInt64
            let observerWindow: [UInt64]
            let workingPayloadBytes: UInt64
            let stagingPayloadBytes: UInt64
            let exceedsWorkingLimit: Bool
            let exceedsStagingLimit: Bool
        }
        let status: Status
        let finalGrid: Grid?
        let previewGrid: Grid?
    }

    struct Settings: Decodable {
        struct Region: Decodable {
            let name: String
            let resolutionM: Double
            let elevation: Source?
        }
        struct ProcessingCRS: Decodable {
            let code: UInt32?
            let definition: String?
        }
        struct Datum: Decodable {
            let name: String?
        }
        struct Limits: Decodable {
            let maxWorkingBytes: UInt64
            let maxStagingBytes: UInt64
            let previewResolutionFactor: UInt32
        }
        struct Source: Decodable {
            let layerId: String
            let sha256: String
        }
        struct Scenario: Decodable {
            let id: String
            let claim: String
            let membership: Source?
        }
        let version: UInt32
        let revision: UInt64
        let verticalReference: Datum
        let horizontalUnit: String
        let verticalUnit: String
        let axisOrder: String
        let method: String
        let executedLibraryVersion: String?
        let scenarios: [Scenario]
        let limits: Limits
        let analysisId: String
        let processingCrs: ProcessingCRS
        let observerHeightM: Double?
        let targetHeightM: Double
        let maxDistanceM: Double
        let curvatureCoefficient: Double
        let regions: [Region]
        let sensitivityDistancesM: [Double]
        let posterMm: [Double]
    }

    let documentRevision: UInt64
    let saved: Bool
    let calculationAvailable: Bool
    let regionEstimates: [RegionEstimate?]
    let settings: Settings
    private let original: [String: Any]
    var observerHeight: String
    var targetHeight: String
    var maxDistance: String
    var curvature: String

    init(inspectionJSON: String) throws {
        let data = Data(inspectionJSON.utf8)
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let inspection = try decoder.decode(Inspection.self, from: data)
        guard inspection.settings.regions.count == inspection.regionEstimates.count,
              let envelope = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let original = envelope["settings"] as? [String: Any] else {
            throw CocoaError(.coderReadCorrupt)
        }
        self.original = original
        self.documentRevision = inspection.documentRevision
        self.saved = inspection.saved
        self.calculationAvailable = inspection.calculationAvailable
        self.regionEstimates = inspection.regionEstimates
        self.settings = inspection.settings
        observerHeight = settings.observerHeightM.map(Self.entryText) ?? ""
        targetHeight = Self.entryText(settings.targetHeightM)
        maxDistance = Self.entryText(settings.maxDistanceM)
        curvature = Self.entryText(settings.curvatureCoefficient)
    }

    static func byteCount(_ bytes: UInt64) -> String {
        guard let signed = Int64(exactly: bytes) else { return "\(bytes.formatted()) bytes" }
        return ByteCountFormatter.string(fromByteCount: signed, countStyle: .binary)
    }

    static func entryText(_ number: Double) -> String {
        let text = String(number)
        return text.hasSuffix(".0") ? String(text.dropLast(2)) : text
    }

    func editedJSON() throws -> String {
        func value(_ text: String, label: String) throws -> Double {
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            let decimal = Locale.current.decimalSeparator ?? "."
            let normalized = trimmed.replacingOccurrences(of: decimal, with: ".")
            guard let value = Double(normalized), value.isFinite else {
                throw EngineError.Failed(message: "Enter a finite number for \(label).")
            }
            return value
        }
        var result: [String: Any] = [:]
        if observerHeight.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            result["observer_height_m"] = NSNull()
        } else {
            result["observer_height_m"] = try value(observerHeight, label: "fallback observer height")
        }
        result["target_height_m"] = try value(targetHeight, label: "target height")
        result["max_distance_m"] = try value(maxDistance, label: "maximum sight distance")
        result["curvature_coefficient"] = try value(curvature, label: "curvature coefficient")
        return String(decoding: try JSONSerialization.data(withJSONObject: result), as: UTF8.self)
    }

    func formattedRecord() throws -> String {
        String(decoding: try JSONSerialization.data(withJSONObject: original,
                                                   options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]),
               as: UTF8.self)
    }
}
