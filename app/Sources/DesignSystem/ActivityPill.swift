// Better Cartography — proprietary, see app/LICENSE.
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

    init(title: String, detail: String? = nil, systemImage: String = "sparkles",
         progress: Double? = nil, isBusy: Bool = false,
         onShow: @escaping () -> Void, onStop: (() -> Void)? = nil,
         showAccessibilityLabel: String? = nil, stopAccessibilityLabel: String = "Stop Assistant",
         isStopEnabled: Bool = true) {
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
    }

    var body: some View {
        HStack(spacing: 8) {
            Button(action: onShow) {
                HStack(spacing: 8) {
                    if isBusy {
                        CartoBusyIndicator(progress: progress)
                    } else {
                        Image(systemName: systemImage).accessibilityHidden(true)
                    }
                    Text(title).font(.callout).monospacedDigit()
                        .lineLimit(1).truncationMode(.tail)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(showAccessibilityLabel ?? title)
            .accessibilityValue(detail ?? "")
            .help(detail.map { "Show Assistant. " + $0 } ?? "Show Assistant")
            if let onStop {
                Button(action: onStop) {
                    Image(systemName: "stop.fill")
                        .frame(width: 24, height: 24)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.borderless)
                .fixedSize()
                .disabled(!isStopEnabled)
                .accessibilityLabel(stopAccessibilityLabel)
                .help("Stop Assistant. Issued results remain observable until they settle.")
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
