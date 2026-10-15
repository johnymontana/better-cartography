// Better Cartography — proprietary, see app/LICENSE.
import FoundationModels

/// Public macOS 27 executor seam. The SDK keeps its fixed tools, batches and
/// repair/continuation behavior. Every actual request is admitted before the
/// underlying executor sees it; model/config/request/channel remain unchanged.
struct InputAdmittedLanguageModel<Base: LanguageModel>: LanguageModel {
    let base: Base
    let admit: @Sendable (LanguageModelExecutorGenerationRequest) async throws -> Void
    var capabilities: LanguageModelCapabilities { base.capabilities }
    var executorConfiguration: Base.Executor.Configuration { base.executorConfiguration }

    struct Executor: LanguageModelExecutor {
        typealias Model = InputAdmittedLanguageModel<Base>
        typealias Configuration = Base.Executor.Configuration
        let base: Base.Executor

        init(configuration: Configuration) throws {
            base = try Base.Executor(configuration: configuration)
        }

        func prewarm(model: Model, transcript: Transcript) {
            base.prewarm(model: model.base, transcript: transcript)
        }

        func respond(to request: LanguageModelExecutorGenerationRequest, model: Model,
                     streamingInto channel: LanguageModelExecutorGenerationChannel) async throws {
            try Task.checkCancellation()
            try await model.admit(request)
            try Task.checkCancellation()
            try await base.respond(to: request, model: model.base, streamingInto: channel)
        }
    }
}
