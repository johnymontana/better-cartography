import SwiftUI

/// A fictional valley, drawn at the same position in each study. All paths and names are
/// authored here. The coordinate system is only for this illustration.
struct BasinMap: View {
    var lettering = false
    var edition = 0

    var body: some View {
        Canvas { context, size in
            let scale = max(size.width / 1400, size.height / 1050)
            context.translateBy(x: size.width / 2, y: size.height / 2)
            context.scaleBy(x: scale, y: scale)
            context.translateBy(x: -700, y: -525)
            Self.paint(&context, edition: edition, lettering: lettering)
        }
        .clipped().accessibilityLabel("Alder Basin topographic map")
    }

    static func paint(_ g: inout GraphicsContext, edition: Int, lettering: Bool) {
        let sheet = CGRect(x: 0, y: 0, width: 1400, height: 1050)
        let water = Color(rgb: 0xA6D9E8)
        let hills = [(30.0, 80.0, 430.0, 380.0), (506, 160, 265, 332), (420, 574, 255, 236),
                     (112, 732, 234, 407), (550, 1040, 244, 253), (942, 906, 196, 314),
                     (1298, 852, 258, 424), (1210, 143, 338, 416), (966, 355, 172, 197)]
        let base = [0xF4EACE, 0xEDF0D8, 0xF6E2C9][edition]
        g.fill(Path(sheet), with: .color(Color(rgb: base)))
        for (i, hill) in hills.enumerated() {
            relief(&g, hill: hill, index: i, edition: edition)
        }

        func stream(_ points: [(CGFloat, CGFloat)], width: CGFloat) {
            let path = smooth(points)
            g.stroke(path, with: .color(.white.opacity(0.7)), lineWidth: width + 1.5)
            g.stroke(path, with: .color(Color.creek.opacity(0.85)), lineWidth: width)
        }
        stream([(20, 244), (136, 313), (112, 336), (158, 395), (266, 402), (342, 345),
                (520, 363), (587, 305), (720, 325)], width: 2)
        stream([(1083, 800), (1165, 639), (1050, 586), (1020, 634), (925, 594),
                (892, 548), (834, 562), (787, 529), (664, 551)], width: 2)
        stream([(1340, 339), (1214, 445), (1257, 513), (1139, 513), (1097, 592)], width: 1.8)
        stream([(299, 1130), (365, 912), (415, 876), (408, 803), (558, 789), (601, 726),
                (686, 746), (739, 712)], width: 3)
        stream([(767, -40), (762, 86), (815, 158), (767, 188), (768, 270), (827, 310),
                (709, 338), (721, 401), (689, 424), (693, 459), (612, 487), (693, 540),
                (645, 573), (700, 618), (698, 686), (760, 730), (802, 776),
                (751, 884), (793, 953), (741, 1060)], width: 6)

        let lake = smooth([(752, 136), (775, 129), (839, 172), (823, 231), (874, 279),
                           (862, 350), (805, 384), (743, 359), (703, 391), (654, 366),
                           (692, 326), (659, 298), (693, 226), (733, 249), (743, 208),
                           (709, 140), (743, 163), (752, 136)])
        g.fill(lake, with: .color(water))
        g.stroke(lake, with: .color(.creek), lineWidth: 2)
        let road = smooth([(1399, 719), (1268, 662), (1205, 648), (1135, 696), (1079, 650),
                           (935, 622), (844, 672), (839, 720), (783, 746), (706, 745),
                           (676, 814), (570, 872), (410, 930), (259, 905), (179, 962), (-10, 991)])
        g.stroke(road, with: .color(Color(rgb: 0xBB723E)), lineWidth: 8)
        g.stroke(road, with: .color(Color(rgb: 0xFFF7E3)), lineWidth: 5)
        let track = smooth([(595, 861), (579, 753), (495, 691), (533, 671), (526, 634),
                            (468, 634), (501, 577), (459, 561), (494, 532), (560, 497),
                            (517, 466), (563, 431), (590, 444), (619, 390), (609, 363),
                            (652, 315), (576, 233), (527, 268), (511, 180), (473, 147)])
        g.stroke(track, with: .color(.white.opacity(0.7)), lineWidth: 4)
        g.stroke(track, with: .color(Color(rgb: 0x994E27)),
                 style: StrokeStyle(lineWidth: 2.5, lineCap: .round, dash: [6, 6]))

        // Registration grid and a few small settlements along the pass.
        for i in 1...8 {
            for j in 1...6 {
                let p = CGPoint(x: 156 * i, y: 150 * j)
                g.fill(Path(CGRect(x: p.x - 4, y: p.y, width: 9, height: 1)), with: .color(.ink.opacity(0.25)))
                g.fill(Path(CGRect(x: p.x, y: p.y - 4, width: 1, height: 9)), with: .color(.ink.opacity(0.25)))
            }
        }
        for (x, y) in [(805, 715), (841, 742), (409, 913), (588, 878), (1217, 620)] {
            for i in 0...4 {
                let box = CGRect(x: x + i * 9, y: y - i % 3 * 7, width: 6, height: 9)
                g.fill(Path(box), with: .color(.ink.opacity(0.68)))
            }
        }

        func name(_ value: String, _ x: CGFloat, _ y: CGFloat, size: CGFloat = 18,
                  angle: Double = 0, blue: Bool = false) {
            var pen = g
            pen.translateBy(x: x, y: y)
            pen.rotate(by: .degrees(angle))
            let face = Font.system(size: size, weight: .medium, design: .serif)
            let text = Text(value).font(blue ? face.italic() : face)
            for dx in [-1.4, 0, 1.4] {
                for dy in [-1.4, 0, 1.4] {
                    pen.draw(text.foregroundStyle(.white.opacity(0.8)), at: CGPoint(x: dx, y: dy))
                }
            }
            pen.draw(text.foregroundStyle(blue ? Color(rgb: 0x165478) : Color.ink), at: .zero)
        }
        name("C E D A R    R A N G E", 217, 179, size: 22, angle: -30)
        name("▲  Juniper Peak", 480, 120)
        name("2,680 m", 480, 145, size: 15)
        name("Alder", 776, 273, size: 25, blue: true)
        name("Lake", 776, 304, size: 25, blue: true)
        name("North Fork", 428, 340, angle: -6, blue: true)
        name("Twin Bluff", 370, 520, angle: -16)
        name("▲  Solace", 1008, 330)
        name("E A S T   F E L L S", 1210, 225, size: 21, angle: 48)
        name("Pass Creek", 1127, 547, angle: -20, blue: true)
        if !lettering { name("Reed Creek", 743, 483, size: 23, angle: 35, blue: true) }
        name("Alder Crossing", 878, 768, size: 26)
        name("Willow", 493, 965, size: 22)
        name("▲  Lookout", 1204, 845)
        name("Windy Gap", 660, 907, angle: -29)
        name("Juniper Trail", 501, 736, size: 16, angle: 29)
        name("P I N E    M E A D O W", 227, 710, angle: -68)
    }

    /// Each outlined ridge shares its small folds between neighboring contours.
    static func relief(_ g: inout GraphicsContext, hill: (Double, Double, Double, Double),
                       index: Int, edition: Int) {
        let (x, y, w, h) = hill
        let phase = Double(index) * 1.17
        let tree = [0xA9C89C, 0xB9CFCE, 0xD8B9AA][edition]
        let crest = Color(rgb: 0xF5EBCE)
        let ring = Color(rgb: 0x937C56)
        let steps = 154
        let angles = (0...steps).map { i -> (Double, Double) in
            let a = Double(i) / Double(steps) * Double.pi * 2
            let r = 1 + 0.13 * sin(a * 4 + phase) + 0.089 * cos(a * 9 + phase)
                + 0.034 * sin(a * 16 + 1.5) + 0.019 * sin(a * 33 + phase)
            return (w * r * cos(a), h * r * sin(a))
        }
        for step in (1...34).reversed() {
            let t = Double(step) / 34
            let offset = (1 - t) * 0.18
            let path = Path { p in
                for (i, unit) in angles.enumerated() {
                    let dx = t * unit.0 + offset * unit.1 * t
                    let dy = t * unit.1 - offset * unit.0 * t
                    let point = CGPoint(x: x + dx, y: y + dy)
                    if i == 0 { p.move(to: point) } else { p.addLine(to: point) }
                }
                p.closeSubpath()
            }
            if step == 34 || step == 24 || step == 13 {
                let tint = step == 13 ? crest : Color(rgb: tree)
                let wash = Gradient(colors: [tint.opacity(0.92), tint.opacity(0.43), Color.forest.opacity(0.34)])
                g.fill(path, with: .linearGradient(wash, startPoint: CGPoint(x: x - w * t, y: y - h * t),
                                                 endPoint: CGPoint(x: x + w * t, y: y + h * t)))
            }
            let major = step.isMultiple(of: 5)
            g.stroke(path, with: .color(ring.opacity(major ? 0.55 : 0.36)), lineWidth: major ? 1.3 : 0.7)
        }
    }

    private static func smooth(_ points: [(CGFloat, CGFloat)]) -> Path {
        Path { path in
            guard let start = points.first, let end = points.last else { return }
            path.move(to: CGPoint(x: start.0, y: start.1))
            for (a, b) in zip(points, points.dropFirst()) {
                let mid = CGPoint(x: (a.0 + b.0) / 2, y: (a.1 + b.1) / 2)
                path.addQuadCurve(to: mid, control: CGPoint(x: a.0, y: a.1))
            }
            path.addLine(to: CGPoint(x: end.0, y: end.1))
        }
    }
}
