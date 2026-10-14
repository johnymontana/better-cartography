// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Who is waiting: lower raw values win. Visible UI (the canvas, a preview the user is
/// looking at) first, then work the user asked for, then background agent work. User
/// cancellation is not a priority: it is never scheduled, it is immediate
/// (`ResourceCoordinator.cancel(_:)`, `EngineJobBridge.cancel(jobID:)`).
public enum WorkPriority: Int, Comparable, Codable, Sendable {
    case visibleUI = 0, userRequest = 1, background = 2

    /// True when `self` is at least as important as `other`.
    public func outranksOrEquals(_ other: WorkPriority) -> Bool { rawValue <= other.rawValue }

    public static func < (lhs: WorkPriority, rhs: WorkPriority) -> Bool { lhs.rawValue < rhs.rawValue }
}

/// What a declared reservation is for.
public enum ResourceKind: Codable, Sendable, Equatable {
    /// Reserved by the coordinator itself when it loads a model (`ModelIdentity.weightsBytes`).
    case modelWeights(ModelRole)
    case kvCache(ModelRole)
    case preview, export, importData, terrainRender
}

/// A declared amount of memory for a piece of work. The coordinator never measures:
/// callers declare, the coordinator keeps the sum within the profile's budgets.
public struct ReservationRequest: Sendable, Equatable {
    public var kind: ResourceKind
    public var bytes: Int64
    public var priority: WorkPriority
    public var label: String

    public init(kind: ResourceKind, bytes: Int64, priority: WorkPriority, label: String) {
        self.kind = kind
        self.bytes = bytes
        self.priority = priority
        self.label = label
    }
}

public struct Reservation: Sendable, Identifiable, Equatable {
    public let id: UUID
    public let request: ReservationRequest
    public let grantedAt: ContinuousClock.Instant

    public init(id: UUID = UUID(), request: ReservationRequest, grantedAt: ContinuousClock.Instant) {
        self.id = id
        self.request = request
        self.grantedAt = grantedAt
    }
}

/// A local recovery the user (or #329 on the user's behalf) may choose. None is applied
/// automatically: the coordinator acts only in `resolve(_:choice:)`. There is no cloud or
/// network choice.
public enum RecoveryChoice: Sendable, Equatable {
    /// Try again (after pressure, also reload the models pressure unloaded).
    case retry
    case cancelBackgroundWork
    case unloadModel(ModelRole)
    case waitForJob(jobID: String)
    case waitForGeneration(GenerationHandle.ID)
    /// Switch to another local model profile. The coordinator never changes the selected
    /// model profile itself: the caller applies it (the model manager's `setProfile`, #42) and
    /// registers the new providers.
    case useProfile(ModelProfile.ID)
}

/// Why the coordinator did not grant something, with the local choices that would let
/// it. Nothing changed because of the refusal, with one exception: an acquisition that
/// had to make room revokes the leases and cancels the generations of the model it
/// evicts (all less important than the request, each reported with
/// `.generationCancelled`) before waiting for them; if they do not end within the
/// profile's `schedulingResponse` it is refused with `.busy`, that cancellation stands
/// and the model stays resident with no lease. A model load admitted before a thermal
/// transition may finish afterward: its weights remain resident, but a background
/// acquisition is refused without a lease or generation. The model-loaded event still
/// reports that actual work; retry never silently changes the selected profile.
public struct ResourceRefusal: Error, Sendable, Equatable {
    public enum Reason: Sendable, Equatable {
        case pressure(MemoryPressureLevel)
        case thermal(ThermalStateLevel)
        case budgetExceeded(declared: Int64, requested: Int64, budget: Int64)
        case reservationLimit(limit: Int)
        case residentLimit(limit: Int)
        /// A model the request needs room from is in use at `holder` priority or above.
        case busy(holder: WorkPriority, role: ModelRole)
        case providerUnavailable(ProviderAvailability.UnavailableReason)
        case loadFailed(ProviderError)
        case jobRefused(String)
    }

    public var reason: Reason
    public var choices: [RecoveryChoice]

    public init(reason: Reason, choices: [RecoveryChoice]) {
        self.reason = reason
        self.choices = choices
    }
}

/// The same factual refusal reaches native chat and headless clients. Formatting
/// adds no policy decision, automatic recovery, model switch or fallback.
extension ResourceRefusal: LocalizedError {
    public var errorDescription: String? {
        switch reason {
        case .pressure(let level):
            "Local memory pressure is \(level). Let other local work finish, then retry, or explicitly choose a smaller profile."
        case .thermal(let level):
            "The Mac's thermal state is \(level). Retry after it cools."
        case .budgetExceeded(let declared, let requested, let budget):
            "Local work reserves \(ByteCountFormatter.string(fromByteCount: declared, countStyle: .memory)). This request needs \(ByteCountFormatter.string(fromByteCount: requested, countStyle: .memory)) more and cannot fit within the profile budget of \(ByteCountFormatter.string(fromByteCount: budget, countStyle: .memory)). Let other work finish, then retry or explicitly choose a smaller profile."
        case .reservationLimit(let limit):
            "Too many local resource reservations are active (limit \(limit)). Let other local work finish, then retry."
        case .residentLimit(let limit):
            "The resource profile permits \(limit) resident model(s). Let other local work finish, then retry."
        case .busy(_, let role):
            "The selected \(role.rawValue) model is in use by another run. Let that run finish, then retry; its work was preserved."
        case .providerUnavailable(let reason):
            switch reason {
            case .deviceNotEligible: "This Mac cannot run the selected system model. Explicitly choose an available local profile."
            case .appleIntelligenceNotEnabled: "Enable Apple Intelligence to use the selected system model, or explicitly choose another local profile."
            case .modelNotReady: "The selected system model is not ready. Retry when its local preparation finishes."
            case .assetsMissing(let repo, _): "Local model files for “\(repo)” are missing. Install them explicitly before retrying."
            case .assetsIncomplete(let repo, _): "Local model files for “\(repo)” are incomplete. Repair or reinstall them before retrying."
            case .unverified(let repo): "Local model files for “\(repo)” are not verified at the selected revision. Verify or reinstall them before retrying."
            case .unsupportedLocale: "The selected system model does not support this locale. Explicitly choose an available local profile."
            }
        case .loadFailed: "The selected local model could not load. Check its verified files and retry, or explicitly choose another local profile."
        case .jobRefused(let reason): reason
        }
    }
}

/// Why a model was unloaded or a generation cancelled.
public enum EvictionReason: Sendable, Equatable {
    /// Unloaded to make room for the other role (the 16 GB serialization, #499).
    case serializedForRole(ModelRole)
    case pressure(MemoryPressureLevel)
    case thermal(ThermalStateLevel)
    /// The user chose it (an unload or cancel-background-work recovery).
    case released
    /// Its files are being removed (the model manager's unload, #42).
    case removed
    /// Its role's provider was replaced (another model profile), or the resource
    /// profile changed.
    case profileChanged
}

/// Permission to use a loaded model at a priority. Weights stay resident after
/// `release` until evicted; a lease held at a priority keeps equal or lower priority
/// requests from evicting its model.
public struct ModelLease: Sendable, Identifiable, Equatable {
    public let id: UUID
    public let role: ModelRole
    public let identity: ModelIdentity
    public let priority: WorkPriority

    public init(id: UUID = UUID(), role: ModelRole, identity: ModelIdentity, priority: WorkPriority) {
        self.id = id
        self.role = role
        self.identity = identity
        self.priority = priority
    }
}

extension LoadProgress: Equatable {
    public static func == (lhs: LoadProgress, rhs: LoadProgress) -> Bool {
        lhs.stage == rhs.stage && lhs.fraction == rhs.fraction
    }
}
