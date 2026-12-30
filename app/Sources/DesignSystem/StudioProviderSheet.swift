// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// CAT-03B. Keep the action and its outbound disclosure in the same sheet.
/// Only the editable side scrolls independently from the pinned actions.
struct StudioProviderSheet<Inputs: View, Actions: View>: View {
    let title: String
    let symbol: String
    let provider: String
    let area: String
    let sends: String
    let estimate: String
    let destination: String
    let error: String?
    @ViewBuilder let inputs: () -> Inputs
    @ViewBuilder let actions: () -> Actions

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: symbol).font(.title2).foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                StudioHeading(title, isTarget: true)
                Spacer()
            }.padding(.horizontal, 20).padding(.vertical, 14)
            Divider()
            HStack(alignment: .top, spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        inputs()
                    }.frame(maxWidth: .infinity, alignment: .leading).padding(18)
                }
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        fact("Provider", provider)
                        fact("Area", area)
                        fact("Sends", sends)
                        fact("Cost", estimate)
                        fact("Destination", destination)
                    }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
                }.frame(width: 258).background(.quaternary.opacity(0.35))
            }
            Divider()
            HStack(spacing: 12) {
                if let error {
                    StudioNotice(text: error, isError: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                Spacer(minLength: 0)
                actions()
            }.padding(.horizontal, 18).padding(.vertical, 12)
        }
        .frame(width: 716, height: 404)
    }

    private func fact(_ title: String, _ text: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Text(text).font(.callout).fixedSize(horizontal: false, vertical: true)
        }.accessibilityElement(children: .combine)
    }
}

/// A public URL is part of the source record. Replace a credential-bearing
/// paste with a refusal instead of echoing the value elsewhere in the sheet.
struct StudioAddressField: View {
    let title: String
    @Binding var address: String
    let prompt: String
    let route: StudioEndpoint.Route

    var body: some View {
        if address == StudioEndpoint.rejected {
            HStack {
                Label("Private address removed", systemImage: "lock")
                Button("Clear") { address = "" }
            }
        } else {
            TextField(title, text: Binding(get: { address }, set: { value in
                address = StudioEndpoint.publicInput(value, route: route)
            }), prompt: Text(prompt))
                .privacySensitive()
        }
    }
}
