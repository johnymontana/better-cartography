// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioTitleTests {
    @Test func noModelNeededToCompareAndUndoOnlyB() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let engine = doc.engine
        let model = LayoutWorkspaceModel(document: doc)
        let groups = try #require(doc.undoManager)
        groups.groupsByEvent = false
        groups.beginUndoGrouping()
        let page = try #require(model.addPage(.a4, landscape: false))
        var title = ""
        let added = doc.performEngineEdit("Heading") { engine in
            let item = try JSONValue.parse(engine.artAddText(pageId: page.id,
                specJson: #"{"at_pt":[35,90],"name":"Title","content":"Harbor","font":{"family":"Helvetica","size_pt":27}}"#))
            title = item["node"]?["id"]?.stringValue ?? ""
            return !title.isEmpty
        }
        groups.endUndoGrouping()
        groups.groupsByEvent = true
        try #require(added)
        model.selectItems([title])
        let target = try #require(ProofTitleTarget(model: model, pageID: page.id))
        let proposal = model.titlePreview
        let original = try engine.artList(pageId: page.id)
        let revision = engine.revision()
        let pair = ProofTitlePair(a: .init(points: 36, ink: .charcoal), b: .init(points: 44, ink: .lake))
        await proposal.compareTitle(target, pair: pair)
        try #require(proposal.canApply, "\(proposal.message ?? "missing preview")")
        #expect(proposal.beforeImage != nil && proposal.afterImage != nil && proposal.alternativeImage != nil)
        #expect(try engine.artList(pageId: page.id) == original)
        await proposal.discard()
        #expect(!proposal.hasProposal && engine.revision() == revision)
        await proposal.compareTitle(target, pair: pair)
        let prior = proposal.review
        proposal.selectedVariant = "B"
        await proposal.apply(review: prior)
        #expect(engine.revision() == revision)
        let b = try #require(proposal.review)
        await proposal.apply(review: b)
        await proposal.apply(review: b)
        #expect(engine.revision() == revision + 1)
        #expect(proposal.record?.chosenVariant == "B")
        let list = try JSONValue.parse(engine.artList(pageId: page.id))
        #expect(list.arrayValue?.first?["node"]?["kind"]?["font"]?["size_pt"]?.doubleValue == 44)
        #expect(proposal.shownChanges.contains { $0.after.lowercased() == ProofTitleInk.lake.rawValue.lowercased() })
        #expect(groups.groupingLevel == 0)
        groups.undo()
        #expect(try engine.artList(pageId: page.id) == original)
        #expect(doc.activeChat?.busy != true)
        model.selectItems([title])
        let fresh = try #require(ProofTitleTarget(model: model, pageID: page.id))
        await proposal.compareTitle(fresh, pair: pair)
        let offered = try #require(proposal.review)
        try #require(model.addRectangle())
        let intervening = try engine.projectJson()
        await proposal.apply(review: offered)
        #expect(try engine.projectJson() == intervening)
        await proposal.discard()

        // New pin from this isolated fixture’s explicit host event. The
        // displayed proposal cannot grant itself permission to change it.
        model.selectItems([title])
        let pinned = try #require(ProofTitleTarget(model: model, pageID: page.id))
        await proposal.compareTitle(pinned, pair: pair)
        let pending = try #require(proposal.review)
        let request: JSONValue = .object([
            "operation_id": .string("agent.constraint.add"),
            "arguments": .object(["record": .object([
                "id": .string(""), "kind": .string("pin_artwork"), "text": .string("Keep the title"),
                "value": .array([.string(title)]), "scope": .object([
                    "document_id": .string(engine.documentId()), "layer_ids": .array([]),
                    "region": .null, "stale_layer_ids": .array([]),
                ]),
                "provenance": .object([
                    "source": .string("user_explicit"), "event_id": .integer(9),
                    "stated_at_revision": .integer(Int64(engine.revision())),
                ]),
                "lifetime": .object(["kind": .string("document"), "expires_at_revision": .null]), "active": .bool(true),
            ])]),
            "expected_revision": .integer(Int64(engine.revision())), "idempotency_key": .string("fixture-user-event-9"),
        ])
        let receipt = try JSONValue.parse(engine.authorizeUserConstraintRequest(requestJson: request.jsonText, userEventId: 9))
        var authorized = try #require(request.objectValue)
        authorized["approval_id"] = try #require(receipt["approval_id"])
        #expect(Outcome.decode(try engine.invokeRequest(requestJson: JSONValue.object(authorized).jsonText)).tag == "success")
        doc.consumeNativeHistory()
        doc.changed()
        let protected = try engine.projectJson()
        await proposal.apply(review: pending)
        #expect(try engine.projectJson() == protected)
        #expect(proposal.record?.chosenVariant == nil)
        await proposal.discard()
    }
}
