// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The initial latency targets (#325's task 5), stored per profile for #509 to measure
/// against. They are data: nothing in the coordinator or its tests asserts them, and a
/// missed target needs an owner disposition, never a silent edit of these values.
public struct LatencyTargets: Codable, Sendable, Equatable {
    /// Visible run acknowledgment.
    public var acknowledgment: Duration
    /// Warm simple-edit completion, 95th percentile.
    public var warmSimpleEditP95: Duration
    /// How long inference scheduling may take to respond (excluding recorded
    /// noninterruptible calls). The coordinator also uses it as the bound on how long
    /// it waits for cancelled generations to end before it gives up on an eviction.
    public var schedulingResponse: Duration
    /// Warm runs #509 needs on an idle machine before a target counts as measured.
    public var minimumWarmRuns: Int

    public init(acknowledgment: Duration = .milliseconds(250), warmSimpleEditP95: Duration = .seconds(15),
                schedulingResponse: Duration = .seconds(1), minimumWarmRuns: Int = 10) {
        self.acknowledgment = acknowledgment
        self.warmSimpleEditP95 = warmSimpleEditP95
        self.schedulingResponse = schedulingResponse
        self.minimumWarmRuns = minimumWarmRuns
    }
}

/// A run's budgets. The runner (#329) reads them from the active profile and never
/// hard-codes them.
public struct RunBudgets: Codable, Sendable, Equatable {
    public var maxToolCalls: Int
    public var maxRepairs: Int
    public var maxCritiques: Int
    public var wallClock: Duration

    public init(maxToolCalls: Int = 20, maxRepairs: Int = 2, maxCritiques: Int = 3, wallClock: Duration = .seconds(120)) {
        self.maxToolCalls = maxToolCalls
        self.maxRepairs = maxRepairs
        self.maxCritiques = maxCritiques
        self.wallClock = wallClock
    }
}

/// A resource profile: what the coordinator may keep resident and declare, plus the
/// stored targets and run budgets. Three ship; #509 records measured values for named
/// hardware (stored through `ResourceProfileStore`), the built-in byte budgets below are
/// conservative starting points, not measurements.
public struct ResourceProfile: Codable, Sendable, Equatable, Identifiable {
    /// "memory-16gb", "memory-higher" or "memory-48gb".
    public var id: String
    /// The profile-selection key only (installed RAM at or below it picks this profile);
    /// never read as available memory.
    public var physicalMemoryUpperBound: Int64?
    /// Models resident at once: 1 on memory-16gb (text and vision serialized, #499), 2
    /// on memory-higher and memory-48gb.
    public var residentModelLimit: Int
    /// Declared model weights resident at once.
    public var weightsBudgetBytes: Int64
    /// Declared context/KV-cache reservations at once.
    public var kvCacheBudgetBytes: Int64
    /// Every declared reservation together (weights, KV cache, preview, export, import,
    /// terrain render).
    public var declaredBudgetBytes: Int64
    /// The engine's own terrain processing ledger (`process_terrain_budget`, 512 MiB).
    /// An additional native hard bound. The process host hook charges these same
    /// RAII allocation lifetimes to the shared declared budget, without changing
    /// this engine limit or treating declared bytes as measured driver/RSS use.
    public var engineTerrainLedgerBytes: Int64
    public var targets: LatencyTargets
    public var runBudgets: RunBudgets

    public init(id: String, physicalMemoryUpperBound: Int64?, residentModelLimit: Int, weightsBudgetBytes: Int64,
                kvCacheBudgetBytes: Int64, declaredBudgetBytes: Int64, engineTerrainLedgerBytes: Int64 = 512 << 20,
                targets: LatencyTargets = LatencyTargets(), runBudgets: RunBudgets = RunBudgets()) {
        self.id = id
        self.physicalMemoryUpperBound = physicalMemoryUpperBound
        self.residentModelLimit = residentModelLimit
        self.weightsBudgetBytes = weightsBudgetBytes
        self.kvCacheBudgetBytes = kvCacheBudgetBytes
        self.declaredBudgetBytes = declaredBudgetBytes
        self.engineTerrainLedgerBytes = engineTerrainLedgerBytes
        self.targets = targets
        self.runBudgets = runBudgets
    }

    static let gibibyte: Int64 = 1 << 30

    /// 16 GB Apple silicon, the intended baseline: one model resident (the #499 pair's
    /// ≈5.4 GB of weights does not stay resident together), so switching between text and
    /// vision unloads one before loading the other, with visible reload events.
    public static let sixteenGB = ResourceProfile(
        id: "memory-16gb", physicalMemoryUpperBound: 17_179_869_184, residentModelLimit: 1,
        weightsBudgetBytes: 4 * gibibyte, kvCacheBudgetBytes: 1 * gibibyte, declaredBudgetBytes: 6 * gibibyte)

    /// More than 16 GB and at most 36 GiB: text and vision may both stay resident. The
    /// #499 pair fits; the Qwen3-30B-A3B pair (#731: ≈16.0 GiB text + ≈2.9 GiB vision
    /// + a 3.5 GiB KV reservation) does not, and is refused with `budgetExceeded`
    /// rather than loaded onto a machine it would thrash.
    public static let higher = ResourceProfile(
        id: "memory-higher", physicalMemoryUpperBound: 36 * gibibyte, residentModelLimit: 2,
        weightsBudgetBytes: 12 * gibibyte, kvCacheBudgetBytes: 4 * gibibyte, declaredBudgetBytes: 20 * gibibyte)

    /// More than 36 GiB (48 GB Macs and up): the Qwen3-30B-A3B pair (#731) stays
    /// resident together, with one 3.5 GiB KV reservation and export/preview work
    /// beside it inside the declared budget. Conservative starting points, not
    /// measurements; #509 records measured per-machine budgets.
    public static let fortyEightGB = ResourceProfile(
        id: "memory-48gb", physicalMemoryUpperBound: nil, residentModelLimit: 2,
        weightsBudgetBytes: 24 * gibibyte, kvCacheBudgetBytes: 4 * gibibyte, declaredBudgetBytes: 32 * gibibyte)

    public static let builtIn: [ResourceProfile] = [sixteenGB, higher, fortyEightGB]

    /// The built-in profile for this much installed memory: at or below 16 GiB is
    /// `sixteenGB`, at or below 36 GiB is `higher`, anything above is `fortyEightGB`.
    public static func select(physicalMemoryBytes: Int64) -> ResourceProfile {
        for profile in builtIn {
            if let bound = profile.physicalMemoryUpperBound, physicalMemoryBytes <= bound { return profile }
        }
        return fortyEightGB
    }

    /// The profile for this process: `-AgentResourceProfile <id>` (a built-in id, to
    /// probe the 16 GB policy on a bigger machine) or the one installed memory selects;
    /// a profile stored under the same id replaces the built-in values (#509's measured
    /// budgets). An unknown override id is ignored.
    public static func forProcess(physicalMemoryBytes: Int64 = Int64(clamping: ProcessInfo.processInfo.physicalMemory),
                                  override: String? = UserDefaults.standard.string(forKey: "AgentResourceProfile"),
                                  store: ResourceProfileStore? = nil) -> ResourceProfile {
        let selected = override.flatMap { id in builtIn.first { $0.id == id } } ?? select(physicalMemoryBytes: physicalMemoryBytes)
        if let stored = try? store?.load(), stored.id == selected.id { return stored }
        return selected
    }
}

/// The stored resource profile, `<Models>/resource-profile.json` beside the model
/// profile. App-wide state, written atomically like `ProfileStore`.
public struct ResourceProfileStore: Sendable {
    public let url: URL

    public init(url: URL) {
        self.url = url
    }

    /// `resource-profile.json` in the store's root, beside `profile.json`.
    public init(store: LocalModelStore) {
        self.init(url: store.rootDirectory.appending(path: "resource-profile.json"))
    }

    /// nil when none was stored.
    public func load() throws -> ResourceProfile? {
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        return try ModelCatalog.decoder().decode(ResourceProfile.self, from: Data(contentsOf: url))
    }

    public func save(_ profile: ResourceProfile) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try AtomicFile.write(ModelCatalog.encoder().encode(profile), to: url)
    }
}
