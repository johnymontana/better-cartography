// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Observation
import CartoEngine

/// The sheet may stop waiting for blocking metadata I/O even when the native
/// loader cannot interrupt its transport. A dismissed request must never commit.
@MainActor
@Observable
final class MetadataRequest {
    private(set) var isLoading = false
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var callbacks: (any MetadataCallbackStorage)?
    @ObservationIgnored private var cancelPreparation: (@Sendable () -> Void)?

    @discardableResult
    func start<Value: Sendable>(
        nativeAdmission: NativeEditAdmission? = nil,
        cancelPreparation: (@Sendable () -> Void)? = nil,
        prepare: @escaping @Sendable () throws -> Value,
        apply: @escaping @MainActor (Value) throws -> Void,
        failure: @escaping @MainActor (Error) -> Void
    ) -> Task<Void, Never> {
        cancel()
        let generation = generation
        let callbacks = MetadataCallbacks(apply: apply, failure: failure)
        self.callbacks = callbacks
        self.cancelPreparation = cancelPreparation
        isLoading = true
        let task = Task { [weak self] in
            // Cancel discards UI callbacks immediately, but the actual native
            // preparation can still be running. Retain its edit admission until
            // that original task and any accepted Undo callback really finish.
            defer { nativeAdmission?.finish() }
            defer { self?.finished(generation) }
            guard !Task.isCancelled else { return }
            do {
                let value = try await Task.detached(priority: .userInitiated) {
                    try prepare()
                }.value
                guard !Task.isCancelled, self?.generation == generation else { return }
                // No suspension between checking cancellation and committing:
                // Cancel and the document mutation are serialized on MainActor.
                callbacks.resolve(.success(value))
            } catch {
                guard !Task.isCancelled, self?.generation == generation else { return }
                callbacks.resolve(.failure(error))
            }
        }
        self.task = task
        return task
    }

    func cancel() {
        generation += 1
        let cancelPreparation = cancelPreparation
        self.cancelPreparation = nil
        cancelPreparation?()
        task?.cancel()
        task = nil
        callbacks?.discard()
        callbacks = nil
        isLoading = false
    }

    private func finished(_ generation: Int) {
        guard self.generation == generation else { return }
        cancelPreparation = nil
        task = nil
        callbacks?.discard()
        callbacks = nil
        isLoading = false
    }
}

@MainActor
private protocol MetadataCallbackStorage: AnyObject {
    func discard()
}

/// The worker may outlive Cancel. Clear callbacks immediately so their sheet
/// and document captures do not stay alive for the native request's timeout.
@MainActor
private final class MetadataCallbacks<Value>: MetadataCallbackStorage {
    private var apply: ((Value) throws -> Void)?
    private var failure: ((Error) -> Void)?

    init(apply: @escaping (Value) throws -> Void, failure: @escaping (Error) -> Void) {
        self.apply = apply
        self.failure = failure
    }

    func resolve(_ result: Result<Value, Error>) {
        let apply = apply
        let failure = failure
        discard()
        do { try apply?(result.get()) }
        catch { failure?(error) }
    }

    func discard() {
        apply = nil
        failure = nil
    }
}
