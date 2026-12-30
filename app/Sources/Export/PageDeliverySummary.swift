// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import os
import SwiftUI

/// Time the work without logging document names, paths or profile data.
final class PageExportTiming {
    private static let intervals = OSSignposter(subsystem: "com.bettercartography.app", category: "print")
    static func start(_ name: StaticString) -> OSSignpostIntervalState {
        intervals.beginInterval(name, id: intervals.makeSignpostID())
    }
    static func end(_ name: StaticString, _ state: OSSignpostIntervalState) {
        intervals.endInterval(name, state)
    }

    private let opened = ContinuousClock.now
    private let interval = PageExportTiming.start("Export sheet first paint")
    private(set) var firstPaint: Duration?
    func painted() {
        guard firstPaint == nil else { return }
        firstPaint = opened.duration(to: .now)
        Self.end("Export sheet first paint", interval)
    }
}

struct PageExportFirstFrame: NSViewRepresentable {
    let runner: PageExportRunner
    final class Probe: NSView {
        weak var timing: PageExportTiming?
        override func draw(_ dirtyRect: NSRect) {
            super.draw(dirtyRect)
            if window != nil { timing?.painted() }
        }
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }
    func makeNSView(context: Context) -> Probe {
        let probe = Probe()
        probe.setAccessibilityElement(false)
        return probe
    }
    func updateNSView(_ view: Probe, context: Context) { view.timing = runner.timing }
}

struct PageDeliverySummary: View {
    let settings: PagePrintSettings
    let reviewed: PagePrintReport?

    private var scope: String {
        switch settings.pages.type {
        case "all": return "All pages"
        case "first": return "First page"
        default: return settings.pages.page_ids?.joined(separator: ", ") ?? "No pages"
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            LabeledContent("Scope", value: scope)
            if let profile = settings.profile {
                LabeledContent("Output intent", value: profile.reference ?? (profile.type == "fogra39" ? "FOGRA39" : "Document CMYK"))
            }
            if let fonts = settings.fonts {
                LabeledContent("Fonts", value: fonts.replacingOccurrences(of: "_", with: " ").capitalized)
            }
            if let dpi = settings.dpi {
                LabeledContent(settings.format == "pdf" ? "Effects" : "Resolution", value: dpi.formatted() + " dpi")
            }
            LabeledContent("Bleed", value: settings.bleed ? "Included" : "Excluded")
            if let reviewed {
                Text("\(reviewed.page_ids.count) pages · Rev. \(reviewed.preflight.revision)")
                    .monospacedDigit().foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(10).background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 8))
    }
}
