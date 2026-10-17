// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Observation

/// Per-window presentation only. The document's AgentChatModel continues to own
/// the one draft, conversation, decisions and run when this surface is hidden.
@MainActor @Observable
final class AgentComposerPresentation {
    var isPresented = true
    var focusRequest: UInt64 = 0

    func showAndFocus() {
        isPresented = true
        focusRequest &+= 1
    }

    func hide() { isPresented = false }
}
