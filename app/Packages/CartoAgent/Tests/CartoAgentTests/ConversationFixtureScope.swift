// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

/// An awaited owner for one test invocation, including each parameterized case.
/// A runner's terminal event is not ownership of its SQLite file: the task, a
/// reopened store or a native session can still retain the connection afterwards.
struct ConversationFixtureLifetime: TestTrait, SuiteTrait, TestScoping {
    var isRecursive: Bool { true }
    func scopeProvider(for test: Test, testCase: Test.Case?) -> Self? { test.isSuite ? nil : self }

    func provideScope(for test: Test, testCase: Test.Case?,
                      performing body: @Sendable () async throws -> Void) async throws {
        try await ConversationFixtureScope.withScope(body)
    }
}

final class ConversationFixtureScope: Sendable {
    @TaskLocal static var current: ConversationFixtureScope?

    private final class Store: @unchecked Sendable {
        weak var value: ConversationStore?
        init(_ value: ConversationStore) { self.value = value }
    }
    private struct Runner: Sendable {
        let value: AgentRunner
        let coordinator: ResourceCoordinator
    }
    private struct State: Sendable {
        var directories: [URL] = []
        var stores: [Store] = []
        var runners: [Runner] = []
        var tasks: [@Sendable () async -> Void] = []
        var beforeStop: [@Sendable () async -> Void] = []
        var whenQuiescent: [@Sendable () async throws -> Void] = []
    }
    private let state = Mutex(State())

    enum CleanupError: Error { case runnerDidNotSettle(String), liveCoordinatorResources }

    static func withScope(_ body: @Sendable () async throws -> Void) async throws {
        let scope = ConversationFixtureScope()
        var originalError: (any Error)?
        do { try await $current.withValue(scope, operation: body) }
        catch { originalError = error }
        do { try await scope.cleanUp() }
        catch {
            // Keep both failures. In particular, failure/cancellation is not proof
            // that a callback ended: leave the owned files in place for diagnosis.
            Issue.record(error, "Conversation fixture cleanup failed; temporary files retained")
            if originalError == nil { throw error }
        }
        if let originalError { throw originalError }
    }

    func beforeStop(_ action: @escaping @Sendable () async -> Void) { state.withLock { $0.beforeStop.append(action) } }
    func whenQuiescent(_ action: @escaping @Sendable () async throws -> Void) { state.withLock { $0.whenQuiescent.append(action) } }
    func own(_ directory: URL) { state.withLock { $0.directories.append(directory) } }
    func track(_ store: ConversationStore) { state.withLock { $0.stores.append(Store(store)) } }
    /// Register a fixture-private coordinator, never the app's shared coordinator.
    /// Its whole provider lifetime belongs to this scope and is retired at cleanup.
    func track(_ runner: AgentRunner, coordinator: ResourceCoordinator) {
        state.withLock {
            guard !$0.runners.contains(where: { $0.value === runner }) else { return }
            $0.runners.append(Runner(value: runner, coordinator: coordinator))
        }
    }
    /// Preparation, transitions and issued native callbacks are owned separately
    /// from the runner's generation. Tests keep their explicit release/await checks.
    func settle<Success: Sendable, Failure: Error>(_ task: Task<Success, Failure>) {
        state.withLock { $0.tasks.append { _ = await task.result } }
    }

    func cleanUp() async throws {
        // Subscribe before any fixture close/Stop action can emit the terminal.
        var runners = state.withLock { $0.runners }.map { ($0, $0.value.subscribe()) }
        for action in state.withLock({ $0.beforeStop }) { await action() }
        for (entry, _) in runners { entry.value.stop() }
        // A native prepare/history operation can register its handle while being
        // drained. The closed test backend refuses admission of further work.
        var settledTasks = 0
        while true {
            let tasks = state.withLock { Array($0.tasks.dropFirst(settledTasks)) }
            if tasks.isEmpty { break }
            for task in tasks { await task() }
            settledTasks += tasks.count
        }
        let owned = state.withLock { $0 }
        for entry in owned.runners where !runners.contains(where: { $0.0.value === entry.value }) {
            let stream = entry.value.subscribe()
            runners.append((entry, stream))
            entry.value.stop()
        }
        // Stop is immediate admission revocation; the event proves persistence
        // and any issued native callback completed.
        for (entry, stream) in runners {
            var stage = await entry.value.stage
            if stage != .idle && !stage.fixtureIsTerminal {
                for await event in stream {
                    if case .ended = event.value {
                        stage = await entry.value.stage
                        if stage.fixtureIsTerminal { break }
                    }
                }
                guard stage.fixtureIsTerminal else { throw CleanupError.runnerDidNotSettle(entry.value.documentID) }
            }
        }
        for entry in owned.runners {
            // Every current resident belongs to this fixture-private coordinator.
            // A run may have selected another text model or loaded vision since
            // registration; the runner's initial text reference is not its lifetime.
            // Retirement waits for actual provider tasks and their bookkeeping,
            // including a provider which returns after cancellation.
            let resident = await entry.coordinator.snapshot().residentModels.values
            for model in resident { await entry.coordinator.unload(reference: model.reference) }
            let resources = await entry.coordinator.snapshot()
            guard resources.residentModels.isEmpty,
                  resources.leases.isEmpty, resources.reservations.isEmpty,
                  resources.liveJobIDs.isEmpty, resources.heldJobIDs.isEmpty else {
                throw CleanupError.liveCoordinatorResources
            }
        }
        try Task.checkCancellation()
        for release in owned.whenQuiescent { try await release() }
        try Task.checkCancellation()
        // All handles, including reopened handles from different services, close
        // before any database/WAL/SHM or parent directory is removed.
        for store in owned.stores { store.value?.close() }
        for directory in owned.directories.reversed() where FileManager.default.fileExists(atPath: directory.path) {
            try FileManager.default.removeItem(at: directory)
        }
        state.withLock { $0 = State() }
    }
}

private extension AgentRunStage {
    var fixtureIsTerminal: Bool {
        switch self {
        case .completed, .cancelled, .failed, .interrupted: true
        default: false
        }
    }
}
