// swift-tools-version: 6.0
// Better Cartography — proprietary, see app/LICENSE.
// Native admission must be usable without the assistant and its model dependencies.
import PackageDescription

let package = Package(
    name: "CartoResources",
    platforms: [.macOS("27.0"), .iOS("27.0")],
    products: [
        .library(name: "CartoResources", targets: ["CartoResources"]),
    ],
    dependencies: [
        .package(path: "../CartoEngine"),
    ],
    targets: [
        .target(name: "CartoResources", dependencies: ["CartoEngine"]),
        .testTarget(name: "CartoResourcesTests", dependencies: ["CartoEngine", "CartoResources"]),
    ]
)
