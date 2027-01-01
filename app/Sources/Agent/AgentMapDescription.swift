// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import SwiftUI

extension MapDescriptionDraft {
    @MainActor func isCurrent(_ document: MapDocument) -> Bool {
        UInt64(clamping: document.state.revision) == revision
            && (document.state.selectedArtIDs == [frameID] || (!attachedFrame && document.state.selectedArtIDs.isEmpty))
            && (document.state.activePageID == nil || document.state.activePageID == pageID)
    }
}

struct MapDescriptionOffer: View {
    let draft: MapDescriptionDraft
    let document: MapDocument
    let chat: AgentChatModel
    @State private var reviewing = false

    var body: some View {
        Button("Review map descriptions…") { reviewing = true }
            .accessibilityHint("Edit alternative text and a detailed description without changing the map.")
            .sheet(isPresented: $reviewing) {
                MapDescriptionEditor(draft: draft, document: document, chat: chat)
            }
    }
}

/// Keep both text buffers local to this sheet. Closing it never updates the
/// page, the document history, the clipboard, or a conversation prompt.
struct MapDescriptionEditor: View {
    let draft: MapDescriptionDraft
    let document: MapDocument
    let chat: AgentChatModel
    @State private var short: String
    @State private var detailed: String
    @Environment(\.dismiss) private var dismiss

    init(draft: MapDescriptionDraft, document: MapDocument, chat: AgentChatModel) {
        self.draft = draft
        self.document = document
        self.chat = chat
        _short = State(initialValue: draft.short)
        _detailed = State(initialValue: draft.detailed)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Map descriptions").font(.title2.bold()).accessibilityAddTraits(.isHeader)
            if draft.isCurrent(document), chat.canReviewDescription(draft) {
                Text(draft.review)
                editor("Alternative text", text: $short, minimum: 76)
                editor("Detailed description", text: $detailed, minimum: 184)
                Text("Copy any wording you want to keep. Closing this review discards the edits.")
                    .font(.callout).foregroundStyle(.secondary)
            } else {
                Text("The map or selection changed. Ask for a fresh description.")
            }
            HStack {
                Spacer()
                Button("Close") { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
        .padding(22)
        .frame(minWidth: 520, idealWidth: 590, minHeight: 520)
    }

    private func editor(_ label: String, text: Binding<String>, minimum: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label).font(.headline).accessibilityHidden(true)
            TextEditor(text: text)
                .font(.body)
                .padding(6)
                .frame(minHeight: minimum)
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(.secondary))
                .accessibilityLabel(Text(label))
        }
    }
}
