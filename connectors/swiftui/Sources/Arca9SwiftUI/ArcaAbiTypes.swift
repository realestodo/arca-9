@_exported import Arca9Client
import CArca9FFI
import Foundation

extension ArcaId {
    internal init(cId: ArcaId16) throws {
        let array = withUnsafeBytes(of: cId.bytes) { Array($0) }
        try self.init(bytes: array)
    }

    internal var cId: ArcaId16 {
        var out = ArcaId16()
        withUnsafeMutableBytes(of: &out.bytes) { buf in
            for i in 0..<16 {
                buf[i] = bytes[i]
            }
        }
        return out
    }
}

extension ArcaStateHash {
    internal init(cHash: ArcaHash32) {
        let array = withUnsafeBytes(of: cHash.bytes) { Array($0) }
        // `ArcaHash32.bytes` is a fixed 32-byte C array.
        try! self.init(bytes: array)
    }

    internal var cHash: ArcaHash32 {
        var out = ArcaHash32()
        withUnsafeMutableBytes(of: &out.bytes) { buf in
            for i in 0..<32 {
                buf[i] = bytes[i]
            }
        }
        return out
    }
}

/// Native C ABI capability flags and v1.3 subcode constants (`connectors/swiftui/include/arcanine_ffi.h`).
public enum ArcaNativeAbiConstants {
    /// Matches `#define ARCA_CAP_NATIVE_ABI_V1_3 ((uint32_t)(1u << 8))` in `arcanine_ffi.h`.
    public static let capabilityNativeAbiV1_3: UInt32 = 1 << 8
    public static let capabilityAll: UInt32 = ARCA_CAP_ALL
    public static let subcodeStaleUndoMarkEvicted: UInt32 = ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED
    public static let subcodeStaleUndoMarkStale: UInt32 = ARCA_SUBCODE_STALE_UNDO_MARK_STALE
}
