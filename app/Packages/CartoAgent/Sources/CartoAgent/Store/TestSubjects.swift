// Better Cartography — proprietary, see app/LICENSE.

/// The #499 model disposition: test subjects for integration runs, not qualified
/// defaults. #42's catalog supersedes these constants.
public enum TestSubjects {
    /// Text and tool calling (non-thinking Instruct-2507).
    public static let text = ModelReference(kind: .mlx, repo: "mlx-community/Qwen3-4B-Instruct-2507-4bit")
    /// Vision.
    public static let vision = ModelReference(kind: .mlx, repo: "mlx-community/Qwen3-VL-4B-Instruct-4bit")
    /// Apple's on-device model.
    public static let system = ModelReference(kind: .system, repo: "apple.system.default")
    /// #499 experiment 2 only.
    public static let experimentalSmall = ModelReference(kind: .mlx, repo: "mlx-community/Qwen3.5-2B-4bit")
    /// The #4 spike's model, kept as a measured comparison only.
    public static let spikeComparison = ModelReference(kind: .mlx, repo: "mlx-community/Qwen3-4B-4bit")
}
