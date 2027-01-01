// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import SwiftUI

/// The assistant's catalog plan card (#362, boards 04/05, CAT-01/CAT-03,
/// COLLAB-002): the proposal the engine returned, every candidate with its
/// licence, estimate and blockers, the words no dataset matched, and Open in
/// Catalog. Presentation is ported from the concept's AssistantCard
/// (design/native-v0.2/Sources/CartographyConcept/AssistantViews.swift):
/// header, title and rationale, a change-style row list and the action row.
/// There is no Add here: the catalog's Add to Map starts the network job.
struct CatalogProposalCard: View {
    @Bindable var model: CatalogPlanProposal
    let openInCatalog: () -> Void

    var body: some View {
        if let proposal = model.proposal {
            VStack(alignment: .trailing, spacing: 8) {
                if !model.isCardVisible {
                    Button("Catalog plan · not downloaded") { model.showCard() }
                        .buttonStyle(.bordered).accessibilityHint("Show the catalog plan card")
                } else {
                    card(proposal)
                }
            }
        }
    }

    private func card(_ proposal: CatalogProposalValue) -> some View {
            CartoFloatingCard(title: "Catalog plan", subtitle: "Not downloaded") {
                VStack(alignment: .leading, spacing: 4) {
                    Text("“\(proposal.text)”").font(.callout).foregroundStyle(.secondary).lineLimit(2)
                        .help(proposal.text)
                    Text(Self.areaLine(proposal)).font(.caption).foregroundStyle(.secondary)
                    if let data = model.data {
                        Text(data.status).font(.caption.bold())
                        if data.requested.contains(.trails) {
                            Text("Transportation can include roads alone. Check path coverage and access before publication.")
                                .font(.caption)
                        }
                    }
                    if let comparison = proposal.naturalEarth {
                        Text(comparison.rationale).font(.caption).fixedSize(horizontal: false, vertical: true)
                        if let edition = comparison.selected?.edition {
                            Text("Layer edition \(edition) · 1:\(comparison.selectedMillions)M").font(.caption.weight(.medium))
                        }
                    }
                }
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(proposal.candidates) { candidate in row(candidate) }
                }
                .padding(10)
                .background(.background.opacity(0.35), in: .rect(cornerRadius: 12))
                let omitted = Self.omissions(proposal)
                if !omitted.isEmpty {
                    Text(omitted).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                if model.isOutOfDate {
                    Label("The map changed since; the catalog plans again for it.", systemImage: "arrow.triangle.2.circlepath")
                        .font(.caption).foregroundStyle(.secondary)
                }
                if let message = model.message {
                    Text(message).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Text("Nothing is downloaded until you choose Add to Map in the catalog.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                HStack {
                    Button("Dismiss") { model.dismiss() }
                    Button("Hide", systemImage: "xmark") { model.hideCard() }.labelStyle(.iconOnly)
                        .help("Hide the card; the plan stays until dismissed")
                    Spacer()
                    Button("Open in Catalog") { openInCatalog() }
                        .buttonStyle(.borderedProminent)
                        .accessibilityHint("Shows the catalog with these filters and area; nothing is downloaded")
                }
            }
            .onExitCommand { model.hideCard() }
    }

    private func row(_ c: CatalogProposalCandidate) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(c.title).font(.callout.weight(.semibold))
                Text(c.providerName).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 4)
                Text(CatalogText.inArea(c.estimates)).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    .help(CatalogText.inArea(c.estimates))
            }
            Text(model.descriptions[c.datasetId] ?? (c.releaseId + " · " + (c.detail ?? "Coverage and resolution unknown")))
                .font(.caption).fixedSize(horizontal: false, vertical: true)
            if let boundary = c.boundary {
                Text(boundary.context).font(.caption).fixedSize(horizontal: false, vertical: true)
                if let credit = boundary.credit {
                    Text(credit).font(.caption2).fixedSize(horizontal: false, vertical: true)
                }
            }
            if let usage = c.serviceUse {
                Text(verbatim: c.datasetId).font(.caption.monospaced()).textSelection(.enabled)
                Text(verbatim: usage).font(.caption).foregroundStyle(.secondary)
            }
            Text(Self.licence(c)).font(.caption)
                .foregroundStyle(c.licenceStatus == .known ? AnyShapeStyle(.green) : AnyShapeStyle(.secondary))
            if c.datasetId.hasPrefix("hydrosheds.") {
                Text(c.summary).font(.caption).fixedSize(horizontal: false, vertical: true)
                if let credit = c.attribution {
                    DisclosureGroup("Source credit") {
                        ScrollView {
                            Text(verbatim: credit).font(.caption2).textSelection(.enabled)
                        }.frame(maxHeight: 84)
                    }
                }
            }
            if let review = Self.reviewText(c) {
                ScrollView {
                    Text(verbatim: review).font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 160).scrollBounceBehavior(.basedOnSize)
            }
            if c.planRequest.serviceOptions?.overture != nil {
                Text("Release \(c.releaseId) · \(c.summary)")
                    .font(.caption).fixedSize(horizontal: false, vertical: true)
                if let reason = c.estimates.downloadBytes.reason {
                    Text(reason).font(.caption2).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if let review = c.releaseReview {
                Label(review.message, systemImage: "clock.arrow.circlepath")
                    .font(.caption).fixedSize(horizontal: false, vertical: true)
            }
            if !c.matched.isEmpty {
                Text("Matched " + Self.matched(c)).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
            }
            ForEach(Array(c.blockers.enumerated()), id: \.offset) { _, blocker in
                Label(blocker.reason, systemImage: "exclamationmark.triangle").font(.caption2).foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .accessibilityElement(children: .combine)
    }

    /// Only engine-generated guidance. Never render a connected service's
    /// abstract as trusted advice or parse the content as Markdown.
    static func reviewText(_ c: CatalogProposalCandidate) -> String? {
        let review: String
        if c.datasetId == CatalogSwissSurvey.dataset, let detail = c.detail {
            review = detail
        } else if c.datasetId.hasPrefix("census.") || c.datasetId == CatalogOpenTopographyReview.dataset {
            review = c.summary
        } else { return nil }
        guard !review.isEmpty, review.utf8.count <= 2048,
              review.rangeOfCharacter(from: .controlCharacters) == nil else { return nil }
        return review
    }

    /// The words the plan leaves out (none matched, past the dataset cap,
    /// past the word cap), worded as the run status words them.
    static func omissions(_ p: CatalogProposalValue) -> String {
        ProposedCatalogPlan.omissions(unmatched: p.unmatched, uncovered: p.uncovered, notSearched: p.notSearched)
            .trimmingCharacters(in: .whitespaces)
    }

    static func licence(_ c: CatalogProposalCandidate) -> String {
        CatalogText.licence(status: c.licenceStatus, name: c.licenceName, checkedOn: nil)
    }

    static func matched(_ c: CatalogProposalCandidate) -> String {
        Array(Set(c.matched.map(\.term))).sorted().joined(separator: ", ")
    }

    /// `Map extent · 43.65–43.80° N` style: the area's kind and its frozen bounds.
    static func areaLine(_ p: CatalogProposalValue) -> String {
        "\(p.areaRequest.title) · \(CatalogText.area(p.area))"
    }
}
