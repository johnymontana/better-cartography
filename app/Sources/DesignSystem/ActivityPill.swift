// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// Board 03 / COLLAB-004. The host supplies truthful activity and Stop behavior.
@MainActor
struct CartoActivityPill: View {
    private let title: String
    private let detail: String?
    private let systemImage: String
    private let progress: Double?
    private let isBusy: Bool
    private let onShow: () -> Void
    private let onStop: (() -> Void)?

    init(title: String, detail: String? = nil, systemImage: String = "sparkles",
         progress: Double? = nil, isBusy: Bool = false,
         onShow: @escaping () -> Void, onStop: (() -> Void)? = nil) {
        self.title = title
        self.detail = detail
        self.systemImage = systemImage
        self.progress = progress
        self.isBusy = isBusy
        self.onShow = onShow
        self.onStop = onStop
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
                        .fixedSize(horizontal: false, vertical: true)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(title)
            .accessibilityValue(detail ?? "")
            .help(detail ?? "Show assistant activity")
            if let onStop {
                Button(action: onStop) {
                    Image(systemName: "stop.fill")
                }
                .buttonStyle(.borderless)
                .accessibilityLabel("Stop assistant")
                .help("Stop the assistant (⌘.)")
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        // Toolbar chrome is a system material, not floating document glass.
        .background(.regularMaterial, in: Capsule())
        .accessibilityElement(children: .contain)
    }
}
