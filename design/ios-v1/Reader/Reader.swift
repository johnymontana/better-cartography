import SwiftUI

enum Board: String, CaseIterable {
    case library = "reader-01-library"
    case open = "reader-02-open"
    case map = "reader-03-map"
    case sheets = "reader-04-sheets"
    case layers = "reader-05-layers"
    case feature = "reader-06-feature"
    case find = "reader-07-find"
    case position = "reader-08-position"
    case note = "reader-09-note"
    case field = "reader-10-field-data"
    case recording = "reader-11-recording"
    case share = "reader-12-share"
    case info = "reader-13-map-info"
    case settings = "reader-14-settings"
    case access = "reader-15-access"

    var title: String {
        switch self {
        case .library: "Library"
        case .open: "Open map"
        case .map: "Juniper Pass"
        case .sheets: "Sheets"
        case .layers: "Layers & legend"
        case .feature: "Feature info"
        case .find: "Find"
        case .position: "Position"
        case .note: "New note"
        case .field: "Notes & tracks"
        case .recording: "Track recording"
        case .share: "Share field data"
        case .info: "Map info"
        case .settings: "Settings"
        case .access: "Features in view"
        }
    }
}

struct Demo {
    let board: Board
    let variant: String

    init(_ board: Board, _ variant: String = "") {
        self.board = board
        self.variant = variant
    }

    static var launch: Demo {
        let args = CommandLine.arguments
        guard let key = args.firstIndex(of: "--demo"), key + 1 < args.count else { return Demo(.library) }
        let state = args[key + 1]
        guard
            let board = Board.allCases.first(where: {
                state == $0.rawValue || state.hasPrefix($0.rawValue + "-")
            })
        else { fatalError("Unknown Reader board \(state)") }
        return Demo(board, String(state.dropFirst(board.rawValue.count + 1)))
    }
}

@main
struct ReaderConcept: App {
    var body: some Scene {
        WindowGroup {
            Reader()
                .preferredColorScheme(.light)
                .tint(.pine)
        }
    }
}

extension Color {
    static let pine = Color(red: 0.04, green: 0.33, blue: 0.30)
    static let paper = Color(red: 0.969, green: 0.969, blue: 0.95)
    static let amber = Color(red: 0.63, green: 0.28, blue: 0.06)
}

struct Reader: View {
    @State var demo = Demo.launch
    @Environment(\.dynamicTypeSize) var typeSize
    @Environment(\.displayScale) var scale
    @Environment(\.horizontalSizeClass) private var widthClass
    var board: Board { demo.board }
    var variant: String { demo.variant }
    var hasSheetPicker: Bool { board != .sheets || variant != "single" }
    var hasPanel: Bool { board != .map && board != .library && hasSheetPicker }
    var recording: Bool {
        (board == .map && variant == "recording")
            || (board == .recording && ["", "background", "paused"].contains(variant))
    }

    var body: some View {
        GeometryReader { geometry in
            let regular = widthClass == .regular && geometry.size.width >= 740
            let showLibrary = regular && (geometry.size.width >= 960 || !hasPanel || board == .open)
            HStack(spacing: 0) {
                if showLibrary {
                    library(regular: true).frame(width: 288)
                    Divider()
                }
                if !regular && board == .library {
                    library(regular: false)
                } else if board == .open {
                    panel(regular: regular)
                        .frame(maxWidth: 540)
                        .frame(maxWidth: .infinity)
                        .background(Color.paper.ignoresSafeArea())
                } else {
                    let height = panelHeight(geometry.size.height)
                    ZStack(alignment: .bottom) {
                        if board == .library && ["empty", "missing"].contains(variant) {
                            ContentUnavailableView(
                                "Choose a map", systemImage: "map",
                                description: Text("Open a published map or explore the sample."))
                        } else {
                            mapArea(regular: regular)
                                .padding(.bottom, hasPanel && !regular ? height : 0)
                        }
                        if hasPanel && !regular {
                            panel(regular: false)
                                .frame(height: height)
                                .background(Color.paper.ignoresSafeArea(edges: .bottom))
                                .clipShape(.rect(topLeadingRadius: 28, topTrailingRadius: 28))
                                .shadow(color: .black.opacity(0.15), radius: 12, y: -2)
                                .background(alignment: .bottom) {
                                    Color.paper.frame(height: 2).ignoresSafeArea()
                                }
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .ignoresSafeArea(.container, edges: .horizontal)
                    if regular && hasPanel {
                        Divider()
                        panel(regular: true).frame(width: geometry.size.width > 1060 ? 372 : 326)
                    }
                }
            }
        }
    }

    private func panelHeight(_ height: CGFloat) -> CGFloat {
        switch board {
        case .feature, .recording, .find, .sheets: min(height * 0.58, 390)
        case .access where variant == "largest": height * 0.76
        case .settings, .info: height * 0.68
        default: min(height * 0.65, 512)
        }
    }

    private func panel(regular: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if !regular && board != .open {
                Capsule().fill(.quaternary).frame(width: 40, height: 5)
                    .frame(maxWidth: .infinity).padding(.top, 8)
            }
            HStack {
                Text(board.title).font(.title2.bold())
                Spacer()
                icon("xmark", "Close", board == .open || board == .settings ? .library : .map)
                    .background(.white, in: Circle())
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 10)
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    switch board {
                    case .open: openPrompt
                    case .sheets: sheets
                    case .layers: layers
                    case .feature: feature
                    case .find: find
                    case .position: position
                    case .note: note
                    case .field: fieldLog
                    case .recording: recorder
                    case .share: share
                    case .info: mapInfo
                    case .settings: settings
                    case .access: access
                    case .library, .map: EmptyView()
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 18).padding(.bottom, 24)
            }
        }
        .dynamicTypeSize(variant == "largest" ? .accessibility5 : typeSize)
        .background(Color.paper.ignoresSafeArea())
    }

    func icon(_ symbol: String, _ label: String, _ target: Board, _ state: String = "") -> some View {
        Button {
            demo = Demo(target, state)
        } label: {
            Image(systemName: symbol).font(.body.weight(.semibold)).frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }.accessibilityLabel(label)
    }

    func action(
        _ title: String, _ symbol: String, _ target: Board, _ state: String = "",
        destructive: Bool = false
    ) -> some View {
        Button {
            demo = Demo(target, state)
        } label: {
            Label(title, systemImage: symbol)
                .font(.headline).frame(maxWidth: .infinity, minHeight: 46)
                .foregroundStyle(.white).background(destructive ? Color.red : Color.pine, in: Capsule())
        }
    }

    func card<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 10, content: content)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(15).background(.white, in: .rect(cornerRadius: 18))
    }

    func row(_ symbol: String, _ title: String, _ subtitle: String = "", tone: Color = .pine) -> some View {
        HStack(spacing: 12) {
            Image(systemName: symbol).foregroundStyle(tone).frame(width: 24)
            VStack(alignment: .leading, spacing: 3) {
                Text(title).font(.headline)
                if !subtitle.isEmpty { Text(subtitle).font(.subheadline).foregroundStyle(.secondary) }
            }
        }.frame(minHeight: 44)
    }

    func item(_ name: String, _ value: String) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack {
                Text(name).foregroundStyle(.secondary)
                Spacer()
                Text(value).fontWeight(.medium)
            }
            .fixedSize(horizontal: false, vertical: true).lineLimit(1)
            VStack(alignment: .leading) {
                Text(name).foregroundStyle(.secondary)
                Text(value).fontWeight(.medium)
            }
        }.font(.subheadline)
    }

    func foot(_ note: String) -> some View {
        Text(note).font(.footnote).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
    }

    func picker(_ labels: [String], selected: Int, choices: [String]) -> some View {
        Picker("Choose", selection: Binding(get: { selected }, set: { demo = Demo(board, choices[$0]) })) {
            ForEach(labels.indices, id: \.self) { i in Text(labels[i]).tag(i) }
        }.pickerStyle(.segmented).frame(minHeight: 44)
    }
}
