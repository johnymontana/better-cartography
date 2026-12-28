// Extracted by generate-jobs.py with uniffi-bindgen 0.32.2.

public enum JobState: Equatable, Hashable {
    
    case queued
    case running
    /**
     * Cancel was acknowledged; teardown has not finished.
     */
    case cancelling
    case completed
    case failed
    case cancelled
    /**
     * The job's external effect cannot be proven absent.
     */
    case unknownEffect





}

#if compiler(>=6)
extension JobState: Sendable {}
#endif

public enum JobKind: Equatable, Hashable {
    
    case export
    case terrainRender
    case `import`
    /**
     * Contour/class generation, verification, pipeline runs and benchmarks.
     * Elevation-source imports remain `Import`; canvas rendering is `TerrainRender`.
     */
    case terrain
    case model





}

#if compiler(>=6)
extension JobKind: Sendable {}
#endif

public struct JobProgress: Equatable, Hashable {
    public var stage: String
    public var done: UInt64
    public var total: UInt64?

    // Default memberwise initializers are never public by default, so we
    // declare one manually.
    public init(stage: String, done: UInt64, total: UInt64?) {
        self.stage = stage
        self.done = done
        self.total = total
    }

    

    
}

#if compiler(>=6)
extension JobProgress: Sendable {}
#endif

public struct JobOutput: Equatable, Hashable {
    public var path: String
    public var published: Bool

    // Default memberwise initializers are never public by default, so we
    // declare one manually.
    public init(path: String, published: Bool) {
        self.path = path
        self.published = published
    }

    

    
}

#if compiler(>=6)
extension JobOutput: Sendable {}
#endif

public struct JobRecord: Equatable, Hashable {
    public var id: String
    public var kind: JobKind
    /**
     * The manifest row that started it (`export.raster.run`); `None` for a
     * canvas terrain render.
     */
    public var operationId: String?
    public var idempotencyKey: String?
    public var label: String
    public var state: JobState
    public var cancelRequested: Bool
    public var progress: JobProgress?
    public var outputs: [JobOutput]
    /**
     * The result value as JSON (an import's `{"layer_id": …}`).
     */
    public var resultJson: String?
    public var diagnostic: String?
    public var recoveryDirectory: String?

    // Default memberwise initializers are never public by default, so we
    // declare one manually.
    public init(id: String, kind: JobKind, 
        /**
         * The manifest row that started it (`export.raster.run`); `None` for a
         * canvas terrain render.
         */operationId: String?, idempotencyKey: String?, label: String, state: JobState, cancelRequested: Bool, progress: JobProgress?, outputs: [JobOutput], 
        /**
         * The result value as JSON (an import's `{"layer_id": …}`).
         */resultJson: String?, diagnostic: String?, recoveryDirectory: String?) {
        self.id = id
        self.kind = kind
        self.operationId = operationId
        self.idempotencyKey = idempotencyKey
        self.label = label
        self.state = state
        self.cancelRequested = cancelRequested
        self.progress = progress
        self.outputs = outputs
        self.resultJson = resultJson
        self.diagnostic = diagnostic
        self.recoveryDirectory = recoveryDirectory
    }

    

    
}

#if compiler(>=6)
extension JobRecord: Sendable {}
#endif
