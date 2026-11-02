// swift-tools-version: 6.0
// Swift package wrapping the Rust engine. `scripts/build-engine.sh` writes the
// generated bindings into Sources/CartoEngine and the XCFramework next to this
// file; both are gitignored build products (Apache-2.0, like the engine).
// The platform is the app's deployment target (AGENTS.md, Known constraints;
// scripts/check-deployment-target.sh).
import PackageDescription

let package = Package(
    name: "CartoEngine",
    platforms: [.macOS("27.0")],
    products: [
        .library(name: "CartoEngine", targets: ["CartoEngine"]),
    ],
    targets: [
        .binaryTarget(name: "CartoEngineFFI", path: "CartoEngineFFI.xcframework"),
        .target(
            name: "CartoEngine",
            dependencies: ["CartoEngineFFI"],
            path: "Sources/CartoEngine",
            linkerSettings: [
                .linkedLibrary("c++"),
                .linkedFramework("Metal"),
                .linkedFramework("CoreGraphics"),
                .linkedFramework("CoreText"),
                .linkedFramework("CoreFoundation"),
                .linkedFramework("Foundation"),
                .linkedFramework("ApplicationServices"),
                .unsafeFlags(["-L/opt/homebrew/lib"]),
                .linkedLibrary("gdal"),
                .linkedLibrary("geos_c"),
                .linkedLibrary("proj"),
                .linkedLibrary("curl"),
                .linkedLibrary("tiff"),
            ]
        ),
    ]
)
