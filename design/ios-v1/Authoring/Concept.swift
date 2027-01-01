import SwiftUI

// A state is a still from a scripted design study. No document, engine or live jobs.
struct Demo {
    let name: String
    let board: Int
    let width: CGFloat?

    init(arguments: [String]) {
        func value(_ flag: String) -> String? {
            guard let i = arguments.firstIndex(of: flag), i + 1 < arguments.count else { return nil }
            return arguments[i + 1]
        }
        name = value("--demo") ?? "ipad-05-workbench-compact"
        let parts = name.split(separator: "-")
        board = parts.count > 1 ? Int(parts[1]) ?? 0 : 0
        if let specified = value("--width"), let points = Int(specified), (375...2732).contains(points) {
            width = CGFloat(points)
        } else if name.contains("-narrow") {
            width = 834
        } else {
            width = [3: 1366, 4: 1024, 5: 678][board]
        }
    }

    var draft: Bool { name.hasSuffix("-draft") }
    var drawing: Bool { (12...14).contains(board) }
    var proof: Bool { board == 15 }
    var paused: Bool { name.hasSuffix("-paused") }
}

@main
struct AuthoringConcept: App {
    let demo = Demo(arguments: CommandLine.arguments)
    var body: some Scene {
        WindowGroup {
            GeometryReader { host in
                let width = demo.width ?? host.size.width
                // Preserve the layout tier even when previewing a wider scene on a smaller device.
                let scale = min(1, host.size.width / width)
                Study(demo: demo, width: width)
                    .frame(width: width, height: host.size.height / scale)
                    .clipped()
                    .scaleEffect(scale)
                    .position(x: host.size.width / 2, y: host.size.height / 2)
            }
            .background(Color.ink)
            .ignoresSafeArea()
            .statusBarHidden()
            .persistentSystemOverlays(.hidden)
            .preferredColorScheme(.light)
        }
    }
}

extension Color {
    init(rgb: Int) {
        self.init(red: Double(rgb >> 16) / 255, green: Double((rgb >> 8) & 255) / 255,
                  blue: Double(rgb & 255) / 255)
    }

    static let ink = Color(rgb: 0x1C3040)
    static let action = Color(rgb: 0x0761BB)
    static let wash = Color(rgb: 0xE1EEFC)
    static let panel = Color(rgb: 0xF2F4F6)
    static let warning = Color(rgb: 0xA84B13)
    static let creek = Color(rgb: 0x24759D)
    static let forest = Color(rgb: 0x537B55)
}

extension View {
    func plate(radius: CGFloat = 20) -> some View {
        self.background(.white, in: RoundedRectangle(cornerRadius: radius))
            .shadow(color: Color.black.opacity(0.14), radius: 10, x: 0, y: 4)
    }
    func capsuleAction(_ filled: Bool = false) -> some View {
        self.font(.subheadline.weight(.semibold)).foregroundStyle(filled ? .white : Color.action)
            .padding(.horizontal, 15).frame(minHeight: 44)
            .background(filled ? Color.action : Color.wash, in: Capsule())
    }
}

struct Glyph: View {
    let symbol: String
    var selected = false
    init(_ symbol: String, selected: Bool = false) {
        self.symbol = symbol
        self.selected = selected
    }
    var body: some View {
        Image(systemName: symbol).font(.body.weight(.medium))
            .frame(width: 44, height: 44)
            .foregroundStyle(selected ? .white : Color.action)
            .background(selected ? Color.action : .clear, in: Circle())
    }
}

struct Study: View {
    let demo: Demo
    let width: CGFloat
    var compact: Bool { width < 700 }
    var medium: Bool { width >= 900 && width < 1100 }
    var wide: Bool { width >= 1100 }
    var layers: Bool { demo.board == 4 && !demo.draft }
    var modal: Bool { [2, 9, 16, 17, 18, 19].contains(demo.board) }
    var inspector: Bool { (3...10).contains(demo.board) && demo.board != 9 || demo.proof }

    var body: some View {
        ZStack {
            if [1, 2, 17].contains(demo.board) {
                Library(width: width)
            } else {
                VStack(spacing: 0) {
                    navigation
                    Divider()
                    if demo.drawing {
                        Lettering(demo: demo, width: width)
                    } else if demo.board == 11 {
                        FeatureTable(width: width)
                    } else {
                        workspace
                    }
                    if !compact || demo.drawing { status }
                }
            }
            if modal { Prompt(demo: demo) }
        }
        .foregroundStyle(Color.ink)
        .background(.white)
        .tint(.action)
    }

    var navigation: some View {
        HStack(spacing: 0) {
            Glyph(demo.drawing ? "chevron.backward" : "sidebar.left")
            if width >= 900 {
                Text("Alder Basin").font(.headline)
                Image(systemName: "chevron.down").font(.caption).padding(.leading, 6)
                Spacer()
                Glyph("arrow.uturn.backward")
                Glyph("arrow.uturn.forward").opacity(0.4)
            }
            Spacer(minLength: 0)
            let modes = ["Workbench", "Drawing Board", "Proof Room"]
            let selected = demo.proof ? 2 : demo.drawing ? 1 : 0
            if compact {
                HStack(spacing: 7) {
                    Text(modes[selected])
                    Image(systemName: "chevron.down").font(.caption.bold())
                }.capsuleAction()
            } else {
                HStack(spacing: 0) {
                    ForEach(modes.indices, id: \.self) { i in
                        Text(modes[i]).font(.subheadline.weight(i == selected ? .semibold : .regular))
                            .frame(minHeight: 44).padding(.horizontal, 15)
                            .background(i == selected ? Color.white : .clear, in: Capsule())
                    }
                }.padding(3).background(Color.panel, in: Capsule())
            }
            Spacer(minLength: 0)
            if width >= 900 { Glyph("magnifyingglass"); Glyph("square.and.arrow.up") }
            Glyph(demo.paused ? "pause.circle" : "waveform.path.ecg")
            if demo.board == 19 {
                Text("Stop").font(.subheadline.bold()).foregroundStyle(.red).frame(minWidth: 44, minHeight: 44)
            }
            Glyph(demo.drawing ? "ellipsis.circle" : "sidebar.right")
        }
        .padding(.horizontal, compact ? 6 : 14).padding(.vertical, 7)
    }

    var status: some View {
        HStack {
            if width >= 700 { Label("Alder Basin", systemImage: "map"); Divider().frame(height: 16) }
            Text("1 : 24,000")
            if width >= 700 { Text("·  UTM 11N") }
            Spacer()
            if demo.drawing {
                Label(demo.board == 14 ? "Pencil" : "Edit with Finger",
                      systemImage: demo.board == 14 ? "pencil.tip" : "hand.point.up.left.fill")
                Image(systemName: demo.board == 14 ? "switch.2" : "checkmark.circle.fill")
                    .foregroundStyle(Color.action)
            } else {
                Label(demo.proof ? "Map review" : "iCloud Drive", systemImage: demo.proof ? "eye" : "icloud")
            }
        }
        .font(.footnote).padding(.horizontal, 16).frame(height: 44).background(Color.panel)
    }

    var workspace: some View {
        GeometryReader { area in
            let showSidebar = wide && !demo.proof
            let dock = (wide || medium) && inspector
            HStack(spacing: 0) {
                if showSidebar { Layers().frame(width: 250); Divider() }
                BasinMap().overlay(alignment: .topTrailing) {
                    if !demo.proof {
                        VStack(spacing: 0) {
                            Glyph("location.north.fill")
                            Divider().frame(width: 28)
                            Glyph("plus")
                            Glyph("minus")
                        }.plate(radius: 24).padding(16)
                    }
                }
                if dock { Divider(); Inspector(demo: demo).frame(width: 324) }
            }
            .overlay(alignment: .topLeading) {
                if layers && medium { Layers().frame(width: 250).clipShape(.rect(cornerRadius: 20)).plate().padding(14) }
            }
            .overlay(alignment: layers ? .leading : .trailing) {
                if !dock && !compact && inspector {
                    Group {
                        if layers { Layers() } else { Inspector(demo: demo) }
                    }
                    .frame(width: layers ? 250 : 324).clipShape(.rect(cornerRadius: 20)).plate().padding(14)
                }
            }
            .overlay(alignment: .bottom) {
                if compact && inspector {
                    VStack(spacing: 0) {
                        Capsule().fill(.tertiary).frame(width: 42, height: 5).padding(8)
                        if layers { Layers() } else { Inspector(demo: demo) }
                    }
                    .frame(height: area.size.height * (demo.board == 6 ? 0.65 : 0.56))
                    .background(Color.panel).clipShape(.rect(topLeadingRadius: 24, topTrailingRadius: 24))
                    .shadow(color: .black.opacity(0.13), radius: 14)
                }
            }
            .overlay {
                if demo.board == 6 && !compact {
                    NumberPad().position(x: area.size.width - 484, y: min(345, area.size.height / 2))
                }
            }
        }
    }
}
