// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Board 03 / COLLAB-004. The host supplies truthful activity and Stop behavior.
@MainActor
struct CartoActivityPill: View {
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.cartoAccessibilityPreview) private var preview
    private let title: String
    private let detail: String?
    private let systemImage: String
    private let progress: Double?
    private let isBusy: Bool
    private let onShow: () -> Void
    private let onStop: (() -> Void)?
    private let showAccessibilityLabel: String?
    private let stopAccessibilityLabel: String
    private let isStopEnabled: Bool
    /// What the show and stop actions say they do (help and tooltip); the
    /// Assistant's by default. A network job (#336) names itself.
    private let showHelp: String
    private let stopHelp: String

    init(title: String, detail: String? = nil, systemImage: String = "sparkles",
         progress: Double? = nil, isBusy: Bool = false,
         onShow: @escaping () -> Void, onStop: (() -> Void)? = nil,
         showAccessibilityLabel: String? = nil, stopAccessibilityLabel: String = "Stop Assistant",
         isStopEnabled: Bool = true,
         showHelp: String = "Show Assistant",
         stopHelp: String = "Stop Assistant. Issued results remain observable until they settle.") {
        self.title = title
        self.detail = detail
        self.systemImage = systemImage
        self.progress = progress
        self.isBusy = isBusy
        self.onShow = onShow
        self.onStop = onStop
        self.showAccessibilityLabel = showAccessibilityLabel
        self.stopAccessibilityLabel = stopAccessibilityLabel
        self.isStopEnabled = isStopEnabled
        self.showHelp = showHelp
        self.stopHelp = stopHelp
    }

    var body: some View {
        HStack(spacing: 8) {
            HStack(spacing: 8) {
                if isBusy {
                    CartoBusyIndicator(progress: progress)
                } else {
                    Image(systemName: systemImage)
                }
                Text(title).font(.callout).monospacedDigit()
                    .lineLimit(1).truncationMode(.tail)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityHidden(true)
            .overlay {
                CartoPillActionButton(label: showAccessibilityLabel ?? title, value: detail ?? "",
                    help: detail.map { showHelp + ". " + $0 } ?? showHelp, isEnabled: true, action: onShow)
            }
            if let onStop {
                Image(systemName: "stop.fill")
                    .frame(width: 24, height: 24)
                    .opacity(isStopEnabled ? 1 : 0.4)
                    .accessibilityHidden(true)
                    .overlay {
                        CartoPillActionButton(label: stopAccessibilityLabel, value: "",
                            help: stopHelp,
                            isEnabled: isStopEnabled, action: onStop)
                    }
                    .fixedSize()
            }
        }
        .frame(height: 24)
        .padding(.horizontal, 10)
        .padding(.vertical, 4)
        // Toolbar chrome is a system material, not floating document glass.
        .background {
            if contrast == .increased || reduceTransparency || preview.increasedContrast || preview.reduceTransparency {
                Capsule().fill(.background)
                    .overlay(Capsule().stroke(.primary.opacity(0.5), lineWidth: 1))
            } else {
                Capsule().fill(.regularMaterial)
            }
        }
        .accessibilityElement(children: .contain)
    }
}

/// Real native controls retain keyboard and accessibility actions even when a
/// hostless window has not created SwiftUI's virtual accessibility children.
/// The SwiftUI content above is decorative; these are the only action controls.
@MainActor
private struct CartoPillActionButton: NSViewRepresentable {
    let label: String
    let value: String
    let help: String
    let isEnabled: Bool
    let action: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(action: action) }

    func makeNSView(context: Context) -> NSButton {
        let button = NSButton(title: "", target: context.coordinator, action: #selector(Coordinator.press(_:)))
        button.setButtonType(.momentaryPushIn)
        button.isBordered = false
        button.focusRingType = .default
        return button
    }

    func updateNSView(_ button: NSButton, context: Context) {
        context.coordinator.action = action
        button.isEnabled = isEnabled
        button.setAccessibilityLabel(label)
        button.setAccessibilityValue(value)
        button.setAccessibilityHelp(help)
        // AppKit exposes a cell-backed button's real action element through its
        // NSButtonCell; keep that native element's metadata current as well.
        if let cell = button.cell as? NSButtonCell {
            cell.setAccessibilityLabel(label)
            cell.setAccessibilityValue(value)
            cell.setAccessibilityHelp(help)
        }
        button.toolTip = help
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSButton, context: Context) -> CGSize? {
        CGSize(width: max(24, proposal.width ?? 24), height: max(24, proposal.height ?? 24))
    }

    @MainActor
    final class Coordinator: NSObject {
        var action: () -> Void
        init(action: @escaping () -> Void) { self.action = action }
        @objc func press(_ sender: NSButton) {
            guard sender.isEnabled else { return }
            action()
        }
    }
}
