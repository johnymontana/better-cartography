// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The raster inspector's arithmetic, apart from the view and the engine so
/// the hostless test bundle compiles it on its own (see `project.yml`): the
/// gamma slider's log scale, levels that keep black under white, and the
/// band numbers a popup offers.
enum RasterOptions {
    /// What the gamma slider spans; 1 (no change) sits in the middle.
    static let gammaRange: ClosedRange<Double> = 0.2...5

    /// The gamma at slider position `position` (0…1), on a log scale so 1
    /// is the middle: 0.2 · 25^position, to two decimals.
    static func gamma(atPosition position: Double) -> Double {
        let p = position.isFinite ? min(max(position, 0), 1) : 0.5
        let value = gammaRange.lowerBound * pow(gammaRange.upperBound / gammaRange.lowerBound, p)
        return (value * 100).rounded() / 100
    }

    /// The slider position (0…1) showing `gamma`; out of range is clamped.
    static func position(ofGamma gamma: Double) -> Double {
        guard gamma.isFinite, gamma > 0 else { return 0.5 }
        let p = log(gamma / gammaRange.lowerBound) / log(gammaRange.upperBound / gammaRange.lowerBound)
        return min(max(p, 0), 1)
    }

    /// A gamma typed into the field: positive, within the slider's range.
    static func clampedGamma(_ gamma: Double) -> Double {
        guard gamma.isFinite else { return 1 }
        return min(max(gamma, gammaRange.lowerBound), gammaRange.upperBound)
    }

    /// A new black point, whole, at least 0 and below `white`.
    static func black(_ value: Double, white: Double) -> Double {
        guard value.isFinite else { return 0 }
        return max(0, min(value.rounded(), white - 1))
    }

    /// A new white point, whole, above `black` (no upper limit: a 16-bit
    /// image's white is above 255).
    static func white(_ value: Double, black: Double) -> Double {
        guard value.isFinite else { return 255 }
        return max(value.rounded(), black + 1)
    }

    /// Retain a disabled item for a saved selection the new file lacks.
    /// Never allocate a menu up to an untrusted saved band number.
    static func bands(count: UInt32, including used: [UInt32]) -> [UInt32] {
        let present: [UInt32] = count == 0 ? [] : Array(1...count)
        let entries = Set(present).union(used)
        return entries.isEmpty ? [1] : entries.sorted()
    }

    static func available(_ band: UInt32, count: UInt32?) -> Bool {
        band > 0 && band <= (count ?? 0)
    }

    /// The colours a ramp strip shows: `colors` blended evenly, or as
    /// `colors.count` equal steps when `stepped`; as (location, index of the
    /// colour) pairs for a gradient's stops.
    static func stripStops(colorCount: Int, stepped: Bool) -> [(location: Double, index: Int)] {
        guard colorCount > 1 else { return colorCount == 1 ? [(0, 0), (1, 0)] : [] }
        if !stepped {
            return (0..<colorCount).map { (Double($0) / Double(colorCount - 1), $0) }
        }
        return (0..<colorCount).flatMap { i -> [(location: Double, index: Int)] in
            let width = 1 / Double(colorCount)
            return [(Double(i) * width, i), (Double(i + 1) * width, i)]
        }
    }

    /// The raster formats File › Import Data… offers, by extension, beside
    /// the vector ones; a PNG or JPEG needs a world file beside it.
    static let rasterExtensions = ["tif", "tiff", "jp2", "img", "vrt", "nc", "asc", "png", "jpg", "jpeg"]
}
