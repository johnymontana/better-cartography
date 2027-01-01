import SwiftUI

@main
struct ReaderApp: App {
    var body: some Scene {
        WindowGroup {
            MapLibrary()
        }
    }
}

private struct MapLibrary: View {
    @Environment(\.colorScheme) private var colorScheme

    private var pine: Color {
        colorScheme == .dark
            ? Color(red: 0.42, green: 0.82, blue: 0.74)
            : Color(red: 0.04, green: 0.33, blue: 0.30)
    }

    var body: some View {
        NavigationStack {
            ContentUnavailableView {
                VStack(spacing: 16) {
                    ZStack {
                        ForEach(0..<7) { index in
                            Contour()
                                .stroke(lineWidth: 1)
                                .scaleEffect(1 - CGFloat(index) * 0.09)
                                .opacity(0.09 + Double(index) * 0.025)
                        }
                        Image(systemName: "map.fill")
                            .symbolRenderingMode(.hierarchical)
                            .font(.system(size: 54))
                    }
                    .frame(width: 240, height: 168)
                    .foregroundStyle(pine)
                    .accessibilityHidden(true)

                    Text("No published maps")
                        .font(.title2.bold())
                }
            } description: {
                Text("This version of Reader can’t open .bcmap files yet.")
                    .foregroundStyle(Color(uiColor: .label).opacity(0.7))
                    .frame(maxWidth: 320)
            }
            .navigationTitle("Library")
            .background {
                if colorScheme == .light {
                    Color(red: 0.969, green: 0.969, blue: 0.95).ignoresSafeArea()
                }
            }
        }
    }
}

// A decorative contour around the empty library symbol.
private struct Contour: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.move(to: CGPoint(x: 0.38, y: 0.05))
        path.addCurve(to: CGPoint(x: 0.89, y: 0.24),
                      control1: CGPoint(x: 0.65, y: -0.08), control2: CGPoint(x: 0.67, y: 0.24))
        path.addCurve(to: CGPoint(x: 0.80, y: 0.78),
                      control1: CGPoint(x: 1.08, y: 0.24), control2: CGPoint(x: 0.95, y: 0.66))
        path.addCurve(to: CGPoint(x: 0.31, y: 0.88),
                      control1: CGPoint(x: 0.51, y: 1.02), control2: CGPoint(x: 0.53, y: 1.06))
        path.addCurve(to: CGPoint(x: 0.08, y: 0.41),
                      control1: CGPoint(x: 0.12, y: 0.72), control2: CGPoint(x: -0.07, y: 0.77))
        path.addCurve(to: CGPoint(x: 0.38, y: 0.05),
                      control1: CGPoint(x: 0.18, y: 0.17), control2: CGPoint(x: 0.21, y: 0.13))
        path.closeSubpath()
        return path.applying(CGAffineTransform(translationX: rect.minX, y: rect.minY)
            .scaledBy(x: rect.width, y: rect.height))
    }
}
