// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine

/// Presentation of trusted host recovery text. Retry requests one canvas draw;
/// it never mutates a selected model, resource profile or terrain quality.
@MainActor
final class CanvasResourceStatusView: NSVisualEffectView {
    private let text = NSTextField(wrappingLabelWithString: "")
    let retryButton = NSButton(title: "Retry Preview", target: nil, action: nil)
    var onRetry: (() -> Void)?
    var message: String { text.stringValue }

    init() {
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        material = .hudWindow
        blendingMode = .withinWindow
        state = .active
        wantsLayer = true
        layer?.cornerRadius = 8
        isHidden = true
        setAccessibilityIdentifier("canvas-resource-status")
        text.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        text.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        text.preferredMaxLayoutWidth = 420
        retryButton.target = self
        retryButton.action = #selector(retry(_:))
        retryButton.bezelStyle = .rounded
        retryButton.setAccessibilityIdentifier("canvas-resource-retry")
        let content = NSStackView(views: [text, retryButton])
        content.orientation = .horizontal
        content.alignment = .centerY
        content.spacing = 12
        content.translatesAutoresizingMaskIntoConstraints = false
        addSubview(content)
        NSLayoutConstraint.activate([
            content.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12),
            content.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12),
            content.topAnchor.constraint(equalTo: topAnchor, constant: 10),
            content.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -10),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    func update(_ refusal: NativeResourceRefusalReceipt?) {
        text.stringValue = refusal.map { "Preview paused. " + $0.reason } ?? ""
        isHidden = refusal == nil
        retryButton.isEnabled = refusal != nil
    }

    @objc private func retry(_ sender: Any?) { onRetry?() }
}
