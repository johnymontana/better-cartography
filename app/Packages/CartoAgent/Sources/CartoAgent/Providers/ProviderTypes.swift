// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

// Value types shared by every local provider (#41). Consumers: the tool layer
// (#502), the runner (#329), the coordinator (#325), the model manager (#42) and
// conversation storage (#324). Local inference only: there is no cloud kind.

/// Which runtime serves a model.
public enum ProviderKind: String, Codable, Sendable {
    /// Apple's on-device `SystemLanguageModel`.
    case system
    /// Installed open-weights model through `MLXLanguageModel`.
    case mlx
}

/// What a provider is used for in a conversation.
public enum ModelRole: String, Codable, Sendable {
    case text, vision
}

/// A model by repository and revision. #42 pins `revision` to a commit hash; until
/// then `nil` means the store's `refs/main`.
public struct ModelReference: Hashable, Codable, Sendable {
    public var kind: ProviderKind
    /// The Hugging Face repository id, or "apple.system.default" for the system model.
    public var repo: String
    public var revision: String?

    public init(kind: ProviderKind, repo: String, revision: String? = nil) {
        self.kind = kind
        self.repo = repo
        self.revision = revision
    }
}

/// What actually runs: the reference, the commit it resolved to and the runtime.
public struct ModelIdentity: Codable, Sendable, Equatable {
    public var reference: ModelReference
    public var resolvedCommit: String?
    /// "FoundationModels" or "mlx-swift-lm 3.32.3".
    public var runtime: String
    public var quantization: String?
    public var weightsBytes: Int64?

    public init(reference: ModelReference, resolvedCommit: String? = nil, runtime: String,
                quantization: String? = nil, weightsBytes: Int64? = nil) {
        self.reference = reference
        self.resolvedCommit = resolvedCommit
        self.runtime = runtime
        self.quantization = quantization
        self.weightsBytes = weightsBytes
    }
}

/// Runtime names recorded in `ModelIdentity.runtime`.
public enum ProviderRuntime {
    public static let foundationModels = "FoundationModels"
    /// Keep equal to the exact version in Package.swift and app/project.yml.
    public static let mlxSwiftLM = "mlx-swift-lm 3.32.3"
}

/// Capabilities a provider declares (or, in `MeasuredCapabilities`, showed).
public struct ProviderCapabilities: Codable, Sendable, Equatable {
    public var toolCalling: Bool
    public var guidedGeneration: Bool
    public var vision: Bool
    public var reasoning: Bool
    /// nil = not known.
    public var contextTokens: Int?
    public var maxOutputTokens: Int?
    /// nil = not measured in this process.
    public var streamsVisibleText: Bool?

    public init(toolCalling: Bool, guidedGeneration: Bool, vision: Bool, reasoning: Bool,
                contextTokens: Int? = nil, maxOutputTokens: Int? = nil, streamsVisibleText: Bool? = nil) {
        self.toolCalling = toolCalling
        self.guidedGeneration = guidedGeneration
        self.vision = vision
        self.reasoning = reasoning
        self.contextTokens = contextTokens
        self.maxOutputTokens = maxOutputTokens
        self.streamsVisibleText = streamsVisibleText
    }

    /// The flags of a Foundation Models capability set.
    public init(_ capabilities: LanguageModelCapabilities, contextTokens: Int? = nil, maxOutputTokens: Int? = nil) {
        self.init(toolCalling: capabilities.contains(.toolCalling),
                  guidedGeneration: capabilities.contains(.guidedGeneration),
                  vision: capabilities.contains(.vision),
                  reasoning: capabilities.contains(.reasoning),
                  contextTokens: contextTokens, maxOutputTokens: maxOutputTokens)
    }
}

/// Declared capabilities plus, only when the probe measured them in this process,
/// the measured ones. Production providers never fill `measured` from a fake or a
/// constant.
public struct CapabilityReport: Codable, Sendable {
    public var declared: ProviderCapabilities
    public var measured: MeasuredCapabilities?

    public init(declared: ProviderCapabilities, measured: MeasuredCapabilities? = nil) {
        self.declared = declared
        self.measured = measured
    }
}

/// What a real run showed.
public struct MeasuredCapabilities: Codable, Sendable {
    public var toolCallParsed: Bool
    public var structuredOutput: Bool
    public var imageAccepted: Bool?
    public var firstVisibleOutput: Duration?
    public var cancelLatency: Duration?
    public var transcriptRoundTrip: Bool?
    public var measuredAt: Date

    public init(toolCallParsed: Bool, structuredOutput: Bool, imageAccepted: Bool? = nil,
                firstVisibleOutput: Duration? = nil, cancelLatency: Duration? = nil,
                transcriptRoundTrip: Bool? = nil, measuredAt: Date = Date()) {
        self.toolCallParsed = toolCallParsed
        self.structuredOutput = structuredOutput
        self.imageAccepted = imageAccepted
        self.firstVisibleOutput = firstVisibleOutput
        self.cancelLatency = cancelLatency
        self.transcriptRoundTrip = transcriptRoundTrip
        self.measuredAt = measuredAt
    }
}

/// Whether a provider can serve a request now. Every unavailable reason is
/// actionable: a system precondition the user must change, or assets #42 installs.
public enum ProviderAvailability: Sendable, Equatable {
    case available
    /// A load is in flight.
    case busy
    case unavailable(UnavailableReason)

    public enum UnavailableReason: Sendable, Equatable {
        /// System path preconditions, shown to the user.
        case deviceNotEligible, appleIntelligenceNotEnabled, modelNotReady
        /// Installation belongs to #42; inference never downloads.
        case assetsMissing(repo: String, expectedPath: String)
        case assetsIncomplete(repo: String, missing: [String])
        /// The files are present at the catalog's pinned commit but carry no install
        /// record: never verified, or a re-verification found corrupt bytes (#42).
        /// The model-management facade's provider list (`model.provider.list`) reports
        /// it; reinstalling repairs it.
        case unverified(repo: String)
        case unsupportedLocale
    }
}

public enum ProviderError: Error, Sendable, Equatable {
    case notLoaded
    case assetsMissing(repo: String, expectedPath: String)
    case assetsIncomplete(repo: String, missing: [String])
    /// The request needs a capability the provider does not declare ("toolCalling",
    /// "guidedGeneration", "vision").
    case capabilityMismatch(required: String)
    case contextExceeded
    case generationInFlight
    case loadFailed(String)
    case generationFailed(String)
}

/// What to generate. A nil transcript starts a fresh session with `instructions`.
public struct GenerationRequest: Sendable {
    public var transcript: Transcript?
    public var instructions: String?
    /// May carry image attachments.
    public var prompt: Prompt
    public var tools: [any Tool]
    /// `maximumResponseTokens` and `toolCallingMode` pass through.
    public var options: GenerationOptions
    /// Structured output when non-nil.
    public var schema: GenerationSchema?
    /// When present, use the macOS 27 DynamicProfile session and its trusted runtime
    /// hooks. Tool routing still comes from the bridge's tools for this turn.
    public var profile: GenerationProfile?

    public init(transcript: Transcript? = nil, instructions: String? = nil, prompt: Prompt,
                tools: [any Tool] = [], options: GenerationOptions = GenerationOptions(),
                schema: GenerationSchema? = nil, profile: GenerationProfile? = nil) {
        self.transcript = transcript
        self.instructions = instructions
        self.prompt = prompt
        self.tools = tools
        self.options = options
        self.schema = schema
        self.profile = profile
    }
}

/// Visible progress of a generation; never reasoning text.
public enum GenerationStage: Sendable, Equatable {
    case waitingForFirstOutput
    case streaming
    case callingTool(name: String)
    case finishing
}

public enum GenerationEvent: Sendable {
    case started(GenerationHandle.ID, at: ContinuousClock.Instant)
    case progress(GenerationStage)
    /// The visible response so far (cumulative, not a delta).
    case partialText(String)
    case toolCalled(name: String)
    case completed(GenerationResult)
    case canceled(latency: Duration)
    case failed(ProviderError)
}

public struct GenerationResult: Sendable {
    /// The session's whole transcript after the turn.
    public var transcript: Transcript
    public var text: String
    public var structured: GeneratedContent?
    public var toolCallNames: [String]
    public var firstVisibleOutput: Duration?
    public var total: Duration
    public var usage: GenerationUsage?

    public init(transcript: Transcript, text: String, structured: GeneratedContent? = nil,
                toolCallNames: [String] = [], firstVisibleOutput: Duration? = nil,
                total: Duration, usage: GenerationUsage? = nil) {
        self.transcript = transcript
        self.text = text
        self.structured = structured
        self.toolCallNames = toolCallNames
        self.firstVisibleOutput = firstVisibleOutput
        self.total = total
        self.usage = usage
    }
}

/// Token counts as the executor reported them; nil where it reported none.
public struct GenerationUsage: Codable, Sendable, Equatable {
    public var inputTokens: Int?
    public var outputTokens: Int?
    /// Count only; reasoning text is never surfaced.
    public var reasoningTokens: Int?

    public init(inputTokens: Int? = nil, outputTokens: Int? = nil, reasoningTokens: Int? = nil) {
        self.inputTokens = inputTokens
        self.outputTokens = outputTokens
        self.reasoningTokens = reasoningTokens
    }
}

extension GenerationEvent {
    /// Scalar diagnostics from this handle's actual terminal event. SDK usage
    /// is the reported terminal result, not a verified sum of internal requests.
    /// No response, tool output, error or reasoning text enters this payload.
    func metricsPayload(generationID: GenerationHandle.ID, elapsed: Duration) -> BoundedJSON? {
        let status: String
        var usage: GenerationUsage?
        var total: Duration?
        var firstVisible: Duration?
        var cancellation: Duration?
        switch self {
        case .completed(let result):
            status = "completed"; usage = result.usage
            total = result.total; firstVisible = result.firstVisibleOutput
        case .failed: status = "failed"
        case .canceled(let latency): status = "cancelled"; cancellation = latency
        default: return nil
        }
        func tokens(_ value: Int?) -> JSONValue { value.map { .integer(Int64($0)) } ?? .null }
        func milliseconds(_ value: Duration?) -> JSONValue { value.map { .number($0.milliseconds) } ?? .null }
        return .bounded(JSONValue.object(["generation_metrics": .object([
            "generation_id": .string(generationID.rawValue.uuidString), "terminal_status": .string(status),
            "status_scope": .string("generation_handle"), "usage_scope": .string("terminal_sdk_result_not_run_total"),
            "usage_status": .string(usage == nil ? "unavailable" : "reported"),
            "input_tokens": tokens(usage?.inputTokens), "output_tokens": tokens(usage?.outputTokens),
            "reasoning_tokens": tokens(usage?.reasoningTokens),
            "observed_elapsed_ms": .number(elapsed.milliseconds), "sdk_total_ms": milliseconds(total),
            "sdk_first_visible_ms": milliseconds(firstVisible), "cancellation_latency_ms": milliseconds(cancellation),
        ])]).jsonText, limit: 1024)
    }
}

public struct LoadProgress: Sendable {
    public var stage: Stage
    public var fraction: Double?

    public enum Stage: String, Codable, Sendable {
        case resolvingAssets, loadingWeights, compilingShaders, ready
    }

    public init(stage: Stage, fraction: Double? = nil) {
        self.stage = stage
        self.fraction = fraction
    }
}

public enum ProviderLifecycleEvent: Sendable {
    case availabilityChanged(ProviderAvailability)
    case loading(LoadProgress)
    case loaded(ModelIdentity, in: Duration)
    case unloaded
    case error(ProviderError)
}
