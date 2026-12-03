import Foundation
import Observation

@MainActor
@Observable
final class ReplayStore {
    private(set) var state: ReplayRunState = .idle
    private(set) var report: ReplayReport?

    @ObservationIgnored
    private let runner: ReplayRunner

    init(runner: ReplayRunner = ReplayRunner()) {
        self.runner = runner
    }

    func runReplay() {
        state = .running
        let activeRunner = runner
        Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                let report = try await activeRunner.run()
                self.report = report
                self.state = .succeeded(Date())
            } catch {
                self.state = .failed(error.localizedDescription)
            }
        }
    }
}
