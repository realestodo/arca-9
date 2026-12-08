import SwiftUI

struct DetailView: View {
    let report: ReplayReport?
    let selectedStep: ReplayStep?
    let state: ReplayRunState

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                HeaderView(report: report, state: state)
                if let selectedStep {
                    StepDetailView(step: selectedStep)
                }
                ProviderHashesView(providerHashes: report?.providerHashes ?? [])
                RawOutputView(output: report?.rawOutput)
            }
            .frame(maxWidth: 1120, alignment: .leading)
            .padding(24)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

private struct HeaderView: View {
    let report: ReplayReport?
    let state: ReplayRunState

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .center, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Replay Cockpit")
                        .font(.largeTitle.weight(.semibold))
                    Text("Native verifier for the real Arca-9 runtime replay.")
                        .foregroundStyle(.secondary)
                }
                Spacer()
                StateBadge(state: state)
            }
            // Unified 4-column grid aligned with Selected Step & Provider Hashes below (D13).
            Grid(horizontalSpacing: 12, verticalSpacing: 12) {
                GridRow {
                    MetricTile(label: "Steps", value: "\(report?.stepCount ?? 0)")
                    MetricTile(label: "Providers", value: "\(report?.providerHashes.count ?? 0)")
                    MetricTile(label: "Final Hash", value: report?.finalStateHash ?? "pending")
                        .gridCellColumns(2)
                }
            }
        }
    }
}

private struct StateBadge: View {
    let state: ReplayRunState

    var body: some View {
        Label(title, systemImage: icon)
            .font(.callout.weight(.medium))
            .foregroundStyle(foreground)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(background, in: Capsule())
    }

    private var title: String {
        switch state {
        case .idle:
            "Idle"
        case .running:
            "Running"
        case .succeeded:
            "Verified"
        case .failed:
            "Failed"
        }
    }

    private var icon: String {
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

    private var foreground: Color {
        switch state {
        case .failed:
            .red
        case .succeeded:
            .green
        default:
            .primary
        }
    }

    private var background: some ShapeStyle {
        .quaternary
    }
}

private struct StepDetailView: View {
    let step: ReplayStep

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text("Selected Step")
                    .font(.title3.weight(.semibold))
                Text("— \(step.name)")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(.secondary)
            }
            Grid(horizontalSpacing: 12, verticalSpacing: 12) {
                GridRow {
                    MetricTile(label: "Step", value: "\(step.id)")
                    MetricTile(label: "Hash", value: step.hash)
                    MetricTile(label: "Durable", value: "\(step.durableCount)")
                    MetricTile(label: "Fan-out", value: "\(step.fanoutCount)")
                }
            }
        }
    }
}

private struct ProviderHashesView: View {
    let providerHashes: [ProviderHash]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Provider Hashes")
                .font(.title3.weight(.semibold))
            // 2 flexible columns matching the 4-column centerline above (D13).
            LazyVGrid(
                columns: [
                    GridItem(.flexible(minimum: 180), spacing: 12),
                    GridItem(.flexible(minimum: 180), spacing: 12),
                ],
                spacing: 12
            ) {
                ForEach(providerHashes) { provider in
                    VStack(alignment: .leading, spacing: 6) {
                        Label(provider.label, systemImage: "externaldrive.connected.to.line.below")
                            .font(.headline)
                        Text(provider.hash)
                            .font(.system(.body, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
                }
            }
        }
    }
}

private struct RawOutputView: View {
    let output: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Raw Replay Output")
                .font(.title3.weight(.semibold))
            Text(output ?? "Replay output will appear after the first run.")
                .font(.system(.body, design: .monospaced))
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(12)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
        }
    }
}

private struct MetricTile: View {
    let label: String
    let value: String

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label)
                .font(.caption)
                .foregroundStyle(.secondary)
            Text(value)
                .font(.system(.title3, design: .monospaced).weight(.semibold))
                .lineLimit(1)
                .minimumScaleFactor(0.7)
                .textSelection(.enabled)
        }
        .padding(12)
        .frame(minWidth: 128, maxWidth: .infinity, alignment: .leading)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
    }
}
