// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct CartoComposerContext: Equatable {
    let title: String
    let systemImage: String

    init(title: String, systemImage: String) {
        self.title = title
        self.systemImage = systemImage
    }
}

@MainActor
struct CartoContextChip: View {
    private let context: CartoComposerContext
    private let onRemove: (() -> Void)?

    init(context: CartoComposerContext, onRemove: (() -> Void)? = nil) {
        self.context = context
        self.onRemove = onRemove
    }

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: context.systemImage).accessibilityHidden(true)
            Text(context.title).lineLimit(2)
            if let onRemove {
                Button(action: onRemove) {
                    Image(systemName: "xmark").font(.system(size: 8, weight: .bold))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Remove \(context.title) from assistant context")
                .help("Remove from assistant context")
            }
        }
        .font(.caption.weight(.medium))
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(.tint.opacity(0.14), in: Capsule())
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Assistant context: \(context.title)")
    }
}

/// Board 01 / #507. Focus, text and actions remain owned by the calling surface.
@MainActor
struct CartoComposerField: View {
    @Binding private var text: String
    private let focus: FocusState<Bool>.Binding
    private let context: CartoComposerContext?
    private let placeholder: String
    private let isBusy: Bool
    private let canSubmit: Bool
    private let onSubmit: () -> Void
    private let onRemoveContext: (() -> Void)?
    private let onStop: (() -> Void)?
    private let isInputEnabled: Bool?
    private let allowsBusySubmission: Bool
    private let isStopEnabled: Bool

    init(text: Binding<String>, focus: FocusState<Bool>.Binding,
         context: CartoComposerContext? = nil,
         placeholder: String = "Describe a change to your map…",
         isBusy: Bool = false, canSubmit: Bool = true,
         onSubmit: @escaping () -> Void, onRemoveContext: (() -> Void)? = nil,
         onStop: (() -> Void)? = nil, isInputEnabled: Bool? = nil,
         allowsBusySubmission: Bool = false, isStopEnabled: Bool = true) {
        _text = text
        self.focus = focus
        self.context = context
        self.placeholder = placeholder
        self.isBusy = isBusy
        self.canSubmit = canSubmit
        self.onSubmit = onSubmit
        self.onRemoveContext = onRemoveContext
        self.onStop = onStop
        self.isInputEnabled = isInputEnabled
        self.allowsBusySubmission = allowsBusySubmission
        self.isStopEnabled = isStopEnabled
    }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "sparkles")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(.tint)
                .accessibilityHidden(true)
            if let context {
                CartoContextChip(context: context, onRemove: onRemoveContext)
                    .frame(maxWidth: 160)
                    .layoutPriority(1)
            }
            TextField(placeholder, text: $text)
                .textFieldStyle(.plain)
                .font(.system(size: 14))
                .focused(focus)
                .disabled(!(isInputEnabled ?? !isBusy))
                .accessibilityLabel("Ask assistant")
                .onSubmit {
                    if canSubmit && (!isBusy || allowsBusySubmission) { onSubmit() }
                }
            if isBusy {
                if let onStop {
                    Button(action: onStop) {
                        Image(systemName: "stop.circle.fill")
                            .font(.system(size: 22))
                    }
                    .buttonStyle(.plain)
                    .disabled(!isStopEnabled)
                    .accessibilityLabel("Stop assistant")
                    .help("Stop the assistant (⌘.)")
                } else {
                    CartoBusyIndicator(progress: nil)
                }
            } else {
                Button(action: onSubmit) {
                    Image(systemName: "arrow.up.circle.fill")
                        .font(.system(size: 22))
                }
                .buttonStyle(.plain)
                .disabled(!canSubmit)
                .accessibilityLabel("Send to assistant")
                .help("Send to assistant")
            }
        }
        .padding(.leading, 16)
        .padding(.trailing, 10)
        .padding(.vertical, 10)
        .frame(minHeight: 46)
        .cartoFloatingSurface(in: Capsule())
        .accessibilityElement(children: .contain)
    }
}
