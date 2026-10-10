// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

/// The projection picker's plain logic (`ProjectionParameters.swift`),
/// compiled into this hostless bundle on its own (see `project.yml`).
struct ProjectionParametersTests {
    @Test func laeaIsBuiltFromTheFields() {
        var params = ProjectionParameters()
        params.centreLatitude = "46.8"
        params.centreLongitude = " 8.23 "
        #expect(params.projString(for: .laea)
            == .success("+proj=laea +lat_0=46.8 +lon_0=8.23 +x_0=0 +y_0=0 +datum=WGS84 +units=m +no_defs"))
    }

    @Test func eachProjectionTakesItsOwnFields() throws {
        var params = ProjectionParameters()
        params.parallel1 = "30"
        params.parallel2 = "60.5"
        params.centreLatitude = "45"
        params.centreLongitude = "-100"
        params.falseEasting = "500000"
        params.falseNorthing = "-12.345"
        let aea = try params.projString(for: .aea).get()
        #expect(aea == "+proj=aea +lat_1=30 +lat_2=60.5 +lat_0=45 +lon_0=-100 +x_0=500000 +y_0=-12.35 "
            + "+datum=WGS84 +units=m +no_defs")
        #expect(try params.projString(for: .lcc).get().hasPrefix("+proj=lcc +lat_1=30 +lat_2=60.5 +lat_0=45"))
        #expect(try params.projString(for: .ortho).get().hasPrefix("+proj=ortho +lat_0=45 +lon_0=-100"))
        for projection in [CustomProjection.robin, .eqearth, .eqc] {
            let text = try params.projString(for: projection).get()
            #expect(text.hasPrefix("+proj=\(projection.rawValue) +lon_0=-100 +x_0=500000"))
            #expect(!text.contains("lat_"))
        }
    }

    @Test func badFieldsSayWhy() {
        var params = ProjectionParameters()
        params.centreLatitude = "north"
        #expect(params.projString(for: .laea)
            == .failure(ParameterError(message: "Centre latitude must be a number.")))
        // Robinson has no centre latitude, so it doesn't care.
        #expect((try? params.projString(for: .robin).get()) != nil)
        params.centreLatitude = "0"
        params.parallel2 = "95"
        #expect(params.projString(for: .aea)
            == .failure(ParameterError(message: "Standard parallel 2 must be from -90 to 90.")))
        params.parallel1 = "-30"
        params.parallel2 = "30"
        #expect(params.projString(for: .lcc)
            == .failure(ParameterError(message: "The standard parallels can’t be symmetric about the equator.")))
        params.parallel2 = "60"
        params.centreLongitude = "200"
        #expect(params.projString(for: .eqearth)
            == .failure(ParameterError(message: "Centre longitude must be from -180 to 180.")))
    }

    @Test func defaultsComeFromTheBoundsThenTheEngineSuggestions() {
        let europe = GeoBounds(west: -10, south: 35, east: 30, north: 71)
        let fromBounds = ProjectionParameters.defaults(suggestions: ["EPSG:3035"], bounds: europe)
        #expect(fromBounds.centreLatitude == "53")
        #expect(fromBounds.centreLongitude == "10")
        #expect(fromBounds.parallel1 == "41")
        #expect(fromBounds.parallel2 == "65")

        let suggested = ProjectionParameters.defaults(suggestions: [
            "+proj=laea +lat_0=52.5 +lon_0=9.75 +datum=WGS84 +units=m +no_defs",
            "+proj=aea +lat_1=40.12 +lat_2=64.88 +lat_0=52.5 +lon_0=9.75 +datum=WGS84 +units=m +no_defs",
        ], bounds: europe)
        #expect(suggested.centreLatitude == "52.5")
        #expect(suggested.centreLongitude == "9.75")
        #expect(suggested.parallel1 == "40.12")
        #expect(suggested.parallel2 == "64.88")

        let world = ProjectionParameters.defaults(suggestions: ["EPSG:8857"], bounds: nil)
        #expect(world.centreLatitude == "0" && world.centreLongitude == "0")
        // 1/6 and 5/6 of the world's latitudes, -60° and 60°, make no conic.
        #expect(world.parallel1 == "20" && world.parallel2 == "50")
        #expect((try? world.projString(for: .aea).get()) != nil)
    }

    @Test func parsesProjStrings() {
        #expect(ProjectionParameters.parseProj("+proj=laea +lat_0=46.8 +no_defs")
            == ["proj": "laea", "lat_0": "46.8", "no_defs": ""])
        #expect(ProjectionParameters.parseProj("EPSG:2056").isEmpty)
        #expect(ProjectionParameters.parseProj("PROJCS[\"x\"]").isEmpty)
    }

    @Test func formatsWithAtMostTwoDecimals() {
        #expect(ProjectionParameters.format(46.80) == "46.8")
        #expect(ProjectionParameters.format(-0.001) == "0")
        #expect(ProjectionParameters.format(2_600_000) == "2600000")
        #expect(ProjectionParameters.format(-12.345) == "-12.35")
    }

    @Test func viewExtentsInGeographicAndWebMercatorGiveBounds() throws {
        let geo = try #require(ProjectionGeometry.geoBounds(
            minX: 5.9, minY: 45.8, maxX: 10.5, maxY: 47.8, crs: "EPSG:4326"))
        #expect(geo == GeoBounds(west: 5.9, south: 45.8, east: 10.5, north: 47.8))
        // Web Mercator: x 1 000 000 m ≈ 8.98°, y 6 000 000 m ≈ 47.35°.
        let merc = try #require(ProjectionGeometry.geoBounds(
            minX: -1_000_000, minY: -6_000_000, maxX: 1_000_000, maxY: 6_000_000, crs: "epsg:3857"))
        #expect(abs(merc.east - 8.983) < 0.001)
        #expect(abs(merc.north - 47.354) < 0.001)
        #expect(abs(merc.south + merc.north) < 1e-9)
        // A view wider than the world clamps to its longitudes.
        let square = try #require(ProjectionGeometry.geoBounds(
            minX: -30_000_000, minY: -20_037_508, maxX: 30_000_000, maxY: 20_037_508, crs: "EPSG:3857"))
        #expect(square.west == -180 && square.east == 180)
        #expect(ProjectionGeometry.geoBounds(minX: 0, minY: 0, maxX: 1, maxY: 1, crs: "EPSG:2056") == nil)
    }

    @Test func recognisesAuthorityCodes() {
        #expect(ProjectionGeometry.isAuthorityCode("EPSG:2056"))
        #expect(ProjectionGeometry.isAuthorityCode("ESRI:54030"))
        #expect(!ProjectionGeometry.isAuthorityCode("+proj=laea +lat_0=0"))
        #expect(!ProjectionGeometry.isAuthorityCode("GEOGCRS[\"WGS 84\", ID[\"EPSG\",4326]]"))
        #expect(!ProjectionGeometry.isAuthorityCode("EPSG:"))
    }

    @Test func favouritesToggleAndPersist() throws {
        let suite = "ProjectionParametersTests.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        var favourites = ProjectionFavourites.load(from: defaults)
        #expect(favourites.crs.isEmpty)
        favourites.toggle("ESRI:54030")
        favourites.toggle("EPSG:2056")
        favourites.toggle("")
        favourites.save(to: defaults)
        #expect(defaults.stringArray(forKey: "projectionFavourites") == ["ESRI:54030", "EPSG:2056"])
        var next = ProjectionFavourites.load(from: defaults)
        #expect(next.contains("ESRI:54030"))
        next.toggle("ESRI:54030")
        #expect(next.crs == ["EPSG:2056"])
        #expect(ProjectionFavourites(["a", "b", "a", ""]).crs == ["a", "b"])
    }

    @Test func arrowsWalkTheListAndStopAtItsEnds() {
        let ids = ["s|1", "f|2", "r|3"]
        #expect(ProjectionListNavigation.move(from: nil, by: 1, in: ids) == "s|1")
        #expect(ProjectionListNavigation.move(from: nil, by: -1, in: ids) == "r|3")
        #expect(ProjectionListNavigation.move(from: "s|1", by: 1, in: ids) == "f|2")
        #expect(ProjectionListNavigation.move(from: "r|3", by: 1, in: ids) == "r|3")
        #expect(ProjectionListNavigation.move(from: "s|1", by: -1, in: ids) == "s|1")
        #expect(ProjectionListNavigation.move(from: "gone", by: 1, in: ids) == "s|1")
        #expect(ProjectionListNavigation.move(from: "s|1", by: 1, in: []) == nil)
    }
}
