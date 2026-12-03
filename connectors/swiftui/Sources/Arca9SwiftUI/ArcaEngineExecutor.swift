import Dispatch
import Foundation

/// Dedicated off-main-thread `SerialExecutor` isolating `ArcaDocumentActor` and all
/// `ArcaRuntimeHandle` Native C ABI v1 calls on a single private `DispatchSerialQueue` (`SW4`).
///
/// Every actor job is dispatched onto `queue` and checked with
/// `dispatchPrecondition(condition: .notOnQueue(.main))` so `arca_runtime_*` FFI calls
/// never execute on `Thread.isMainThread`.
public final class ArcaEngineExecutor: SerialExecutor, Sendable {
    public let queue: DispatchSerialQueue

    public init(
        label: String = "dev.arca9.swiftui.engine",
        qos: DispatchQoS = .userInitiated
    ) {
        self.queue = DispatchSerialQueue(label: label, qos: qos)
    }

    public func enqueue(_ job: consuming ExecutorJob) {
        let unownedJob = UnownedJob(job)
        let executorRef = asUnownedSerialExecutor()
        queue.async {
            dispatchPrecondition(condition: .notOnQueue(.main))
            assert(!Thread.isMainThread, "ArcaEngineExecutor must never run on Thread.isMainThread")
            unownedJob.runSynchronously(on: executorRef)
        }
    }

    public func asUnownedSerialExecutor() -> UnownedSerialExecutor {
        UnownedSerialExecutor(ordinary: self)
    }

    public func isSameExclusiveExecutionContext(other: ArcaEngineExecutor) -> Bool {
        self.queue === other.queue
    }

    public func checkIsolated() {
        dispatchPrecondition(condition: .onQueue(queue))
        dispatchPrecondition(condition: .notOnQueue(.main))
    }
}
