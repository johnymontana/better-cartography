// swift-tools-version: 6.0
// Swift package wrapping the Rust engine. `scripts/build-engine.sh` writes the
// generated bindings into Sources/CartoEngine and the XCFramework next to this
// file; both are gitignored build products (Apache-2.0, like the engine).
// The macOS platform is the app's deployment target (AGENTS.md, Known
// constraints; scripts/check-deployment-target.sh). Keep the platforms on one
// line: that script reads it.
//
// iOS (engine spike): `scripts/build-engine-ios.sh` adds an iOS slice to the
// same XCFramework. The iOS settings below link only what every iOS build of
// the engine needs from the SDK: the frameworks Skia uses there and the SDK's
// sqlite3, z, iconv, xml2 and expat. The third-party native libraries (GDAL,
// PROJ, libtiff, GEOS, DuckDB with spatial) are NOT named here, because where
// they come from is a build decision, not a property of the package:
//   1. merged into the slice's libcarto_ffi.a, which is what
//      scripts/build-engine-ios.sh produces (the default; nothing to add), or
//   2. separate static archives in a prefix, which the consuming app links
//      (app/iOS/EngineSpike/Config/EngineSpike.xcconfig, CARTO_IOS_NATIVE_LDFLAGS;
//      a package cannot choose a per-SDK library directory).
// The macOS settings are the ones this package always had.
import PackageDescription

let package = Package(
    name: "CartoEngine",
    platforms: [.macOS("27.0"), .iOS("26.0")],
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
                // Every platform.
                .linkedLibrary("c++"),
                .linkedFramework("Metal"),
                .linkedFramework("CoreGraphics"),
                .linkedFramework("CoreText"),
                .linkedFramework("CoreFoundation"),
                .linkedFramework("Foundation"),
                // macOS: development links Homebrew's GDAL, PROJ, curl and libtiff.
                .linkedFramework("ApplicationServices", .when(platforms: [.macOS])),
                .unsafeFlags(["-L/opt/homebrew/lib"], .when(platforms: [.macOS])),
                .linkedLibrary("gdal", .when(platforms: [.macOS])),
                .linkedLibrary("proj", .when(platforms: [.macOS])),
                .linkedLibrary("curl", .when(platforms: [.macOS])),
                .linkedLibrary("tiff", .when(platforms: [.macOS])),
                // iOS: Skia's frameworks there, and the SDK libraries static
                // PROJ (sqlite3) and GDAL (z, iconv, xml2, expat) resolve against.
                .linkedFramework("UIKit", .when(platforms: [.iOS])),
                .linkedFramework("MobileCoreServices", .when(platforms: [.iOS])),
                .linkedFramework("ImageIO", .when(platforms: [.iOS])),
                .linkedLibrary("sqlite3", .when(platforms: [.iOS])),
                .linkedLibrary("z", .when(platforms: [.iOS])),
                .linkedLibrary("iconv", .when(platforms: [.iOS])),
                .linkedLibrary("xml2", .when(platforms: [.iOS])),
                .linkedLibrary("expat", .when(platforms: [.iOS])),
            ]
        ),
    ]
)
