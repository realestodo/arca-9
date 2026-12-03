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
