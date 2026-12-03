import Foundation

struct ReplayStep: Identifiable, Equatable, Sendable {
    let id: Int
    let name: String
    let hash: String
    let durableCount: Int
    let fanoutCount: Int
}

struct ProviderHash: Identifiable, Equatable, Sendable {
    let id: String
    let label: String
    let hash: String
}

struct ReplayReport: Equatable, Sendable {
    let stepCount: Int
    let steps: [ReplayStep]
    let providerHashes: [ProviderHash]
    let finalStateHash: String?
    let rawOutput: String
}

enum ReplayRunState: Equatable, Sendable {
    case idle
    case running
    case succeeded(Date)
    case failed(String)
}
