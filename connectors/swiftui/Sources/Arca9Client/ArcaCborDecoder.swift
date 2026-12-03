import Foundation

/// Deterministic CBOR codec for connector boundary artifacts (`patch-format-v1`,
/// `table-projection-v1`, `chart-projection-v1`, and `ArcaMarkValue`).
public enum ArcaCborCodec {
    public indirect enum Value: Equatable, Sendable {
        case uint(UInt64)
        case negInt(Int64)
        /// A negative integer below `Int64.min`: the CBOR argument `n` of the value `-1 - n`.
        case bigNegInt(UInt64)
        case bytes(Data)
        case text(String)
        case array([Value])
        case map([(Value, Value)])
        case bool(Bool)
        case null

        public static func == (lhs: Value, rhs: Value) -> Bool {
            switch (lhs, rhs) {
            case (.uint(let a), .uint(let b)):
                return a == b
            case (.negInt(let a), .negInt(let b)):
                return a == b
            case (.bigNegInt(let a), .bigNegInt(let b)):
                return a == b
            case (.bytes(let a), .bytes(let b)):
                return a == b
            case (.text(let a), .text(let b)):
                return a == b
            case (.array(let a), .array(let b)):
                return a == b
            case (.map(let a), .map(let b)):
                guard a.count == b.count else { return false }
                for (pairA, pairB) in zip(a, b) {
                    if pairA.0 != pairB.0 || pairA.1 != pairB.1 {
                        return false
                    }
                }
                return true
            case (.bool(let a), .bool(let b)):
                return a == b
            case (.null, .null):
                return true
            default:
                return false
            }
        }
    }

    public static func encodeMarkValue(_ markValue: ArcaMarkValue) -> Data {
        switch markValue {
        case .rawCanonicalCbor(let data):
            return data
        case .bool(let flag):
            return Data([flag ? 0xf5 : 0xf4])
        case .int(let num):
            if num >= 0 {
                return encodeMajorLength(major: 0, value: UInt64(num))
            } else {
                let encoded = UInt64(bitPattern: -(num + 1))
                return encodeMajorLength(major: 1, value: encoded)
            }
        case .bytes(let bytes):
            var out = encodeMajorLength(major: 2, value: UInt64(bytes.count))
            out.append(bytes)
            return out
        case .text(let str):
            let utf8 = Data(str.utf8)
            var out = encodeMajorLength(major: 3, value: UInt64(utf8.count))
            out.append(utf8)
            return out
        case .array(let items):
            var out = encodeMajorLength(major: 4, value: UInt64(items.count))
            for item in items {
                out.append(encodeMarkValue(item))
            }
            return out
        case .map(let entries):
            let encodedPairs: [(Data, Data)] = entries.map { (key, val) in
                (encodeMarkValue(.text(key)), encodeMarkValue(val))
            }.sorted { lhs, rhs in
                lhs.0.lexicographicallyPrecedes(rhs.0)
            }
            var out = encodeMajorLength(major: 5, value: UInt64(encodedPairs.count))
            for (k, v) in encodedPairs {
                out.append(k)
                out.append(v)
            }
            return out
        }
    }

    public static func encodeValue(_ value: Value) -> Data {
        switch value {
        case .uint(let u):
            return encodeMajorLength(major: 0, value: u)
        case .negInt(let n):
            let encoded = UInt64(bitPattern: -(n + 1))
            return encodeMajorLength(major: 1, value: encoded)
        case .bigNegInt(let argument):
            return encodeMajorLength(major: 1, value: argument)
        case .bytes(let data):
            var out = encodeMajorLength(major: 2, value: UInt64(data.count))
            out.append(data)
            return out
        case .text(let str):
            let utf8 = Data(str.utf8)
            var out = encodeMajorLength(major: 3, value: UInt64(utf8.count))
            out.append(utf8)
            return out
        case .array(let items):
            var out = encodeMajorLength(major: 4, value: UInt64(items.count))
            for item in items {
                out.append(encodeValue(item))
            }
            return out
        case .map(let entries):
            let encodedPairs: [(Data, Data)] = entries.map { (k, v) in
                (encodeValue(k), encodeValue(v))
            }.sorted { lhs, rhs in
                lhs.0.lexicographicallyPrecedes(rhs.0)
            }
            var out = encodeMajorLength(major: 5, value: UInt64(encodedPairs.count))
            for (k, v) in encodedPairs {
                out.append(k)
                out.append(v)
            }
            return out
        case .bool(let flag):
            return Data([flag ? 0xf5 : 0xf4])
        case .null:
            return Data([0xf6])
        }
    }

    private static func encodeMajorLength(major: UInt8, value: UInt64) -> Data {
        let prefix = major << 5
        if value < 24 {
            return Data([prefix | UInt8(value)])
        } else if value <= UInt64(UInt8.max) {
            return Data([prefix | 24, UInt8(value)])
        } else if value <= UInt64(UInt16.max) {
            let v = UInt16(value).bigEndian
            return withUnsafeBytes(of: v) { Data([prefix | 25] + Array($0)) }
        } else if value <= UInt64(UInt32.max) {
            let v = UInt32(value).bigEndian
            return withUnsafeBytes(of: v) { Data([prefix | 26] + Array($0)) }
        } else {
            let v = value.bigEndian
            return withUnsafeBytes(of: v) { Data([prefix | 27] + Array($0)) }
        }
    }

    public static func decodePatchListV1(_ data: Data) throws -> [ArcaPatch] {
        let root = try decodeRoot(data)
        guard case .array(let items) = root else {
            throw ArcaError.invalidCbor("Expected CBOR array for patch-format-v1")
        }
        return try items.map(decodePatchV1)
    }

    private static func expectPlacementTarget(_ value: Value, context: String) throws -> ArcaPlacementTarget {
        guard case .array(let parts) = value, let first = parts.first,
              case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("Expected placement target for \(context)")
        }
        switch (tag, parts.count) {
        case (0, 1):
            return .scopeRoot
        case (1, 3):
            let slot = try expectText(parts[2], context: "\(context).slot")
            guard !slot.isEmpty else {
                throw ArcaError.invalidCbor("Empty slot name for \(context)")
            }
            return .slot(parent: try expectId(parts[1], context: "\(context).parent"), slot: slot)
        default:
            throw ArcaError.invalidCbor("Invalid placement target for \(context)")
        }
    }

    private static func expectUInt32(_ value: Value, context: String) throws -> UInt32 {
        guard let narrowed = UInt32(exactly: try expectUInt64(value, context: context)) else {
            throw ArcaError.invalidCbor("Value out of range for \(context)")
        }
        return narrowed
    }

    private static func expectPayload(_ value: Value, count: Int, context: String) throws -> [Value] {
        guard case .array(let items) = value, items.count == count else {
            throw ArcaError.invalidCbor("\(context) payload expects \(count) elements")
        }
        return items
    }

    /// Decodes one patch of patch-list version 1: `[kind, payload]` for every kind (ADR-0022
    /// decision 9, rule P-V). A kind that this connector does not type is carried as
    /// `.unrecognized` with its raw canonical bytes and its resync target (rule P-U).
    private static func decodePatchV1(_ value: Value) throws -> ArcaPatch {
        guard case .array(let fields) = value, fields.count == 2 else {
            throw ArcaError.invalidCbor("Expected [kind, payload] for patch-v1")
        }
        let kind = try expectUInt64(fields[0], context: "patch-kind")
        let payload = fields[1]
        switch kind {
        case 0:
            let p = try expectPayload(payload, count: 4, context: "TextInserted")
            return .textInserted(
                textId: try expectId(p[0], context: "text-id"),
                range: ArcaUtf16Range(
                    start: try expectUInt64(p[1], context: "range-start"),
                    len: try expectUInt64(p[2], context: "range-len")
                ),
                text: try expectText(p[3], context: "patch-text")
            )
        case 1, 2, 4:
            let context = kind == 1 ? "TextDeleted" : (kind == 2 ? "MarksChanged" : "InlineChanged")
            let p = try expectPayload(payload, count: 3, context: context)
            let textId = try expectId(p[0], context: "text-id")
            let range = ArcaUtf16Range(
                start: try expectUInt64(p[1], context: "range-start"),
                len: try expectUInt64(p[2], context: "range-len")
            )
            switch kind {
            case 1: return .textDeleted(textId: textId, range: range)
            case 2: return .marksChanged(textId: textId, range: range)
            default: return .inlineChanged(textId: textId, range: range)
            }
        case 3:
            let p = try expectPayload(payload, count: 1, context: "CommentChanged")
            return .commentChanged(commentId: try expectId(p[0], context: "comment-id"))
        case 5:
            let p = try expectPayload(payload, count: 3, context: "ComponentInserted")
            return .componentInserted(
                componentId: try expectId(p[0], context: "component-id"),
                parent: try expectPlacementTarget(p[1], context: "parent"),
                index: try expectUInt32(p[2], context: "index")
            )
        case 6:
            let p = try expectPayload(payload, count: 4, context: "ComponentRemoved")
            var oldTarget: ArcaPlacementTarget?
            if case .null = p[1] {
                oldTarget = nil
            } else {
                oldTarget = try expectPlacementTarget(p[1], context: "old-target")
            }
            var oldIndex: UInt32?
            if case .null = p[2] {
                oldIndex = nil
            } else {
                oldIndex = try expectUInt32(p[2], context: "old-index")
            }
            guard (oldTarget == nil) == (oldIndex == nil) else {
                throw ArcaError.invalidCbor("ComponentRemoved names its old target and old index together")
            }
            let rawState = try expectUInt64(p[3], context: "new-state")
            guard rawState == 1 || rawState == 2, let state = ArcaRemovedState(rawValue: UInt8(rawState)) else {
                throw ArcaError.invalidCbor("ComponentRemoved new-state must be 1 or 2")
            }
            return .componentRemoved(
                componentId: try expectId(p[0], context: "component-id"),
                oldTarget: oldTarget,
                oldIndex: oldIndex,
                newState: state
            )
        case 7:
            let p = try expectPayload(payload, count: 5, context: "ComponentMoved")
            return .componentMoved(
                componentId: try expectId(p[0], context: "component-id"),
                oldTarget: try expectPlacementTarget(p[1], context: "old-target"),
                oldIndex: try expectUInt32(p[2], context: "old-index"),
                newTarget: try expectPlacementTarget(p[3], context: "new-target"),
                newIndex: try expectUInt32(p[4], context: "new-index")
            )
        case 8:
            let p = try expectPayload(payload, count: 2, context: "ComponentChanged")
            guard case .array(let rawPaths) = p[1], !rawPaths.isEmpty else {
                throw ArcaError.invalidCbor("ComponentChanged expects at least one field path")
            }
            let paths: [ArcaFieldPath] = try rawPaths.map { rawPath in
                guard case .array(let pair) = rawPath, pair.count == 2 else {
                    throw ArcaError.invalidCbor("Expected [field, key] field path")
                }
                let field = try expectText(pair[0], context: "field-name")
                guard (1...64).contains(field.utf8.count) else {
                    throw ArcaError.invalidCbor("field-name must be 1 to 64 bytes")
                }
                if case .null = pair[1] {
                    return ArcaFieldPath(field: field, key: nil)
                }
                return ArcaFieldPath(field: field, key: try expectText(pair[1], context: "field-key"))
            }
            return .componentChanged(
                componentId: try expectId(p[0], context: "component-id"),
                fieldPaths: paths
            )
        case 9:
            let p = try expectPayload(payload, count: 1, context: "DerivedChanged")
            return .derivedChanged(componentId: try expectId(p[0], context: "component-id"))
        case 11:
            let p = try expectPayload(payload, count: 1, context: "RegistryChanged")
            guard case .array(let rawHashes) = p[0], !rawHashes.isEmpty else {
                throw ArcaError.invalidCbor("RegistryChanged expects at least one definition hash")
            }
            let hashes: [Data] = try rawHashes.map { rawHash in
                guard case .bytes(let digest) = rawHash, digest.count == 32 else {
                    throw ArcaError.invalidCbor("definition-hash must be 32 bytes")
                }
                return digest
            }
            return .registryChanged(definitionHashes: hashes)
        default:
            // The kind 10 (ADR-0024) and every kind above 11 (rule P-U).
            var target = ArcaPatchResyncTarget.document
            if case .array(let items) = payload, let first = items.first,
               case .bytes(let bytes) = first, bytes.count == 16 {
                target = .identifier(try ArcaId(data: bytes))
            }
            return .unrecognized(kind: kind, raw: encodeValue(value), target: target)
        }
    }

    public static func decodeTableProjectionV1(_ data: Data) throws -> ArcaTableProjection {
        let root = try decodeRoot(data)
        guard case .array(let items) = root, items.count == 4 else {
            throw ArcaError.invalidCbor("Expected 4-element CBOR array for table-projection-v1")
        }
        let componentId = try expectId(items[0], context: "table.component_id")
        let datasetId = try expectId(items[1], context: "table.dataset_id")
        guard case .array(let fieldItems) = items[2] else {
            throw ArcaError.invalidCbor("Expected fields array in table-projection-v1")
        }
        let fields: [ArcaDatasetFieldSpec] = try fieldItems.map { item in
            guard case .array(let pair) = item, pair.count == 2 else {
                throw ArcaError.invalidCbor("Expected 2-element field pair in table-projection-v1")
            }
            let fieldId = try expectText(pair[0], context: "field_id")
            let rawType = try expectUInt64(pair[1], context: "field_type")
            guard let rawTypeU32 = UInt32(exactly: rawType),
                  let fieldType = ArcaDatasetFieldType(rawValue: rawTypeU32) else {
                throw ArcaError.invalidCbor("Unknown dataset field type \(rawType)")
            }
            return ArcaDatasetFieldSpec(fieldId: fieldId, fieldType: fieldType)
        }
        guard case .array(let rowItems) = items[3] else {
            throw ArcaError.invalidCbor("Expected rows array in table-projection-v1")
        }
        let rows: [ArcaTableRow] = try rowItems.map { rowItem in
            guard case .array(let rowPair) = rowItem, rowPair.count == 2 else {
                throw ArcaError.invalidCbor("Expected 2-element row pair in table-projection-v1")
            }
            let rowId = try expectText(rowPair[0], context: "row_id")
            guard case .array(let cellItems) = rowPair[1] else {
                throw ArcaError.invalidCbor("Expected cells array in table row")
            }
            let cells: [ArcaTableCellEntry] = try cellItems.map { cellItem in
                guard case .array(let cellPair) = cellItem, cellPair.count == 2 else {
                    throw ArcaError.invalidCbor("Expected 2-element cell pair in table row")
                }
                let fieldId = try expectText(cellPair[0], context: "cell.field_id")
                let cellValue: ArcaDatasetCellValue?
                switch cellPair[1] {
                case .null:
                    cellValue = nil
                case .array(let valArr) where valArr.count == 2:
                    let tag = try expectUInt64(valArr[0], context: "cell.tag")
                    switch tag {
                    case 0:
                        cellValue = .text(try expectText(valArr[1], context: "cell.text"))
                    case 1:
                        cellValue = .int(try expectInt64(valArr[1], context: "cell.int"))
                    default:
                        throw ArcaError.invalidCbor("Unknown cell value tag \(tag)")
                    }
                default:
                    throw ArcaError.invalidCbor("Invalid cell value encoding")
                }
                return ArcaTableCellEntry(fieldId: fieldId, value: cellValue)
            }
            return ArcaTableRow(rowId: rowId, cells: cells)
        }
        return ArcaTableProjection(
            componentId: componentId,
            datasetId: datasetId,
            fields: fields,
            rows: rows
        )
    }

    public static func decodeChartProjectionV1(_ data: Data) throws -> ArcaChartProjection {
        let root = try decodeRoot(data)
        guard case .array(let items) = root, items.count == 5 else {
            throw ArcaError.invalidCbor("Expected 5-element CBOR array for chart-projection-v1")
        }
        let componentId = try expectId(items[0], context: "chart.component_id")
        let datasetId = try expectId(items[1], context: "chart.dataset_id")
        let labelFieldId = try expectText(items[2], context: "chart.label_field_id")
        let valueFieldId = try expectText(items[3], context: "chart.value_field_id")
        guard case .array(let pointItems) = items[4] else {
            throw ArcaError.invalidCbor("Expected points array in chart-projection-v1")
        }
        let points: [ArcaChartSeriesPoint] = try pointItems.map { ptItem in
            guard case .array(let triple) = ptItem, triple.count == 3 else {
                throw ArcaError.invalidCbor("Expected 3-element point tuple in chart-projection-v1")
            }
            let rowId = try expectText(triple[0], context: "point.row_id")
            let label = try expectText(triple[1], context: "point.label")
            let value = try expectInt64(triple[2], context: "point.value")
            return ArcaChartSeriesPoint(rowId: rowId, label: label, value: value)
        }
        return ArcaChartProjection(
            componentId: componentId,
            datasetId: datasetId,
            labelFieldId: labelFieldId,
            valueFieldId: valueFieldId,
            points: points
        )
    }

    private static func expectUInt64(_ value: Value, context: String) throws -> UInt64 {
        guard case .uint(let u) = value else {
            throw ArcaError.invalidCbor("Expected unsigned int for \(context)")
        }
        return u
    }

    private static func expectInt64(_ value: Value, context: String) throws -> Int64 {
        switch value {
        case .uint(let u):
            guard let i = Int64(exactly: u) else {
                throw ArcaError.invalidCbor("Unsigned int overflow for \(context)")
            }
            return i
        case .negInt(let n):
            return n
        default:
            throw ArcaError.invalidCbor("Expected integer for \(context)")
        }
    }

    private static func expectText(_ value: Value, context: String) throws -> String {
        guard case .text(let s) = value else {
            throw ArcaError.invalidCbor("Expected text string for \(context)")
        }
        return s
    }

    private static func expectId(_ value: Value, context: String) throws -> ArcaId {
        guard case .bytes(let b) = value else {
            throw ArcaError.invalidCbor("Expected 16-byte ID for \(context)")
        }
        return try ArcaId(bytes: Array(b))
    }

    public static func decodeRoot(_ data: Data) throws -> Value {
        let bytes = Array(data)
        var offset = 0
        let val = try decodeValue(bytes, offset: &offset, depth: 0)
        guard offset == bytes.count else {
            throw ArcaError.invalidCbor("Unexpected trailing bytes after CBOR root")
        }
        return val
    }

    private static func decodeValue(_ bytes: [UInt8], offset: inout Int, depth: Int) throws -> Value {
        guard depth <= 64 else {
            throw ArcaError.invalidCbor("CBOR nesting depth exceeded")
        }
        guard offset < bytes.count else {
            throw ArcaError.invalidCbor("Unexpected end of CBOR input")
        }
        let initial = bytes[offset]
        offset += 1
        let major = initial >> 5
        let info = initial & 0x1f

        switch major {
        case 0:
            let u = try readArgument(bytes, offset: &offset, info: info)
            return .uint(u)
        case 1:
            let u = try readArgument(bytes, offset: &offset, info: info)
            guard u <= UInt64(Int64.max) else {
                return .bigNegInt(u)
            }
            return .negInt(-1 - Int64(u))
        case 2:
            let len = try readLength(bytes, offset: &offset, info: info)
            guard len <= bytes.count - offset else {
                throw ArcaError.invalidCbor("Truncated CBOR byte string")
            }
            let slice = Data(bytes[offset..<(offset + len)])
            offset += len
            return .bytes(slice)
        case 3:
            let len = try readLength(bytes, offset: &offset, info: info)
            guard len <= bytes.count - offset else {
                throw ArcaError.invalidCbor("Truncated CBOR text string")
            }
            let slice = Data(bytes[offset..<(offset + len)])
            offset += len
            guard String(data: slice, encoding: .utf8) != nil else {
                throw ArcaError.invalidCbor("Invalid UTF-8 in CBOR text string")
            }
            // The validated bytes are decoded scalar for scalar: a leading U+FEFF stays in the text,
            // so scalar indices do not shift (step 2 review, R1).
            return .text(String(decoding: slice, as: UTF8.self))
        case 4:
            let count = try readLength(bytes, offset: &offset, info: info)
            guard count <= bytes.count - offset else {
                throw ArcaError.invalidCbor("Truncated CBOR array")
            }
            var arr: [Value] = []
            arr.reserveCapacity(min(count, 1024))
            for _ in 0..<count {
                arr.append(try decodeValue(bytes, offset: &offset, depth: depth + 1))
            }
            return .array(arr)
        case 5:
            let count = try readLength(bytes, offset: &offset, info: info)
            guard count <= bytes.count - offset else {
                throw ArcaError.invalidCbor("Truncated CBOR map")
            }
            var pairs: [(Value, Value)] = []
            pairs.reserveCapacity(min(count, 1024))
            var prevKeyRange: Range<Int>?
            for _ in 0..<count {
                let keyStart = offset
                let k = try decodeValue(bytes, offset: &offset, depth: depth + 1)
                let keyRange = keyStart..<offset
                if let prev = prevKeyRange {
                    guard bytes[prev].lexicographicallyPrecedes(bytes[keyRange]) else {
                        throw ArcaError.invalidCbor("Non-canonical or duplicate CBOR map key order")
                    }
                }
                prevKeyRange = keyRange
                let v = try decodeValue(bytes, offset: &offset, depth: depth + 1)
                pairs.append((k, v))
            }
            return .map(pairs)
        case 7:
            switch info {
            case 20:
                return .bool(false)
            case 21:
                return .bool(true)
            case 22:
                return .null
            default:
                throw ArcaError.invalidCbor("Unsupported CBOR simple/float info \(info)")
            }
        default:
            throw ArcaError.invalidCbor("Unsupported CBOR major type \(major)")
        }
    }

    private static func readLength(_ bytes: [UInt8], offset: inout Int, info: UInt8) throws -> Int {
        let u = try readArgument(bytes, offset: &offset, info: info)
        guard let len = Int(exactly: u), len >= 0 else {
            throw ArcaError.invalidCbor("CBOR length overflow")
        }
        return len
    }

    private static func readArgument(_ bytes: [UInt8], offset: inout Int, info: UInt8) throws -> UInt64 {
        switch info {
        case 0...23:
            return UInt64(info)
        case 24:
            guard offset + 1 <= bytes.count else {
                throw ArcaError.invalidCbor("Truncated 1-byte CBOR uint")
            }
            let v = UInt64(bytes[offset])
            offset += 1
            guard v >= 24 else {
                throw ArcaError.invalidCbor("Non-canonical 1-byte CBOR uint")
            }
            return v
        case 25:
            guard offset + 2 <= bytes.count else {
                throw ArcaError.invalidCbor("Truncated 2-byte CBOR uint")
            }
            let v = (UInt64(bytes[offset]) << 8) | UInt64(bytes[offset + 1])
            offset += 2
            guard v > UInt64(UInt8.max) else {
                throw ArcaError.invalidCbor("Non-canonical 2-byte CBOR uint")
            }
            return v
        case 26:
            guard offset + 4 <= bytes.count else {
                throw ArcaError.invalidCbor("Truncated 4-byte CBOR uint")
            }
            let v = (UInt64(bytes[offset]) << 24)
                | (UInt64(bytes[offset + 1]) << 16)
                | (UInt64(bytes[offset + 2]) << 8)
                | UInt64(bytes[offset + 3])
            offset += 4
            guard v > UInt64(UInt16.max) else {
                throw ArcaError.invalidCbor("Non-canonical 4-byte CBOR uint")
            }
            return v
        case 27:
            guard offset + 8 <= bytes.count else {
                throw ArcaError.invalidCbor("Truncated 8-byte CBOR uint")
            }
            var v: UInt64 = 0
            for i in 0..<8 {
                v = (v << 8) | UInt64(bytes[offset + i])
            }
            offset += 8
            guard v > UInt64(UInt32.max) else {
                throw ArcaError.invalidCbor("Non-canonical 8-byte CBOR uint")
            }
            return v
        default:
            throw ArcaError.invalidCbor("Unsupported CBOR additional info \(info)")
        }
    }
}
