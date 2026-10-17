// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// The focused question for an assistant request that would change a layer the
/// user protected (#508; board 01 callout 2, COLLAB-002/006, D2). The engine
/// staged the call with `policy.protected_layer`; Allow Once grants that one
/// staged call through the #322 approval path and the protection stays on.
/// Keep Protected declines it: nothing runs. Shown over the canvas and in the
/// Assistant tab from the same `AgentChatModel` state.
struct AgentPermissionQuestionContent: View {
    let text: String
    let onAllowOnce: () -> Void
    let onKeepProtected: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(text).font(.callout)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button("Keep Protected", action: onKeepProtected)
                    .accessibilityHint("Nothing changes; the layer stays protected")
                Button("Allow Once", action: onAllowOnce)
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .accessibilityHint("Allows only this request; the layer stays protected")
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

/// The floating "Needs your permission" card at the top right of the map: it
/// never collides with the bottom-trailing proposal card. Escape and Hide only
/// hide it; the approval stays pending and the toolbar pill shows it again.
struct AgentPermissionOverlay: View {
    let document: MapDocument
    @Bindable var chat: AgentChatModel

    var body: some View {
        if chat.isPermissionQuestionVisible,
           let text = chat.protectionQuestionText(layers: document.state.layers.map { ($0.id, $0.name) }) {
            ZStack(alignment: .topTrailing) {
                Color.clear
                CartoFloatingCard(title: "Needs your permission") {
                    AgentPermissionQuestionContent(text: text, onAllowOnce: chat.allow,
                                                   onKeepProtected: chat.keepProtected)
                    HStack {
                        Text("The map is unchanged until you allow it.")
                            .font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        Button("Hide", systemImage: "xmark") { chat.hidePermissionQuestion() }
                            .labelStyle(.iconOnly)
                            .help("Hide; the question stays in the Assistant tab")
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
