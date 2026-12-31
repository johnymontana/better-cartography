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
        proposal.refreshStatus()
        #expect(proposal.canStopTitle)
        proposal.stopTitlePreview()
        #expect(!proposal.canStopTitle && !proposal.canApply)
        let stoppedBy = ContinuousClock.now + .seconds(15)
        while proposal.isBusy, ContinuousClock.now < stoppedBy { await Task.yield() }
        #expect(!proposal.isBusy && proposal.hasProposal && !proposal.canApply)
        #expect(proposal.message?.contains("Preview stopped") == true)
        #expect(try engine.artList(pageId: page.id) == original)
        proposal.refreshStatus()
        let retryBy = ContinuousClock.now + .seconds(15)
        while proposal.isBusy, ContinuousClock.now < retryBy { try await Task.sleep(for: .milliseconds(15)) }
        #expect(proposal.canApply && !proposal.canStopTitle)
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
        #expect(groups.undoActionName == "Apply Title Treatment B")
        groups.undo()
        #expect(try engine.artList(pageId: page.id) == original)
        #expect(doc.activeChat?.busy != true)
        model.selectItems([title])
        let beforeRename = try #require(ProofTitleTarget(model: model, pageID: page.id))
        await proposal.compareTitle(beforeRename, pair: pair)
        proposal.selectedVariant = "B"
        let old = try #require(proposal.review)
        groups.groupsByEvent = false
        groups.beginUndoGrouping()
        let renamed = model.apply(.init(name: "Survey"), to: page.id, actionName: "Rename Sheet")
        groups.endUndoGrouping()
        groups.groupsByEvent = true
        try #require(renamed)
        let changed = engine.revision()
        proposal.refreshStatus()
        let deadline = ContinuousClock.now + .seconds(30)
        while proposal.isBusy, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(20)) }
        let refreshed = try #require(proposal.review)
        #expect(refreshed != old)
        #expect(refreshed.variant == "B")
        await proposal.apply(review: old)
        #expect(engine.revision() == changed)
        await proposal.apply(review: refreshed)
        #expect(engine.revision() == changed + 1)
        #expect(proposal.record?.chosenVariant == "B")
        groups.undo()
        #expect(try engine.artList(pageId: page.id) == original)
        #expect(model.pages.first?.name == "Survey")

        model.selectItems([title])
        let fresh = try #require(ProofTitleTarget(model: model, pageID: page.id))
        await proposal.compareTitle(fresh, pair: pair)
        let offered = try #require(proposal.review)
        groups.groupsByEvent = false
        groups.beginUndoGrouping()
        let rectangle = model.addRectangle()
        groups.endUndoGrouping()
        groups.groupsByEvent = true
        try #require(rectangle)
        let intervening = try engine.projectJson()
        await proposal.apply(review: offered)
        #expect(try engine.projectJson() == intervening)
        await proposal.discard()

        // Returning through map review without a page must still let
        // the user release the single proposal slot.
        model.selectItems([title])
        let parked = try #require(ProofTitleTarget(model: model, pageID: page.id))
        await proposal.compareTitle(parked, pair: pair)
        try #require(proposal.hasProposal)
        groups.groupsByEvent = false
        groups.beginUndoGrouping()
        let removed = model.removePage(page.id)
        groups.endUndoGrouping()
        groups.groupsByEvent = true
        try #require(removed && model.pages.isEmpty)
        let reopened = LayoutWorkspaceModel(document: doc)
        #expect(reopened.titlePreview === proposal)
        await reopened.titlePreview.discard()
        #expect(!proposal.hasProposal)
        groups.undo()
        try #require(!model.pages.isEmpty)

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
