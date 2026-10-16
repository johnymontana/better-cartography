// swift-tools-version: 6.2
// Native design concept for Better Cartography. Not part of the app build.
import PackageDescription

let package = Package(
    name: "CartographyConcept",
    platforms: [.macOS(.v26)],
    targets: [
        .executableTarget(
            name: "CartographyConcept",
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .testTarget(name: "CartographyConceptTests", dependencies: ["CartographyConcept"])
    ]
)
