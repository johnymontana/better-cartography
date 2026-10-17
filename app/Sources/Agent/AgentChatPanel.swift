// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI

struct AgentChatPanel: View {
    @Bindable var model: AgentChatModel
    let document: MapDocument
    @Environment(\.inspectorPresentationContext) private var presentation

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
                        if model.rows.isEmpty {
                            Text("Ask about this map. Selection and view come from the map window. Generated text is shown separately from actual engine results.")
                                .foregroundStyle(.secondary)
                            Text(model.capabilityScopeHelp)
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        ForEach(model.rows) { row in
                            VStack(alignment: .leading, spacing: 3) {
                                Text(row.kind.rawValue).font(.caption).bold().foregroundStyle(row.kind == .verified ? .primary : .secondary)
                                Text(row.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                                if let key = row.operationKey {
                                    Text(key).font(.caption2).foregroundStyle(.secondary).textSelection(.enabled)
                                }
                            }.frame(maxWidth: .infinity, alignment: .leading).id(row.id)
                        }
                    }.padding(.vertical, 4)
                }.accessibilityLabel("Conversation text and actual engine results")
                    .onChange(of: model.rows) { _, rows in if let last = rows.last { proxy.scrollTo(last.id, anchor: .bottom) } }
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
                VStack(alignment: .leading) {
                    Text(question.question).font(.callout).bold()
                    ForEach(Array(question.options.enumerated()), id: \.offset) { _, option in
                        Button(option) { model.answer(option) }
                    }
                    Text("Or type an answer below.").font(.caption).foregroundStyle(.secondary)
                }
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
            TextField(model.question == nil ? "Ask or revise the goal…" : "Your answer…", text: $model.composer, axis: .vertical)
                .lineLimit(2...5).textFieldStyle(.roundedBorder).accessibilityLabel("Chat message")
                .onSubmit { if model.question != nil { model.answer() } else if model.canSend { model.send() } }
            HStack {
                if model.question != nil {
                    Button("Answer") { model.answer() }.disabled(model.composer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                } else {
                    Button("Send") { model.send() }.disabled(!model.canSend)
                    if model.busy { Button("Revise Goal") { model.steer() }.disabled(!model.canSteer) }
                }
                Spacer()
                Text("Local only").font(.caption).foregroundStyle(.secondary)
            }
        }.padding(12).frame(minWidth: 300, idealWidth: 360)
            .task { if presentation?.claimInitialLoad() != false { model.reload() } }
            .onChange(of: document.state.refreshGeneration) { _, _ in model.refreshBinding() }
    }
}
