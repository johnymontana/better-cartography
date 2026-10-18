// Better Cartography — proprietary, see app/LICENSE.
#if DEBUG
import SwiftUI

/// Presentation fixtures, not a second assistant or a production demo mode.
/// Compare native concept v0.2 boards 01/03 (and board 02 for dark chrome).
@MainActor
struct CartoDesignSystemPreview: View {
    enum State: String, CaseIterable {
        case proposal, preparing, question, stale
    }

    let state: State
    @State private var text = ""
    @State private var comparison = CartoComparison.after
    @State private var visible = true
    @State private var locked = false
    @FocusState private var focused: Bool

    static let changes = [
        CartoProposalChange(id: "color", label: "Route color", before: "Teal", after: "Warm red",
                            beforeSwatch: Color(red: 0.12, green: 0.44, blue: 0.48),
                            afterSwatch: Color(red: 0.73, green: 0.20, blue: 0.13)),
        CartoProposalChange(id: "width", label: "Route width", before: "3.0 pt", after: "3.6 pt"),
        CartoProposalChange(id: "casing", label: "Casing width", before: "1.5 pt", after: "1.8 pt"),
        CartoProposalChange(id: "opacity", label: "Contour opacity", before: "55%", after: "40%"),
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            CartoActivityPill(title: activityTitle, detail: "On-device assistant",
                              systemImage: state == .stale ? "exclamationmark.triangle" : "sparkles",
                              progress: state == .preparing ? 0.5 : nil,
                              isBusy: state == .preparing, onShow: {},
                              onStop: state == .preparing ? {} : nil)
            HStack(alignment: .top, spacing: 20) {
                VStack(spacing: 4) {
                    CartoLayerRow(title: "High Route", subtitle: "Line artwork", systemImage: "point.topleft.down.to.point.bottomright.curvepath",
                                  isVisible: $visible, isLocked: $locked,
                                  hasProposal: state == .proposal, isSelected: true)
                    CartoLayerRow(title: "Peak Labels", subtitle: "Manual labels", systemImage: "mountain.2",
                                  isVisible: .constant(true), isLocked: .constant(false),
                                  isAssistantProtected: true)
                    CartoLayerRow(title: "Contours", subtitle: "Derived · 50 m", systemImage: "circle",
                                  isVisible: .constant(true), isLocked: .constant(false),
                                  hasProposal: state == .proposal, isBusy: state == .preparing)
                    CartoLayerRow(title: "trails.gpkg", subtitle: "Source data", systemImage: "externaldrive",
                                  isVisible: .constant(true), isLocked: .constant(true),
                                  visibilityEnabled: false, lockingEnabled: false)
                }
                .padding(8)
                .frame(width: 260)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
                card
            }
            CartoComposerField(text: $text, focus: $focused,
                               context: .init(title: "High Route", systemImage: "point.topleft.down.to.point.bottomright.curvepath"),
                               placeholder: state == .preparing ? "Working on it…" : "Refine the proposal…",
                               isBusy: state == .preparing, canSubmit: !text.isEmpty,
                               onSubmit: {}, onRemoveContext: {}, onStop: {})
                .frame(maxWidth: 600)
        }
        .padding(24)
        .frame(width: 680, alignment: .leading)
        .background(Color(nsColor: .windowBackgroundColor))
    }

    private var activityTitle: String {
        switch state {
        case .proposal: "Proposal ready"
        case .preparing: "Preparing · 3 of 4"
        case .question: "Waiting for you"
        case .stale: "Proposal out of date"
        }
    }

    @ViewBuilder private var card: some View {
        switch state {
        case .preparing:
            CartoFloatingCard(title: "Preparing", subtitle: "On-device") {
                Text("“Make the High Route a little quieter”")
                    .font(.callout).foregroundStyle(.secondary)
                Label("Reading context — High Route", systemImage: "checkmark.circle.fill")
                Label("Keeping protected layers", systemImage: "checkmark.circle.fill")
                HStack(spacing: 8) {
                    CartoBusyIndicator(progress: nil)
                    Text("Comparing contrast against relief and contours")
                }
                HStack {
                    Text("The map is unchanged until you apply.")
                        .font(.caption).foregroundStyle(.secondary)
                    Spacer()
                    Button("Stop") {}
                }
            }
        case .question:
            CartoFloatingCard(title: "Needs your permission") {
                Text("Peak Labels is protected. Allow this proposal to change it once?")
                    .font(.callout)
                HStack {
                    Spacer()
                    Button("Keep Protected") {}
                    Button("Allow Once") {}.buttonStyle(.glassProminent)
                }
            }
        case .proposal, .stale:
            CartoFloatingCard(title: "Proposal", subtitle: "4 changes · one undo step") {
                Text("Bring the High Route forward").font(.title3.weight(.semibold))
                Text("A warm red on a light casing is the strongest figure on this palette; contours step back to make room.")
                    .font(.callout).foregroundStyle(.secondary)
                CartoProposalChangeTable(changes: Self.changes)
                if state == .stale {
                    Label("You edited the map after this was prepared. Your edit is kept.",
                          systemImage: "exclamationmark.triangle")
                        .font(.caption)
                    Button("Re-prepare") {}.controlSize(.small)
                } else {
                    CartoBeforeAfterControl(selection: $comparison)
                }
                HStack {
                    Button("Discard") {}
                    Button("Refine…") {}
                    Spacer()
                    Button("Apply") {}.buttonStyle(.glassProminent).disabled(state == .stale)
                }
            }
        }
    }
}

#Preview("01 Proposal · Light") {
    CartoDesignSystemPreview(state: .proposal).preferredColorScheme(.light)
}
#Preview("01 Proposal · Dark") {
    CartoDesignSystemPreview(state: .proposal).preferredColorScheme(.dark)
}
#Preview("03 Preparing · Light") {
    CartoDesignSystemPreview(state: .preparing).preferredColorScheme(.light)
}
#Preview("03 Preparing · Dark") {
    CartoDesignSystemPreview(state: .preparing).preferredColorScheme(.dark)
}
#Preview("Question · Light") {
    CartoDesignSystemPreview(state: .question).preferredColorScheme(.light)
}
#Preview("Question · Dark") {
    CartoDesignSystemPreview(state: .question).preferredColorScheme(.dark)
}
#Preview("Stale · Light") {
    CartoDesignSystemPreview(state: .stale).preferredColorScheme(.light)
}
#Preview("Stale · Dark") {
    CartoDesignSystemPreview(state: .stale).preferredColorScheme(.dark)
}
#Preview("Increased contrast · Light") {
    CartoDesignSystemPreview(state: .proposal).preferredColorScheme(.light)
        .environment(\.cartoAccessibilityPreview, .init(increasedContrast: true))
}
#Preview("Increased contrast · Dark") {
    CartoDesignSystemPreview(state: .proposal).preferredColorScheme(.dark)
        .environment(\.cartoAccessibilityPreview, .init(increasedContrast: true))
}
#Preview("Reduced motion · Light") {
    CartoDesignSystemPreview(state: .preparing).preferredColorScheme(.light)
        .environment(\.cartoAccessibilityPreview, .init(reduceMotion: true))
}
#Preview("Reduced motion · Dark") {
    CartoDesignSystemPreview(state: .preparing).preferredColorScheme(.dark)
        .environment(\.cartoAccessibilityPreview, .init(reduceMotion: true))
}
#endif
