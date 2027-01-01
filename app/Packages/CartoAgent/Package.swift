// swift-tools-version: 6.0
// The agent runtime (#41, docs/m3-readiness-review.md §3.5): local model providers,
// the model store reader, conversation handoff and the debug provider probe. The app
// and the headless runner (#331) depend on it. Proprietary, like the app (app/LICENSE).
//
// Local inference only (ADR 0004, amendment of 2026-10-13): no cloud provider package,
// and only Sources/CartoAgent/Install may import HuggingFace;
// scripts/check-agent-local-only.sh enforces both. The remote versions match
// app/project.yml so Xcode resolves one package graph. MLXHuggingFace is deliberately
// not a dependency: its macros make xcodebuild require -skipMacroValidation (ADR 0004
// addendum), so Install/ writes out the two adapters they generate.
import PackageDescription

let package = Package(
    name: "CartoAgent",
    platforms: [.macOS("27.0")],
    products: [
        .library(name: "CartoAgent", targets: ["CartoAgent"]),
    ],
    dependencies: [
        .package(path: "../CartoEngine"),
        .package(path: "../CartoResources"),
        .package(url: "https://github.com/ml-explore/mlx-swift-lm", exact: "3.32.3"),
        .package(url: "https://github.com/huggingface/swift-huggingface", from: "0.9.0"),
        .package(url: "https://github.com/huggingface/swift-transformers", from: "1.3.0"),
    ],
    targets: [
        .target(
            name: "CartoAgent",
            dependencies: [
                .product(name: "CartoEngine", package: "CartoEngine"),
                .product(name: "CartoResources", package: "CartoResources"),
                .product(name: "MLXFoundationModels", package: "mlx-swift-lm"),
                .product(name: "MLXLLM", package: "mlx-swift-lm"),
                .product(name: "MLXVLM", package: "mlx-swift-lm"),
                .product(name: "MLXLMCommon", package: "mlx-swift-lm"),
                .product(name: "HuggingFace", package: "swift-huggingface"),
                .product(name: "Tokenizers", package: "swift-transformers"),
            ],
            resources: [.copy("Catalog/Resources")],
            // The conversation store (#324) uses the system SQLite library.
            linkerSettings: [.linkedLibrary("sqlite3")]
        ),
        .testTarget(
            name: "CartoAgentTests",
            dependencies: [
                "CartoAgent",
                .product(name: "CartoResources", package: "CartoResources"),
                .product(name: "MLXFoundationModels", package: "mlx-swift-lm"),
            ]
        ),
    ]
)
