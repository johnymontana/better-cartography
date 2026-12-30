// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

/// `RasterOptions`, compiled into this hostless bundle on its own (see
/// `project.yml`): the raster inspector's gamma scale, levels and bands.
struct RasterOptionsTests {
    @Test func gammaSliderIsLogarithmicWithOneInTheMiddle() {
        #expect(RasterOptions.gamma(atPosition: 0) == 0.2)
        #expect(RasterOptions.gamma(atPosition: 0.5) == 1)
        #expect(RasterOptions.gamma(atPosition: 1) == 5)
        #expect(RasterOptions.gamma(atPosition: 2) == 5)
        #expect(RasterOptions.gamma(atPosition: .nan) == 1)
        for gamma in [0.2, 0.5, 1, 2.2, 5] {
            let back = RasterOptions.gamma(atPosition: RasterOptions.position(ofGamma: gamma))
            #expect(abs(back - gamma) < 0.011, "\(gamma) → \(back)")
        }
        #expect(RasterOptions.position(ofGamma: 100) == 1)
        #expect(RasterOptions.position(ofGamma: -1) == 0.5)
    }

    @Test func gammaFieldIsClamped() {
        #expect(RasterOptions.clampedGamma(2.2) == 2.2)
        #expect(RasterOptions.clampedGamma(0) == 0.2)
        #expect(RasterOptions.clampedGamma(9) == 5)
        #expect(RasterOptions.clampedGamma(.infinity) == 1)
    }

    @Test func levelsKeepBlackBelowWhite() {
        #expect(RasterOptions.black(10.4, white: 255) == 10)
        #expect(RasterOptions.black(200, white: 100) == 99)
        #expect(RasterOptions.black(-5, white: 255) == 0)
        #expect(RasterOptions.white(240.6, black: 0) == 241)
        #expect(RasterOptions.white(50, black: 100) == 101)
        #expect(RasterOptions.white(4000, black: 0) == 4000)
    }

    @Test func bandsCoverTheCountAndTheStylesBands() {
        #expect(RasterOptions.bands(count: 3, including: [1, 2, 3]) == [1, 2, 3])
        #expect(RasterOptions.bands(count: 0, including: [2]) == [2])
        #expect(RasterOptions.bands(count: 0, including: []) == [1])
        #expect(RasterOptions.bands(count: 1, including: [4]) == [1, 4])
        #expect(RasterOptions.bands(count: 2, including: [.max, 2, 0]) == [0, 1, 2, .max])
        #expect(!RasterOptions.available(0, count: 1))
        #expect(!RasterOptions.available(4, count: 3))
        #expect(!RasterOptions.available(1, count: nil))
        #expect(RasterOptions.available(3, count: 3))
    }

    @Test func steppedStripsHoldEachColour() {
        #expect(RasterOptions.stripStops(colorCount: 3, stepped: false).map(\.location) == [0, 0.5, 1])
        let stepped = RasterOptions.stripStops(colorCount: 2, stepped: true)
        #expect(stepped.map(\.location) == [0, 0.5, 0.5, 1])
        #expect(stepped.map(\.index) == [0, 0, 1, 1])
        #expect(RasterOptions.stripStops(colorCount: 1, stepped: false).map(\.index) == [0, 0])
        #expect(RasterOptions.stripStops(colorCount: 0, stepped: true).isEmpty)
    }
}
