// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Board 01 / SH-03, COLLAB-002. The list owner supplies selection and commands.
@MainActor
struct CartoLayerRow: View {
    private let title: String
    private let subtitle: String?
    private let systemImage: String
    @Binding private var isVisible: Bool
    @Binding private var isLocked: Bool
    private let hasProposal: Bool
    private let isSelected: Bool
    private let isBusy: Bool
    private let isMissing: Bool
    private let isGroup: Bool
    private let visibilityEnabled: Bool
    private let lockingEnabled: Bool
    private let isAssistantProtected: Bool
    private let preview: [SymbolLayerSpec]
    private let inheritedProtection: Bool
    private let toggleProtection: (() -> Void)?

    /// The help and accessibility text of the protection badge (#508).
    static let assistantProtectionHelp = "Protected from the assistant — it asks before changing this layer"

    init(title: String, subtitle: String? = nil, systemImage: String,
         isVisible: Binding<Bool>, isLocked: Binding<Bool>,
         hasProposal: Bool = false, isSelected: Bool = false, isBusy: Bool = false,
         isMissing: Bool = false, isGroup: Bool = false,
         visibilityEnabled: Bool = true, lockingEnabled: Bool = true,
         isAssistantProtected: Bool = false, preview: [SymbolLayerSpec] = [],
         inheritedProtection: Bool = false, toggleProtection: (() -> Void)? = nil) {
        self.title = title
        self.subtitle = subtitle
        self.systemImage = systemImage
        _isVisible = isVisible
        _isLocked = isLocked
        self.hasProposal = hasProposal
        self.isSelected = isSelected
        self.isBusy = isBusy
        self.isMissing = isMissing
        self.isGroup = isGroup
        self.visibilityEnabled = visibilityEnabled
        self.lockingEnabled = lockingEnabled
        self.isAssistantProtected = isAssistantProtected
        self.preview = preview
        self.inheritedProtection = inheritedProtection
        self.toggleProtection = toggleProtection
    }

    var body: some View {
        HStack(spacing: 6) {
            if !preview.isEmpty {
                SymbolPreview(layers: preview)
                    .frame(width: 22).help("Color sample from the first symbol rule")
                    .accessibilityLabel("Color sample from the first symbol rule")
            } else {
                Image(systemName: isGroup ? "folder" : systemImage)
                    .frame(width: 22).accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(title).fontWeight(isGroup || isSelected ? .semibold : .regular)
                    .fixedSize(horizontal: false, vertical: true)
                if let subtitle {
                    Text(subtitle).font(.caption).foregroundStyle(.secondary)
                        .lineLimit(2).help(subtitle)
                }
            }
            .foregroundStyle(isVisible ? .primary : .secondary)
            Spacer(minLength: 4)
            if isMissing {
                Image(systemName: "exclamationmark.triangle")
                    .accessibilityLabel("Missing source")
                    .help("Missing source")
            }
            if isBusy { CartoBusyIndicator(progress: nil).accessibilityHidden(false).accessibilityLabel("Busy") }
            if hasProposal {
                Image(systemName: "sparkles").foregroundStyle(.tint)
                    .accessibilityLabel("Changed by pending proposal")
                    .help("Changed by the pending proposal")
            }
            if let toggleProtection {
                Button(action: toggleProtection) {
                    Image(systemName: isAssistantProtected ? "shield.fill" : "shield")
                        .font(.caption).frame(width: 18, height: 22)
                }
                .buttonStyle(.borderless)
                .disabled(inheritedProtection)
                .accessibilityLabel(isAssistantProtected ? "Allow assistant changes to \(title)" : "Protect \(title) from assistant")
                .accessibilityValue(inheritedProtection ? "Protected by group" : isAssistantProtected ? "Protected" : "Unprotected")
                .help(inheritedProtection ? "Protected by group" : isAssistantProtected ? Self.assistantProtectionHelp :
                      "Ask before assistant changes. Manual edits stay available.")
            } else if isAssistantProtected {
                Image(systemName: "shield.fill")
                    .font(.caption).foregroundStyle(.secondary)
                    .accessibilityLabel("Protected from Assistant")
                    .help(Self.assistantProtectionHelp)
            }
            Button { isLocked.toggle() } label: {
                Image(systemName: isLocked ? "lock.fill" : "lock.open")
                    .font(.caption)
            }
            .buttonStyle(.borderless)
            .disabled(!lockingEnabled)
            .accessibilityLabel(isLocked ? "Unlock \(title)" : "Lock \(title)")
            .accessibilityValue(isLocked ? "Locked" : "Unlocked")
            .help(isLocked ? "Unlock layer" : "Lock layer")
            Button { isVisible.toggle() } label: {
                Image(systemName: isVisible ? "eye" : "eye.slash")
            }
            .buttonStyle(.borderless)
            .disabled(!visibilityEnabled)
            .accessibilityLabel(isVisible ? "Hide \(title)" : "Show \(title)")
            .accessibilityValue(isVisible ? "Visible" : "Hidden")
            .help(isVisible ? "Hide layer" : "Show layer")
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 5)
        // The native List owns the selection background. The selected trait and
        // heavier name keep selection legible without relying on that color.
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
        .accessibilityValue(accessibilityStatus)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    private var accessibilityStatus: String {
        var values = [isVisible ? "Visible" : "Hidden", isLocked ? "Locked" : "Unlocked"]
        if isAssistantProtected { values.append("Protected from Assistant") }
        if hasProposal { values.append("Changed by pending proposal") }
        if isMissing { values.append("Missing source") }
        if isBusy { values.append("Busy") }
        return values.joined(separator: ", ")
    }
}
