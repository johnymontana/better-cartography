// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Where a page sits in the Layout canvas: fitted with its bleed inside the
/// view, less a padding, at one uniform scale so the page keeps its aspect.
/// Pure geometry, in view points, y down like the page.
struct LayoutPageGeometry: Equatable {
    /// View points per page point.
    let scale: Double
    /// The trim box.
    let trim: CGRect
    /// The trim box less the margins.
    let margins: CGRect
    /// The trim box grown by the bleed on every side.
    let bleed: CGRect

    /// `nil` when the view or the page has no area.
    static func fit(_ page: LayoutPageSummary, in size: CGSize, padding: Double = 48) -> LayoutPageGeometry? {
        let w = page.width, h = page.height, b = max(0, page.bleedPt)
        let availableW = Double(size.width) - 2 * padding, availableH = Double(size.height) - 2 * padding
        guard w > 0, h > 0, availableW > 0, availableH > 0 else { return nil }
        let scale = min(availableW / (w + 2 * b), availableH / (h + 2 * b))
        guard scale.isFinite, scale > 0 else { return nil }
        let trim = CGRect(x: (Double(size.width) - w * scale) / 2, y: (Double(size.height) - h * scale) / 2,
                          width: w * scale, height: h * scale)
        let top = page.margin(.top) * scale, right = page.margin(.right) * scale
        let bottom = page.margin(.bottom) * scale, left = page.margin(.left) * scale
        let margins = CGRect(x: trim.minX + left, y: trim.minY + top,
                             width: max(0, trim.width - left - right), height: max(0, trim.height - top - bottom))
        return LayoutPageGeometry(scale: scale, trim: trim, margins: margins,
                                  bleed: trim.insetBy(dx: -b * scale, dy: -b * scale))
    }

    /// A ruler guide's line across the trim box.
    func line(_ guide: LayoutGuide) -> (CGPoint, CGPoint) {
        switch guide.axis {
        case .vertical:
            let x = trim.minX + guide.positionPt * scale
            return (CGPoint(x: x, y: trim.minY), CGPoint(x: x, y: trim.maxY))
        case .horizontal:
            let y = trim.minY + guide.positionPt * scale
            return (CGPoint(x: trim.minX, y: y), CGPoint(x: trim.maxX, y: y))
        }
    }
}

/// The Layout workspace's center (board 18): the selected page on the
/// pasteboard with its margin, bleed and ruler guides. Guides are workspace
/// chrome and never output; the page's artwork is drawn from the display
/// list by #843, not here.
@MainActor
struct LayoutPageCanvas: View {
    @Bindable var model: LayoutWorkspaceModel
    @State private var addingCustom = false

    var body: some View {
        ZStack {
            Color(nsColor: .underPageBackgroundColor).ignoresSafeArea()
            if let page = model.selectedPage {
                GeometryReader { proxy in
                    Canvas { context, size in
                        guard let geometry = LayoutPageGeometry.fit(page, in: size) else { return }
                        Self.draw(&context, page: page, geometry: geometry)
                    }
                    .frame(width: proxy.size.width, height: proxy.size.height)
                }
                .accessibilityElement()
                // The page's own name ("Page 1", "Poster"), never "Page Page 1".
                .accessibilityLabel(page.name)
                .accessibilityValue(Self.spokenSummary(page, unit: model.unit))
                .accessibilityAddTraits(.isImage)
                .overlay(alignment: .bottomTrailing) {
                    LayoutPageStrip(page: page, unit: model.unit).padding(16)
                }
            } else if let message = model.pageListError {
                ContentUnavailableView("Pages Unavailable", systemImage: "exclamationmark.triangle",
                                       description: Text(message))
            } else {
                ContentUnavailableView {
                    Label("No Pages", systemImage: "doc.richtext")
                } description: {
                    Text("Add a page to set its size, margins and bleed.")
                } actions: {
                    LayoutAddPageMenu(model: model, custom: { addingCustom = true })
                        .fixedSize()
                }
            }
        }
        .sheet(isPresented: $addingCustom) { LayoutCustomPageSheet(model: model) }
    }

    static func draw(_ context: inout GraphicsContext, page: LayoutPageSummary, geometry g: LayoutPageGeometry) {
        context.drawLayer { layer in
            layer.addFilter(.shadow(color: .black.opacity(0.22), radius: 16, y: 5))
            layer.fill(Path(g.trim), with: .color(.white))
        }
        if page.bleedPt > 0 {
            context.stroke(Path(g.bleed), with: .color(.red.opacity(0.6)),
                           style: StrokeStyle(lineWidth: 0.8, dash: [5, 4]))
        }
        if g.margins != g.trim {
            context.stroke(Path(g.margins), with: .color(.blue.opacity(0.45)),
                           style: StrokeStyle(lineWidth: 0.6, dash: [3, 3]))
        }
        for guide in page.guides {
            let (a, b) = g.line(guide)
            var path = Path(); path.move(to: a); path.addLine(to: b)
            context.stroke(path, with: .color(.cyan.opacity(0.8)), lineWidth: 0.6)
        }
        context.stroke(Path(g.trim), with: .color(.black.opacity(0.18)), lineWidth: 0.5)
    }

    /// VoiceOver's value for the page: "A2 landscape, 594 × 420 mm, margins
    /// 12 mm, bleed 3 mm".
    static func spokenSummary(_ page: LayoutPageSummary, unit: LayoutLengthUnit) -> String {
        let margins = page.uniformMargin.map { "margins \(unit.label($0))" }
            ?? "margins " + LayoutMarginSide.allCases.map { "\($0.title.lowercased()) \(unit.label(page.margin($0)))" }
                .joined(separator: ", ")
        return "\(page.sizeTitle), \(page.dimensions(in: unit)), \(margins), bleed \(unit.label(page.bleedPt))"
    }
}

/// The physical-size strip at the canvas's corner: "A2 landscape · 594 × 420
/// mm · bleed 3 mm".
@MainActor
struct LayoutPageStrip: View {
    let page: LayoutPageSummary
    let unit: LayoutLengthUnit

    static func text(_ page: LayoutPageSummary, unit: LayoutLengthUnit) -> String {
        var parts = [page.sizeTitle, page.dimensions(in: unit)]
        if page.bleedPt > 0 { parts.append("bleed \(unit.label(page.bleedPt))") }
        return parts.joined(separator: " · ")
    }

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "ruler").accessibilityHidden(true)
            Text(Self.text(page, unit: unit))
        }
        .font(.caption)
        .foregroundStyle(.secondary)
        .padding(.horizontal, 10).padding(.vertical, 6)
        .cartoFloatingSurface(in: Capsule())
        .accessibilityElement(children: .combine)
    }
}
