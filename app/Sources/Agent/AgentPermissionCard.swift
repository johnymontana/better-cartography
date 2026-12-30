// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI

/// The focused question for an assistant request that would change a layer the
/// user protected (#508; board 01 callout 2, COLLAB-002/006, D2). The engine
/// staged the call with `policy.protected_layer`; Allow Once grants that one
/// staged call through the #322 approval path. History edits may change protection.
/// Keep Protected declines it: nothing runs. Shown over the canvas and in the
/// Assistant tab from the same `AgentChatModel` state.
struct AgentPermissionQuestionContent: View {
    let text: String
    let onAllowOnce: () -> Void
    let onKeepProtected: () -> Void
    var allowDisabled = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(text).font(.callout)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button("Keep Protected", action: onKeepProtected)
                    .accessibilityHint("Declines this request")
                Button("Allow Once", action: onAllowOnce)
                    .buttonStyle(.borderedProminent)
                    .disabled(allowDisabled)
                    .accessibilityHint("Allows only this request")
            }
        }
    }
}

extension AgentChatModel {
    /// The question text for the pending protection approval, naming the layers
    /// from `layers` (their ids when a layer is not in the list).
    func protectionQuestionText(layers: [(id: String, name: String)]) -> String? {
        guard let question = protectionQuestion else { return nil }
        let names = question.layerIDs.map { id in layers.first(where: { $0.id == id })?.name ?? id }
        return Self.protectionQuestionText(layerNames: names)
    }
}

/// Both the floating card and Conversation retain the exact displayed
/// completion. Only the runner can authorize the engine's staged operation.
struct StudioPermissionDecision: View {
    let document: MapDocument
    let model: AgentChatModel
    let request: AgentToolCompletion
    var floating = false
    @State private var showsDetails = false

    /// One level of registry indirection is supported by the engine.
    /// Unknown operations keep their exact name and full arguments in Details.
    static func action(_ operation: String, _ arguments: JSONValue) -> String {
        let registry = operation == "capability.registry.run"
        let id = registry ? arguments["id"]?.stringValue ?? operation : operation
        let fields = registry ? arguments["arguments"] ?? arguments : arguments
        switch id {
        case "style.simple.set":
            var edits: [String] = []
            if let fill = fields["fill"] { edits.append("Fill \(fill.jsonText)") }
            if let stroke = fields["stroke"] { edits.append("Stroke \(stroke.jsonText)") }
            if let width = fields["width"]?.doubleValue { edits.append("Stroke width \(width) pt") }
            return edits.isEmpty ? "Edit layer style" : edits.joined(separator: " · ")
        case "document.history.undo": return "Undo the last document step. This can change layer protection."
        case "document.history.redo": return "Redo the next document step. This can change layer protection."
        default: return id == operation ? "" : id
        }
    }

    private var changed: Bool {
        request.expectedRevision.map { $0 != UInt64(clamping: document.state.revision) } ?? false
    }

    private func answer(_ decision: AgentChatModel.RequestDecision) {
        guard !floating || model.isPermissionQuestionVisible else { return }
        guard decision != .allow || !changed else { return }
        model.respond(to: request, decision: decision)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !floating {
                Label("Needs your permission", systemImage: "lock.shield").font(.headline)
            }
            HStack {
                Text(request.operationID).font(.callout.monospaced()).textSelection(.enabled)
                Spacer(minLength: 4)
                Button("Details") { showsDetails = true }
                    .controlSize(.small)
                    .popover(isPresented: $showsDetails) { details }
            }
            let action = Self.action(request.operationID, request.arguments)
            if !action.isEmpty {
                Text(action).font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
            }
            if changed {
                Label("Map changed. Decline this request and check the current selection.",
                      systemImage: "exclamationmark.triangle").font(.callout)
            }
            if let text = model.protectionQuestionText(layers: document.state.layers.map { ($0.id, $0.name) }) {
                Text("One request only").font(.caption).foregroundStyle(.secondary)
                AgentPermissionQuestionContent(text: text, onAllowOnce: { answer(.allow) },
                    onKeepProtected: { answer(.keepProtected) }, allowDisabled: changed)
            } else {
                Text(AgentChatModel.outcomeText(request)).font(.callout).textSelection(.enabled)
                if request.operationID == "export.page.run", let path = request.arguments["path"]?.stringValue {
                    Text(verbatim: path).font(.caption.monospaced()).textSelection(.enabled)
                    Text("Allowing this request can replace the file. Undo cannot restore it.").font(.caption)
                }
                if let summary = model.approvalDetails?.summary, !summary.isEmpty {
                    Text(summary).font(.callout).lineLimit(3).help(summary)
                }
                Text("Only this request and its displayed arguments").font(.caption).foregroundStyle(.secondary)
                HStack {
                    Button("Deny") { answer(.deny) }
                    Button("Allow This Request") { answer(.allow) }.disabled(changed)
                }
            }
        }
        .disabled(model.stopping || model.approval != request || model.stage != .waitingForApproval)
        .accessibilityElement(children: .contain)
    }

    private var details: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                Text("Exact request details").font(.headline)
                Text(AgentChatModel.outcomeText(request))
                if let revision = request.expectedRevision {
                    Text("Review revision \(revision) · Current \(document.state.revision)")
                }
                if let info = model.approvalDetails {
                    Text(info.summary)
                    ForEach(Array(info.targets.enumerated()), id: \.offset) { _, id in
                        let layer = document.state.layers.first { $0.id == id }
                        if let layer { Text(layer.name).bold() }
                        Text(id).font(.caption.monospaced())
                    }
                }
                Text(verbatim: request.arguments.jsonText).font(.callout.monospaced())
                    .fixedSize(horizontal: false, vertical: true)
                Text(request.key.description).font(.caption2.monospaced())
            }.frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
        }.padding(14).frame(width: 340, height: 260)
    }
}

/// The floating "Needs your permission" card at the top right of the map: it
/// never collides with the bottom-trailing proposal card. Escape and Hide only
/// hide it; the approval stays pending and the toolbar pill shows it again.
struct AgentPermissionOverlay: View {
    let document: MapDocument
    @Bindable var chat: AgentChatModel

    var body: some View {
        if chat.isPermissionQuestionVisible, chat.protectionQuestion != nil, let request = chat.approval {
            ZStack(alignment: .topTrailing) {
                Color.clear
                CartoFloatingCard(title: "Needs your permission") {
                    StudioPermissionDecision(document: document, model: chat, request: request, floating: true)
                        .id(request.key)
                    HStack {
                        Text("Hide keeps this decision pending.")
                            .font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        Button("Hide", systemImage: "xmark") { chat.hidePermissionQuestion() }
                            .labelStyle(.iconOnly)
                            .help("Hide without answering. Reopen from the toolbar.")
                    }
                }
                .onExitCommand { chat.hidePermissionQuestion() }
                .background(GeometryReader { proxy in
                    Color.clear.preference(key: PermissionInteractionBounds.self,
                                           value: proxy.frame(in: .named("permissionOverlay")))
                })
                .padding(12)
            }
            .coordinateSpace(name: "permissionOverlay")
            .onPreferenceChange(PermissionInteractionBounds.self) { chat.permissionCardBounds = $0 }
        }
    }
}

/// Passes every click to the map except those on a visible permission card.
final class AgentPermissionHostingView: NSHostingView<AgentPermissionOverlay> {
    override func hitTest(_ point: NSPoint) -> NSView? {
        takesClick(at: point) ? super.hitTest(point) : nil
    }

    /// Whether a click at `point`, in the superview's coordinates as AppKit
    /// passes it to `hitTest` (the map canvas, which is not flipped), is on
    /// the visible card, whose frame is in this flipped view's own space.
    func takesClick(at point: NSPoint) -> Bool {
        let chat = rootView.chat
        guard chat.protectionQuestion != nil, chat.isPermissionQuestionVisible else { return false }
        return chat.permissionCardBounds.contains(convert(point, from: superview))
    }
}

private struct PermissionInteractionBounds: PreferenceKey {
    static let defaultValue = CGRect.zero
    static func reduce(value: inout CGRect, nextValue: () -> CGRect) { value = nextValue() }
}
