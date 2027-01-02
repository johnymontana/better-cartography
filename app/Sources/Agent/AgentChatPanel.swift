// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI

struct AgentChatPanel: View {
    @Bindable var model: AgentChatModel
    let document: MapDocument
    var returnToAsk: (() -> Void)?
    @Environment(\.inspectorPresentationContext) private var presentation

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                StudioHeading("Chat · \(model.documentName)", isTarget: true)
                Text("Map \(model.documentID.prefix(8)) · \(model.modelName)")
                    .font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                Text("\(document.state.selectedLayerIDs.count) selected layer(s) · revision \(document.state.revision)")
                    .font(.caption).foregroundStyle(.secondary)
                Text(model.capabilityScopeText)
                    .font(.caption).foregroundStyle(.secondary)
                if model.retainedConstraints {
                    Text("Editing is unavailable while this map has retained constraint records. Starting a new chat keeps that restriction.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            HStack {
                Button("New Chat") { model.newConversation() }.disabled(model.busy || model.hasInFlightEffect)
                Button("History…") { document.manageConversationHistory(nil) }
                    .help("Manage conversations and review local exports for this map")
                Button("Models…") { NSApp.sendAction(#selector(AppDelegate.showModels(_:)), to: nil, from: nil) }
            }.controlSize(.small)
            if !model.conversations.isEmpty {
                Picker("Conversation", selection: Binding(get: { model.conversationID }, set: { if let id = $0 { model.reload(conversationID: id) } else { model.newConversation() } })) {
                    Text("New conversation").tag(nil as UUID?)
                    ForEach(model.conversations) { Text($0.title).tag(Optional($0.id)) }
                }.disabled(model.busy || model.hasInFlightEffect)
            }
            Divider()
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 12) {
                        // The Ask popover gives the plan its own tab. Keep
                        // conversation history accessible above the fold.
                        if returnToAsk == nil, let brief = model.mapBrief {
                            AgentMapBriefView(model: model, brief: brief, revision: document.state.revision, document: document)
                                .id(brief.originalEventID)
                            Divider()
                        }
                        if model.rows.isEmpty && model.mapBrief == nil {
                            Text("Ask about this map. Selection and view come from the map window. Generated text is shown separately from actual engine results.")
                                .foregroundStyle(.secondary)
                            Text(model.capabilityScopeHelp)
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        ForEach(model.rows) { row in
                            ConversationTranscriptRow(row: row, document: document, model: model).id(row.id)
                        }
                    }.padding(.vertical, 4)
                }.accessibilityLabel("Conversation text and actual engine results")
                    .onChange(of: model.mapBrief?.originalEventID) { _, id in
                        if let id { proxy.scrollTo(id, anchor: .top) }
                    }
                    .onChange(of: model.rows) { _, rows in
                        if returnToAsk != nil || model.mapBrief == nil, let last = rows.last { proxy.scrollTo(last.id, anchor: .bottom) }
                    }
            }
            if let guide = model.hike, !model.busy {
                AgentHikingGuideView(guide: guide, document: document, chat: model)
                    .id(guide.origin.originalEventID)
            }
            if let chain = model.visitor, !model.busy {
                VisitorPageProgress(chain: chain, model: model, document: document)
            }
            if returnToAsk == nil, let review = model.displayedWorkflow, !model.busy {
                MapWorkflowReviewView(review: review, model: model, document: document).id(review.id)
            }
            if let request = model.toolReview, !model.busy {
                AgentMapToolView(request: request, document: document, chat: model).id(request.id)
            }
            if let progress = model.rateReview, !model.busy {
                AgentRateReviewView(progress: progress, model: model, document: document).id(progress.firstRun)
            }
            if let review = model.imageReview, !model.busy {
                AgentImageReviewView(review: review, document: document, chat: model)
            }
            if let review = model.projectionReview, !model.busy {
                AgentProjectionReviewView(review: review, chat: model, document: document)
            }
            if let review = model.importReview, !model.busy {
                AgentImportReviewView(review: review, chat: model, document: document)
            }
            if let request = model.areaQuestion {
                Button("Use current view for " + request.roles.map(\.rawValue).joined(separator: " and ")) {
                    model.useCurrentArea()
                }.disabled(!model.canResume)
            }
            if let draft = model.mapDescription, model.canReviewDescription(draft),
               draft.isCurrent(document) {
                MapDescriptionOffer(draft: draft, document: document, chat: model).id(draft.id)
            }
            if let result = model.pageResult, result.runID == model.rows.last?.runID,
               !model.busy, !model.loadingHistory, result.isCurrent(document) {
                Button(result.preflight == nil ? "Open in Layout" : "Review print findings") { result.open(document) }
            }
            if let review = model.thematicReview, model.canReviewMeasure(review), model.rateReview?.step != .classified {
                let guide = ThematicGuide(goal: review, chat: model)
                if guide.available(document) {
                    Button("Review Classification…") { document.reviewMeasure(guide) }
                } else {
                    Text("Select the inspected, unlocked layer and check its fields again.")
                }
            }
            if let review = model.joinReview, model.canReviewJoin(review), model.rateReview?.step != .joined {
                JoinTableOffer(document: document, model: model, review: review)
                    .id(review.id)
            }
            if let review = model.spatialReview, model.canReviewSpatial(review) {
                AgentSpatialReview(document: document, model: model, review: review)
                    .id(review.id)
            }
            if let unavailable = model.unavailable, model.rows.last?.text != unavailable {
                Label(unavailable, systemImage: "exclamationmark.triangle").font(.callout).textSelection(.enabled)
            }
            if let draft = model.failedDraft, !model.busy {
                let editing = !model.composer.isEmpty && model.composer != draft
                if editing {
                    DisclosureGroup("Original request") {
                        ScrollView {
                            Text(draft).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                        }.frame(maxHeight: 96)
                    }.help("Your newer draft is unchanged. Copy the original wording here.")
                } else {
                    Button("Review original draft", systemImage: "square.and.pencil") {
                        model.restoreFailedDraft()
                        if let returnToAsk { returnToAsk() } else { document.askInCurrentEditor() }
                    }.disabled(model.loadingHistory)
                }
            }
            if let preparationHold = model.preparationHoldMessage {
                Text(preparationHold).font(.callout).foregroundStyle(.secondary)
            }
            if !model.recoveryRuns.isEmpty && !model.busy {
                VStack(alignment: .leading) {
                    Text("Interrupted runs do not restart automatically. Inspect History and the map before resuming.").font(.caption)
                    ForEach(model.recoveryRuns, id: \.id) { run in
                        if let goal = AgentChatModel.recoveryGoal(for: run) {
                            Button("Resume “\(goal)”") { model.resume(run) }.disabled(!model.canResume)
                        } else {
                            Text("This FIRMS request used a private link. Start a new request in Catalog.")
                                .font(.callout).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            if let question = model.question {
                AgentQuestionOptions(model: model, question: question,
                    isPresented: { presentation?.isPresented != false })
            }
            if let approval = model.approval {
                StudioPermissionDecision(document: document, model: model, request: approval)
                    .id(approval.key)
            }
            if let input = model.nativeInput {
                VStack(alignment: .leading) {
                    Text(AgentChatModel.outcomeText(input)).font(.callout)
                    Button("Continue in Native Panel…") { model.continueNative() }.disabled(!model.canContinueNative)
                }.accessibilityLabel("Pending native picker or document action")
            }
            Divider()
            HStack {
                if model.busy || model.loadingHistory {
                    ProgressView().controlSize(.small).accessibilityHidden(true)
                } else {
                    Image(systemName: model.stage == .failed ? "exclamationmark.triangle" : "bubble.left")
                        .foregroundStyle(.secondary).accessibilityHidden(true)
                }
                Text(model.loadingHistory ? "Loading conversation history" : model.activity)
                    .font(.caption).accessibilityLabel("Run activity: \(model.loadingHistory ? "Loading conversation history" : model.activity)")
                Spacer()
                Button("Stop") { model.stop() }.disabled(!model.canStop).accessibilityHint("Stops this map's run immediately; actual issued results remain visible.")
            }
            .padding(.horizontal, 9).padding(.vertical, 5)
            .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 7))
            if model.containsPrivateFeedKey {
                Text(CatalogFirmsReport.keyHint).font(.caption).foregroundStyle(.orange)
            }
            HStack {
                if model.question?.pageDestination == nil {
                    Button(model.question == nil ? "Ask…" : "Answer…") {
                        if let returnToAsk { returnToAsk() }
                        else { document.askInCurrentEditor() }
                    }
                    .help("Use the same request editor as Ask Assistant (⌘K)")
                }
                if model.question == nil {
                    if model.busy { Button("Revise Goal") { model.steer() }.disabled(!model.canSteer) }
                    else if model.supportsMapBrief {
                        Button("Map brief") { model.requestBrief() }.disabled(!model.canSend)
                            .help("Review the request and current map without editing the document")
                    }
                }
                Spacer()
                Text("Local only").font(.caption).foregroundStyle(.secondary)
            }
        }.padding(12).frame(minWidth: 300, idealWidth: 360)
            .task { if returnToAsk == nil, presentation?.claimInitialLoad() != false { model.reload() } }
            .onChange(of: document.state.refreshGeneration) { _, _ in model.refreshBinding() }
    }
}

private struct ConversationTranscriptRow: View {
    let row: AgentChatRow
    let document: MapDocument
    let model: AgentChatModel

    private var symbol: String {
        switch row.kind {
        case .user: "person"
        case .skill: "book"
        case .proposed: "pencil.and.list.clipboard"
        case .verified: "gearshape"
        case .generated: "text.bubble"
        case .status: "clock"
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Label(row.kind.rawValue, systemImage: symbol)
                .font(.caption.weight(.semibold))
                .foregroundStyle(row.kind == .verified ? Color.primary : .secondary)
            Text(row.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if let preview = row.thematicKey { AgentThematicKeyView(key: preview) }
            if row.kind == .skill, row.skillID == "color-accessibility" {
                AgentColorProofButton(document: document).disabled(model.busy)
            }
            if let key = row.operationKey {
                DisclosureGroup("Operation ID") {
                    Text(key).font(.caption.monospaced()).textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                }.font(.caption)
            }
        }
        .padding(.vertical, 4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
    }
}
