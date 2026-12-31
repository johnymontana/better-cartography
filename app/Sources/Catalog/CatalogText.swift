// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// The display rules every catalog surface follows (#52; #57's Source
/// section and #362's summaries reuse them). An unknown value is always
/// "Unknown · <reason>", never blank and never a reassuring number.
enum CatalogText {
    static func count(_ value: UInt64) -> String {
        value.formatted(.number.grouping(.automatic))
    }

    static func bytes(_ value: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: value), countStyle: .file)
    }

    /// `≈ <value>`, `≈ <value> · <reason>`, or `Unknown · <reason>`.
    static func estimate(_ estimate: CatalogEstimate, unit: (UInt64) -> String = count, suffix: String = "") -> String {
        guard let value = estimate.value else {
            return "Unknown · \(nonEmpty(estimate.reason) ?? "not given")"
        }
        let known = "≈ \(unit(value))\(suffix)"
        return nonEmpty(estimate.reason).map { "\(known) · \($0)" } ?? known
    }

    static func features(_ estimate: CatalogEstimate) -> String {
        Self.estimate(estimate, suffix: estimate.value == 1 ? " feature" : " features")
    }

    /// `1 tile · <reason>` (exact: a tile count is computed, not estimated).
    static func tiles(_ estimate: CatalogEstimate) -> String {
        guard let value = estimate.value else { return Self.estimate(estimate) }
        let known = "\(value.formatted(.number)) \(value == 1 ? "tile" : "tiles")"
        return nonEmpty(estimate.reason).map { "\(known) · \($0)" } ?? known
    }

    /// What a dataset delivers in the area: tiles for a tiled source,
    /// else features.
    static func inArea(_ estimates: CatalogEstimates) -> String {
        estimates.tiles.map(tiles) ?? features(estimates.features)
    }

    /// `checkedOn` is `.some(nil)` when the descriptor says the terms were
    /// not checked live, and `nil` when the caller does not know (a search
    /// hit carries no date), so nothing is claimed either way.
    static func licence(status: CatalogLicenceStatus, name: String?, checkedOn: String??) -> String {
        switch status {
        case .known:
            let base = nonEmpty(name) ?? "Licence known"
            if case .some(.none) = checkedOn { return "\(base) · not checked live" }
            return base
        case .check: return "Licence unknown · to check"
        case .varies: return "Licence varies"
        case .other(let word): return "Licence \(word)"
        }
    }

    static func licence(_ licence: CatalogLicence) -> String {
        Self.licence(status: licence.status, name: licence.name, checkedOn: .some(licence.checkedOn))
    }

    /// `<id> (pinned)`, then `not verified live` when no live check confirmed
    /// it; `No fixed release` when the data has none (#352), never a date.
    static func release(_ release: CatalogRelease) -> String {
        guard release.pinned else { return "No fixed release" }
        var text = "\(release.id) (pinned)"
        if release.verifiedOn == nil { text += " · not verified live" }
        return text
    }

    /// `z10 152.87 m · … · z15 4.78 m per pixel at the equator`: the finest
    /// six zooms of a tiled dataset (board 14's resolution row).
    static func resolutionByZoom(_ xyz: CatalogXyzTiles) -> String? {
        let levels = xyz.levels.sorted { $0.zoom < $1.zoom }.suffix(6)
        guard !levels.isEmpty else { return nil }
        let text = levels.map { "z\($0.zoom) \(String(format: "%.2f", $0.metresPerPixel)) m" }
        return text.joined(separator: " · ") + " per pixel at the equator"
    }

    static func credential(_ credential: CatalogCredentialRef) -> String {
        switch credential {
        case .none: "None · public source"
        case .required(let profile): "Requires a \(profile) connection profile · not connected"
        case .profile(let id): "Profile “\(id)” · key hidden"
        case .other(let kind): "Unknown credential (\(kind))"
        }
    }

    static func credentialNeed(_ need: CatalogCredentialNeed) -> String? {
        switch need {
        case .none: nil
        case .account: "Requires an account"
        case .apiKey: "Requires API key"
        case .other(let word): "Requires \(word)"
        }
    }

    static func degrees(_ value: Double) -> String {
        value.formatted(.number.precision(.fractionLength(0...4)))
    }

    /// `<W>…<E>, <S>…<N> · EPSG:4326 lon/lat`.
    static func bounds(_ b: CatalogGeographicBounds, crs: String = "EPSG:4326") -> String {
        "\(degrees(b.west))…\(degrees(b.east)), \(degrees(b.south))…\(degrees(b.north)) · \(crs) lon/lat"
    }

    /// The frozen area in full: `… · read in <source_crs> at revision <n>`.
    static func area(_ area: CatalogArea) -> String {
        "\(bounds(area.bounds, crs: area.crs)) · read in \(area.sourceCrs) at revision \(area.frozenAtRevision)"
    }

    static func coverage(_ coverage: CatalogCoverage) -> String {
        switch coverage {
        case .global: "Global"
        case .bounds(let b): bounds(b)
        case .described(let text): text
        case .other(let word): word
        }
    }

    static func comparison(_ dataset: CatalogDatasetDescriptor, area: CatalogGeographicBounds) -> String {
        var coverageLine = coverage(dataset.coverage)
        if case .bounds(let bounds) = dataset.coverage,
           bounds.west > area.west || bounds.east < area.east || bounds.south > area.south || bounds.north < area.north {
            coverageLine = "Limited coverage · " + coverageLine
        }
        let vintage = dataset.release.date ?? "Unknown release date"
        let detail = dataset.elevation?.nativeResolutionM.map { "\($0.formatted()) m" }
            ?? dataset.detail ?? "Unknown resolution"
        return [coverageLine, vintage, detail].joined(separator: " · ")
    }

    static func surface(_ surface: CatalogSurface) -> String {
        switch surface {
        case .dsm: "Surface model (DSM): includes buildings and trees"
        case .dtm: "Terrain model (DTM): bare earth"
        case .unknown: "Unknown surface"
        case .other(let word): word
        }
    }

    /// The result as a person reads it. With clip, `rule` says whether the
    /// features meeting the area are kept whole or cut to it (#778); a
    /// query envelope is never called clipping. A raster is cropped to the
    /// area's envelope whatever the rule, and is not editable features.
    static func result(_ result: String, clip: Bool, rule: CatalogAreaRule = .intersect,
                       raster: Bool = false) -> String {
        if result == "clipped_working_copy" {
            if raster {
                return clip ? "Cropped to the area's envelope, managed copy" : "Everything delivered, managed copy"
            }
            guard clip else { return "Everything delivered, editable working copy" }
            return rule == .clip ? "Clipped to the area, editable working copy"
                : "Intersecting features, editable working copy"
        }
        if result == "service_image" { return "Service image copy (not editable features)" }
        if result == "live_service_link" { return "Live service link (needs network)" }
        return result
    }

    /// `2026-10-18` as a medium date; the text itself when it is not one.
    static func date(_ text: String) -> String {
        let parser = DateFormatter()
        parser.locale = Locale(identifier: "en_US_POSIX"); parser.timeZone = TimeZone(identifier: "UTC")
        parser.dateFormat = "yyyy-MM-dd"
        guard let date = parser.date(from: text) else { return text }
        let out = DateFormatter()
        out.dateStyle = .medium; out.timeStyle = .none; out.timeZone = TimeZone(identifier: "UTC")
        return out.string(from: date)
    }

    static func matched(_ reasons: [CatalogMatchReason]) -> [String] {
        reasons.map { "Matched \(fieldTitle($0.field)): \($0.term)" }
    }

    static func fieldTitle(_ field: String) -> String {
        switch field {
        case "provider_name": "provider"
        default: field.replacingOccurrences(of: "_", with: " ")
        }
    }

    static func message(_ error: Error) -> String {
        if case let EngineError.Failed(message) = error { return message }
        if error is DecodingError { return "The engine's catalog reply could not be read: \(error)" }
        return error.localizedDescription
    }

    private static func nonEmpty(_ text: String?) -> String? {
        guard let text, !text.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
        return text
    }
}
