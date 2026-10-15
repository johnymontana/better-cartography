// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

struct DocumentConstraintPresenceTests {
    @Test func retainedFactsRemainVisibleAcrossReopenAndAnotherConversationBeyondListLimit() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let document = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(service, document)
        let original = try store.createConversation(title: "Original confirmed constraint")
        let event = try store.record(ConversationEvent(conversationID: original, kind: .userPrompt, text: "Keep my labels"))
        #expect(try !store.documentHasActiveConstraints())
        let constraint = try store.setConstraint(conversationID: original, text: "Keep my labels", sourceEventID: event)
        for index in 0..<1_002 { _ = try store.createConversation(title: "Unconstrained conversation \(index)") }
        #expect(!store.conversations().contains { $0.id == original }, "The old conversation is beyond the bounded list")
        #expect(try store.documentHasActiveConstraints())
        store.close()
        let (reopened, _) = try ConversationFixtures.open(service, document)
        #expect(try reopened.documentHasActiveConstraints())
        let retirement = try reopened.record(ConversationEvent(conversationID: original, kind: .userPrompt, text: "Retire this confirmed constraint"))
        try reopened.retireConstraint(constraint, eventID: retirement)
        #expect(try !reopened.documentHasActiveConstraints())
    }

    @Test func anotherDocumentCannotInheritFactsAndAnUnreadableStoreIsNotAnEmptyStore() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let (first, _) = try ConversationFixtures.open(service, ConversationFixtures.documentID())
        let (other, _) = try ConversationFixtures.open(service, ConversationFixtures.documentID())
        let conversation = try first.createConversation(title: "Document-bound constraint")
        let event = try first.record(ConversationEvent(conversationID: conversation, kind: .userPrompt, text: "Keep the region"))
        _ = try first.setConstraint(conversationID: conversation, text: "Keep the region", sourceEventID: event)
        #expect(try first.documentHasActiveConstraints())
        #expect(try !other.documentHasActiveConstraints())
        first.close()
        #expect(throws: ConversationStoreError.self) { try first.documentHasActiveConstraints() }
    }
}
