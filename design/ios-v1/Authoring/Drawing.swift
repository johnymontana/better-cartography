import SwiftUI

struct Lettering: View {
    let demo: Demo
    let width: CGFloat

    var picking: Bool { demo.board == 13 }
    var pencil: Bool { demo.board == 14 }
    var rotate: Bool { demo.name.hasSuffix("-rotate") }
    var angle: Double { rotate ? -26 : -12 }

    var body: some View {
        GeometryReader { bounds in
            let size = bounds.size
            let anchor = CGPoint(x: size.width * 0.5, y: size.height * (picking ? 0.66 : 0.54))
            ZStack {
                BasinMap(lettering: true)
                if picking {
                    Circle().fill(.white.opacity(0.6)).stroke(Color.action, lineWidth: 2)
                        .frame(width: 32, height: 32).position(anchor)
                    choices.position(x: anchor.x, y: anchor.y - 135)
                } else {
                    selection.position(anchor)
                    if pencil {
                        let tip = CGPoint(x: anchor.x + 84, y: anchor.y - 18)
                        Circle().fill(Color.action.opacity(0.18)).frame(width: 38, height: 38).position(tip)
                        if !demo.name.hasSuffix("-hover") {
                            tools.position(x: min(anchor.x + 115, size.width - 130), y: tip.y + 112)
                        }
                    } else {
                        // The loupe is a magnified duplicate of the same static scene.
                        let finger = CGPoint(x: anchor.x - 84, y: anchor.y + 18)
                        Circle().fill(Color.action.opacity(0.19)).frame(width: 44, height: 44).position(finger)
                        loupe(size: size, finger: finger, anchor: anchor)
                            .position(x: finger.x, y: finger.y - 120)
                    }
                }
                VStack(spacing: 10) {
                    if !pencil || demo.name.hasSuffix("-hover") { tools }
                    Spacer()
                    if !picking {
                        HStack(spacing: 14) {
                            Label("Reed Creek", systemImage: "textformat")
                            Divider().frame(height: 22)
                            Text(rotate ? "−26°" : "−12°").monospacedDigit().foregroundStyle(Color.action)
                            Glyph("number")
                            Glyph("ellipsis")
                        }.font(.subheadline.weight(.medium)).padding(.leading, 15).padding(3).plate(radius: 28)
                    }
                    modifiers
                }.padding(.vertical, 18)
            }
        }
    }

    var tools: some View {
        HStack(spacing: 3) {
            Glyph("hand.draw")
            Glyph("textformat", selected: true)
            Glyph("arrow.uturn.backward")
            Glyph("arrow.uturn.forward")
            Glyph("magnifyingglass")
        }.padding(6).plate(radius: 28)
    }

    var modifiers: some View {
        HStack(spacing: 0) {
            ForEach(["Constrain", "From Centre", "No Snap"], id: \.self) { title in
                Text(title).font(.subheadline.weight(.medium)).padding(.horizontal, 11).frame(minHeight: 44)
                    .foregroundStyle(rotate && title == "Constrain" ? .white : Color.ink)
                    .background(rotate && title == "Constrain" ? Color.action : .clear, in: Capsule())
            }
        }.padding(4).plate(radius: 26)
    }

    var choices: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text("Choose an object").font(.headline)
            Finding(icon: "textformat", title: "Reed Creek", detail: "Place names", tint: .action)
            Divider()
            Finding(icon: "water.waves", title: "Reed Creek", detail: "Streams", tint: .creek)
        }.padding(18).frame(width: 268).plate()
    }

    var selection: some View {
        ZStack {
            Text("Reed Creek").font(.system(size: 26, weight: .medium, design: .serif).italic())
                .foregroundStyle(Color(rgb: 0x0A4767))
                .frame(width: 168, height: 44)
                .background(.white.opacity(0.45))
                .overlay(Rectangle().stroke(Color.action, lineWidth: 1.5))
            ForEach([-84, 84], id: \.self) { x in
                Circle().fill(.white).stroke(Color.action, lineWidth: 2)
                    .frame(width: 12, height: 12).offset(x: CGFloat(x))
            }
            Rectangle().fill(Color.action).frame(width: 1.5, height: 50).offset(y: -47)
            Image(systemName: "arrow.clockwise").font(.footnote.bold())
                .foregroundStyle(.white).frame(width: 26, height: 26)
                .background(Color.action, in: Circle()).offset(y: -72)
        }
        .rotationEffect(.degrees(angle))
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Reed Creek, selected label")
    }

    func loupe(size: CGSize, finger: CGPoint, anchor: CGPoint) -> some View {
        ZStack {
            ZStack {
                BasinMap(lettering: true)
                selection.position(anchor)
            }
            .frame(width: size.width, height: size.height)
            .scaleEffect(2)
            .offset(x: 2 * (size.width / 2 - finger.x), y: 2 * (size.height / 2 - finger.y))
            Rectangle().fill(Color.ink).frame(width: 1, height: 28)
            Rectangle().fill(Color.ink).frame(width: 28, height: 1)
        }
        .frame(width: 120, height: 120).clipShape(Circle())
        .overlay(Circle().stroke(.white, lineWidth: 5))
        .shadow(color: .black.opacity(0.28), radius: 10, y: 5)
    }
}
