import Testing

struct TerrainPresentationIntervalTests {
    @Test func preservesCrossClockBoundaryUncertainty() {
        let interval = TerrainPresentationInterval.make(requestAgeNs: 500_000_000,
            before: 10, after: 10.125, presented: 10.25)
        #expect(interval == TerrainPresentationInterval(lowerSeconds: 0.625, upperSeconds: 0.75))
    }
    @Test func absentBackwardAndNonfinitePresentationCannotQualify() {
        for presented in [0, -1, 9.0, Double.infinity, Double.nan] {
            #expect(TerrainPresentationInterval.make(requestAgeNs: 1,
                before: 10, after: 11, presented: presented) == nil)
        }
        #expect(TerrainPresentationInterval.make(requestAgeNs: 1,
            before: 12, after: 11, presented: 13) == nil)
    }
}
