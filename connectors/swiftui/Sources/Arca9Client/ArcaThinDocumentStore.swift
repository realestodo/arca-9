import Foundation
import Observation

/// Pure-Swift `@Observable` `@MainActor` store driving SwiftUI views over `ArcaThinClient`
/// (`sync-protocol-frame@4` tags `14..=25`) without native FFI linkage.
@MainActor
@Observable
public final class ArcaThinDocumentStore {
    public let client: ArcaThinClient

    public var documentId: ArcaId { client.documentId }
    public var scopeId: ArcaId { client.scopeId }

    public private(set) var status: ArcaThinClient.ConnectionStatus = .disconnected
    public private(set) var actorId: ArcaId? = nil
    public private(set) var stateHash: ArcaStateHash? = nil
    public private(set) var registryKeys: [ArcaRegistryKey] = []
    public private(set) var canUndo: Bool = false
    public private(set) var canRedo: Bool = false
    public private(set) var peerPresence: [ArcaId: Data] = [:]
    public private(set) var lineage: ArcaScopeLineage? = nil
    public private(set) var refusedCommands: [Data] = []
    public private(set) var reconnectCount: Int = 0
    public private(set) var isReconnecting: Bool = false
    public private(set) var reconnectAttempt: Int = 0
    public private(set) var revision: UInt64 = 0
    public private(set) var lastPatchEvent: ArcaThinClient.PatchEvent? = nil
    public private(set) var lastError: String? = nil
    public private(set) var rootChildren: [ArcaId] = []
    public private(set) var rootTexts: [ArcaId] = []
    public private(set) var commentIds: [ArcaId] = []
    public private(set) var slotChildren: [ArcaPlacementTarget: [ArcaId]] = [:]
    public private(set) var components: [ArcaId: ArcaComponentView] = [:]
    public private(set) var texts: [ArcaId: ArcaTextView] = [:]
    public private(set) var comments: [ArcaId: ArcaCommentView] = [:]

    @ObservationIgnored
    private var storeGeneration: UInt64 = 0

    @ObservationIgnored
    private nonisolated(unsafe) var snapshotListenerTask: Task<Void, Never>?

    @ObservationIgnored
    private nonisolated(unsafe) var patchListenerTask: Task<Void, Never>?

    @ObservationIgnored
    private nonisolated(unsafe) var reconnectRehydrationTask: Task<Void, Never>?

    @ObservationIgnored
    private var nextRehydrationTaskToken: UInt64 = 1

    @ObservationIgnored
    private var activeRehydrationTaskToken: UInt64? = nil

    @ObservationIgnored
    private var refreshTailTask: Task<Void, Never>?

    @ObservationIgnored
    private var listenersActiveForGeneration: UInt64? = nil

    @ObservationIgnored
    private var lastObservedReconnectCount: Int? = nil

    @ObservationIgnored
    private var desiredRehydrationReconnectCount: Int = 0

    @ObservationIgnored
    private var completedRehydrationReconnectCount: Int = 0

    @ObservationIgnored
    private var activeExplicitRefreshCount: Int = 0

    @ObservationIgnored
    private var appliedChangeIds: Set<ArcaStateHash> = []

    @ObservationIgnored
    private var appliedChangeOrder: [ArcaStateHash] = []

    @ObservationIgnored
    private var changeRefreshWaiters: [ArcaStateHash: [CheckedContinuation<Void, Never>]] = [:]

    private static let maxTrackedChangeIds = 4096

    public init(client: ArcaThinClient) {
        self.client = client
        attachListeners(for: storeGeneration)
    }

    public convenience init(
        documentId: ArcaId,
        scopeId: ArcaId,
        maxFrameBytes: UInt64 = ArcaWireFrame.defaultMaxFrameBytes,
        presence: Bool = true,
        deviceId: String? = nil,
        actorMode: ArcaThinActorMode = .session,
        sessionConfiguration: URLSessionConfiguration = .ephemeral,
        ticketProvider: ArcaRoomTicketProvider? = nil,
        reconnectPolicy: ArcaThinReconnectPolicy = .disabled,
        sleep: (@Sendable (UInt64) async throws -> Void)? = nil
    ) {
        let thinClient = ArcaThinClient(
            documentId: documentId,
            scopeId: scopeId,
            maxFrameBytes: maxFrameBytes,
            presence: presence,
            deviceId: deviceId,
            actorMode: actorMode,
            sessionConfiguration: sessionConfiguration,
            ticketProvider: ticketProvider,
            reconnectPolicy: reconnectPolicy,
            sleep: sleep
        )
        self.init(client: thinClient)
    }

    deinit {
        snapshotListenerTask?.cancel()
        patchListenerTask?.cancel()
        reconnectRehydrationTask?.cancel()
    }

    // MARK: - Synchronous SwiftUI View Readers

    public func children(of target: ArcaPlacementTarget) -> [ArcaId] {
        switch target {
        case .scopeRoot:
            return rootChildren
        case .slot:
            return slotChildren[target] ?? []
        }
    }

    public func component(_ id: ArcaId) -> ArcaComponentView? {
        components[id]
    }

    public func text(_ id: ArcaId) -> ArcaTextView? {
        texts[id]
    }

    public func visibleText(of componentId: ArcaId, field: String = "text") -> String? {
        guard let componentView = components[componentId],
              let fieldView = componentView.fields[field],
              case .ownedText(let textId) = fieldView else {
            return nil
        }
        return texts[textId]?.visible
    }

    public func comment(_ id: ArcaId) -> ArcaCommentView? {
        comments[id]
    }

    // MARK: - Session Lifecycle

    public func connect(
        url: URL,
        ticket: String? = nil,
        preloadTree: Bool = true
    ) async throws -> ArcaThinClient.Snapshot {
        cancelListenersAndWaiters()
        storeGeneration &+= 1
        let generation = storeGeneration

        clearDocumentCaches()
        lastPatchEvent = nil
        lastError = nil
        lastObservedReconnectCount = nil
        desiredRehydrationReconnectCount = 0
        completedRehydrationReconnectCount = 0
        activeExplicitRefreshCount = 0

        let snapshotStream = await client.snapshotEvents()
        let patchStream = await client.patchEvents()
        guard storeGeneration == generation else {
            throw ArcaError.disconnected("Store generation changed before connection started")
        }

        attachListeners(
            for: generation,
            snapshotStream: snapshotStream,
            patchStream: patchStream
        )

        do {
            let connectedSnapshot = try await client.connect(url: url, ticket: ticket)
            guard storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed during connection handshake")
            }
            lastObservedReconnectCount = max(
                lastObservedReconnectCount ?? connectedSnapshot.reconnectCount,
                connectedSnapshot.reconnectCount
            )
            desiredRehydrationReconnectCount = max(
                desiredRehydrationReconnectCount,
                connectedSnapshot.reconnectCount
            )
            completedRehydrationReconnectCount = max(
                completedRehydrationReconnectCount,
                connectedSnapshot.reconnectCount
            )
            applySnapshot(connectedSnapshot, includeStateHash: !preloadTree)
            if preloadTree {
                try await refreshTree()
            }
            return connectedSnapshot
        } catch {
            if storeGeneration == generation {
                let latest = await client.snapshot()
                applySnapshot(latest, includeStateHash: latest.status == .connected)
                lastError = String(describing: error)
                cancelListenersAndWaiters()
                revision &+= 1
            }
            throw error
        }
    }

    /// Proactively rotates the room ticket and reconnects the underlying `ArcaThinClient`,
    /// then rehydrates the cached document tree via `refreshTree()`.
    @discardableResult
    public func refreshAndReconnect(ticket: String? = nil) async throws -> ArcaThinClient.Snapshot {
        let generation = storeGeneration
        lastError = nil
        cancelReconnectRehydration()
        if listenersActiveForGeneration != generation {
            let snapshotStream = await client.snapshotEvents()
            let patchStream = await client.patchEvents()
            guard storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed before refreshAndReconnect")
            }
            attachListeners(
                for: generation,
                snapshotStream: snapshotStream,
                patchStream: patchStream
            )
        }
        activeExplicitRefreshCount += 1
        var didReleaseExplicitRefresh = false
        let releaseExplicitRefresh: () -> Void = {
            guard !didReleaseExplicitRefresh else { return }
            didReleaseExplicitRefresh = true
            if self.storeGeneration == generation {
                self.activeExplicitRefreshCount = max(0, self.activeExplicitRefreshCount - 1)
            }
        }
        defer {
            releaseExplicitRefresh()
        }
        do {
            let reconnectedSnapshot = try await client.refreshAndReconnect(ticket: ticket)
            releaseExplicitRefresh()
            guard storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed during refreshAndReconnect")
            }
            let targetCount = reconnectedSnapshot.reconnectCount
            lastObservedReconnectCount = max(lastObservedReconnectCount ?? targetCount, targetCount)
            desiredRehydrationReconnectCount = max(desiredRehydrationReconnectCount, targetCount)
            applySnapshot(reconnectedSnapshot, includeStateHash: false)
            try await refreshTree()
            guard storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed during refreshAndReconnect rehydration")
            }
            completedRehydrationReconnectCount = max(completedRehydrationReconnectCount, targetCount)
            return reconnectedSnapshot
        } catch {
            releaseExplicitRefresh()
            if storeGeneration == generation {
                let latest = await client.snapshot()
                applySnapshot(latest, includeStateHash: latest.status == .connected)
                lastError = String(describing: error)
                revision &+= 1
            }
            throw error
        }
    }

    public func disconnect() async {
        storeGeneration &+= 1
        cancelListenersAndWaiters()
        await client.disconnect()
        status = .disconnected
        actorId = nil
        canUndo = false
        canRedo = false
        peerPresence = [:]
        isReconnecting = false
        reconnectAttempt = 0
        revision &+= 1
    }

    // MARK: - Explicit Tree & Target Loaders

    public func refreshTree() async throws {
        let generation = storeGeneration
        try await enqueueSerializedThrowing {
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed before refreshTree")
            }
            let loaded = try await self.fetchFullTree()
            let currentSnap = await self.client.snapshot()
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed during refreshTree")
            }
            self.applySnapshot(currentSnap, includeStateHash: false)
            self.rootChildren = loaded.rootChildren
            self.rootTexts = loaded.rootTexts
            self.commentIds = loaded.commentIds
            self.slotChildren = loaded.slotChildren
            self.components = loaded.components
            self.texts = loaded.texts
            self.comments = loaded.comments
            self.stateHash = loaded.stateHash
            self.revision &+= 1
        }
    }

    public func loadChildren(of target: ArcaPlacementTarget) async throws -> [ArcaId] {
        let generation = storeGeneration
        return try await enqueueSerializedThrowing {
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed before loadChildren")
            }
            let ids = try await self.client.readChildren(target)
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed during loadChildren")
            }
            switch target {
            case .scopeRoot:
                self.rootChildren = ids
            case .slot:
                if ids.isEmpty {
                    self.slotChildren.removeValue(forKey: target)
                } else {
                    self.slotChildren[target] = ids
                }
            }
            self.revision &+= 1
            return ids
        }
    }

    public func loadComponent(_ componentId: ArcaId) async throws -> ArcaComponentView {
        let generation = storeGeneration
        return try await enqueueSerializedThrowing {
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed before loadComponent")
            }
            let view = try await self.client.readComponent(componentId)
            var newlyLoadedTexts: [ArcaId: ArcaTextView] = [:]
            for fieldView in view.fields.values {
                if case .ownedText(let textId) = fieldView,
                   self.texts[textId] == nil,
                   newlyLoadedTexts[textId] == nil {
                    newlyLoadedTexts[textId] = try await self.client.readText(textId)
                }
            }
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed during loadComponent")
            }
            self.components[componentId] = view
            self.syncCachedSlots(for: view)
            for (textId, textView) in newlyLoadedTexts {
                self.texts[textId] = textView
            }
            self.revision &+= 1
            return view
        }
    }

    public func loadText(_ textId: ArcaId) async throws -> ArcaTextView {
        let generation = storeGeneration
        return try await enqueueSerializedThrowing {
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed before loadText")
            }
            let view = try await self.client.readText(textId)
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed during loadText")
            }
            self.texts[textId] = view
            self.revision &+= 1
            return view
        }
    }

    public func loadComment(_ commentId: ArcaId) async throws -> ArcaCommentView {
        let generation = storeGeneration
        return try await enqueueSerializedThrowing {
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed before loadComment")
            }
            let view = try await self.client.readComment(commentId)
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed during loadComment")
            }
            self.comments[commentId] = view
            self.revision &+= 1
            return view
        }
    }

    public func readRootChildren() async throws -> [ArcaId] {
        let generation = storeGeneration
        return try await enqueueSerializedThrowing {
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed before readRootChildren")
            }
            let children = try await self.client.rootChildren()
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed during readRootChildren")
            }
            self.rootChildren = children
            self.revision &+= 1
            return children
        }
    }

    public func resolveReference(
        componentId: ArcaId,
        field: String
    ) async throws -> ArcaReferenceResolutionView? {
        let generation = storeGeneration
        return try await enqueueSerializedThrowing {
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed before resolveReference")
            }
            let view = try await self.client.resolveReference(componentId: componentId, field: field)
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed during resolveReference")
            }
            return view
        }
    }

    public func effectiveRegistry() async throws -> [ArcaEffectiveRegistryEntryView] {
        let generation = storeGeneration
        return try await enqueueSerializedThrowing {
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed before effectiveRegistry")
            }
            let entries = try await self.client.effectiveRegistry()
            guard self.storeGeneration == generation else {
                throw ArcaError.disconnected("Store generation changed during effectiveRegistry")
            }
            return entries
        }
    }

    // MARK: - Thin Authoring & Undo/Redo Convenience API

    public func resolveDefinition(
        typeId: String,
        schemaVersion: UInt32 = 1
    ) throws -> ArcaPinnedDefinitionKey {
        try ArcaHostCommandCodec.resolveDefinition(
            keys: registryKeys,
            typeId: typeId,
            schemaVersion: schemaVersion
        )
    }

    public func executeStep(
        _ step: ArcaHostStepCommand,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> ArcaThinClient.CommandOutcome {
        let generation = storeGeneration
        do {
            let outcome = try await client.executeStep(step, undoable: undoable, undoGroup: undoGroup)
            try await finalizeCommandOutcome(outcome, source: .local, generation: generation)
            return outcome
        } catch {
            if storeGeneration == generation {
                applySnapshot(await client.snapshot(), includeStateHash: false)
            }
            throw error
        }
    }

    public func executeTransaction(
        _ steps: [ArcaHostStepCommand],
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> ArcaThinClient.CommandOutcome {
        let generation = storeGeneration
        do {
            let outcome = try await client.executeTransaction(steps, undoable: undoable, undoGroup: undoGroup)
            try await finalizeCommandOutcome(outcome, source: .local, generation: generation)
            return outcome
        } catch {
            if storeGeneration == generation {
                applySnapshot(await client.snapshot(), includeStateHash: false)
            }
            throw error
        }
    }

    public func executeHostCommandBytes(
        _ commandBytes: Data,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> ArcaThinClient.CommandOutcome {
        let generation = storeGeneration
        do {
            let outcome = try await client.executeHostCommandBytes(
                commandBytes,
                undoable: undoable,
                undoGroup: undoGroup
            )
            try await finalizeCommandOutcome(outcome, source: .local, generation: generation)
            return outcome
        } catch {
            if storeGeneration == generation {
                applySnapshot(await client.snapshot(), includeStateHash: false)
            }
            throw error
        }
    }

    public func clearRefusedCommands() async {
        let generation = storeGeneration
        await client.clearRefusedCommands()
        if storeGeneration == generation {
            applySnapshot(await client.snapshot(), includeStateHash: false)
        }
    }

    public func sealDocument(
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId
    ) async throws -> ArcaScopeLineage {
        let generation = storeGeneration
        do {
            let resolvedLineage = try await client.sealDocument(
                successorDocumentId: successorDocumentId,
                successorScopeId: successorScopeId
            )
            if storeGeneration == generation {
                applySnapshot(await client.snapshot(), includeStateHash: false)
            }
            return resolvedLineage
        } catch {
            if storeGeneration == generation {
                applySnapshot(await client.snapshot(), includeStateHash: false)
            }
            throw error
        }
    }

    public func queryLineage() async throws -> ArcaScopeLineage {
        let generation = storeGeneration
        let resolvedLineage = try await client.queryLineage()
        if storeGeneration == generation {
            applySnapshot(await client.snapshot(), includeStateHash: false)
        }
        return resolvedLineage
    }

    public func planRefusedCommandsReapplication(
        commands: [Data]? = nil
    ) async throws -> (plan: ArcaSuccessorReapplyPlan, planBytes: Data) {
        try await client.planRefusedCommandsReapplication(commands: commands)
    }

    public func executeReapplyPlan(
        _ planBytes: Data,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> ArcaThinClient.CommandOutcome {
        let generation = storeGeneration
        do {
            let outcome = try await client.executeReapplyPlan(
                planBytes,
                undoable: undoable,
                undoGroup: undoGroup
            )
            try await finalizeCommandOutcome(outcome, source: .local, generation: generation)
            return outcome
        } catch {
            if storeGeneration == generation {
                applySnapshot(await client.snapshot(), includeStateHash: false)
            }
            throw error
        }
    }

    public func executeReapplyPlan(
        _ plan: ArcaSuccessorReapplyPlan,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> ArcaThinClient.CommandOutcome {
        try await executeReapplyPlan(
            try ArcaReapplyPlanCodec.encodePlan(plan),
            undoable: undoable,
            undoGroup: undoGroup
        )
    }

    public func undo() async throws -> ArcaThinClient.CommandOutcome {
        let generation = storeGeneration
        let outcome = try await client.undo()
        try await finalizeCommandOutcome(outcome, source: .undo, generation: generation)
        return outcome
    }

    public func redo() async throws -> ArcaThinClient.CommandOutcome {
        let generation = storeGeneration
        let outcome = try await client.redo()
        try await finalizeCommandOutcome(outcome, source: .redo, generation: generation)
        return outcome
    }

    public func closeUndoGroup() async throws -> ArcaThinClient.CommandOutcome {
        let generation = storeGeneration
        let outcome = try await client.closeUndoGroup()
        if storeGeneration == generation {
            stateHash = outcome.stateHash
            canUndo = outcome.canUndo
            canRedo = outcome.canRedo
            revision &+= 1
        }
        return outcome
    }

    // MARK: - Wave 1, 3 & 4 Thin Store Parity

    public func setScopePolicy(
        _ policy: ArcaScopePolicyV1,
        undoable: Bool = false,
        undoGroup: String? = nil
    ) async throws -> ArcaThinClient.CommandOutcome {
        try await executeStep(.setScopePolicy(policy), undoable: undoable, undoGroup: undoGroup)
    }

    public func readScopePolicy() async throws -> ArcaScopePolicyState? {
        try await client.readScopePolicy()
    }

    public func readSubtree(
        _ componentId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        maxDepth: UInt32? = nil
    ) async throws -> ArcaSubtreeView {
        try await client.readSubtree(
            componentId,
            includeTexts: includeTexts,
            includeComments: includeComments,
            maxDepth: maxDepth
        )
    }

    public func readDocument(
        includeTexts: Bool = true,
        includeComments: Bool = true,
        includeDetached: Bool = false,
        includeRegistry: Bool = false
    ) async throws -> ArcaDocumentView {
        try await client.readDocument(
            includeTexts: includeTexts,
            includeComments: includeComments,
            includeDetached: includeDetached,
            includeRegistry: includeRegistry
        )
    }

    public func readBatch(_ queries: [ArcaReadQuery]) async throws -> ArcaReadBatchView {
        try await client.readBatch(queries)
    }

    public func readPlacementDiagnostics() async throws -> [ArcaPlacementDiagnosticView] {
        try await client.readPlacementDiagnostics()
    }

    public func readBudgetReport() async throws -> ArcaBudgetReportView {
        try await client.readBudgetReport()
    }

    public func executeConditionalTransaction(
        preconditions: [ArcaHostPrecondition],
        steps: [ArcaHostStepCommand],
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> ArcaThinClient.CommandOutcome {
        let generation = storeGeneration
        do {
            let outcome = try await client.executeConditionalTransaction(
                preconditions: preconditions,
                steps: steps,
                undoable: undoable,
                undoGroup: undoGroup
            )
            try await finalizeCommandOutcome(outcome, source: .local, generation: generation)
            return outcome
        } catch {
            if storeGeneration == generation {
                applySnapshot(await client.snapshot(), includeStateHash: false)
            }
            throw error
        }
    }

    public func executeBulkCommand(
        _ commandBytes: Data,
        undoable: Bool = true,
        undoGroup: String? = nil,
        chunkBytes: Int? = nil
    ) async throws -> ArcaThinClient.CommandOutcome {
        let generation = storeGeneration
        do {
            let outcome = try await client.executeBulkCommand(
                commandBytes,
                undoable: undoable,
                undoGroup: undoGroup,
                chunkBytes: chunkBytes
            )
            try await finalizeCommandOutcome(outcome, source: .local, generation: generation)
            return outcome
        } catch {
            if storeGeneration == generation {
                applySnapshot(await client.snapshot(), includeStateHash: false)
            }
            throw error
        }
    }

    public func tombstoneSubtree(
        _ componentId: ArcaId,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> ArcaThinClient.CommandOutcome {
        let generation = storeGeneration
        do {
            let outcome = try await client.tombstoneSubtree(
                componentId,
                undoable: undoable,
                undoGroup: undoGroup
            )
            try await finalizeCommandOutcome(outcome, source: .local, generation: generation)
            return outcome
        } catch {
            if storeGeneration == generation {
                applySnapshot(await client.snapshot(), includeStateHash: false)
            }
            throw error
        }
    }

    public func createUndoMark() async throws -> ArcaThinClient.UndoMarkOutcome {
        try await client.createUndoMark()
    }

    public func undoToMark(_ markId: UInt64) async throws -> ArcaThinClient.UndoMarkOutcome {
        let generation = storeGeneration
        let outcome = try await client.undoToMark(markId)
        if storeGeneration == generation {
            stateHash = outcome.stateHash
            canUndo = outcome.canUndo
            canRedo = outcome.canRedo
            if !outcome.changeIds.isEmpty {
                try await refreshTree()
            } else {
                revision &+= 1
            }
        }
        return outcome
    }

    public func readSuccessorIdMap() async throws -> ArcaSuccessorIdMapOutcome {
        try await client.readSuccessorIdMap()
    }

    public func subscribeFeed(
        afterCursor: UInt64? = nil,
        mode: ArcaFeedMode = .changes,
        maxBatchChanges: UInt64 = ArcaWireFrame.defaultFeedBatchChanges,
        onBatch: @escaping @Sendable (ArcaFeedBatch) throws -> Void,
        onCursorExpired: (@Sendable (ArcaFeedCursorExpired) throws -> Void)? = nil,
        onLineage: (@Sendable (ArcaScopeLineage) throws -> Void)? = nil
    ) async throws -> ArcaFeedSubscribeResult {
        try await client.subscribeFeed(
            afterCursor: afterCursor,
            mode: mode,
            maxBatchChanges: maxBatchChanges,
            onBatch: onBatch,
            onCursorExpired: onCursorExpired,
            onLineage: onLineage
        )
    }

    public func unsubscribeFeed() async throws {
        try await client.unsubscribeFeed()
    }

    public func createCheckpoint(label: String = "") async throws -> ArcaCheckpointMetadata {
        try await client.createCheckpoint(label: label)
    }

    public func listCheckpoints() async throws -> [ArcaCheckpointMetadata] {
        try await client.listCheckpoints()
    }

    public func deleteCheckpoint(_ checkpointId: ArcaId) async throws -> ArcaCheckpointDeleteResult {
        try await client.deleteCheckpoint(checkpointId)
    }

    public func readAsOfCheckpoint(checkpointId: ArcaId, queryBytes: Data) async throws -> ArcaThinClient.ReadOutcome {
        try await client.readAsOfCheckpoint(checkpointId: checkpointId, queryBytes: queryBytes)
    }

    public func readDocumentAsOfCheckpoint(
        checkpointId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        includeDetached: Bool = false,
        includeRegistry: Bool = false
    ) async throws -> ArcaDocumentView {
        try await client.readDocumentAsOfCheckpoint(
            checkpointId: checkpointId,
            includeTexts: includeTexts,
            includeComments: includeComments,
            includeDetached: includeDetached,
            includeRegistry: includeRegistry
        )
    }

    public func readSubtreeAsOfCheckpoint(
        checkpointId: ArcaId,
        componentId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        maxDepth: UInt32? = nil
    ) async throws -> ArcaSubtreeView {
        try await client.readSubtreeAsOfCheckpoint(
            checkpointId: checkpointId,
            componentId: componentId,
            includeTexts: includeTexts,
            includeComments: includeComments,
            maxDepth: maxDepth
        )
    }

    public func readBatchAsOfCheckpoint(
        checkpointId: ArcaId,
        queries: [ArcaReadQuery]
    ) async throws -> ArcaReadBatchView {
        try await client.readBatchAsOfCheckpoint(checkpointId: checkpointId, queries: queries)
    }

    public func sealFromCheckpoint(
        checkpointId: ArcaId,
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId
    ) async throws -> ArcaScopeLineage {
        let generation = storeGeneration
        let resolvedLineage = try await client.sealFromCheckpoint(
            checkpointId: checkpointId,
            successorDocumentId: successorDocumentId,
            successorScopeId: successorScopeId
        )
        if storeGeneration == generation {
            applySnapshot(await client.snapshot(), includeStateHash: false)
        }
        return resolvedLineage
    }

    public func appendParagraph(
        text: String = "",
        to target: ArcaPlacementTarget = .scopeRoot,
        initialFields: [(String, ArcaMarkValue)] = [],
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> (componentId: ArcaId, textId: ArcaId) {
        let definition = try resolveDefinition(typeId: "core.paragraph", schemaVersion: 1)
        return try await appendTextBlockComponent(
            definition: definition,
            initialFields: initialFields,
            text: text,
            target: target,
            undoable: undoable,
            undoGroup: undoGroup
        )
    }

    public func appendHeading(
        level: Int64,
        text: String = "",
        to target: ArcaPlacementTarget = .scopeRoot,
        extraFields: [(String, ArcaMarkValue)] = [],
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> (componentId: ArcaId, textId: ArcaId) {
        let definition = try resolveDefinition(typeId: "core.heading", schemaVersion: 1)
        let filteredExtra = extraFields.filter { $0.0 != "level" }
        let fields = [("level", ArcaMarkValue.int(level))] + filteredExtra
        return try await appendTextBlockComponent(
            definition: definition,
            initialFields: fields,
            text: text,
            target: target,
            undoable: undoable,
            undoGroup: undoGroup
        )
    }

    // MARK: - Internal Helpers & Target-Granular Patch Invalidation

    private struct LoadedTree {
        let rootChildren: [ArcaId]
        let rootTexts: [ArcaId]
        let commentIds: [ArcaId]
        let slotChildren: [ArcaPlacementTarget: [ArcaId]]
        let components: [ArcaId: ArcaComponentView]
        let texts: [ArcaId: ArcaTextView]
        let comments: [ArcaId: ArcaCommentView]
        let stateHash: ArcaStateHash
    }

    private func fetchFullTree() async throws -> LoadedTree {
        let maxConsistentPasses = 4
        var lastTree: LoadedTree?
        for _ in 0..<maxConsistentPasses {
            let rootChildrenOutcome = try await client.readQuery(.children(.scopeRoot))
            let firstReadHash = rootChildrenOutcome.stateHash
            var latestReadHash = firstReadHash
            let fetchedRootChildren = try ArcaReadCodec.decodeChildren(rootChildrenOutcome.viewBytes)

            let rootTextsOutcome = try await client.readQuery(.rootTexts)
            latestReadHash = rootTextsOutcome.stateHash
            let fetchedRootTexts = try ArcaReadCodec.decodeRootTexts(rootTextsOutcome.viewBytes)

            let commentIdsOutcome = try await client.readQuery(.commentIds)
            latestReadHash = commentIdsOutcome.stateHash
            let fetchedCommentIds = try ArcaReadCodec.decodeCommentIds(commentIdsOutcome.viewBytes)

            var visitedComponents: Set<ArcaId> = []
            var componentQueue: [ArcaId] = fetchedRootChildren
            var queueIndex = 0
            var fetchedComponents: [ArcaId: ArcaComponentView] = [:]
            var fetchedSlotChildren: [ArcaPlacementTarget: [ArcaId]] = [:]
            var textIdsToLoad: [ArcaId] = []
            var queuedTextIds: Set<ArcaId> = []

            for rootTextId in fetchedRootTexts where queuedTextIds.insert(rootTextId).inserted {
                textIdsToLoad.append(rootTextId)
            }

            while queueIndex < componentQueue.count {
                let componentId = componentQueue[queueIndex]
                queueIndex += 1
                guard visitedComponents.insert(componentId).inserted else {
                    continue
                }
                let componentOutcome = try await client.readQuery(.component(componentId))
                latestReadHash = componentOutcome.stateHash
                let view = try ArcaReadCodec.decodeComponentView(componentOutcome.viewBytes)
                fetchedComponents[componentId] = view
                for slotView in view.slots {
                    let target: ArcaPlacementTarget = .slot(parent: componentId, slot: slotView.slot)
                    fetchedSlotChildren[target] = slotView.children
                    for childId in slotView.children where !visitedComponents.contains(childId) {
                        componentQueue.append(childId)
                    }
                }
                for fieldView in view.fields.values {
                    if case .ownedText(let textId) = fieldView, queuedTextIds.insert(textId).inserted {
                        textIdsToLoad.append(textId)
                    }
                }
            }

            var fetchedTexts: [ArcaId: ArcaTextView] = [:]
            for textId in textIdsToLoad {
                let textOutcome = try await client.readQuery(.text(textId))
                latestReadHash = textOutcome.stateHash
                fetchedTexts[textId] = try ArcaReadCodec.decodeTextView(textOutcome.viewBytes)
            }

            var fetchedComments: [ArcaId: ArcaCommentView] = [:]
            for commentId in fetchedCommentIds {
                let commentOutcome = try await client.readQuery(.comment(commentId))
                latestReadHash = commentOutcome.stateHash
                fetchedComments[commentId] = try ArcaReadCodec.decodeCommentView(commentOutcome.viewBytes)
            }

            let candidate = LoadedTree(
                rootChildren: fetchedRootChildren,
                rootTexts: fetchedRootTexts,
                commentIds: fetchedCommentIds,
                slotChildren: fetchedSlotChildren,
                components: fetchedComponents,
                texts: fetchedTexts,
                comments: fetchedComments,
                stateHash: latestReadHash
            )
            if latestReadHash == firstReadHash {
                return candidate
            }
            lastTree = candidate
        }
        guard let fallbackTree = lastTree else {
            throw ArcaError.disconnected("fetchFullTree completed zero passes")
        }
        return fallbackTree
    }

    private func appendTextBlockComponent(
        definition: ArcaPinnedDefinitionKey,
        initialFields: [(String, ArcaMarkValue)],
        text: String,
        target: ArcaPlacementTarget,
        undoable: Bool,
        undoGroup: String?
    ) async throws -> (componentId: ArcaId, textId: ArcaId) {
        let ownsSyntheticGroup = undoable && undoGroup == nil
        let effectiveGroup: String? = ownsSyntheticGroup
            ? "arca.append.\(UUID().uuidString)"
            : undoGroup

        let createOutcome = try await executeStep(
            .createComponent(
                definition: definition,
                initialFields: initialFields,
                references: []
            ),
            undoable: undoable,
            undoGroup: effectiveGroup
        )
        guard let componentId = createOutcome.created.first(where: { $0.kind == .component })?.id,
              let textId = createOutcome.created.first(where: { $0.kind == .text })?.id else {
            throw ArcaError.invalidCbor(
                "Expected CreateComponent for \(definition.typeId) to return component and owned text identities"
            )
        }

        let beforeRef: ArcaBlockRef = children(of: target).last.map(ArcaBlockRef.component) ?? .start
        var steps: [ArcaHostStepCommand] = [
            .place(
                kind: .attach,
                componentId: componentId,
                target: target,
                before: beforeRef,
                after: .end
            )
        ]
        if !text.isEmpty {
            steps.append(.insertText(textId: textId, scalarIndex: 0, text: text))
        }
        _ = try await executeTransaction(steps, undoable: undoable, undoGroup: effectiveGroup)

        if ownsSyntheticGroup {
            _ = try await closeUndoGroup()
        }
        return (componentId: componentId, textId: textId)
    }

    private func finalizeCommandOutcome(
        _ outcome: ArcaThinClient.CommandOutcome,
        source: ArcaThinClient.PatchEventSource,
        generation: UInt64
    ) async throws {
        guard storeGeneration == generation else {
            return
        }
        canUndo = outcome.canUndo
        canRedo = outcome.canRedo

        if let changeId = outcome.changeId {
            if listenersActiveForGeneration == generation {
                await waitForAppliedChange(changeId, generation: generation)
            } else {
                let origin: ArcaId
                if let existingActor = actorId {
                    origin = existingActor
                } else {
                    let currentSnap = await client.snapshot()
                    origin = currentSnap.actorId ?? .zero
                }
                let fallbackEvent = ArcaThinClient.PatchEvent(
                    source: source,
                    originActorId: origin,
                    changeIds: [changeId],
                    stateHash: outcome.stateHash,
                    patchesCbor: outcome.patchesCbor,
                    patches: outcome.patches
                )
                await enqueueSerialized {
                    await self.applyPatchEvent(fallbackEvent, generation: generation)
                }
            }
        } else {
            stateHash = outcome.stateHash
            revision &+= 1
        }

        guard storeGeneration == generation else {
            return
        }

        let hasUnloadedCreated = outcome.created.contains { created in
            switch created.kind {
            case .component:
                return components[created.id] == nil
            case .text:
                return texts[created.id] == nil
            case .comment:
                return comments[created.id] == nil || !commentIds.contains(created.id)
            case .rootText:
                return texts[created.id] == nil || !rootTexts.contains(created.id)
            }
        }

        if hasUnloadedCreated {
            await enqueueSerialized {
                await self.refreshCreatedIdentities(outcome.created, generation: generation)
            }
        }

        if storeGeneration == generation {
            let latest = await client.snapshot()
            canUndo = latest.canUndo
            canRedo = latest.canRedo
            if !latest.registryKeys.isEmpty {
                registryKeys = latest.registryKeys
            }
        }
    }

    private func refreshCreatedIdentities(
        _ createdList: [ArcaCreatedIdentity],
        generation: UInt64
    ) async {
        guard storeGeneration == generation else { return }
        do {
            var didMutate = false
            let needsRootTexts = createdList.contains { $0.kind == .rootText && !rootTexts.contains($0.id) }
            if needsRootTexts {
                let updatedRootTexts = try await client.readRootTexts()
                guard storeGeneration == generation else { return }
                rootTexts = updatedRootTexts
                didMutate = true
            }
            let needsComments = createdList.contains { $0.kind == .comment && !commentIds.contains($0.id) }
            if needsComments {
                let updatedCommentIds = try await client.readCommentIds()
                guard storeGeneration == generation else { return }
                commentIds = updatedCommentIds
                didMutate = true
            }
            for created in createdList {
                guard storeGeneration == generation else { return }
                switch created.kind {
                case .component where components[created.id] == nil:
                    let view = try await client.readComponent(created.id)
                    guard storeGeneration == generation else { return }
                    components[created.id] = view
                    syncCachedSlots(for: view)
                    didMutate = true
                case .text where texts[created.id] == nil, .rootText where texts[created.id] == nil:
                    let view = try await client.readText(created.id)
                    guard storeGeneration == generation else { return }
                    texts[created.id] = view
                    didMutate = true
                case .comment where comments[created.id] == nil:
                    let view = try await client.readComment(created.id)
                    guard storeGeneration == generation else { return }
                    comments[created.id] = view
                    didMutate = true
                default:
                    break
                }
            }
            if didMutate {
                revision &+= 1
            }
        } catch {
            recordBackgroundRefreshError(error, generation: generation)
        }
    }

    private func applyPatchEvent(_ event: ArcaThinClient.PatchEvent, generation: UInt64) async {
        guard storeGeneration == generation else { return }

        var requiresFullRefresh = false
        var needsRegistryRefresh = false
        var needsRootTextsRefresh = false
        var needsCommentIdsRefresh = false
        var dirtyTargets: Set<ArcaPlacementTarget> = []
        var dirtyComponents: Set<ArcaId> = []
        var subtreeComponents: Set<ArcaId> = []
        var dirtyTexts: Set<ArcaId> = []
        var dirtyComments: Set<ArcaId> = []
        var unrecognizedIds: Set<ArcaId> = []

        for patch in event.patches {
            switch patch {
            case .unrecognized(_, _, .document):
                requiresFullRefresh = true

            case .unrecognized(_, _, .identifier(let id)):
                dirtyTargets.insert(.scopeRoot)
                if components[id] != nil {
                    dirtyComponents.insert(id)
                } else if texts[id] != nil {
                    dirtyTexts.insert(id)
                } else if comments[id] != nil {
                    dirtyComments.insert(id)
                    needsCommentIdsRefresh = true
                } else {
                    unrecognizedIds.insert(id)
                }

            case .componentInserted(let id, let parent, _):
                dirtyTargets.insert(parent)
                if case .slot(let parentId, _) = parent {
                    dirtyComponents.insert(parentId)
                }
                dirtyComponents.insert(id)
                subtreeComponents.insert(id)

            case .componentRemoved(let id, let oldTarget, _, let newState):
                if let oldTarget {
                    dirtyTargets.insert(oldTarget)
                    if case .slot(let parentId, _) = oldTarget {
                        dirtyComponents.insert(parentId)
                    }
                }
                if newState == .tombstoned || newState == .detached {
                    dirtyComponents.insert(id)
                }

            case .componentMoved(let id, let oldTarget, _, let newTarget, _):
                dirtyTargets.insert(oldTarget)
                dirtyTargets.insert(newTarget)
                if case .slot(let oldParentId, _) = oldTarget {
                    dirtyComponents.insert(oldParentId)
                }
                if case .slot(let newParentId, _) = newTarget {
                    dirtyComponents.insert(newParentId)
                }
                dirtyComponents.insert(id)
                subtreeComponents.insert(id)

            case .componentChanged(let id, _), .derivedChanged(let id):
                dirtyComponents.insert(id)

            case .textInserted(let tid, _, _),
                 .textDeleted(let tid, _),
                 .marksChanged(let tid, _),
                 .inlineChanged(let tid, _):
                dirtyTexts.insert(tid)
                if texts[tid] == nil && !isOwnedByCachedComponent(tid) {
                    needsRootTextsRefresh = true
                }

            case .commentChanged(let cid):
                dirtyComments.insert(cid)
                needsCommentIdsRefresh = true

            case .registryChanged:
                needsRegistryRefresh = true
            }
        }

        if requiresFullRefresh {
            do {
                if needsRegistryRefresh {
                    let updatedKeys = try await client.readRegistryKeys()
                    guard storeGeneration == generation else { return }
                    registryKeys = updatedKeys
                }
                let loaded = try await fetchFullTree()
                guard storeGeneration == generation else { return }
                rootChildren = loaded.rootChildren
                rootTexts = loaded.rootTexts
                commentIds = loaded.commentIds
                slotChildren = loaded.slotChildren
                components = loaded.components
                texts = loaded.texts
                comments = loaded.comments
                lastPatchEvent = event
                stateHash = loaded.stateHash
                revision &+= 1
            } catch {
                guard storeGeneration == generation else { return }
                lastPatchEvent = event
                stateHash = event.stateHash
                recordBackgroundRefreshError(error, generation: generation)
            }
            return
        }

        do {
            if needsRegistryRefresh {
                let updatedKeys = try await client.readRegistryKeys()
                guard storeGeneration == generation else { return }
                registryKeys = updatedKeys
            }

            var targetUpdates: [(ArcaPlacementTarget, [ArcaId])] = []
            for target in dirtyTargets {
                let childrenIds = try await client.readChildren(target)
                targetUpdates.append((target, childrenIds))
                for childId in childrenIds where components[childId] == nil {
                    dirtyComponents.insert(childId)
                    subtreeComponents.insert(childId)
                }
            }

            for unknownId in unrecognizedIds {
                await refreshUnrecognizedIdentifier(
                    unknownId,
                    dirtyComponents: &dirtyComponents,
                    subtreeComponents: &subtreeComponents,
                    dirtyTexts: &dirtyTexts,
                    dirtyComments: &dirtyComments,
                    needsRootTextsRefresh: &needsRootTextsRefresh,
                    needsCommentIdsRefresh: &needsCommentIdsRefresh
                )
            }

            var loadedComponents: [ArcaId: ArcaComponentView] = [:]
            var componentQueue = Array(dirtyComponents)
            var visitedComponents: Set<ArcaId> = []
            var queueIndex = 0

            while queueIndex < componentQueue.count {
                let compId = componentQueue[queueIndex]
                queueIndex += 1
                guard visitedComponents.insert(compId).inserted else {
                    continue
                }
                let view = try await client.readComponent(compId)
                loadedComponents[compId] = view

                let expandSubtree = subtreeComponents.contains(compId)
                for slotView in view.slots {
                    for childId in slotView.children {
                        if (expandSubtree || components[childId] == nil) && !visitedComponents.contains(childId) {
                            subtreeComponents.insert(childId)
                            componentQueue.append(childId)
                        }
                    }
                }
                for fieldView in view.fields.values {
                    if case .ownedText(let textId) = fieldView {
                        if expandSubtree || texts[textId] == nil {
                            dirtyTexts.insert(textId)
                        }
                    }
                }
            }

            var fetchedRootTexts: [ArcaId]? = nil
            if needsRootTextsRefresh {
                let rootTextIds = try await client.readRootTexts()
                fetchedRootTexts = rootTextIds
                for textId in rootTextIds where texts[textId] == nil {
                    dirtyTexts.insert(textId)
                }
            }

            var loadedTexts: [ArcaId: ArcaTextView] = [:]
            for textId in dirtyTexts {
                loadedTexts[textId] = try await client.readText(textId)
            }

            var fetchedCommentIds: [ArcaId]? = nil
            if needsCommentIdsRefresh {
                let updatedCommentIds = try await client.readCommentIds()
                fetchedCommentIds = updatedCommentIds
                for cid in updatedCommentIds where comments[cid] == nil {
                    dirtyComments.insert(cid)
                }
            }

            var loadedComments: [ArcaId: ArcaCommentView] = [:]
            let validCommentSet = fetchedCommentIds.map(Set.init)
            for commentId in dirtyComments {
                if let validCommentSet, !validCommentSet.contains(commentId) {
                    continue
                }
                loadedComments[commentId] = try await client.readComment(commentId)
            }

            guard storeGeneration == generation else { return }

            for (target, childrenIds) in targetUpdates {
                switch target {
                case .scopeRoot:
                    rootChildren = childrenIds
                case .slot:
                    if childrenIds.isEmpty {
                        slotChildren.removeValue(forKey: target)
                    } else {
                        slotChildren[target] = childrenIds
                    }
                }
            }

            for (compId, view) in loadedComponents {
                components[compId] = view
                syncCachedSlots(for: view)
            }

            if let fetchedRootTexts {
                rootTexts = fetchedRootTexts
            }

            for (textId, view) in loadedTexts {
                texts[textId] = view
            }

            if let fetchedCommentIds {
                commentIds = fetchedCommentIds
                let keepSet = Set(fetchedCommentIds)
                for existingId in Array(comments.keys) where !keepSet.contains(existingId) {
                    comments.removeValue(forKey: existingId)
                }
            }

            for (commentId, view) in loadedComments {
                comments[commentId] = view
            }

            lastPatchEvent = event
            stateHash = event.stateHash
            revision &+= 1
        } catch {
            guard storeGeneration == generation else { return }
            lastPatchEvent = event
            stateHash = event.stateHash
            recordBackgroundRefreshError(error, generation: generation)
        }
    }

    private func refreshUnrecognizedIdentifier(
        _ id: ArcaId,
        dirtyComponents: inout Set<ArcaId>,
        subtreeComponents: inout Set<ArcaId>,
        dirtyTexts: inout Set<ArcaId>,
        dirtyComments: inout Set<ArcaId>,
        needsRootTextsRefresh: inout Bool,
        needsCommentIdsRefresh: inout Bool
    ) async {
        do {
            _ = try await client.readComponent(id)
            dirtyComponents.insert(id)
            subtreeComponents.insert(id)
            return
        } catch ArcaError.relayRejected {
            // Probe as text or comment next when id does not name a component.
        } catch {
            dirtyComponents.insert(id)
            return
        }

        do {
            _ = try await client.readText(id)
            dirtyTexts.insert(id)
            needsRootTextsRefresh = true
            return
        } catch ArcaError.relayRejected {
            // Probe as comment next when id does not name a text.
        } catch {
            dirtyTexts.insert(id)
            return
        }

        dirtyComments.insert(id)
        needsCommentIdsRefresh = true
    }

    private func syncCachedSlots(for view: ArcaComponentView) {
        let parentId = view.componentId
        let activeSlots = Set(view.slots.map(\.slot))
        for existingTarget in Array(slotChildren.keys) {
            if case .slot(let candidateParent, let slotName) = existingTarget,
               candidateParent == parentId,
               !activeSlots.contains(slotName) {
                slotChildren.removeValue(forKey: existingTarget)
            }
        }
        for slotView in view.slots {
            slotChildren[.slot(parent: parentId, slot: slotView.slot)] = slotView.children
        }
    }

    private func isOwnedByCachedComponent(_ textId: ArcaId) -> Bool {
        for componentView in components.values {
            for fieldView in componentView.fields.values {
                if case .ownedText(let candidate) = fieldView, candidate == textId {
                    return true
                }
            }
        }
        return false
    }

    private func applySnapshot(_ snap: ArcaThinClient.Snapshot, includeStateHash: Bool) {
        let nextHash = includeStateHash ? snap.stateHash : stateHash
        let changed = status != snap.status
            || actorId != snap.actorId
            || stateHash != nextHash
            || registryKeys != snap.registryKeys
            || canUndo != snap.canUndo
            || canRedo != snap.canRedo
            || peerPresence != snap.peerPresence
            || lineage != snap.lineage
            || refusedCommands != snap.refusedCommands
            || reconnectCount != snap.reconnectCount
            || isReconnecting != snap.isReconnecting
            || reconnectAttempt != snap.reconnectAttempt
        guard changed else { return }

        status = snap.status
        actorId = snap.actorId
        if includeStateHash {
            stateHash = snap.stateHash
        }
        registryKeys = snap.registryKeys
        canUndo = snap.canUndo
        canRedo = snap.canRedo
        peerPresence = snap.peerPresence
        lineage = snap.lineage
        refusedCommands = snap.refusedCommands
        reconnectCount = snap.reconnectCount
        isReconnecting = snap.isReconnecting
        reconnectAttempt = snap.reconnectAttempt
        revision &+= 1
    }

    private func cancelReconnectRehydration() {
        activeRehydrationTaskToken = nil
        reconnectRehydrationTask?.cancel()
        reconnectRehydrationTask = nil
    }

    private func scheduleReconnectRehydration(targetReconnectCount: Int, generation: UInt64) {
        desiredRehydrationReconnectCount = max(desiredRehydrationReconnectCount, targetReconnectCount)
        guard reconnectRehydrationTask == nil else {
            return
        }
        let token = nextRehydrationTaskToken
        nextRehydrationTaskToken &+= 1
        activeRehydrationTaskToken = token
        reconnectRehydrationTask = Task { @MainActor [weak self] in
            defer {
                if let self,
                   self.storeGeneration == generation,
                   self.activeRehydrationTaskToken == token {
                    self.activeRehydrationTaskToken = nil
                    self.reconnectRehydrationTask = nil
                }
            }
            while let self,
                  !Task.isCancelled,
                  self.storeGeneration == generation,
                  self.activeRehydrationTaskToken == token,
                  self.completedRehydrationReconnectCount < self.desiredRehydrationReconnectCount {
                let target = self.desiredRehydrationReconnectCount
                do {
                    try await self.refreshTree()
                    guard !Task.isCancelled,
                          self.storeGeneration == generation,
                          self.activeRehydrationTaskToken == token else {
                        return
                    }
                    self.completedRehydrationReconnectCount = max(
                        self.completedRehydrationReconnectCount,
                        target
                    )
                } catch {
                    guard !Task.isCancelled,
                          self.storeGeneration == generation,
                          self.activeRehydrationTaskToken == token else {
                        return
                    }
                    if case ArcaError.disconnected = error {
                        if self.desiredRehydrationReconnectCount > target {
                            continue
                        }
                        return
                    }
                    self.recordBackgroundRefreshError(error, generation: generation)
                    self.completedRehydrationReconnectCount = max(
                        self.completedRehydrationReconnectCount,
                        target
                    )
                }
            }
        }
    }

    private func recordBackgroundRefreshError(_ error: Error, generation: UInt64) {
        guard storeGeneration == generation else { return }
        if case ArcaError.disconnected = error {
            return
        }
        lastError = String(describing: error)
        revision &+= 1
    }

    private func clearDocumentCaches() {
        stateHash = nil
        lineage = nil
        refusedCommands = []
        rootChildren = []
        rootTexts = []
        commentIds = []
        slotChildren = [:]
        components = [:]
        texts = [:]
        comments = [:]
        appliedChangeIds.removeAll()
        appliedChangeOrder.removeAll()
    }

    private func attachListeners(
        for generation: UInt64,
        snapshotStream existingSnapshotStream: AsyncStream<ArcaThinClient.Snapshot>? = nil,
        patchStream existingPatchStream: AsyncStream<ArcaThinClient.PatchEvent>? = nil
    ) {
        let client = self.client
        listenersActiveForGeneration = generation
        snapshotListenerTask = Task { @MainActor [weak self] in
            let stream: AsyncStream<ArcaThinClient.Snapshot>
            if let existingSnapshotStream {
                stream = existingSnapshotStream
            } else {
                stream = await client.snapshotEvents()
            }
            for await snap in stream {
                guard let self, self.storeGeneration == generation, !Task.isCancelled else { break }
                self.applySnapshot(snap, includeStateHash: self.stateHash == nil && snap.status == .connected)
                if let prevCount = self.lastObservedReconnectCount {
                    if snap.status == .connected && snap.reconnectCount > prevCount {
                        self.lastObservedReconnectCount = snap.reconnectCount
                        if self.activeExplicitRefreshCount == 0 {
                            self.scheduleReconnectRehydration(
                                targetReconnectCount: snap.reconnectCount,
                                generation: generation
                            )
                        }
                    }
                } else {
                    self.lastObservedReconnectCount = snap.reconnectCount
                    self.desiredRehydrationReconnectCount = max(
                        self.desiredRehydrationReconnectCount,
                        snap.reconnectCount
                    )
                    self.completedRehydrationReconnectCount = max(
                        self.completedRehydrationReconnectCount,
                        snap.reconnectCount
                    )
                }
            }
        }
        patchListenerTask = Task { @MainActor [weak self] in
            defer {
                self?.handlePatchListenerTerminated(generation: generation)
            }
            let stream: AsyncStream<ArcaThinClient.PatchEvent>
            if let existingPatchStream {
                stream = existingPatchStream
            } else {
                stream = await client.patchEvents()
            }
            for await event in stream {
                guard let self, self.storeGeneration == generation, !Task.isCancelled else { break }
                await self.enqueueSerialized {
                    await self.applyPatchEvent(event, generation: generation)
                }
                if self.storeGeneration == generation {
                    self.markChangeIdsApplied(event.changeIds)
                }
            }
        }
    }

    @MainActor
    private final class SerializedResultBox<Value> {
        var result: Result<Value, Error>?
    }

    private func enqueueSerialized(_ operation: @escaping @MainActor () async -> Void) async {
        let previous = refreshTailTask
        let task = Task { @MainActor in
            if let previous {
                await previous.value
            }
            await operation()
        }
        refreshTailTask = task
        await task.value
    }

    private func enqueueSerializedThrowing<T>(
        _ operation: @escaping @MainActor () async throws -> T
    ) async throws -> T {
        let previous = refreshTailTask
        let box = SerializedResultBox<T>()
        let task = Task { @MainActor in
            if let previous {
                await previous.value
            }
            do {
                box.result = .success(try await operation())
            } catch {
                box.result = .failure(error)
            }
        }
        refreshTailTask = task
        await task.value
        guard let outcome = box.result else {
            throw ArcaError.disconnected("Serialized store operation terminated without result")
        }
        return try outcome.get()
    }

    private func markChangeIdsApplied(_ changeIds: [ArcaStateHash]) {
        for changeId in changeIds {
            if appliedChangeIds.insert(changeId).inserted {
                appliedChangeOrder.append(changeId)
                if appliedChangeOrder.count > Self.maxTrackedChangeIds {
                    let evicted = appliedChangeOrder.removeFirst()
                    appliedChangeIds.remove(evicted)
                }
            }
            if let waiters = changeRefreshWaiters.removeValue(forKey: changeId) {
                for waiter in waiters {
                    waiter.resume()
                }
            }
        }
    }

    private func waitForAppliedChange(_ changeId: ArcaStateHash, generation: UInt64) async {
        if appliedChangeIds.contains(changeId) || storeGeneration != generation || listenersActiveForGeneration != generation {
            return
        }
        await withCheckedContinuation { continuation in
            if appliedChangeIds.contains(changeId) || storeGeneration != generation || listenersActiveForGeneration != generation {
                continuation.resume()
                return
            }
            changeRefreshWaiters[changeId, default: []].append(continuation)
        }
    }

    private func handlePatchListenerTerminated(generation: UInt64) {
        if listenersActiveForGeneration == generation {
            listenersActiveForGeneration = nil
            drainAllChangeRefreshWaiters()
        }
    }

    private func cancelListenersAndWaiters() {
        listenersActiveForGeneration = nil
        activeExplicitRefreshCount = 0
        snapshotListenerTask?.cancel()
        snapshotListenerTask = nil
        patchListenerTask?.cancel()
        patchListenerTask = nil
        cancelReconnectRehydration()
        refreshTailTask = nil
        drainAllChangeRefreshWaiters()
    }

    private func drainAllChangeRefreshWaiters() {
        let allWaiters = Array(changeRefreshWaiters.values)
        changeRefreshWaiters.removeAll()
        for group in allWaiters {
            for waiter in group {
                waiter.resume()
            }
        }
    }
}
