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
        .package(url: "https://github.com/ml-explore/mlx-swift-lm", exact: "3.32.3"),
        .package(url: "https://github.com/huggingface/swift-huggingface", from: "0.9.0"),
        .package(url: "https://github.com/huggingface/swift-transformers", from: "1.3.0"),
        // Already resolved transitively at 2.5.1 / 4588064a; the public literal
        // null value bridges Foundation NSNull without changing JSON semantics.
        .package(url: "https://github.com/huggingface/swift-jinja.git", exact: "2.5.1"),
    ],
    targets: [
        .target(
            name: "CartoAgent",
            dependencies: [
                .product(name: "CartoEngine", package: "CartoEngine"),
                .product(name: "MLXFoundationModels", package: "mlx-swift-lm"),
                .product(name: "MLXLLM", package: "mlx-swift-lm"),
                .product(name: "MLXVLM", package: "mlx-swift-lm"),
                .product(name: "MLXLMCommon", package: "mlx-swift-lm"),
                .product(name: "HuggingFace", package: "swift-huggingface"),
                .product(name: "Tokenizers", package: "swift-transformers"),
                .product(name: "Jinja", package: "swift-jinja"),
            ],
            resources: [.copy("Catalog/Resources")],
            // The conversation store (#324) uses the system SQLite library.
            linkerSettings: [.linkedLibrary("sqlite3")]
        ),
        .testTarget(
            name: "CartoAgentTests",
            dependencies: [
                "CartoAgent",
                .product(name: "MLXFoundationModels", package: "mlx-swift-lm"),
                .product(name: "Tokenizers", package: "swift-transformers"),
                .product(name: "Jinja", package: "swift-jinja"),
            ]
        ),
    ]
)
