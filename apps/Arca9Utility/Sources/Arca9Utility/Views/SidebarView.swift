import SwiftUI

struct SidebarView: View {
    let report: ReplayReport?
    let state: ReplayRunState
    @Binding var selectedStepID: Int?

    var body: some View {
        List(selection: $selectedStepID) {
            Section("Replay") {
                StatusRow(state: state, report: report)
            }
            Section("Demo Steps") {
                ForEach(report?.steps ?? []) { step in
                    StepRow(step: step)
                        .tag(Optional(step.id))
                }
            }
        }
        .listStyle(.sidebar)
    }
}

private struct StatusRow: View {
    let state: ReplayRunState
    let report: ReplayReport?

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Label(statusTitle, systemImage: statusIcon)
                .font(.headline)
            Text(statusDetail)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(2)
        }
        .padding(.vertical, 4)
    }

    private var statusTitle: String {
        switch state {
        case .idle:
            "Ready"
        case .running:
            "Running"
        case .succeeded:
            "Verified"
        case .failed:
            "Failed"
        }
    }

    private var statusIcon: String {
        switch state {
        case .idle:
            "circle"
        case .running:
            "play.circle"
        case .succeeded:
            "checkmark.seal"
        case .failed:
            "exclamationmark.triangle"
        }
    }

    private var statusDetail: String {
        switch state {
        case .idle:
            "Replay has not run yet."
        case .running:
            "Executing bundled runtime proof."
        case let .succeeded(date):
            "Last run \(date.formatted(date: .omitted, time: .standard))"
        case let .failed(message):
            message
        }
    }
}

private struct StepRow: View {
    let step: ReplayStep

    var body: some View {
        HStack(spacing: 8) {
            Text("\(step.id)")
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
                .frame(width: 22, alignment: .trailing)
            VStack(alignment: .leading, spacing: 2) {
                Text(step.name)
                    .lineLimit(1)
                Text("durable \(step.durableCount) · fanout \(step.fanoutCount)")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
        }
        .padding(.vertical, 2)
    }
}
