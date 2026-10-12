// Untimed fixture utility only. Uses the accepted generated Engine binding.
import CartoEngine
import Foundation

@main struct Starter {
    static func main() throws {
        let args = CommandLine.arguments
        guard args.count == 3 else { throw NSError(domain: "Starter", code: 1,
            userInfo: [NSLocalizedDescriptionKey: "usage: Starter filtered-lake.gpkg new-package.bcarto"]) }
        guard !FileManager.default.fileExists(atPath: args[2]) else {
            throw NSError(domain: "Starter", code: 2,
                userInfo: [NSLocalizedDescriptionKey: "Refusing to replace an existing package"])
        }
        let engine = Engine()
        engine.newProject(name: "Alps styling starter")
        _ = try engine.setCrs(crs: "EPSG:2056")
        let lake = try engine.importVector(path: args[1], name: "Lake mask")
        try engine.setLayerVisibility(id: lake.id, visible: false)
        try engine.setViewExtent(extent: ViewExtent(
            minX: 2608116.6749807, minY: 1110477.39397941,
            maxX: 2612346.6749807, maxY: 1114767.39397941))
        try engine.savePackage(path: args[2])
        // Read the published package through a fresh shared session too.
        let reopened = Engine()
        try reopened.openPackage(path: args[2])
        let layers = reopened.listLayers()
        guard layers.count == 1, layers[0].name == "Lake mask" else {
            throw NSError(domain: "Starter", code: 3,
                userInfo: [NSLocalizedDescriptionKey: "Starter layer verification failed"])
        }
        print(try reopened.projectJson())
    }
}
