// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization

/// Five narrow Swift-owned model operations. Rust normalizes and gates every
/// request, including wrappers. This adapter holds no ambient approval or path.
public final class ModelHostAdapter: Sendable {
    public static let operationIDs: Set<String> = [
        "model.catalog.list", "model.profile.get", "model.profile.set", "model.provider.list", "model.weights.verify",
    ]
    private struct Preparation: Decodable {
        let revision: UInt64?
        let request: JSONValue?
        let outcome: JSONValue
    }
    private struct Success: Encodable {
        let outcome = "success"
        let revision: UInt64
        let result: JSONValue
        let summary: String
    }
    private struct Original: Decodable, Sendable {
        let operation_id: String
        let arguments: JSONValue?
        let expected_revision: UInt64?
        let idempotency_key: String?
        let approval_id: String?
        func matches(_ other: Self) -> Bool {
            operation_id == other.operation_id && (arguments ?? .object([:])) == (other.arguments ?? .object([:]))
                && expected_revision == other.expected_revision && idempotency_key == other.idempotency_key
        }
    }
    private struct Entry: Sendable {
        let owner: UUID
        let original: Original
        var outcome: String?
    }
    private let completed = Mutex<[String: Entry]>([:])
    private let management: ModelManagement
    public init(management: ModelManagement) { self.management = management }

    /// Trusted runtime composition only. Headless inference receives this closed
    /// five-operation adapter, never the installer-capable management facade.
    public static func live(rootDirectory: URL, coordinator: ResourceCoordinator) throws -> ModelHostAdapter {
        let store = LocalModelStore(rootDirectory: rootDirectory)
        let management = try ModelManagement.live(store: store, unload: { await coordinator.unload(reference: $0) })
        return ModelHostAdapter(management: management)
    }

    static func accepts(_ request: JSONValue) -> Bool {
        let operation = request["operation_id"]?.stringValue
        let target = operation == "capability.registry.run" ? request["arguments"]?["id"]?.stringValue : operation
        return target.map(operationIDs.contains) ?? false
    }

    /// Called only in TurnContext's serial GCD action slot. The synchronous
    /// CapabilityInvoker boundary waits here, never on Swift's cooperative pool
    /// or MainActor; actor work and real jobs run outside this queue.
    func invoke(requestJSON: String, invoker: any NativeHostRunInvoker, owner: UUID) throws -> String {
        guard !invoker.isStopped else { return Outcome.cancelled(jobID: nil).jsonText }
        let parsed = try JSONValue.parse(requestJSON)
        let allowed: Set<String> = ["operation_id", "arguments", "expected_revision", "idempotency_key", "approval_id"]
        let validFields = parsed.objectValue.map { Set($0.keys).isSubset(of: allowed) } == true
        let original = validFields ? try? JSONDecoder().decode(Original.self, from: Data(requestJSON.utf8)) : nil
        if let original, let key = original.idempotency_key, let entry = completed.withLock({ $0[key] }) {
            guard entry.owner == owner, entry.original.matches(original) else {
                return Outcome.denied(reasonCode: "host.operation_key_mismatch", scope: "model").jsonText
            }
            return entry.outcome
                ?? Outcome.needsInput(
                    field: "model_operation_in_flight",
                    question: "This exact model operation is still running; wait for its actual outcome"
                ).jsonText
        }
        let preparation = try JSONDecoder().decode(
            Preparation.self, from: Data(try invoker.prepareNativeHostRequest(requestJSON: requestJSON).utf8))
        let outcome = preparation.outcome
        guard outcome["outcome"]?.stringValue == "needs_input", outcome["field"]?.stringValue == "native_host_action",
            let original, let request = preparation.request, let exactRevision = preparation.revision,
            let operation = request["operation_id"]?.stringValue,
            Self.operationIDs.contains(operation), let key = request["idempotency_key"]?.stringValue
        else { return outcome.jsonText }
        let existing = completed.withLock { entries -> String? in
            if let entry = entries[key] {
                guard entry.owner == owner, entry.original.matches(original) else {
                    return Outcome.denied(reasonCode: "host.operation_key_mismatch", scope: operation).jsonText
                }
                return entry.outcome
                    ?? Outcome.needsInput(
                        field: "model_operation_in_flight",
                        question: "This exact model operation is still running; wait for its actual outcome"
                    ).jsonText
            }
            guard entries.count < NativeHostRouter.capacity else {
                return Outcome.denied(reasonCode: "host.request_capacity", scope: operation).jsonText
            }
            entries[key] = Entry(owner: owner, original: original, outcome: nil)
            return nil
        }
        if let existing { return existing }
        let result: String
        do {
            if operation == "model.weights.verify" {
                let cancellation = VerificationCancellation()
                switch try invoker.prepareModelVerification(requestJSON: request.jsonText, cancellation: cancellation) {
                case .existing(let answer): result = answer
                case .prepared(let job):
                    let management = management
                    let repo = request["arguments"]?["repo"]?.stringValue ?? ""
                    // The object captured by this worker retains the registry's physical
                    // job lease until the actor's detached hash task has really settled.
                    DispatchQueue.global(qos: .utility).async {
                        do { try job.start() } catch {
                            _ = job.finish(resultJson: nil, diagnostic: String(describing: error), cancelled: true)
                            return
                        }
                        let task = Task.detached(priority: .utility) {
                            do {
                                guard let entry = await management.catalog.entry(repo: repo) else {
                                    throw InstallError.notInCatalog(repo)
                                }
                                let report = try await management.verify(
                                    entryID: entry.id, admitPublication: { job.claimPublication() == .issued })
                                let value = try modelVerificationJSON(report)
                                _ = job.finish(resultJson: value.jsonText, diagnostic: nil, cancelled: false)
                            } catch {
                                _ = job.finish(
                                    resultJson: nil, diagnostic: String(describing: error),
                                    cancelled: error is CancellationError)
                            }
                        }
                        cancellation.attach(task)
                    }
                    result = Outcome.jobStarted(jobID: job.id(), kind: operation).jsonText
                }
            } else {
                let proof = try invoker.prepareEffect(requestJSON: request.jsonText, effectKey: "model-host-result")
                let management = management
                result = try Self.actorCall {
                    let value: JSONValue
                    switch operation {
                    case "model.catalog.list":
                        let statuses = await management.list()
                        let offset = Int(request["arguments"]?["offset"]?.doubleValue ?? 0)
                        let limit = Int(request["arguments"]?["limit"]?.doubleValue ?? 1)
                        let end = min(statuses.count, offset + limit)
                        let page = statuses.dropFirst(offset).prefix(limit)
                        value = try .object([
                            "entries": .array(page.map(modelCatalogStatusJSON)),
                            "profiles": modelJSON(await management.catalog.profiles),
                            "offset": .integer(Int64(offset)), "limit": .integer(Int64(limit)),
                            "total": .integer(Int64(statuses.count)),
                            "next_offset": end < statuses.count ? .integer(Int64(end)) : .null,
                            "truncated": .bool(false),
                        ])
                        guard proof.claim() == .issued else { return Outcome.cancelled(jobID: nil).jsonText }
                    case "model.profile.get":
                        value = try modelJSON(await management.profile())
                        guard proof.claim() == .issued else { return Outcome.cancelled(jobID: nil).jsonText }
                    case "model.provider.list":
                        value = try .object(["providers": .array(await management.providers().map(modelProviderJSON))])
                        guard proof.claim() == .issued else { return Outcome.cancelled(jobID: nil).jsonText }
                    case "model.profile.set":
                        let id = request["arguments"]?["profile_id"]?.stringValue ?? ""
                        value = try modelJSON(
                            await management.setProfile(id: id, admitPublication: { proof.claim() == .issued }))
                    default: throw CocoaError(.featureUnsupported)
                    }
                    let success = Success(
                        revision: exactRevision, result: value,
                        summary: operation == "model.profile.set"
                            ? "Saved the selected local model profile; the current run keeps its original inference providers"
                            : "Read the configured local model store")
                    return String(decoding: try JSONEncoder().encode(success), as: UTF8.self)
                }
            }
        } catch {
            result =
                error is CancellationError
                ? Outcome.cancelled(jobID: nil).jsonText : Outcome.failed(message: String(describing: error)).jsonText
        }
        completed.withLock { $0[key] = Entry(owner: owner, original: original, outcome: result) }
        return result
    }

    private static func actorCall<T: Sendable>(_ work: @escaping @Sendable () async throws -> T) throws -> T {
        let answer = Mutex<Result<T, any Error>?>(nil)
        let done = DispatchSemaphore(value: 0)
        Task.detached {
            let result: Result<T, any Error>
            do { result = .success(try await work()) } catch { result = .failure(error) }
            answer.withLock { $0 = result }
            done.signal()
        }
        done.wait()
        return try answer.withLock { value in
            guard let value else { throw CocoaError(.coderInvalidValue) }
            return try value.get()
        }
    }
}

private final class VerificationCancellation: ModelVerificationCancellation, Sendable {
    private struct State {
        var cancelled = false
        var task: Task<Void, Never>?
    }
    private let state = Mutex(State())
    func cancelled() {
        state.withLock {
            $0.cancelled = true
            $0.task?.cancel()
        }
    }
    func attach(_ task: Task<Void, Never>) {
        state.withLock {
            $0.task = task
            if $0.cancelled { task.cancel() }
        }
    }
}
