// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// Native concept v0.2 boards 01/03; DS-GLASS (D6). This is chrome only.
@MainActor
struct CartoFloatingCard<Content: View>: View {
    private let title: String
    private let subtitle: String?
    private let content: Content

    init(title: String, subtitle: String? = nil, @ViewBuilder content: () -> Content) {
        self.title = title
        self.subtitle = subtitle
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: "sparkles")
                    .foregroundStyle(.tint)
                    .accessibilityHidden(true)
                Text(title).font(.subheadline.weight(.semibold))
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 4)
                if let subtitle {
                    Text(subtitle).font(.caption2).foregroundStyle(.secondary)
                        .multilineTextAlignment(.trailing)
                }
            }
            content
        }
        .padding(16)
        .frame(maxWidth: 330, alignment: .leading)
        .cartoFloatingSurface(in: RoundedRectangle(cornerRadius: 22))
        .accessibilityElement(children: .contain)
    }
}

/// Glass is reserved for surfaces floating over document content. Opaque chrome
/// keeps the same hierarchy when increased contrast or reduced transparency is on.
@MainActor
private struct CartoFloatingSurface<S: Shape>: ViewModifier {
    let shape: S
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.cartoAccessibilityPreview) private var preview

    func body(content: Content) -> some View {
        if contrast == .increased || reduceTransparency || preview.increasedContrast || preview.reduceTransparency {
            content
                .background(.background, in: shape)
                .overlay(shape.stroke(.primary.opacity(0.5), lineWidth: 1))
        } else {
            content.glassEffect(.regular, in: shape)
        }
    }
}

extension View {
    @MainActor
    func cartoFloatingSurface<S: Shape>(in shape: S) -> some View {
        modifier(CartoFloatingSurface(shape: shape))
    }
}

/// Never run decorative indefinite motion when the user requests reduced motion.
@MainActor
struct CartoBusyIndicator: View {
    let progress: Double?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.cartoAccessibilityPreview) private var preview

    var body: some View {
        Group {
            if let progress, progress.isFinite {
                ProgressView(value: min(1, max(0, progress)))
                    .progressViewStyle(.circular)
                    .controlSize(.small)
            } else if reduceMotion || preview.reduceMotion {
                Image(systemName: "hourglass")
            } else {
                ProgressView().controlSize(.small)
            }
        }
        .frame(width: 16, height: 16)
        // The enclosing control carries the caller's actual progress description.
        .accessibilityHidden(true)
    }
}

/// SwiftUI's accessibility environment is read-only. These additive presentation
/// overrides exercise the same components in previews/tests without changing the
/// user's macOS settings or depending on underscored SDK setters.
struct CartoAccessibilityPreviewOptions: Equatable, Sendable {
    var increasedContrast = false
    var reduceMotion = false
    var reduceTransparency = false
}

#if DEBUG
private struct CartoAccessibilityPreviewKey: EnvironmentKey {
    static let defaultValue = CartoAccessibilityPreviewOptions()
}

extension EnvironmentValues {
    var cartoAccessibilityPreview: CartoAccessibilityPreviewOptions {
        get { self[CartoAccessibilityPreviewKey.self] }
        set { self[CartoAccessibilityPreviewKey.self] = newValue }
    }
}
#else
extension EnvironmentValues {
    var cartoAccessibilityPreview: CartoAccessibilityPreviewOptions { .init() }
}
#endif
