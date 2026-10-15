// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

/// A clock tests move by hand.
final class TestClock: Sendable {
    private let value: Mutex<Date>

    init(_ start: Date = Date(timeIntervalSince1970: 1_800_000_000)) { value = Mutex(start) }

    var now: Date { value.withLock { $0 } }

    func advance(seconds: TimeInterval) { value.withLock { $0 = $0.addingTimeInterval(seconds) } }
    func advance(days: Double) { advance(seconds: days * 86_400) }
}

enum ConversationFixtures {
    static let model = Fixtures.textIdentity

    static func service(_ directory: TemporaryDirectory, clock: TestClock = TestClock()) -> ConversationService {
        ConversationService(rootDirectory: directory.url.appending(path: "Conversations", directoryHint: .isDirectory),
                            clock: { clock.now })
    }

    static func documentID() -> String { UUID().uuidString.lowercased() }

    static func open(_ service: ConversationService, _ documentID: String, parent: String? = nil,
                     revision: UInt64 = 0, jobs: any JobOutcomeSource = FakeJobOutcomeSource(),
                     packagePath: String? = nil) throws -> (ConversationStore, ReconciliationReport) {
        let scope = try #require(ConversationFixtureScope.current, "Conversation tests require ConversationFixtureLifetime")
        let opened = try service.store(for: documentID, parentDocumentID: parent, currentRevision: revision, jobs: jobs,
                                       packagePath: packagePath)
        scope.track(opened.0)
        return opened
    }

    /// A conversation with one run, one prompt and one tool call; returns the ids.
    static func seed(_ store: ConversationStore, title: String = "Oceans",
                     prompt: String = "Make the oceans darker") throws -> (conversation: UUID, run: UUID, prompt: Int64) {
        let conversation = try store.createConversation(title: title)
        let run = try store.beginRun(conversationID: conversation, model: model, goal: nil, baseRevision: 3)
        let promptEvent = try store.record(ConversationEvent(conversationID: conversation, runID: run, kind: .userPrompt,
                                                             text: prompt))
        try store.record(ConversationEvent(conversationID: conversation, runID: run, kind: .toolCall,
                                           operationKey: OperationKey(runID: run, index: 1),
                                           capabilityID: "layer.opacity.set",
                                           payload: .bounded(#"{"layer_id":"l1","opacity":0.5}"#,
                                                             limit: BoundedJSON.argumentLimit)))
        return (conversation, run, promptEvent)
    }

    static func posixMode(_ url: URL) -> Int {
        ((try? FileManager.default.attributesOfItem(atPath: url.path)[.posixPermissions]) as? NSNumber)?.intValue ?? -1
    }
}
