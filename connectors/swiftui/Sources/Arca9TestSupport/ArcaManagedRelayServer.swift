#if os(macOS)
import Arca9Client
import Arca9SwiftUI
import Foundation

/// Manages a local child process running the Rust `arca9-relay` WebSocket server
/// for live multi-replica editor sessions and integration tests.
public final class ArcaManagedRelayServer {
    public let url: URL
    public let documentId: ArcaId
    public let scopeId: ArcaId
    private let process: Process

    private init(process: Process, url: URL, documentId: ArcaId, scopeId: ArcaId) {
        self.process = process
        self.url = url
        self.documentId = documentId
        self.scopeId = scopeId
    }

    deinit {
        stop()
    }

    public func stop() {
        if process.isRunning {
            process.terminate()
            process.waitUntilExit()
        }
    }

    public static func start(
        documentId: ArcaId = .zero,
        scopeId: ArcaId = .zero,
        bindAddress: String = "127.0.0.1:0",
        extraArguments: [String] = [],
        environment: [String: String] = [:]
    ) throws -> ArcaManagedRelayServer {
        try startWithArguments(
            [
                "--bind", bindAddress,
                "--document-id", documentId.hex,
                "--scope-id", scopeId.hex,
            ] + extraArguments,
            documentId: documentId,
            scopeId: scopeId,
            environment: environment
        )
    }

    public static func startMultiRoom(
        maxRooms: Int = 8,
        bindAddress: String = "127.0.0.1:0",
        extraArguments: [String] = [],
        environment: [String: String] = [:]
    ) throws -> ArcaManagedRelayServer {
        try startWithArguments(
            [
                "--bind", bindAddress,
                "--multi-room",
                "--max-rooms", "\(maxRooms)",
            ] + extraArguments,
            documentId: .zero,
            scopeId: .zero,
            environment: environment
        )
    }

    private static func startWithArguments(
        _ arguments: [String],
        documentId: ArcaId,
        scopeId: ArcaId,
        environment: [String: String] = [:]
    ) throws -> ArcaManagedRelayServer {
        let binaryURL = try resolveRelayBinaryURL()
        let process = Process()
        process.executableURL = binaryURL
        process.arguments = arguments
        if !environment.isEmpty {
            var merged = ProcessInfo.processInfo.environment
            for (key, value) in environment {
                merged[key] = value
            }
            process.environment = merged
        }

        let stdoutPipe = Pipe()
        let stderrPipe = Pipe()
        process.standardOutput = stdoutPipe
        process.standardError = stderrPipe
        try process.run()

        let handle = stdoutPipe.fileHandleForReading
        var accumulated = Data()
        let deadline = Date().addingTimeInterval(5.0)
        while Date() < deadline {
            let chunk = handle.availableData
            if chunk.isEmpty {
                if !process.isRunning {
                    break
                }
                Thread.sleep(forTimeInterval: 0.01)
                continue
            }
            accumulated.append(chunk)
            if let text = String(data: accumulated, encoding: .utf8),
               let firstLine = text.split(separator: "\n").first,
               firstLine.hasPrefix("ARCANINE_RELAY_LISTENING ") {
                let parts = firstLine.split(separator: " ")
                if parts.count >= 2, let wsURL = URL(string: String(parts[1])) {
                    return ArcaManagedRelayServer(
                        process: process,
                        url: wsURL,
                        documentId: documentId,
                        scopeId: scopeId
                    )
                }
            }
        }

        if process.isRunning {
            process.terminate()
        }
        let errData = stderrPipe.fileHandleForReading.availableData
        let errStr = String(data: errData, encoding: .utf8) ?? ""
        throw ArcaError.conformanceFailure("Failed to start arca9-relay: \(errStr)")
    }

    public static func resolveRelayBinaryURL() throws -> URL {
        let env = ProcessInfo.processInfo.environment
        for envKey in ["ARCA9_RELAY_BIN", "ARCANINE_RELAY_BIN"] {
            if let explicit = env[envKey], !explicit.isEmpty {
                let url = URL(fileURLWithPath: explicit)
                if FileManager.default.isExecutableFile(atPath: url.path) {
                    return url
                }
            }
        }
        if let bundled = Bundle.main.url(forResource: "arca9-relay", withExtension: nil),
           FileManager.default.isExecutableFile(atPath: bundled.path) {
            return bundled
        }
        if let cargoTarget = env["CARGO_TARGET_DIR"], !cargoTarget.isEmpty {
            for profile in ["debug", "release"] {
                let candidate = URL(fileURLWithPath: cargoTarget)
                    .appendingPathComponent(profile)
                    .appendingPathComponent("arca9-relay")
                if FileManager.default.isExecutableFile(atPath: candidate.path) {
                    return candidate
                }
            }
        }
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        for profile in ["debug", "release"] {
            let candidate = repoRoot
                .appendingPathComponent("runtime/target")
                .appendingPathComponent(profile)
                .appendingPathComponent("arca9-relay")
            if FileManager.default.isExecutableFile(atPath: candidate.path) {
                return candidate
            }
        }
        throw ArcaError.conformanceFailure(
            "Could not locate `arca9-relay` binary; build `cargo build -p collab-ws --bin arca9-relay`."
        )
    }
}
#endif
