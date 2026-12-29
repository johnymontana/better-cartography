// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Board 05's job card (design/native-v0.2 `FetchCard`): the plan's stages
/// with checkmarks, the download's byte progress and Cancel. #52 shows it
/// in the catalog's detail view with the plan's `stages`.
@MainActor
struct CatalogJobCard: View {
    let model: CatalogJobModel
    let stages: [String]
    /// The job operations this card shows: the acquisition under a
    /// dataset's plan, the recipe job under a basemap card (#361).
    let operations: Set<String>
    let transferRecord: JobRecord?

    init(model: CatalogJobModel, stages: [String],
         transferRecord: JobRecord? = nil, operations: Set<String> = [NetworkJobPresentation.operationID]) {
        self.model = model
        self.stages = stages
        self.operations = operations
        self.transferRecord = transferRecord
    }

    var body: some View {
        content.onAppear { model.attach() }
    }

    @ViewBuilder private var content: some View {
        // The plan's stages describe an acquisition; a refresh preview (#360)
        // shows in its own sheet and the toolbar pill, not under a plan.
        let record = transferRecord ?? model.live ?? model.last
        if let record, let operation = record.operationId, operations.contains(operation),
           let job = NetworkJobPresentation(record: record, stages: stages) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Image(systemName: "arrow.down.circle.fill").foregroundStyle(.tint)
                    Text(job.title).font(.subheadline.weight(.semibold))
                    Spacer()
                    Text("Network").font(.caption2.weight(.semibold))
                        .padding(.horizontal, 6).padding(.vertical, 2)
                        .background(.orange.opacity(0.18), in: .capsule)
                        .accessibilityLabel("Network job")
                }
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(stages.enumerated()), id: \.offset) { index, stage in
                        HStack(spacing: 8) {
                            Group {
                                if index < job.currentStageIndex && !job.partial {
                                    Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                                } else if index == job.currentStageIndex && job.isLive {
                                    ProgressView().controlSize(.mini)
                                } else {
                                    Image(systemName: "circle").foregroundStyle(.tertiary)
                                }
                            }
                            .frame(width: 14)
                            Text(NetworkJobPresentation.stageTitle(stage)).font(.callout)
                                .foregroundStyle(index <= job.currentStageIndex ? .primary : .tertiary)
                        }
                        if ["download", "list_tiles"].contains(NetworkJobPresentation.baseStage(stage))
                            && index == job.currentStageIndex && job.isLive {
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
                if !job.isLive {
                    Text(job.detail).font(.caption)
                        .foregroundStyle(job.state == .completed ? Color.secondary : Color.red)
                }
                HStack {
                    Text(job.isLive ? "Follow this job in Activity from any mode." : "Review the result in Activity.")
                        .font(.caption).foregroundStyle(.secondary)
                    Spacer()
                    if job.canCancel {
                        Button("Stop") { model.cancel(id: record.id) }
                            .accessibilityLabel("Stop Download")
                    }
                }
            }
            .padding(16)
            .frame(maxWidth: 340)
        }
    }
}
