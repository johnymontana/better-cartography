// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI

struct AgentChatPanel: View {
    @Bindable var model: AgentChatModel
    let document: MapDocument
    @Environment(\.inspectorPresentationContext) private var presentation

    private var sharedComposer: some View {
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        let draft = Binding(get: { model.composer }, set: { value in
            let current = document.engine.documentLifecycleControl()
            guard !current.isClosed(), current.incarnationId() == incarnation else { return }
            model.composer = value
        })
        return CartoComposerField(text: draft,
            placeholder: model.mapBrief?.question != nil ? "Totals or density…" :
                (model.question == nil ? "Ask or revise the goal…" : "Your answer…"),
            isBusy: model.busy, canSubmit: model.canSubmitComposer,
            onSubmit: {
                let current = document.engine.documentLifecycleControl()
                guard !current.isClosed(), current.incarnationId() == incarnation else { return }
                model.submitComposer()
            }, onStop: {
                let current = document.engine.documentLifecycleControl()
                if !current.isClosed(), current.incarnationId() == incarnation, model.canStop { model.stop() }
            },
            isInputEnabled: true, isStopEnabled: model.canStop)
            .id(incarnation)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                Text("Chat · \(model.documentName)").font(.headline)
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
                        if let brief = model.mapBrief {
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
                            VStack(alignment: .leading, spacing: 3) {
                                Text(row.kind.rawValue).font(.caption).bold().foregroundStyle(row.kind == .verified ? .primary : .secondary)
                                Text(row.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                                if let preview = row.thematicKey { AgentThematicKeyView(key: preview) }
                                if row.kind == .skill, row.skillID == "color-accessibility" {
                                    AgentColorProofButton(document: document).disabled(model.busy)
                                }
                                if let key = row.operationKey {
                                    Text(key).font(.caption2).foregroundStyle(.secondary).textSelection(.enabled)
                                }
                            }.frame(maxWidth: .infinity, alignment: .leading).id(row.id)
                        }
                    }.padding(.vertical, 4)
                }.accessibilityLabel("Conversation text and actual engine results")
                    .onChange(of: model.mapBrief?.originalEventID) { _, id in
                        if let id { proxy.scrollTo(id, anchor: .top) }
                    }
                    .onChange(of: model.rows) { _, rows in
                        if model.mapBrief == nil, let last = rows.last { proxy.scrollTo(last.id, anchor: .bottom) }
                    }
            }
            if let guide = model.hike, !model.busy {
                AgentHikingGuideView(guide: guide, document: document, chat: model)
                    .id(guide.origin.originalEventID)
            }
            if let chain = model.visitor, !model.busy {
                VisitorPageProgress(chain: chain, model: model, document: document)
            }
            if let review = model.workflow ?? model.pausedWorkflow, !model.busy {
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
            if let unavailable = model.unavailable {
                Label(unavailable, systemImage: "exclamationmark.triangle").font(.callout).textSelection(.enabled)
            }
            if let preparationHold = model.preparationHoldMessage {
                Text(preparationHold).font(.callout).foregroundStyle(.secondary)
            }
            if !model.recoveryRuns.isEmpty && !model.busy {
                VStack(alignment: .leading) {
                    Text("Interrupted runs do not restart automatically. Inspect History and the map before resuming.").font(.caption)
                    ForEach(model.recoveryRuns, id: \.id) { run in
                        Button("Resume “\(run.goal ?? "Interrupted run")”") { model.resume(run) }.disabled(!model.canResume)
                    }
                }
            }
            if let question = model.question {
                AgentQuestionOptions(model: model, question: question,
                    isPresented: { presentation?.isPresented != false })
            }
            if let approval = model.approval {
                VStack(alignment: .leading) {
                    // #508: a protected layer's question is the same Allow Once /
                    // Keep Protected decision the floating card shows.
                    if let text = model.protectionQuestionText(layers: document.state.layers.map { ($0.id, $0.name) }) {
                        Text("Needs your permission").font(.callout).bold()
                        AgentPermissionQuestionContent(text: text, onAllowOnce: model.allow,
                                                       onKeepProtected: model.keepProtected)
                    } else {
                        Text(AgentChatModel.outcomeText(approval)).font(.callout)
                        if approval.operationID == "export.page.run", let path = approval.arguments["path"]?.stringValue {
                            Text(verbatim: path).font(.caption.monospaced()).textSelection(.enabled)
                            Text("Allowing this request can replace the file. Undo cannot restore it.").font(.caption)
                        }
                    }
                    DisclosureGroup("Exact request details") {
                        Text(AgentChatModel.bounded(approval.arguments.jsonText)).font(.caption.monospaced()).textSelection(.enabled)
                        Text(approval.key.description).font(.caption2).textSelection(.enabled)
                    }
                    if model.protectionQuestion == nil {
                        HStack {
                            Button("Allow This Request") { model.allow() }
                            Button("Deny") { model.deny() }
                        }
                    }
                }
            }
            if let input = model.nativeInput {
                VStack(alignment: .leading) {
                    Text(AgentChatModel.outcomeText(input)).font(.callout)
                    Button("Continue in Native Panel…") { model.continueNative() }.disabled(!model.canContinueNative)
                }.accessibilityLabel("Pending native picker or document action")
            }
            Divider()
            HStack {
                if model.busy || model.loadingHistory { ProgressView().controlSize(.small) }
                Text(model.loadingHistory ? "Loading conversation history" : model.activity)
                    .font(.caption).accessibilityLabel("Run activity: \(model.loadingHistory ? "Loading conversation history" : model.activity)")
                Spacer()
                Button("Stop") { model.stop() }.disabled(!model.canStop).accessibilityHint("Stops this map's run immediately; actual issued results remain visible.")
            }
            if model.question?.pageDestination == nil { sharedComposer }
            HStack {
                if model.question != nil {
                    if model.question?.pageDestination == nil {
                        Button("Answer") { model.submitComposer() }.disabled(!model.canSubmitComposer)
                    }
                } else {
                    Button("Send") { model.submitComposer() }.disabled(!model.canSend)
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
            .task { if presentation?.claimInitialLoad() != false { model.reload() } }
            .onChange(of: document.state.refreshGeneration) { _, _ in model.refreshBinding() }
    }
}
