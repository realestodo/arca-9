import Foundation

enum ReplayRunnerError: Error, LocalizedError {
    case missingBundledReplayBinary
    case processFailed(Int32, String)
    case invalidOutput(String)

    var errorDescription: String? {
        switch self {
        case .missingBundledReplayBinary:
            "The bundled arca9-replay binary was not found."
        case let .processFailed(status, output):
            "Replay exited with status \(status).\n\(output)"
        case let .invalidOutput(reason):
            "Replay output could not be parsed: \(reason)"
        }
    }
}

struct ReplayProcessOutput: Sendable, Equatable {
    let terminationStatus: Int32
    let output: String
}

private final class ActiveProcessHandle: @unchecked Sendable {
    private let lock = NSLock()
    private var process: Process?
    private var cancelled = false

    func start(_ process: Process) throws -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if cancelled {
            return false
        }
        try process.run()
        self.process = process
        return true
    }

    func finish() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        self.process = nil
        return cancelled
    }

    func cancel() {
        lock.lock()
        defer { lock.unlock() }
        cancelled = true
        if let process, process.isRunning {
            process.terminate()
        }
    }
}

struct ReplayRunner: Sendable {
    func run() async throws -> ReplayReport {
        let binaryURL = try replayBinaryURL()
        let replayRoot = FileManager.default.temporaryDirectory
            .appendingPathComponent("arca9-utility-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(
            at: replayRoot,
            withIntermediateDirectories: true
        )
        defer {
            try? FileManager.default.removeItem(at: replayRoot)
        }

        let result = try await runProcess(
            executableURL: binaryURL,
            arguments: [replayRoot.path]
        )
        guard result.terminationStatus == 0 else {
            throw ReplayRunnerError.processFailed(result.terminationStatus, result.output)
        }
        return try parse(output: result.output)
    }

    func runProcess(
        executableURL: URL,
        arguments: [String]
    ) async throws -> ReplayProcessOutput {
        try Task.checkCancellation()
        let activeProcess = ActiveProcessHandle()

        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                DispatchQueue.global(qos: .userInitiated).async {
                    let process = Process()
                    process.executableURL = executableURL
                    process.arguments = arguments

                    let pipe = Pipe()
                    let readHandle = pipe.fileHandleForReading
                    let writeHandle = pipe.fileHandleForWriting
                    process.standardOutput = pipe
                    process.standardError = pipe

                    let started: Bool
                    do {
                        started = try activeProcess.start(process)
                    } catch {
                        try? writeHandle.close()
                        try? readHandle.close()
                        continuation.resume(throwing: error)
                        return
                    }

                    guard started else {
                        try? writeHandle.close()
                        try? readHandle.close()
                        continuation.resume(throwing: CancellationError())
                        return
                    }

                    // Close the parent's write end immediately after spawn so
                    // readToEnd() observes EOF as soon as the child closes its streams.
                    try? writeHandle.close()

                    // Drain the single merged stdout+stderr pipe completely BEFORE
                    // waitUntilExit() so a child writing more than the OS pipe
                    // buffer (~64 KiB) never deadlocks. (If stdout and stderr are
                    // ever split into two pipes, drain both concurrently.)
                    let data: Data
                    do {
                        data = try readHandle.readToEnd() ?? Data()
                    } catch {
                        try? readHandle.close()
                        if process.isRunning {
                            process.terminate()
                        }
                        process.waitUntilExit()
                        let wasCancelled = activeProcess.finish()
                        continuation.resume(throwing: wasCancelled ? CancellationError() : error)
                        return
                    }
                    try? readHandle.close()

                    process.waitUntilExit()
                    let wasCancelled = activeProcess.finish()
                    if wasCancelled {
                        continuation.resume(throwing: CancellationError())
                        return
                    }

                    let output = String(decoding: data, as: UTF8.self)
                    continuation.resume(
                        returning: ReplayProcessOutput(
                            terminationStatus: process.terminationStatus,
                            output: output
                        )
                    )
                }
            }
        } onCancel: {
            activeProcess.cancel()
        }
    }

    private func replayBinaryURL() throws -> URL {
        if let resourceURL = Bundle.main.url(forResource: "arca9-replay", withExtension: nil),
           FileManager.default.isExecutableFile(atPath: resourceURL.path) {
            return resourceURL
        }
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        for profile in ["debug", "release"] {
            let candidate = repoRoot
                .appendingPathComponent("runtime/target")
                .appendingPathComponent(profile)
                .appendingPathComponent("arca9-replay")
            if FileManager.default.isExecutableFile(atPath: candidate.path) {
                return candidate
            }
        }
        throw ReplayRunnerError.missingBundledReplayBinary
    }

    func parse(output: String) throws -> ReplayReport {
        let lines = output
            .split(separator: "\n", omittingEmptySubsequences: true)
            .map(String.init)
        guard let title = lines.first,
              title.hasPrefix("ArcaNine deterministic replay:") else {
            throw ReplayRunnerError.invalidOutput("missing replay title")
        }

        let stepCount = parseStepCount(from: title)
        let steps = lines.compactMap(parseStepLine)
        guard !steps.isEmpty else {
            throw ReplayRunnerError.invalidOutput("missing demo steps")
        }

        let providerHashes = lines.compactMap(parseProviderHash)
        let finalStateHash = lines
            .first(where: { $0.hasPrefix("final state hash: ") })?
            .replacingOccurrences(of: "final state hash: ", with: "")

        return ReplayReport(
            stepCount: stepCount,
            steps: steps,
            providerHashes: providerHashes,
            finalStateHash: finalStateHash,
            rawOutput: output.trimmingCharacters(in: .whitespacesAndNewlines)
        )
    }

    private func parseStepCount(from title: String) -> Int {
        let parts = title.split(separator: " ")
        return parts.compactMap { Int($0) }.first ?? 0
    }

    private func parseStepLine(_ line: String) -> ReplayStep? {
        guard let numberEnd = line.firstIndex(of: "."),
              let id = Int(line[..<numberEnd]) else {
            return nil
        }
        let afterNumber = line[line.index(after: numberEnd)...].trimmingCharacters(in: .whitespaces)
        guard let statusRange = afterNumber.range(of: ": ok, ") else {
            return nil
        }
        let name = String(afterNumber[..<statusRange.lowerBound])
        let fields = afterNumber[statusRange.upperBound...]
            .split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespaces) }
        var hash = ""
        var durable = 0
        var fanout = 0
        for field in fields {
            if field.hasPrefix("hash=") {
                hash = String(field.dropFirst("hash=".count))
            } else if field.hasPrefix("durable=") {
                durable = Int(field.dropFirst("durable=".count)) ?? 0
            } else if field.hasPrefix("fanout=") {
                fanout = Int(field.dropFirst("fanout=".count)) ?? 0
            }
        }
        return ReplayStep(
            id: id,
            name: name,
            hash: hash,
            durableCount: durable,
            fanoutCount: fanout
        )
    }

    private func parseProviderHash(_ line: String) -> ProviderHash? {
        let suffix = " provider hash: "
        guard let range = line.range(of: suffix) else {
            return nil
        }
        let key = String(line[..<range.lowerBound])
        let label = key
            .split(separator: " ")
            .map { $0.prefix(1).uppercased() + $0.dropFirst() }
            .joined(separator: " ")
        let hash = String(line[range.upperBound...])
        return ProviderHash(id: key, label: label, hash: hash)
    }
}
