import Foundation
import XCTest
@testable import Arca9Utility

private enum TestTimeoutError: Error, LocalizedError {
    case timedOut(TimeInterval)

    var errorDescription: String? {
        switch self {
        case let .timedOut(seconds):
            "Subprocess did not complete within \(seconds)s (likely pipe-buffer deadlock)."
        }
    }
}

private final class OnceContinuation<T: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<T, Error>?

    init(_ continuation: CheckedContinuation<T, Error>) {
        self.continuation = continuation
    }

    func resume(with result: Result<T, Error>) {
        lock.lock()
        let cont = continuation
        continuation = nil
        lock.unlock()
        cont?.resume(with: result)
    }
}

private func runWithTimeout<T: Sendable>(
    seconds: TimeInterval,
    operation: @escaping @Sendable () async throws -> T
) async throws -> T {
    try await withCheckedThrowingContinuation { continuation in
        let once = OnceContinuation(continuation)
        let timeoutTask = Task.detached {
            do {
                try await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
            } catch {
                return
            }
            once.resume(with: .failure(TestTimeoutError.timedOut(seconds)))
        }
        let workTask = Task.detached {
            defer { timeoutTask.cancel() }
            do {
                let value = try await operation()
                once.resume(with: .success(value))
            } catch {
                once.resume(with: .failure(error))
            }
        }
        Task.detached {
            await timeoutTask.value
            if !timeoutTask.isCancelled {
                workTask.cancel()
            }
        }
    }
}

final class ReplayRunnerTests: XCTestCase {
    func testRunProcessDrainsLargeStdoutAndStderrWithoutDeadlock() async throws {
        let runner = ReplayRunner()
        let chunks = 16
        let chunkBytes = 12 * 1024 // 12 KiB per stream per chunk => 192 KiB stdout + 192 KiB stderr = 384 KiB (> 256 KiB)
        let expectedPerStream = chunks * chunkBytes
        let script = """
        import sys
        sys.stdout.write("STDOUT_START\\n")
        sys.stdout.flush()
        sys.stderr.write("STDERR_START\\n")
        sys.stderr.flush()
        for _ in range(\(chunks)):
            sys.stdout.write("a" * \(chunkBytes))
            sys.stdout.flush()
            sys.stderr.write("b" * \(chunkBytes))
            sys.stderr.flush()
        sys.stdout.write("\\nSTDOUT_END\\n")
        sys.stdout.flush()
        sys.stderr.write("\\nSTDERR_END\\n")
        sys.stderr.flush()
        """

        let result = try await runWithTimeout(seconds: 5.0) {
            try await runner.runProcess(
                executableURL: URL(fileURLWithPath: "/usr/bin/python3"),
                arguments: ["-c", script]
            )
        }

        XCTAssertEqual(result.terminationStatus, 0)
        XCTAssertTrue(result.output.contains("STDOUT_START"))
        XCTAssertTrue(result.output.contains("STDOUT_END"))
        XCTAssertTrue(result.output.contains("STDERR_START"))
        XCTAssertTrue(result.output.contains("STDERR_END"))
        XCTAssertEqual(result.output.utf8.filter { $0 == UInt8(ascii: "a") }.count, expectedPerStream)
        XCTAssertEqual(result.output.utf8.filter { $0 == UInt8(ascii: "b") }.count, expectedPerStream)
        XCTAssertGreaterThan(result.output.utf8.count, 256 * 1024)
    }

    func testRunProcessCapturesLargeOutputOnNonZeroExitWithoutDeadlock() async throws {
        let runner = ReplayRunner()
        let stdoutBytes = 144 * 1024
        let stderrBytes = 144 * 1024
        let script = """
        import sys
        sys.stdout.write("X" * \(stdoutBytes))
        sys.stdout.flush()
        sys.stderr.write("Y" * \(stderrBytes))
        sys.stderr.write("\\nFAIL_TAIL\\n")
        sys.stderr.flush()
        sys.exit(42)
        """

        let result = try await runWithTimeout(seconds: 5.0) {
            try await runner.runProcess(
                executableURL: URL(fileURLWithPath: "/usr/bin/python3"),
                arguments: ["-c", script]
            )
        }

        XCTAssertEqual(result.terminationStatus, 42)
        XCTAssertEqual(result.output.utf8.filter { $0 == UInt8(ascii: "X") }.count, stdoutBytes)
        XCTAssertEqual(result.output.utf8.filter { $0 == UInt8(ascii: "Y") }.count, stderrBytes)
        XCTAssertTrue(result.output.contains("FAIL_TAIL"))
    }

    func testRunProcessHandlesEmptyOutput() async throws {
        let runner = ReplayRunner()
        let result = try await runWithTimeout(seconds: 5.0) {
            try await runner.runProcess(
                executableURL: URL(fileURLWithPath: "/usr/bin/true"),
                arguments: []
            )
        }

        XCTAssertEqual(result.terminationStatus, 0)
        XCTAssertEqual(result.output, "")
    }

    func testRunProcessThrowsForMissingExecutable() async {
        let runner = ReplayRunner()
        do {
            _ = try await runner.runProcess(
                executableURL: URL(fileURLWithPath: "/nonexistent/arca9-missing-binary"),
                arguments: []
            )
            XCTFail("Expected missing executable to throw an error.")
        } catch {
            // Expected error from Process.run()
        }
    }

    func testRunProcessCancellationTerminatesSubprocessPromptly() async throws {
        let runner = ReplayRunner()
        let task = Task {
            try await runner.runProcess(
                executableURL: URL(fileURLWithPath: "/bin/sleep"),
                arguments: ["30"]
            )
        }

        try await Task.sleep(nanoseconds: 100_000_000)
        task.cancel()

        do {
            _ = try await runWithTimeout(seconds: 3.0) {
                try await task.value
            }
            XCTFail("Expected cancelled subprocess task to throw CancellationError.")
        } catch is CancellationError {
            // Expected
        }
    }

    func testParsesReplayOutput() throws {
        let output = """
        ArcaNine deterministic replay: 9 steps
        1. Open from snapshot: ok, hash=975247e9b6df, durable=0, fanout=0
        8. Provider recovery parity: ok, hash=dcd5b8763b74, durable=6, fanout=6
        memory provider hash: dcd5b8763b74
        filesystem provider hash: dcd5b8763b74
        postgres provider hash: dcd5b8763b74
        final state hash: 085794aa5ac2
        """

        let report = try ReplayRunner().parse(output: output)

        XCTAssertEqual(report.stepCount, 9)
        XCTAssertEqual(report.steps.count, 2)
        XCTAssertEqual(report.steps[0].name, "Open from snapshot")
        XCTAssertEqual(report.steps[1].durableCount, 6)
        XCTAssertEqual(report.providerHashes.map(\.label), ["Memory", "Filesystem", "Postgres"])
        XCTAssertEqual(report.finalStateHash, "085794aa5ac2")
    }

    @MainActor
    func testCollaborativeEditorStoreLiveRelayConvergenceAndAnchorRemap() async throws {
        let store = CollaborativeEditorStore()
        await store.startLiveRelayAndSeedIfNeeded()

        XCTAssertTrue(store.isRelayRunning)
        XCTAssertTrue(store.relayURLString.hasPrefix("ws://127.0.0.1:"))
        let replicaA = try XCTUnwrap(store.replicaA)
        let replicaB = try XCTUnwrap(store.replicaB)
        let sessionA = try XCTUnwrap(store.sessionA)
        let sessionB = try XCTUnwrap(store.sessionB)

        let seedDeadline = Date().addingTimeInterval(5.0)
        while (replicaB.primaryTextBuffer.isEmpty || !store.isConverged) && Date() < seedDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertTrue(store.isConverged)
        XCTAssertEqual(replicaA.stateHash, replicaB.stateHash)
        XCTAssertEqual(replicaA.primaryVisibleText, replicaB.primaryVisibleText)
        XCTAssertFalse(store.patchLog.isEmpty)
        XCTAssertEqual(replicaA.comments.count, 1)
        XCTAssertEqual(replicaB.comments.count, 1)
        let seededCommentA = try XCTUnwrap(replicaA.comments.values.first)
        let seededCommentB = try XCTUnwrap(replicaB.comments.values.first)
        XCTAssertEqual(seededCommentA.status, .open)
        XCTAssertEqual(seededCommentB.status, .open)
        XCTAssertEqual(seededCommentB.createdBy, .text("alice"))
        XCTAssertEqual(
            seededCommentB.messages.map(\.body),
            ["Anchored to 'Native Collaborative Editor' via text-anchor-v1"]
        )

        await store.runConcurrentEditAndSelectionRemapDemo()
        let syncDeadline = Date().addingTimeInterval(5.0)
        while (!store.isConverged || !replicaB.primaryVisibleText.contains("Concurrent edit committed locally"))
            && Date() < syncDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertTrue(store.isConverged)
        XCTAssertEqual(replicaA.stateHash, replicaB.stateHash)
        XCTAssertEqual(replicaA.primaryVisibleText, replicaB.primaryVisibleText)
        XCTAssertTrue(replicaA.primaryVisibleText.hasPrefix("✨ [Live Peer Edit] "))

        let turnsA = await replicaA.engine.engineTurnCount
        let mainTurnsA = await replicaA.engine.mainThreadTurnCount
        let turnsB = await replicaB.engine.engineTurnCount
        let mainTurnsB = await replicaB.engine.mainThreadTurnCount
        XCTAssertGreaterThan(turnsA, 0)
        XCTAssertEqual(mainTurnsA, 0)
        XCTAssertGreaterThan(turnsB, 0)
        XCTAssertEqual(mainTurnsB, 0)

        sessionA.disconnect()
        sessionB.disconnect()
    }
}
