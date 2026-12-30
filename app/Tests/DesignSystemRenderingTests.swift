// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI
import Testing

/// These render presentation fixtures without presenting a window or running an assistant.
/// They do not qualify live VoiceOver interaction or glass over the Metal canvas.
@MainActor @Suite(.serialized)
struct DesignSystemRenderingTests {
    private func render<V: View>(_ view: V, width: CGFloat, name: String,
                                appearance: NSAppearance.Name = .aqua) throws -> Data {
        _ = NSApplication.shared
        let host = NSHostingView(rootView: view.frame(width: width).padding(16)
            .background(Color(nsColor: .windowBackgroundColor)))
        host.appearance = NSAppearance(named: appearance)
        host.setFrameSize(host.fittingSize)
        // Native TextField/Picker controls cannot be rendered by ImageRenderer.
        // A backing window supplies their AppKit environment but is NEVER ordered
        // on screen, made key or activated. No app window is launched by this test.
        let window = NSWindow(contentRect: host.bounds, styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = host.appearance
        window.contentView = host
        defer { window.close() }
        #expect(!window.isVisible)
        host.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.effectiveAppearance.performAsCurrentDrawingAppearance {
            host.cacheDisplay(in: host.bounds, to: bitmap)
        }
        let image = try #require(bitmap.cgImage, "\(name) must render headlessly")
        #expect(host.bounds.width == width + 32, "\(name) must honor its proposed width")
        #expect(host.bounds.height > 32 && host.bounds.height < 2_000, "\(name) must have finite useful height")
        #expect(image.width > 0 && image.height > 0)
        let data = try #require(bitmap.representation(using: .png, properties: [:]))
        // Sample the actual rendered pixels; a successfully allocated blank image
        // is not sufficient evidence that the controls and text rendered.
        var colors = Set<UInt32>()
        for y in stride(from: 0, to: image.height, by: 3) {
            for x in stride(from: 0, to: image.width, by: 3) {
                if let color = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.deviceRGB) {
                    let red = UInt32((color.redComponent * 255).rounded())
                    let green = UInt32((color.greenComponent * 255).rounded())
                    let blue = UInt32((color.blueComponent * 255).rounded())
                    colors.insert(red << 16 | green << 8 | blue)
                }
            }
        }
        #expect(colors.count > 8, "\(name) must contain rendered component pixels")
        if let directory = ProcessInfo.processInfo.environment["CARTO_DESIGN_SYSTEM_RENDER_DIR"] {
            let root = URL(fileURLWithPath: directory, isDirectory: true)
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
            try data.write(to: root.appendingPathComponent("\(name).png"))
        }
        return data
    }

    @Test func boardStatesRenderInBothAppearances() throws {
        for state in CartoDesignSystemPreview.State.allCases {
            let light = try render(CartoDesignSystemPreview(state: state).environment(\.colorScheme, .light),
                                   width: 680, name: "\(state.rawValue)-light")
            let dark = try render(CartoDesignSystemPreview(state: state).environment(\.colorScheme, .dark),
                                  width: 680, name: "\(state.rawValue)-dark", appearance: .darkAqua)
            #expect(light != dark, "Appearance must change chrome for \(state.rawValue)")
        }
    }

    @Test func accessibilityVariantsRenderActualComponents() throws {
        for appearance in [ColorScheme.light, .dark] {
            _ = try render(CartoDesignSystemPreview(state: .proposal)
                .environment(\.colorScheme, appearance)
                .environment(\.cartoAccessibilityPreview, .init(increasedContrast: true)),
                           width: 680, name: "contrast-\(appearance)",
                           appearance: appearance == .dark ? .darkAqua : .aqua)
            _ = try render(CartoDesignSystemPreview(state: .preparing)
                .environment(\.colorScheme, appearance)
                .environment(\.cartoAccessibilityPreview, .init(reduceMotion: true, reduceTransparency: true)),
                           width: 680, name: "reduced-\(appearance)",
                           appearance: appearance == .dark ? .darkAqua : .aqua)
        }
    }

    @Test func tableRendersEmptyLongAndSwatchValuesAtNarrowWidth() throws {
        let empty = try render(CartoProposalChangeTable(changes: []), width: 230, name: "empty-table")
        let changes = [CartoProposalChange(id: "long", label: "A long changed property on a protected artwork layer",
                                           before: "A deliberately long previous value with units and context",
                                           after: "A deliberately long proposed value which must remain readable"),
                       CartoProposalChange(id: "swatch", label: "Route color", before: "Teal", after: "Warm red",
                                           beforeSwatch: .teal, afterSwatch: .red)]
        let populated = try render(CartoProposalChangeTable(changes: changes), width: 230, name: "long-table")
        #expect(empty != populated)
        _ = try render(CartoFloatingCard(title: "Proposal", subtitle: "Preview only") {
            CartoProposalChangeTable(changes: changes)
            CartoBeforeAfterControl(selection: .constant(.before), isEnabled: false)
        }, width: 260, name: "narrow-card")
    }

    @Test func productionActivityToolbarRendersBoundedStatesAndAccessibilityVariants() throws {
        let document = MapDocument(); defer { document.close() }
        let backend = ChatPresentationBackend()
        backend.documentID = document.engine.documentLifecycleControl().documentId()
        backend.incarnation = UUID(uuidString: document.engine.documentLifecycleControl().incarnationId())
        let model = AgentChatModel(backend: backend)
        #expect(document.installChatPresentationForTesting(model))
        let run = UUID()
        model.consume(.init(runID: run, documentID: model.documentID, revision: 0, value: .stage(.preparing)))
        let light = try render(AgentActivityToolbarView(document: document, onShow: {})
            .environment(\.colorScheme, .light).environment(\.cartoAccessibilityPreview, .init(reduceMotion: true)),
                               width: 150, name: "toolbar-preparing-light-reduced")
        let dark = try render(AgentActivityToolbarView(document: document, onShow: {})
            .environment(\.colorScheme, .dark).environment(\.cartoAccessibilityPreview, .init(reduceMotion: true)),
                              width: 150, name: "toolbar-preparing-dark-reduced", appearance: .darkAqua)
        #expect(light != dark)
        let staticFixture = AgentActivityToolbarView(document: document, onShow: {})
            .environment(\.cartoAccessibilityPreview, .init(increasedContrast: true, reduceMotion: true, reduceTransparency: true))
        let staticFirst = try render(staticFixture, width: 150, name: "toolbar-preparing-contrast")
        let staticAgain = try render(staticFixture, width: 150, name: "toolbar-preparing-contrast-again")
        #expect(staticFirst == staticAgain, "Reduced motion renders a static hourglass rather than indefinite progress")
        model.stop()
        let stopped = try render(AgentActivityToolbarView(document: document, onShow: {})
            .environment(\.cartoAccessibilityPreview, .init(reduceMotion: true)),
                                 width: 150, name: "toolbar-stopping-disabled")
        #expect(stopped != light)
        _ = try render(CartoActivityPill(title: String(repeating: "A long actual activity title ", count: 20),
            detail: "Full actual activity remains available to accessibility", isBusy: true, onShow: {}, onStop: {},
            showAccessibilityLabel: "Show Assistant", isStopEnabled: true)
            .environment(\.cartoAccessibilityPreview, .init(reduceMotion: true)),
                       width: 150, name: "toolbar-long-title")
    }

    @Test func activityAndLayerStatesRenderWithoutRuntime() throws {
        let ready = try render(CartoActivityPill(title: "Proposal ready", onShow: {}),
                               width: 260, name: "ready-activity")
        let stopping = try render(CartoActivityPill(title: "Stopping", detail: "Waiting for actual completion",
                                                   progress: nil, isBusy: true, onShow: {})
            .environment(\.cartoAccessibilityPreview, .init(reduceMotion: true)), width: 260, name: "stopping-activity")
        #expect(ready != stopping)
        _ = try render(VStack {
            CartoLayerRow(title: "Hidden group", subtitle: "Layer group", systemImage: "folder",
                          isVisible: .constant(false), isLocked: .constant(false), isGroup: true)
            CartoLayerRow(title: "Missing protected source", systemImage: "externaldrive",
                          isVisible: .constant(true), isLocked: .constant(true),
                          hasProposal: true, isMissing: true, visibilityEnabled: false, lockingEnabled: false)
            CartoLayerRow(title: "Busy layer", systemImage: "square.3.layers.3d",
                          isVisible: .constant(true), isLocked: .constant(false), isBusy: true)
        }.environment(\.cartoAccessibilityPreview, .init(reduceMotion: true)), width: 260, name: "layer-states")
    }

    /// #508: the permission card and the protection badge render in both appearances.
    @Test func permissionQuestionAndProtectedRowRenderInBothAppearances() throws {
        var images: [Data] = []
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            images.append(try render(CartoFloatingCard(title: "Needs your permission") {
                AgentPermissionQuestionContent(
                    text: AgentChatModel.protectionQuestionText(layerNames: ["Towns"]),
                    onAllowOnce: {}, onKeepProtected: {})
            }, width: 360, name: "permission-\(appearance.rawValue)", appearance: appearance))
        }
        #expect(images[0] != images[1])
        let plain = try render(CartoLayerRow(title: "Towns", systemImage: "map",
                                             isVisible: .constant(true), isLocked: .constant(false)),
                               width: 260, name: "row-plain")
        let protected = try render(CartoLayerRow(title: "Towns", systemImage: "map",
                                                 isVisible: .constant(true), isLocked: .constant(false),
                                                 isAssistantProtected: true),
                                   width: 260, name: "row-protected")
        #expect(plain != protected, "the badge draws")
        _ = try render(CartoLayerRow(title: "Towns", systemImage: "map",
                                     isVisible: .constant(true), isLocked: .constant(true),
                                     isAssistantProtected: true),
                       width: 260, name: "row-protected-dark", appearance: .darkAqua)
    }
}

extension DesignSystemRenderingTests {
    @Test func actualCanvasComposerRendersCompactAndAccessibilityAppearancesWithoutSubmitting() throws {
        let document = MapDocument(); defer { document.close() }
        document.chatModel.composer = "An unsent draft that remains editable while the same Assistant owns its state"
        let original = try document.engine.projectJson()
        let presentation = AgentComposerPresentation()
        #expect(!presentation.isPresented)
        presentation.showAndFocus()
        #expect(presentation.isPresented)
        let light = try render(AgentCanvasOverlay(document: document, presentation: presentation).frame(height: 300),
            width: 300, name: "composer-compact-light")
        let dark = try render(AgentCanvasOverlay(document: document, presentation: presentation)
            .frame(height: 300).environment(\.colorScheme, .dark), width: 300, name: "composer-compact-dark", appearance: .darkAqua)
        #expect(light != dark)
        _ = try render(AgentCanvasOverlay(document: document, presentation: presentation).frame(height: 400)
            .environment(\.cartoAccessibilityPreview, .init(increasedContrast: true, reduceMotion: true, reduceTransparency: true)),
            width: 800, name: "composer-wide-accessibility")
        #expect(try document.engine.projectJson() == original && !document.chatModel.busy)
        #expect(document.chatModel.composer.hasPrefix("An unsent draft"))
    }
}

extension DesignSystemRenderingTests {
    @Test func studioStrokeKeepsUnitValueAndKeyboardFocusInCompactInspector() async throws {
        _ = NSApplication.shared
        let property = NumberProperty(title: "Width", unit: "pt", value: .constant(.constant(10.25)),
                                      defaultValue: 1, range: 0...100, step: 0.1)
        let host = NSHostingView(rootView: property.frame(width: 244).padding(12))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 268, height: 96),
                              styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.close() }
        func editor(_ view: NSView) -> NSTextView? {
            if let field = view as? NSTextView, field.accessibilityLabel() == "Width" { return field }
            for child in view.subviews { if let field = editor(child) { return field } }
            return nil
        }
        host.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(80))
        let field = try #require(editor(host))
        let control = try #require(field.enclosingScrollView)
        #expect(window.makeFirstResponder(field))
        let range = NSRange(location: 3, length: 2)
        field.setSelectedRange(range)
        for look in [NSAppearance.Name.aqua, .darkAqua, .accessibilityHighContrastDarkAqua] {
            window.appearance = NSAppearance(named: look)
            host.layoutSubtreeIfNeeded()
            try await Task.sleep(for: .milliseconds(50))
            #expect(field.accessibilityHelp()?.contains("pt") == true)
            #expect(control.bounds.width >= 72)
            let line = control.layer?.borderWidth ?? 0
            #expect(line >= 2, "Focus in \(look.rawValue)")
            #expect(field.string == "10.25" && field.selectedRange() == range)
            #expect(window.firstResponder === field && !window.isVisible)
        }
    }
}

extension DesignSystemRenderingTests {
    @Test func studioSelectionReportsMixedValuesAndRendersAccessibleStates() throws {
        #expect(StudioLayerSelection.common(["normal", "normal"], format: BlendModes.title) == "Normal")
        #expect(StudioLayerSelection.common(["normal", "multiply"], format: BlendModes.title) == "Mixed")
        #expect(StudioLayerSelection.common([true, false]) { $0 ? "Visible" : "Hidden" } == "Mixed")
        #expect(StudioLayerSelection.common([String](), format: BlendModes.title) == "None")
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            let controls = VStack(alignment: .leading, spacing: 8) {
                StudioHeading("Braided river channels", isTarget: true)
                CartoLayerRow(title: "Rivers", subtitle: "Vector", systemImage: "map",
                              isVisible: .constant(true), isLocked: .constant(true),
                              isSelected: true, lockingEnabled: false, isAssistantProtected: true)
                StudioSwatch(value: .sql("line_color"))
                StudioSwatch(value: .constant(.black), isStroke: true)
                NumberProperty(title: "Width", unit: "pt", value: .constant(.constant(100)),
                               defaultValue: 1, range: 0...100, step: 0.1).disabled(true)
                NumberProperty(title: "Offset", unit: "pt", value: .constant(.sql("1.5")),
                               defaultValue: 0, range: -100...100, step: 0.5)
                StudioNotice(text: "Enter a number in points.", isError: true)
                StudioNotice(text: "Two labels overlap at this scale.")
            }
            .modifier(StudioPanel())
            .environment(\.cartoAccessibilityPreview, .init(increasedContrast: true, reduceTransparency: true))
            _ = try render(controls, width: 244, name: "studio-inspector-\(appearance.rawValue)", appearance: appearance)
        }
    }
}
