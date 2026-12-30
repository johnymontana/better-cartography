// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Board 05's job card (design/native-v0.2 `FetchCard`): the plan's stages
/// with checkmarks, the download's byte progress and Cancel. #52 shows it
/// in the catalog's detail view with the plan's `stages`.
@MainActor
struct CatalogJobCard: View {
    @State private var completed: CatalogTransferStatus?
    let model: CatalogJobModel
    let stages: [String]
    let datasetId: String?
    /// The job operations this card shows: the acquisition under a
    /// dataset's plan, the recipe job under a basemap card (#361).
    let operations: Set<String>
    let transferRecord: JobRecord?

    init(model: CatalogJobModel, stages: [String], datasetId: String? = nil,
         transferRecord: JobRecord? = nil, operations: Set<String> = [NetworkJobPresentation.operationID]) {
        self.model = model
        self.stages = stages
        self.datasetId = datasetId
        self.operations = operations
        self.transferRecord = transferRecord
    }

    var body: some View {
        content.onAppear { model.attach() }
    }

    @ViewBuilder private var content: some View {
        // The plan's stages describe an acquisition; a refresh preview (#360)
        // shows in its own sheet and the toolbar pill, not under a plan.
        if let record = model.cardRecord(for: datasetId, operations: operations, transferRecord: transferRecord),
           let job = model.presentation(for: record, stages: stages) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Image(systemName: job.systemImage).foregroundStyle(.tint)
                    Text(job.title).font(.subheadline.weight(.semibold))
                    Spacer()
                    Text(job.sourceLabel).font(.caption2.weight(.semibold))
                        .padding(.horizontal, 6).padding(.vertical, 2)
                        .background(.orange.opacity(0.18), in: .capsule)
                        .accessibilityLabel(job.sourceLabel + " job")
                }
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(job.liveStages.enumerated()), id: \.offset) { index, stage in
                        HStack(spacing: 8) {
                            Group {
                                if index < job.currentStageIndex && !job.partial {
                                    Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                                } else if index == job.currentStageIndex {
                                    ProgressView().controlSize(.mini)
                                } else {
                                    Image(systemName: "circle").foregroundStyle(.tertiary)
                                }
                            }
                            .frame(width: 14)
                            Text(job.displayedStage(stage)).font(.callout)
                                .foregroundStyle(index <= job.currentStageIndex ? .primary : .tertiary)
                        }
                        if ["download", "list_tiles"].contains(NetworkJobPresentation.baseStage(stage))
                            && index == job.currentStageIndex && job.source == .network && job.canCancel {
                            Group {
                                if let fraction = job.progress {
                                    ProgressView(value: fraction) { Text(job.detail).font(.caption).monospacedDigit() }
                                } else {
                                    ProgressView { Text(job.detail).font(.caption).monospacedDigit() }
                                }
                            }
                            .padding(.leading, 22)
                        }
                    }
                }
                if job.canCancel {
                    HStack {
                        Text("Follow this job in Activity from any mode.")
                            .font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        Button("Stop") { model.cancel(id: record.id) }
                            .accessibilityLabel(job.source == .savedLayers ? "Stop Adding Group"
                                                : (job.source == .network ? "Stop Download" : "Stop Import"))
                    }
                } else {
                    Text(job.detail).font(.caption)
                        .foregroundStyle(job.isLive || job.state == .completed ? Color.secondary : Color.red)
                }
                if let attempt = completed?.attempt, attempt.jobId == record.id {
                    CatalogTransferMeasurements(usage: attempt.usage, providerId: completed?.delivery?.providerId)
                }
                if !job.isLive {
                    Text("Review the result in Activity.").font(.caption).foregroundStyle(.secondary)
                }
            }
            .padding(16)
            .frame(maxWidth: 340)
            .task(id: job.state == .completed ? record.id : nil) {
                completed = nil
                guard job.state == .completed, job.source != .localFiles, record.operationId == NetworkJobPresentation.operationID else { return }
                let status = await model.completedTransfer(record)
                if !Task.isCancelled { completed = status }
            }
        }
    }
}

/// HTTP measurements and actual storage are different from plan estimates.
/// A reservation without a response is not evidence that bytes arrived.
@MainActor
struct CatalogTransferMeasurements: View {
    let usage: CatalogTransferStatus.Usage
    let providerId: String?

    static func requestsText(_ count: UInt64) -> String {
        count == 1 ? "1 request" : "\(CatalogText.count(count)) requests"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text("\(Self.requestsText(usage.requests)) · \(CatalogText.bytes(usage.observedBodyBytes)) received · \(CatalogText.bytes(usage.reusedBytes)) reused")
            if usage.reservedBodyBytes > usage.observedBodyBytes {
                Text("\(CatalogText.bytes(usage.reservedBodyBytes - usage.observedBodyBytes)) reserved for unfinished requests")
            }
            if let wire = usage.observedWireBytes {
                Text("\(CatalogText.bytes(wire)) in completed HTTP exchanges · \(CatalogText.bytes(usage.metadataBytes)) metadata")
            }
            Text("\(CatalogText.bytes(usage.peakBufferBytes)) peak response · \(CatalogText.bytes(usage.stagedBytes)) staged")
            if let peak = usage.processPeakBytes {
                Text("Peak memory for the whole app · \(CatalogText.bytes(peak))")
            }
            if let bytes = usage.finalDiskBytes {
                if providerId == "stac" {
                    Text("Managed image · \(CatalogText.bytes(bytes))")
                } else if ["aws", "copernicus", "gebco", "usgs"].contains(providerId ?? "") {
                    Text("Managed terrain files · \(CatalogText.bytes(bytes))")
                } else {
                    Text("Whole working database including journal · \(CatalogText.bytes(bytes))")
                }
            }
            if let charge = usage.chargeCents {
                Text("Provider charge · \(charge) cents")
            } else {
                Text("Provider charges unknown · no charges authorized")
            }
        }
        .font(.caption).monospacedDigit().foregroundStyle(.secondary)
        .fixedSize(horizontal: false, vertical: true)
    }
}
