import SwiftUI

@MainActor
protocol EntitlementProvider {
    var canAuthor: Bool { get }
}

// Authoring is ungated in simulator and TestFlight builds.
struct PreviewEntitlements: EntitlementProvider {
    let canAuthor = true
}

@main
struct AuthoringApp: App {
    var body: some Scene {
        WindowGroup {
            AuthoringRoot(entitlements: PreviewEntitlements())
        }
    }
}

struct AuthoringRoot: View {
    let entitlements: any EntitlementProvider

    var body: some View {
        if entitlements.canAuthor {
            ProjectLibrary()
        } else {
            ContentUnavailableView("Authoring unavailable", systemImage: "lock")
        }
    }
}

private struct ProjectLibrary: View {
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        GeometryReader { viewport in
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    Text("Library")
                        .font(.largeTitle.bold())
                        .accessibilityAddTraits(.isHeader)
                    Label("Recent", systemImage: "clock")
                        .font(.headline)
                        .accessibilityAddTraits(.isHeader)
                    VStack(spacing: 10) {
                        Image(systemName: "square.3.layers.3d")
                            .font(.system(size: 64, weight: .medium))
                            .symbolRenderingMode(.hierarchical)
                            .foregroundStyle(.blue)
                            .accessibilityHidden(true)
                            .padding(.bottom, 10)
                        Text("No recent projects")
                            .font(.title2.bold())
                        Text("This version of Better Cartography can’t open .bcarto projects yet.")
                            .foregroundStyle(Color(uiColor: .label).opacity(0.7))
                            .frame(maxWidth: 360)
                    }
                    .multilineTextAlignment(.center)
                    .padding(24)
                    .frame(maxWidth: .infinity, minHeight: max(260, viewport.size.height * 0.5))
                    .background(Color(uiColor: .secondarySystemGroupedBackground),
                                in: .rect(cornerRadius: 17))
                }
                .padding(viewport.size.width < 590 ? 18 : 42)
            }
            .scrollBounceBehavior(.basedOnSize)
            .background {
                if colorScheme == .light {
                    Color(red: 0.949, green: 0.957, blue: 0.965).ignoresSafeArea()
                } else {
                    Color(uiColor: .systemGroupedBackground).ignoresSafeArea()
                }
            }
        }
    }
}
