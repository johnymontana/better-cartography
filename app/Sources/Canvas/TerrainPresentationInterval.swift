// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Rust samples request age somewhere inside a bracketed native FFI call.
/// CAMetalDrawable.presentedTime and the Swift bracket share the CA clock.
/// This gives bounds without assuming Rust Instant has the same epoch.
struct TerrainPresentationInterval: Equatable {
    let lowerSeconds: Double
    let upperSeconds: Double

    static func make(requestAgeNs: UInt64, before: Double, after: Double,
                     presented: Double) -> TerrainPresentationInterval? {
        guard before.isFinite, after.isFinite, presented.isFinite,
              after >= before, presented > 0, presented >= after else { return nil }
        let age = Double(requestAgeNs) / 1_000_000_000
        return Self(lowerSeconds: age + presented - after,
                    upperSeconds: age + presented - before)
    }
}
