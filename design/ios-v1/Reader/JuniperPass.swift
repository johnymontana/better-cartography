import SwiftUI

/// A fictional plate for the study. No tile loader, renderer or sensor input.
struct JuniperPass: View {
    var angle = 0.0
    var zoom = 1.0
    var recording = false
    var selected = false
    var alternate = false
    var showTrails = true
    var showWater = true

    private let water = Color(red: 0.27, green: 0.58, blue: 0.65)
    private let shore = Color(red: 0.12, green: 0.43, blue: 0.51)
    private let trail = Color(red: 0.71, green: 0.27, blue: 0.11)
    private let ink = Color(red: 0.22, green: 0.27, blue: 0.20)

    var body: some View {
        Canvas { g, size in
            let scale = max(size.width / 760, size.height / 840) * zoom
            g.translateBy(x: size.width / 2, y: size.height / 2)
            g.rotate(by: .degrees(angle))
            g.scaleBy(x: scale, y: scale)
            g.translateBy(x: -205, y: -411)
            let half = Int(hypot(size.width, size.height) / (scale * 2)) + 4
            relief(&g, half: half)
            if showWater { watercourses(&g) }
            if showTrails { paths(&g) }
            type(&g)
        }
        .accessibilityHidden(true)
    }

    // Nested contours share the same warping as their elevation tints.
    private func relief(_ g: inout GraphicsContext, half: Int) {
        let forests = Color(red: 0.71, green: 0.81, blue: 0.67)
        let meadows = Color(red: 0.89, green: 0.91, blue: 0.79)
        let alpine = Color(red: 0.96, green: 0.92, blue: 0.80)
        let line = Color(red: 0.49, green: 0.39, blue: 0.19)
        let bounds = CGRect(x: 205 - half, y: 411 - half, width: half * 2, height: half * 2)
        g.fill(
            Path(bounds),
            with: .linearGradient(
                Gradient(colors: [meadows, forests, meadows]), startPoint: bounds.origin,
                endPoint: CGPoint(x: bounds.maxX, y: bounds.maxY)
            ))
        for (cx, cy, rotation, scale) in [
            (-120.0, 250.0, 0.55, 1.05), (104.0, 749.0, 0.28, 1.15),
            (383.0, 178.0, -0.75, 1.24), (510.0, 640.0, 0.85, 1.24),
            (-208.0, 783.0, 0.2, 1.0), (183.0, -176.0, 0.50, 1.22),
            (29.0, 398.0, 0.19, 0.70),
        ] {
            var ridge = g
            ridge.translateBy(x: cx, y: cy)
            ridge.scaleBy(x: scale, y: scale)
            ridge.rotate(by: .radians(rotation))
            for level in (1...34).reversed() {
                let r = Double(level) * 6
                var contour = Path()
                for n in 0..<160 {
                    let a = Double(n) * .pi / 80
                    let slope = 1.1 + 0.19 * sin(3 * a + 0.25) + 0.1 * sin(5 * a + r / 108)
                    let ripple = 0.058 * sin(11 * a - r / 88) + 0.023 * cos(23 * a + r / 64)
                    let d = r * (slope + ripple)
                    let point = CGPoint(x: (d * cos(a) + r * 0.15) * 0.66, y: d * sin(a))
                    if n == 0 { contour.move(to: point) } else { contour.addLine(to: point) }
                }
                contour.closeSubpath()
                let tint = level < 20 ? alpine : meadows
                ridge.fill(
                    contour,
                    with: .linearGradient(
                        Gradient(colors: [tint.opacity(0.16), tint.opacity(0.06), ink.opacity(0.024)]),
                        startPoint: CGPoint(x: -r * 0.65, y: -r),
                        endPoint: CGPoint(x: r * 0.65, y: r)
                    ))
                let index = level.isMultiple(of: 5)
                ridge.stroke(
                    contour, with: .color(line.opacity(index ? 0.43 : 0.27)),
                    lineWidth: index ? 0.94 : 0.53)
            }
        }
    }

    private func watercourses(_ g: inout GraphicsContext) {
        let fork = Path { p in
            p.move(to: CGPoint(x: -240, y: -44))
            p.addCurve(
                to: CGPoint(x: 88, y: 97), control1: CGPoint(x: 2, y: 66), control2: CGPoint(x: 1, y: 15))
            p.addCurve(
                to: CGPoint(x: 205, y: 320), control1: CGPoint(x: 207, y: 163),
                control2: CGPoint(x: 104, y: 226))
            p.addCurve(
                to: CGPoint(x: 294, y: 549), control1: CGPoint(x: 250, y: 396),
                control2: CGPoint(x: 299, y: 397))
            p.addCurve(
                to: CGPoint(x: 279, y: 939), control1: CGPoint(x: 290, y: 677),
                control2: CGPoint(x: 163, y: 678))
        }
        g.stroke(fork, with: .color(.white.opacity(0.8)), lineWidth: 4.6)
        g.stroke(fork, with: .color(water), lineWidth: 2.5)
        let lake = Path { p in
            p.move(to: CGPoint(x: 127, y: 244))
            func bend(_ x: Double, _ y: Double, _ u: Double, _ v: Double) {
                p.addQuadCurve(to: CGPoint(x: x, y: y), control: CGPoint(x: u, y: v))
            }
            bend(174, 264, 168, 236)
            bend(233, 297, 189, 302)
            bend(268, 326, 251, 287)
            bend(301, 389, 259, 357)
            bend(305, 420, 333, 433)
            bend(356, 480, 346, 421)
            bend(303, 506, 366, 519)
            bend(268, 536, 312, 551)
            bend(247, 474, 263, 483)
            bend(239, 418, 211, 448)
            bend(203, 370, 251, 374)
            bend(143, 340, 151, 364)
            bend(114, 307, 137, 311)
            bend(127, 244, 78, 300)
            p.closeSubpath()
        }
        g.stroke(lake, with: .color(.white.opacity(0.75)), lineWidth: 5)
        g.fill(
            lake,
            with: .linearGradient(
                Gradient(colors: [water, shore, water]),
                startPoint: CGPoint(x: 319, y: 305), endPoint: CGPoint(x: 155, y: 460)))
        g.stroke(lake, with: .color(shore), lineWidth: 1.3)
        var inner = g
        inner.clip(to: lake)
        inner.stroke(lake, with: .color(.white.opacity(0.25)), lineWidth: 11)
        inner.stroke(lake, with: .color(.white.opacity(0.35)), lineWidth: 4)
    }

    private func paths(_ g: inout GraphicsContext) {
        let trailPath = Path { p in
            p.move(to: CGPoint(x: -152, y: 755))
            p.addCurve(
                to: CGPoint(x: 115, y: 548), control1: CGPoint(x: 131, y: 670),
                control2: CGPoint(x: 13, y: 628))
            p.addCurve(
                to: CGPoint(x: 182, y: 414), control1: CGPoint(x: 152, y: 527),
                control2: CGPoint(x: 191, y: 471))
            p.addCurve(
                to: CGPoint(x: 86, y: 314), control1: CGPoint(x: 175, y: 371),
                control2: CGPoint(x: 91, y: 393))
            p.addCurve(
                to: CGPoint(x: 160, y: 205), control1: CGPoint(x: 77, y: 230),
                control2: CGPoint(x: 83, y: 203))
            p.addCurve(
                to: CGPoint(x: 626, y: 8), control1: CGPoint(x: 259, y: 194), control2: CGPoint(x: 132, y: 17)
            )
        }
        g.stroke(trailPath, with: .color(.white.opacity(0.88)), lineWidth: 5.5)
        g.stroke(trailPath, with: .color(trail), style: StrokeStyle(lineWidth: 2.6, dash: [7, 3]))
        let spur = Path { p in
            p.move(to: CGPoint(x: 115, y: 548))
            p.addCurve(
                to: CGPoint(x: 294, y: 576), control1: CGPoint(x: 182, y: 515),
                control2: CGPoint(x: 207, y: 570))
            p.addCurve(
                to: CGPoint(x: 641, y: 381), control1: CGPoint(x: 435, y: 596),
                control2: CGPoint(x: 330, y: 321))
        }
        g.stroke(spur, with: .color(.white.opacity(0.88)), lineWidth: 4)
        g.stroke(spur, with: .color(trail), style: StrokeStyle(lineWidth: 2, dash: [5, 3]))
        if recording {
            var record = g
            record.clip(to: Path(CGRect(x: -159, y: 414, width: 384, height: 360)))
            record.stroke(trailPath, with: .color(.indigo), lineWidth: 4)
        }
        if selected {
            let highlight = Path(ellipseIn: CGRect(x: 141, y: 186, width: 38, height: 38))
            g.fill(highlight, with: .color(.yellow.opacity(0.45)))
            g.stroke(highlight, with: .color(.orange), lineWidth: 3)
        }
        for point in [CGPoint(x: 160, y: 205), CGPoint(x: 115, y: 548), CGPoint(x: 294, y: 576)] {
            let marker = Path(ellipseIn: CGRect(x: point.x - 4, y: point.y - 4, width: 8, height: 8))
            g.fill(marker, with: .color(.white))
            g.stroke(marker, with: .color(ink), lineWidth: 2.2)
        }
    }

    private func type(_ g: inout GraphicsContext) {
        func label(
            _ text: String, _ x: CGFloat, _ y: CGFloat, _ angle: Double, _ size: CGFloat,
            _ color: Color, _ serif: Bool = false
        ) {
            var context = g
            context.translateBy(x: x, y: y)
            context.rotate(by: .degrees(angle))
            let font = Font.system(size: size, weight: .semibold, design: serif ? .serif : .default)
            let title = Text(text).font(serif ? font.italic() : font)
            if color != .white {
                for dx in [-1.35, 0.0, 1.35] {
                    for dy in [-1.35, 0.0, 1.35] {
                        context.draw(title.foregroundColor(.white.opacity(0.63)), at: CGPoint(x: dx, y: dy))
                    }
                }
            }
            context.draw(title.foregroundColor(color), at: .zero)
        }
        if showWater {
            label("Alder Creek", 222, 672, -55, 14, shore, true)
            label(alternate ? "Mirror Tarn" : "Alder Lake", 209, 327, 30, 18, .white, true)
        }
        if showTrails {
            label("Alder footbridge", 222, 214, 0, 13, ink)
            label("North Fork Trail", 117, 478, -49, 14, trail)
            label("South fork", 348, 589, 0, 13, ink)
        }
        label("E C H O   R I D G E", 338, 161, 49, 15, ink, true)
        label("Juniper Pass", 71, 570, 0, 13, ink)
        label("2,184 m", 72, 587, 0, 11, ink)
        label("L A R C H   B A S I N", 67, 167, -24, 13, ink, true)
        label("P I N E   H I L L", -102, 385, 26, 14, ink, true)
        label("G R E Y   C R A G S", 524, 479, 38, 15, ink, true)
        label("1,950", 52, 398, 21, 11, ink)
        label("2,050", 311, 669, 31, 11, ink)
    }
}
