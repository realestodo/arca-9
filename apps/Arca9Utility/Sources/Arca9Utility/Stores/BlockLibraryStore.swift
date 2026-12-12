import Arca9Client
import Arca9SwiftUI
import Arca9TestSupport
import Foundation
import Observation
import SwiftUI

@MainActor
@Observable
final class BlockLibraryStore {
    let documentId: ArcaId
    let scopeId: ArcaId
    let actorA: ArcaId
    let actorB: ArcaId

    private(set) var replicaA: ArcaObservableDocument?
    private(set) var replicaB: ArcaObservableDocument?
    private(set) var sessionA: ArcaRelaySyncSession?
    private(set) var sessionB: ArcaRelaySyncSession?
    private(set) var presence: StudioPresence?

    private(set) var registry: ArcaBlockRendererRegistry = .standard
    private(set) var actions: ArcaBlockActions = .none

    let localStateA = ArcaBlockLocalState()
    let localStateB = ArcaBlockLocalState()
    let editorControllerA = ArcaEditorController()
    let editorControllerB = ArcaEditorController()

    private(set) var lockedBlockIds: Set<ArcaId> = []
    var activeLinkDraft: String = "https://arca9.dev"

    private(set) var relayURLString: String = "Offline"
    private(set) var isRelayRunning: Bool = false
    private(set) var lastActionBanner: String = "Ready to start Block Library Studio."
    private(set) var mainThreadTurnCount: UInt64 = 0
    private(set) var engineTurnCount: UInt64 = 0
    var replicaBEditable: Bool = false

    private var appendedParagraphCount: Int = 0
    private var appendedCalloutCount: Int = 0
    private var appendedMentionCardCount: Int = 0

    struct SlashCommandItem: Identifiable, Equatable, Sendable {
        let id: String
        let title: String
        let subtitle: String
        let symbolName: String
        let keywords: [String]
        let spec: ArcaBlockCreationSpec
    }

    struct MentionItem: Identifiable, Equatable, Sendable {
        let id: String
        let ref: String
        let label: String
        let role: String
    }

    static let slashCatalog: [SlashCommandItem] = [
        SlashCommandItem(id: "paragraph", title: "Paragraph", subtitle: "Plain rich-text paragraph", symbolName: "text.alignleft", keywords: ["text", "p", "paragraph"], spec: .paragraph()),
        SlashCommandItem(id: "h1", title: "Heading 1", subtitle: "Large section heading", symbolName: "textformat.size.larger", keywords: ["h1", "heading", "title"], spec: .heading(level: 1)),
        SlashCommandItem(id: "h2", title: "Heading 2", subtitle: "Medium section heading", symbolName: "textformat.size", keywords: ["h2", "heading", "subtitle"], spec: .heading(level: 2)),
        SlashCommandItem(id: "h3", title: "Heading 3", subtitle: "Compact subsection heading", symbolName: "textformat.size.smaller", keywords: ["h3", "heading"], spec: .heading(level: 3)),
        SlashCommandItem(id: "bulleted", title: "Bulleted List", subtitle: "Unordered list item", symbolName: "list.bullet", keywords: ["bullet", "ul", "list"], spec: .bulletedList()),
        SlashCommandItem(id: "numbered", title: "Numbered List", subtitle: "Ordered list item", symbolName: "list.number", keywords: ["number", "ol", "list"], spec: .numberedList()),
        SlashCommandItem(id: "task", title: "Task List", subtitle: "Checkable to-do item", symbolName: "checklist", keywords: ["todo", "task", "check", "checkbox"], spec: .taskList(checked: false)),
        SlashCommandItem(id: "quote", title: "Quote", subtitle: "Indented blockquote container", symbolName: "text.quote", keywords: ["quote", "blockquote"], spec: .blockquote()),
        SlashCommandItem(id: "callout", title: "Callout", subtitle: "Highlighted callout box", symbolName: "lightbulb.min", keywords: ["callout", "note", "tip"], spec: .callout(icon: "💡", tone: "info", backgroundColor: "#eff6ff")),
        SlashCommandItem(id: "toggle", title: "Toggle", subtitle: "Collapsible details disclosure", symbolName: "chevron.right.square", keywords: ["toggle", "details", "collapse"], spec: .details(summary: "Toggle summary")),
        SlashCommandItem(id: "code", title: "Code Block", subtitle: "Monospace code snippet", symbolName: "chevron.left.forwardslash.chevron.right", keywords: ["code", "snippet", "pre"], spec: .codeBlock(language: "swift")),
        SlashCommandItem(id: "columns", title: "Columns", subtitle: "Side-by-side column layout", symbolName: "rectangle.split.2x1", keywords: ["columns", "grid", "layout"], spec: .columnGroup(columnCount: 2)),
        SlashCommandItem(id: "table", title: "Table", subtitle: "Structured multi-cell table", symbolName: "tablecells", keywords: ["table", "rows", "cells"], spec: .table(rows: 2, columns: 3, hasHeaderRow: true)),
        SlashCommandItem(id: "divider", title: "Divider", subtitle: "Horizontal section rule", symbolName: "minus", keywords: ["divider", "hr", "rule", "line"], spec: .horizontalRule),
    ]

    static let mentionCatalog: [MentionItem] = [
        MentionItem(id: "user:ada", ref: "user:ada", label: "Ada Lovelace", role: "Runtime Architect"),
        MentionItem(id: "user:grace", ref: "user:grace", label: "Grace Hopper", role: "Compiler Lead"),
        MentionItem(id: "user:alan", ref: "user:alan", label: "Alan Turing", role: "Protocol Verification"),
        MentionItem(id: "user:margaret", ref: "user:margaret", label: "Margaret Hamilton", role: "Flight Systems"),
    ]

    var selectedBlockId: ArcaId? {
        guard let blockId = editorControllerA.selection?.blockId else { return nil }
        guard let docA = replicaA, docA.blockSnapshot(id: blockId) != nil else { return nil }
        return blockId
    }

    var isSelectedBlockLocked: Bool {
        guard let blockId = resolvedTargetBlockId else { return false }
        return lockedBlockIds.contains(blockId)
    }

    var activeMarks: ArcaActiveMarksSnapshot {
        editorControllerA.selection?.activeMarks ?? .empty
    }

    var hasActiveSelection: Bool {
        editorControllerA.selection != nil
    }

    private var resolvedTargetBlockId: ArcaId? {
        guard let docA = replicaA else { return nil }
        if let selected = editorControllerA.selection?.blockId, docA.blockSnapshot(id: selected) != nil {
            return selected
        }
        return docA.rootChildren.last
    }

    func filteredSlashItems(query: String) -> [SlashCommandItem] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !needle.isEmpty else { return Self.slashCatalog }
        return Self.slashCatalog.filter { item in
            item.title.lowercased().contains(needle)
                || item.subtitle.lowercased().contains(needle)
                || item.id.lowercased().contains(needle)
                || item.keywords.contains(where: { $0.contains(needle) })
        }
    }

    func filteredMentions(query: String) -> [MentionItem] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !needle.isEmpty else { return Self.mentionCatalog }
        return Self.mentionCatalog.filter { item in
            item.label.lowercased().contains(needle)
                || item.ref.lowercased().contains(needle)
                || item.role.lowercased().contains(needle)
        }
    }

    var converged: Bool {
        guard let replicaA, let replicaB else { return false }
        return replicaA.stateHash == replicaB.stateHash
    }

    var replicaAHash: String {
        replicaA?.stateHash.hex ?? ArcaStateHash.zero.hex
    }

    var replicaBHash: String {
        replicaB?.stateHash.hex ?? ArcaStateHash.zero.hex
    }

    @ObservationIgnored
    private var relayServer: ArcaManagedRelayServer?

    @ObservationIgnored
    private var isStarting: Bool = false

    @ObservationIgnored
    private var patchObserverIdA: UInt64?

    @ObservationIgnored
    private var patchObserverIdB: UInt64?

    @ObservationIgnored
    private var telemetryRefreshTask: Task<Void, Never>?

    private struct RelayServerTransfer: @unchecked Sendable {
        let server: ArcaManagedRelayServer
    }

    init() {
        self.documentId = ArcaId(repeating: 0x51)
        self.scopeId = ArcaId(repeating: 0x52)
        self.actorA = ArcaId(repeating: 0x11)
        self.actorB = ArcaId(repeating: 0x22)
        self.registry = Self.buildRegistry()
        self.actions = ArcaBlockActions(
            onSelectHeading: { [weak self] headingId in
                self?.lastActionBanner = "Selected TOC heading \(headingId.hex.prefix(8))…"
            },
            onActivateLink: { [weak self] url in
                self?.lastActionBanner = "Activated link: \(url.absoluteString)"
            },
            onActivateMention: { [weak self] ref, label in
                if let label, !label.isEmpty {
                    self?.lastActionBanner = "Opened reference \(label) (\(ref))"
                } else {
                    self?.lastActionBanner = "Opened mention \(ref)"
                }
            },
            onActivateFootnote: { [weak self] identifier in
                self?.lastActionBanner = "Jumped to footnote [^\(identifier)]"
            },
            onOpenMedia: { [weak self] blockId, url in
                let target = url?.absoluteString ?? blockId.hex.prefix(8).description
                self?.lastActionBanner = "Opened media asset: \(target)"
            },
            onSelectionChange: { [weak self] selection in
                if let link = selection?.activeLinkHref, !link.isEmpty {
                    self?.activeLinkDraft = link
                }
            },
            onSlashTrigger: { [weak self] event in
                if let event {
                    self?.lastActionBanner = "Slash menu: /\(event.query)"
                }
            },
            onMentionTrigger: { [weak self] event in
                if let event {
                    self?.lastActionBanner = "Mention menu: @\(event.query)"
                }
            },
            onPasteFiles: { [weak self] urls, location in
                guard let self, let docA = self.replicaA, let sessA = self.sessionA else { return false }
                let imageExts: Set<String> = ["png", "jpg", "jpeg", "gif", "webp", "heic", "svg"]
                var placement: ArcaBlockPlacement = location.blockId.map(ArcaBlockPlacement.afterBlock) ?? .endOfRoot
                do {
                    for url in urls {
                        let ext = url.pathExtension.lowercased()
                        let spec: ArcaBlockCreationSpec = imageExts.contains(ext)
                            ? .image(url: url.absoluteString, caption: url.lastPathComponent)
                            : .file(url: url.absoluteString, name: url.lastPathComponent)
                        let created = try await docA.createBlock(spec, placement: placement)
                        placement = .afterBlock(created.blockId)
                    }
                    await sessA.flushOutboundChanges()
                    await self.refreshTelemetry()
                    self.lastActionBanner = "Pasted \(urls.count) file block(s) via onPasteFiles hook."
                    return true
                } catch {
                    self.lastActionBanner = "Paste files error: \(String(describing: error))"
                    return false
                }
            },
            onPasteUrl: { [weak self] url, _ in
                self?.lastActionBanner = "Pasted URL: \(url.absoluteString)"
                return false
            },
            onBeforeBlockDelete: { [weak self] blockId in
                guard let self else { return true }
                if self.lockedBlockIds.contains(blockId) {
                    self.lastActionBanner = "Deletion blocked: block \(blockId.hex.prefix(8))… is locked."
                    return false
                }
                return true
            }
        )
        self.editorControllerA.actions = self.actions
        self.editorControllerB.actions = self.actions
    }

    // MARK: - Extensible Custom 131 Renderer Registry

    private static func buildRegistry() -> ArcaBlockRendererRegistry {
        var registry = ArcaBlockRendererRegistry.standard

        registry.register(typeId: "irrumpe.gallery", schemaVersion: 1) { context in
            AnyView(IrrumpeGalleryBlockView(context: context))
        }

        registry.register(typeId: "irrumpe.mention-card", schemaVersion: 1) { context in
            AnyView(IrrumpeMentionCardBlockView(context: context))
        }

        return registry
    }

    // MARK: - Lifecycle

    func start() async {
        guard !isRelayRunning, !isStarting else { return }
        isStarting = true
        defer { isStarting = false }

        var createdDocA: ArcaObservableDocument?
        var createdDocB: ArcaObservableDocument?
        var createdSessA: ArcaRelaySyncSession?
        var createdSessB: ArcaRelaySyncSession?
        var createdServer: ArcaManagedRelayServer?
        var createdObserverA: UInt64?
        var createdObserverB: UInt64?

        func cleanupPartialStart() async {
            telemetryRefreshTask?.cancel()
            telemetryRefreshTask = nil
            if let obsA = createdObserverA, let docA = createdDocA {
                docA.removePatchObserver(obsA)
            }
            if let obsB = createdObserverB, let docB = createdDocB {
                docB.removePatchObserver(obsB)
            }
            createdSessA?.disconnect()
            createdSessB?.disconnect()
            createdServer?.stop()
            if let docA = createdDocA {
                do { try await docA.close() } catch {}
            }
            if let docB = createdDocB {
                do { try await docB.close() } catch {}
            }
            self.patchObserverIdA = nil
            self.patchObserverIdB = nil
            self.presence = nil
            self.sessionA = nil
            self.sessionB = nil
            self.replicaA = nil
            self.replicaB = nil
            self.editorControllerA.dismissTriggers()
            self.editorControllerA.updateSelection(nil)
            self.editorControllerA.activeDataSource = nil
            self.editorControllerB.dismissTriggers()
            self.editorControllerB.updateSelection(nil)
            self.editorControllerB.activeDataSource = nil
            self.lockedBlockIds.removeAll()
            self.relayServer = nil
            self.isRelayRunning = false
            self.relayURLString = "Offline"
        }

        do {
            try Task.checkCancellation()
            let docA = try await ArcaObservableDocument.creatingRootText(
                documentId: documentId,
                scopeId: scopeId,
                actorId: actorA
            )
            createdDocA = docA
            try Task.checkCancellation()

            let docB = try await ArcaObservableDocument.open(
                documentId: documentId,
                scopeId: scopeId,
                actorId: actorB,
                primaryTextId: docA.primaryTextId
            )
            createdDocB = docB
            try Task.checkCancellation()

            let sessA = ArcaRelaySyncSession(sessionId: actorA, document: docA)
            let sessB = ArcaRelaySyncSession(sessionId: actorB, document: docB)
            createdSessA = sessA
            createdSessB = sessB

            createdObserverA = docA.addPatchObserver { [weak self] _ in
                self?.scheduleCoalescedTelemetryRefresh()
            }
            createdObserverB = docB.addPatchObserver { [weak self] _ in
                self?.scheduleCoalescedTelemetryRefresh()
            }

            let targetDocId = documentId
            let targetScopeId = scopeId
            let transfer = try await Task.detached(priority: .userInitiated) {
                let started = try ArcaManagedRelayServer.start(
                    documentId: targetDocId,
                    scopeId: targetScopeId
                )
                return RelayServerTransfer(server: started)
            }.value
            let server = transfer.server
            createdServer = server
            try Task.checkCancellation()

            self.lastActionBanner = "Connecting Replica A & Replica B to \(server.url.absoluteString)…"

            // Replica B connects before Replica A flushes initial root-text and catalog seed.
            try await sessB.connect(url: server.url)
            try Task.checkCancellation()
            try await sessA.connect(url: server.url)
            try Task.checkCancellation()

            if docA.rootChildren.isEmpty {
                try await seedFullCatalogAndCustom131Document(in: docA)
                try Task.checkCancellation()
                try await docA.closeUndoGroup()
                await sessA.flushOutboundChanges()
                try Task.checkCancellation()
            }

            self.presence = try StudioPresence(sessionA: sessA, sessionB: sessB)
            self.patchObserverIdA = createdObserverA
            self.patchObserverIdB = createdObserverB
            self.replicaA = docA
            self.replicaB = docB
            self.editorControllerA.activeDataSource = docA
            self.editorControllerB.activeDataSource = docB
            self.sessionA = sessA
            self.sessionB = sessB
            self.relayServer = server
            self.relayURLString = server.url.absoluteString
            self.isRelayRunning = true

            await refreshTelemetry()
            self.lastActionBanner = "Seeded 24 official definitions + 2 custom 131 blocks over \(server.url.absoluteString)"
        } catch is CancellationError {
            await cleanupPartialStart()
            self.lastActionBanner = "Start cancelled."
        } catch {
            await cleanupPartialStart()
            self.lastActionBanner = "Start error: \(String(describing: error))"
        }
    }

    private func scheduleCoalescedTelemetryRefresh() {
        guard telemetryRefreshTask == nil else { return }
        telemetryRefreshTask = Task { @MainActor [weak self] in
            defer { self?.telemetryRefreshTask = nil }
            await self?.refreshTelemetry()
        }
    }

    func stop() async {
        await presence?.stop()
        presence = nil
        telemetryRefreshTask?.cancel()
        telemetryRefreshTask = nil
        editorControllerA.dismissTriggers()
        editorControllerA.updateSelection(nil)
        editorControllerA.activeDataSource = nil
        editorControllerB.dismissTriggers()
        editorControllerB.updateSelection(nil)
        editorControllerB.activeDataSource = nil
        lockedBlockIds.removeAll()
        if let obsA = patchObserverIdA, let docA = replicaA {
            docA.removePatchObserver(obsA)
        }
        if let obsB = patchObserverIdB, let docB = replicaB {
            docB.removePatchObserver(obsB)
        }
        patchObserverIdA = nil
        patchObserverIdB = nil

        sessionA?.disconnect()
        sessionB?.disconnect()
        relayServer?.stop()
        relayServer = nil
        isRelayRunning = false
        relayURLString = "Offline"
        if let docA = replicaA {
            do {
                try await docA.close()
            } catch {
                lastActionBanner = "Close A error: \(error.localizedDescription)"
            }
        }
        if let docB = replicaB {
            do {
                try await docB.close()
            } catch {
                lastActionBanner = "Close B error: \(error.localizedDescription)"
            }
        }
        replicaA = nil
        replicaB = nil
        sessionA = nil
        sessionB = nil
        lastActionBanner = "Stopped Block Library Studio relay and replicas."
    }

    // MARK: - Live Interactive Actions

    func appendParagraph() async {
        guard let docA = replicaA, let sessA = sessionA else { return }
        do {
            appendedParagraphCount += 1
            let index = appendedParagraphCount
            let created = try await docA.createBlock(
                .paragraph(
                    text: "Live collaborative paragraph #\(index) — committed locally and synced to Replica B."
                ),
                placement: .endOfRoot
            )
            if let textId = created.textId {
                editorControllerA.focusText(textId: textId, target: .end)
            }
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Appended paragraph #\(index) on Replica A."
        } catch {
            lastActionBanner = "Append paragraph error: \(String(describing: error))"
        }
    }

    func appendCallout() async {
        guard let docA = replicaA, let sessA = sessionA else { return }
        do {
            appendedCalloutCount += 1
            let index = appendedCalloutCount
            let created = try await docA.createBlock(
                .callout(
                    icon: "🚀",
                    tone: "info",
                    backgroundColor: "#eff6ff",
                    text: "Live callout #\(index): nested container slots render recursively across both replicas."
                ),
                placement: .endOfRoot
            )
            if let textId = created.textId {
                editorControllerA.focusText(textId: textId, target: .end)
            }
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Appended callout #\(index) on Replica A."
        } catch {
            lastActionBanner = "Append callout error: \(String(describing: error))"
        }
    }

    func appendCustomMentionCard() async {
        guard let docA = replicaA, let sessA = sessionA else { return }
        do {
            appendedMentionCardCount += 1
            let index = appendedMentionCardCount
            _ = try await docA.createBlock(
                .custom(
                    typeId: "irrumpe.mention-card",
                    schemaVersion: 1,
                    initialFields: [
                        ("kind", .text("CUSTOM 131")),
                        ("ref", .text("irrumpe://card/\(index)")),
                        ("subtitle", .text("Rendered purely via ArcaBlockRendererRegistry without runtime enums.")),
                        ("title", .text("Irrumpe Reference Card #\(index)")),
                    ]
                ),
                placement: .endOfRoot
            )
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Appended custom 131 irrumpe.mention-card@1 #\(index)."
        } catch {
            lastActionBanner = "Append mention card error: \(String(describing: error))"
        }
    }

    // MARK: - Formatting, Slash, Mention, Block & Table Studio Controls

    func toggleActiveMark(_ key: String, value: ArcaMarkValue? = nil) async {
        guard let sessA = sessionA else { return }
        guard editorControllerA.selection != nil else {
            lastActionBanner = "Place the caret in Replica A before formatting."
            return
        }
        do {
            let active = try await editorControllerA.toggleMarkOnActiveSelection(key, value: value)
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            let label = ArcaEditorCommands.normalizeMarkKey(key).replacingOccurrences(of: "core.", with: "")
            lastActionBanner = "\(active ? "Enabled" : "Cleared") \(label) mark."
        } catch {
            lastActionBanner = "Format mark error: \(String(describing: error))"
        }
    }

    func toggleActiveLink(urlString: String? = nil) async {
        guard let sessA = sessionA else { return }
        guard editorControllerA.selection != nil else {
            lastActionBanner = "Select text in Replica A before toggling a link."
            return
        }
        do {
            if activeMarks.linkUrl != nil {
                try await editorControllerA.clearMarkOnActiveSelection("core.link")
                await sessA.flushOutboundChanges()
                await refreshTelemetry()
                lastActionBanner = "Removed link mark."
                return
            }
            let raw = (urlString ?? activeLinkDraft).trimmingCharacters(in: .whitespacesAndNewlines)
            guard let safeURL = ArcaRichPasteParser.validatedSafeLinkURL(from: raw) else {
                lastActionBanner = "Invalid link URL (use http://, https://, or mailto:)."
                return
            }
            let normalized = safeURL.absoluteString
            activeLinkDraft = normalized
            try await editorControllerA.setMarkOnActiveSelection(
                "core.link",
                value: .map([("url", .text(normalized))])
            )
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Applied link: \(normalized)"
        } catch {
            lastActionBanner = "Link mark error: \(String(describing: error))"
        }
    }

    func applySlashCommand(_ item: SlashCommandItem) async {
        guard let docA = replicaA, let sessA = sessionA else { return }
        do {
            if let trigger = editorControllerA.slashTrigger {
                _ = try await trigger.replaceTriggerWithBlock(item.spec)
            } else {
                let placement: ArcaBlockPlacement = selectedBlockId.map(ArcaBlockPlacement.afterBlock) ?? .endOfRoot
                let created = try await docA.createBlock(item.spec, placement: placement)
                if let textId = created.textId {
                    editorControllerA.focusText(textId: textId, target: .start)
                }
            }
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Inserted \(item.title) via slash command."
        } catch {
            lastActionBanner = "Slash command error: \(String(describing: error))"
        }
    }

    func applyMention(_ item: MentionItem) async {
        guard let docA = replicaA, let sessA = sessionA else { return }
        do {
            if let trigger = editorControllerA.mentionTrigger {
                try await trigger.insertMention(ref: item.ref, label: item.label)
            } else if let sel = editorControllerA.selection {
                try await docA.insertTextInline(
                    textId: sel.textId,
                    scalarIndex: sel.scalarRange.end,
                    kind: .mention,
                    value: ArcaHostCommandCodec.mentionValue(ref: item.ref, label: item.label)
                )
            } else {
                lastActionBanner = "Place the caret in Replica A to insert a mention."
                return
            }
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Inserted mention @\(item.label) (\(item.ref))."
        } catch {
            lastActionBanner = "Mention error: \(String(describing: error))"
        }
    }

    func dismissEditorTriggers() {
        editorControllerA.dismissTriggers()
    }

    func moveSelectedBlock(delta: Int) async {
        guard let docA = replicaA, let sessA = sessionA, let blockId = resolvedTargetBlockId else { return }
        do {
            let moved = try await docA.moveBlockByDelta(blockId: blockId, delta: delta)
            if moved {
                await sessA.flushOutboundChanges()
                await refreshTelemetry()
                lastActionBanner = "Moved block \(delta < 0 ? "up" : "down") in its parent slot."
            } else {
                lastActionBanner = "Block is already at the \(delta < 0 ? "top" : "bottom") boundary."
            }
        } catch {
            lastActionBanner = "Move block error: \(String(describing: error))"
        }
    }

    func toggleLockBlock(_ blockId: ArcaId) {
        if lockedBlockIds.contains(blockId) {
            lockedBlockIds.remove(blockId)
            lastActionBanner = "Unlocked block \(blockId.hex.prefix(8))… for deletion."
        } else {
            lockedBlockIds.insert(blockId)
            lastActionBanner = "Locked block \(blockId.hex.prefix(8))… (onBeforeBlockDelete guard active)."
        }
    }

    func toggleLockSelectedBlock() {
        guard let blockId = resolvedTargetBlockId else {
            lastActionBanner = "No block available to lock."
            return
        }
        toggleLockBlock(blockId)
    }

    @discardableResult
    func deleteSelectedBlock() async -> Bool {
        guard let docA = replicaA, let sessA = sessionA, let blockId = resolvedTargetBlockId else { return false }
        do {
            let result = try await editorControllerA.deleteBlock(blockId, in: docA)
            if result.deleted {
                lockedBlockIds.remove(blockId)
                await sessA.flushOutboundChanges()
                await refreshTelemetry()
                lastActionBanner = "Deleted block \(blockId.hex.prefix(8))…."
                return true
            }
            return false
        } catch {
            lastActionBanner = "Delete block error: \(String(describing: error))"
            return false
        }
    }

    private func findActiveAncestorOrFirst(typeId: String, in doc: ArcaObservableDocument) -> ArcaId? {
        var cursor = selectedBlockId
        var guardDepth = 0
        while let currentId = cursor, guardDepth < 16 {
            guardDepth += 1
            guard let block = doc.blockSnapshot(id: currentId) else { break }
            if block.typeId == typeId {
                return currentId
            }
            if case .attached(.slot(let parent, _), _) = block.lifecycle {
                cursor = parent
            } else {
                cursor = nil
            }
        }
        if let rootMatch = doc.rootChildren.first(where: { doc.blockSnapshot(id: $0)?.typeId == typeId }) {
            return rootMatch
        }
        return doc.blocks.values.first(where: { $0.typeId == typeId })?.id
    }

    func addRowToActiveTable() async {
        guard let docA = replicaA, let sessA = sessionA,
              let tableId = findActiveAncestorOrFirst(typeId: "core.table", in: docA) else {
            lastActionBanner = "No table block found."
            return
        }
        do {
            _ = try await docA.addTableRow(tableId: tableId)
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Added row to table \(tableId.hex.prefix(8))…."
        } catch {
            lastActionBanner = "Add table row error: \(String(describing: error))"
        }
    }

    func removeLastRowFromActiveTable() async {
        guard let docA = replicaA, let sessA = sessionA,
              let tableId = findActiveAncestorOrFirst(typeId: "core.table", in: docA) else {
            lastActionBanner = "No table block found."
            return
        }
        let rows = docA.slotChildren(parent: tableId, slot: "rows")
        guard rows.count > 1, let lastRowId = rows.last else {
            lastActionBanner = "Table must retain at least 1 row."
            return
        }
        do {
            try await docA.deleteTableRow(tableId: tableId, rowId: lastRowId)
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Removed last table row."
        } catch {
            lastActionBanner = "Remove table row error: \(String(describing: error))"
        }
    }

    func addColumnToActiveTable() async {
        guard let docA = replicaA, let sessA = sessionA,
              let tableId = findActiveAncestorOrFirst(typeId: "core.table", in: docA) else {
            lastActionBanner = "No table block found."
            return
        }
        do {
            _ = try await docA.addTableColumn(tableId: tableId)
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Added column to table \(tableId.hex.prefix(8))…."
        } catch {
            lastActionBanner = "Add table column error: \(String(describing: error))"
        }
    }

    func removeLastColumnFromActiveTable() async {
        guard let docA = replicaA, let sessA = sessionA,
              let tableId = findActiveAncestorOrFirst(typeId: "core.table", in: docA) else {
            lastActionBanner = "No table block found."
            return
        }
        let cols = docA.slotChildren(parent: tableId, slot: "columns")
        guard cols.count > 1, let lastColId = cols.last else {
            lastActionBanner = "Table must retain at least 1 column."
            return
        }
        do {
            try await docA.deleteTableColumn(tableId: tableId, columnId: lastColId)
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Removed last table column."
        } catch {
            lastActionBanner = "Remove table column error: \(String(describing: error))"
        }
    }

    func toggleHeaderOnActiveTable() async {
        guard let docA = replicaA, let sessA = sessionA,
              let tableId = findActiveAncestorOrFirst(typeId: "core.table", in: docA),
              let firstRowId = docA.slotChildren(parent: tableId, slot: "rows").first else {
            lastActionBanner = "No table header row found."
            return
        }
        do {
            let isHeader = try await docA.toggleTableHeaderRow(tableId: tableId, rowId: firstRowId)
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Table header row is now \(isHeader ? "ON" : "OFF")."
        } catch {
            lastActionBanner = "Toggle table header error: \(String(describing: error))"
        }
    }

    func addColumnToActiveColumnGroup() async {
        guard let docA = replicaA, let sessA = sessionA,
              let groupId = findActiveAncestorOrFirst(typeId: "core.column-group", in: docA) else {
            lastActionBanner = "No column group found."
            return
        }
        do {
            _ = try await docA.addColumn(groupId: groupId)
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Added column to layout group \(groupId.hex.prefix(8))…."
        } catch {
            lastActionBanner = "Add column error: \(String(describing: error))"
        }
    }

    func toggleFirstTask() async {
        guard let docA = replicaA, let sessA = sessionA else { return }
        guard let taskId = docA.rootChildren.first(where: { id in
            guard let block = docA.blockSnapshot(id: id) else { return false }
            return block.typeId == "core.paragraph" && block.stringField("list_type") == "task"
        }) else {
            lastActionBanner = "No task item found to toggle."
            return
        }
        let current = docA.blockSnapshot(id: taskId)?.boolField("checked") ?? false
        do {
            try await ArcaBlockInteractiveActions.toggleTaskCheckbox(
                componentId: taskId,
                currentChecked: current,
                in: docA
            )
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = "Toggled first task checkbox to \(!current ? "checked" : "unchecked")."
        } catch {
            lastActionBanner = "Toggle task error: \(String(describing: error))"
        }
    }

    func undo() async {
        guard let docA = replicaA, let sessA = sessionA else { return }
        do {
            let outcome: ArcaCommitOutcome? = try await docA.undo()
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = outcome != nil ? "Undid latest change on Replica A." : "Nothing to undo."
        } catch {
            lastActionBanner = "Undo error: \(String(describing: error))"
        }
    }

    func redo() async {
        guard let docA = replicaA, let sessA = sessionA else { return }
        do {
            let outcome: ArcaCommitOutcome? = try await docA.redo()
            await sessA.flushOutboundChanges()
            await refreshTelemetry()
            lastActionBanner = outcome != nil ? "Redid change on Replica A." : "Nothing to redo."
        } catch {
            lastActionBanner = "Redo error: \(String(describing: error))"
        }
    }

    func refreshTelemetry() async {
        var totalMain: UInt64 = 0
        var totalEngine: UInt64 = 0
        if let docA = replicaA {
            totalMain += await docA.engine.mainThreadTurnCount
            totalEngine += await docA.engine.engineTurnCount
        }
        if let docB = replicaB {
            totalMain += await docB.engine.mainThreadTurnCount
            totalEngine += await docB.engine.engineTurnCount
        }
        mainThreadTurnCount = totalMain
        engineTurnCount = totalEngine
    }

    // MARK: - Full 24 Official + 2 Custom 131 Document Seeding

    private func seedFullCatalogAndCustom131Document(in doc: ArcaObservableDocument) async throws {
        var lastRootId: ArcaId? = nil

        func attachToRoot(_ componentId: ArcaId) async throws {
            let beforeRef: ArcaBlockRef = lastRootId.map(ArcaBlockRef.component) ?? .start
            _ = try await doc.transactHostStep(
                .place(kind: .attach, componentId: componentId, target: .scopeRoot, before: beforeRef, after: .end),
                undoable: false
            )
            lastRootId = componentId
        }

        func createBlock(
            typeId: String,
            schemaVersion: UInt32 = 1,
            fields: [(String, ArcaMarkValue)] = [],
            references: [(String, ArcaComponentReference)] = []
        ) async throws -> (componentId: ArcaId, textIds: [ArcaId]) {
            let def = try await doc.engine.resolveDefinition(typeId: typeId, schemaVersion: schemaVersion)
            let outcome = try await doc.transactHostStep(
                .createComponent(definition: def, initialFields: fields, references: references),
                undoable: false
            )
            guard let compId = outcome.created.first(where: { $0.kind == .component })?.id else {
                throw ArcaError.conformanceFailure("Expected created component id for \(typeId)")
            }
            let textIds = outcome.created.filter { $0.kind == .text }.map(\.id)
            return (compId, textIds)
        }

        func insertSeedText(_ textId: ArcaId, _ text: String) async throws {
            _ = try await doc.transactHostStep(
                .insertText(textId: textId, scalarIndex: 0, text: text),
                undoable: false
            )
        }

        // Register app-defined custom 131 manifests (irrumpe.gallery@1, irrumpe.mention-card@1).
        let galleryManifest = Self.makeGalleryManifest()
        let mentionCardManifest = Self.makeMentionCardManifest()
        _ = try await doc.transactHostStep(
            .appendRegistryDefinitions(definitions: [galleryManifest, mentionCardManifest]),
            undoable: false
        )

        // 1. core.heading (H1)
        let titleHeading = try await createBlock(typeId: "core.heading", fields: [("level", .int(1))])
        try await attachToRoot(titleHeading.componentId)
        try await insertSeedText(titleHeading.textIds[0], "Arca-9 Utility — SwiftUI Block Library")

        // 2. core.toc
        let toc = try await createBlock(typeId: "core.toc")
        try await attachToRoot(toc.componentId)

        // Section: Rich Text (all 14 marks + all 4 inline atoms)
        let richHeading = try await createBlock(typeId: "core.heading", fields: [("level", .int(2))])
        try await attachToRoot(richHeading.componentId)
        try await insertSeedText(richHeading.textIds[0], "Rich Text: 14 Marks & 4 Inline Atoms")

        // 3. core.paragraph with ALL 14 marks
        let marksPara = try await createBlock(
            typeId: "core.paragraph",
            fields: [("line_height", .text("1.5")), ("text_align", .text("left"))]
        )
        try await attachToRoot(marksPara.componentId)
        let marksText = "Bold Italic Under Strike Code Kbd Sub Sup High Color Bg Size Serif Arca-9"
        let marksLen = UInt64(marksText.unicodeScalars.count)
        try await insertSeedText(marksPara.textIds[0], marksText)
        let marksSteps: [ArcaHostStepCommand] = [
            .setMark(textId: marksPara.textIds[0], startScalar: 0, endScalar: 4, key: "core.bold", value: .bool(true), boundary: .expanding),
            .setMark(textId: marksPara.textIds[0], startScalar: 5, endScalar: 11, key: "core.italic", value: .bool(true), boundary: .expanding),
            .setMark(textId: marksPara.textIds[0], startScalar: 12, endScalar: 17, key: "core.underline", value: .bool(true), boundary: .expanding),
            .setMark(textId: marksPara.textIds[0], startScalar: 18, endScalar: 24, key: "core.strikethrough", value: .bool(true), boundary: .expanding),
            .setMark(textId: marksPara.textIds[0], startScalar: 25, endScalar: 29, key: "core.code", value: .bool(true), boundary: .fixed),
            .setMark(textId: marksPara.textIds[0], startScalar: 30, endScalar: 33, key: "core.kbd", value: .bool(true), boundary: .fixed),
            .setMark(textId: marksPara.textIds[0], startScalar: 34, endScalar: 37, key: "core.subscript", value: .bool(true), boundary: .fixed),
            .setMark(textId: marksPara.textIds[0], startScalar: 38, endScalar: 41, key: "core.superscript", value: .bool(true), boundary: .fixed),
            .setMark(textId: marksPara.textIds[0], startScalar: 42, endScalar: 46, key: "core.highlight", value: .bool(true), boundary: .expanding),
            .setMark(textId: marksPara.textIds[0], startScalar: 47, endScalar: 52, key: "core.color", value: .text("#b91c1c"), boundary: .expanding),
            .setMark(textId: marksPara.textIds[0], startScalar: 53, endScalar: 55, key: "core.background-color", value: .text("#dbeafe"), boundary: .expanding),
            .setMark(textId: marksPara.textIds[0], startScalar: 56, endScalar: 60, key: "core.font-size", value: .text("18px"), boundary: .expanding),
            .setMark(textId: marksPara.textIds[0], startScalar: 61, endScalar: 66, key: "core.font-family", value: .text("Georgia, serif"), boundary: .expanding),
            .setMark(textId: marksPara.textIds[0], startScalar: 67, endScalar: marksLen, key: "core.link", value: .map([("url", .text("https://arca9.dev"))]), boundary: .fixed),
        ]
        _ = try await doc.transactHostCommand(
            undoable: false,
            command: try ArcaHostCommandCodec.encodeTransaction(marksSteps)
        )

        // Paragraph with ALL 4 inline atoms (core.mention, core.date, core.inline-equation, core.footnote-reference)
        let inlinesPara = try await createBlock(typeId: "core.paragraph")
        try await attachToRoot(inlinesPara.componentId)
        let inlinesTextId = inlinesPara.textIds[0]
        let p0 = "Reviewed by "
        let p1 = " on "
        let p2 = " proving "
        let p3 = " with parity note "
        let idxMention = UInt64(p0.unicodeScalars.count)
        let idxDate = idxMention + 1 + UInt64(p1.unicodeScalars.count)
        let idxEq = idxDate + 1 + UInt64(p2.unicodeScalars.count)
        let idxFn = idxEq + 1 + UInt64(p3.unicodeScalars.count)
        let inlineSteps: [ArcaHostStepCommand] = [
            .insertText(textId: inlinesTextId, scalarIndex: 0, text: p0),
            .insertInline(textId: inlinesTextId, scalarIndex: idxMention, kind: .mention, value: ArcaHostCommandCodec.mentionValue(ref: "user:ada", label: "Ada")),
            .insertText(textId: inlinesTextId, scalarIndex: idxMention + 1, text: p1),
            .insertInline(textId: inlinesTextId, scalarIndex: idxDate, kind: .date, value: ArcaHostCommandCodec.dateValue("2026-11-30")),
            .insertText(textId: inlinesTextId, scalarIndex: idxDate + 1, text: p2),
            .insertInline(textId: inlinesTextId, scalarIndex: idxEq, kind: .inlineEquation, value: ArcaHostCommandCodec.inlineEquationValue(tex: "H(A) = H(B)")),
            .insertText(textId: inlinesTextId, scalarIndex: idxEq + 1, text: p3),
            .insertInline(textId: inlinesTextId, scalarIndex: idxFn, kind: .footnoteReference, value: ArcaHostCommandCodec.footnoteReferenceValue(identifier: "parity")),
        ]
        for step in inlineSteps {
            _ = try await doc.transactHostStep(step, undoable: false)
        }

        // Flat Lists (L1-L3: bulleted, nested numbered, task checklist)
        let listsHeading = try await createBlock(typeId: "core.heading", fields: [("level", .int(2))])
        try await attachToRoot(listsHeading.componentId)
        try await insertSeedText(listsHeading.textIds[0], "Flat Lists & Containers")

        let bulletA = try await createBlock(
            typeId: "core.paragraph",
            fields: [("indent", .int(0)), ("list_style", .text("disc")), ("list_type", .text("bulleted"))]
        )
        try await attachToRoot(bulletA.componentId)
        try await insertSeedText(bulletA.textIds[0], "Zero main-thread FFI turns via dedicated Swift actor")

        let num1 = try await createBlock(
            typeId: "core.paragraph",
            fields: [("indent", .int(0)), ("list_id", .text("roadmap")), ("list_type", .text("numbered"))]
        )
        try await attachToRoot(num1.componentId)
        try await insertSeedText(num1.textIds[0], "Convergent causal DAG across embedded & thin clients")

        let num1a = try await createBlock(
            typeId: "core.paragraph",
            fields: [("indent", .int(1)), ("list_id", .text("roadmap")), ("list_style", .text("lower-alpha")), ("list_type", .text("numbered"))]
        )
        try await attachToRoot(num1a.componentId)
        try await insertSeedText(num1a.textIds[0], "Flat-list L1-L3 ordinals match the conformance oracle")

        let task1 = try await createBlock(
            typeId: "core.paragraph",
            fields: [("checked", .bool(false)), ("list_id", .text("checklist")), ("list_type", .text("task"))]
        )
        try await attachToRoot(task1.componentId)
        try await insertSeedText(task1.textIds[0], "Toggle this task live — syncs SetField over WebSocket relay")

        let task2 = try await createBlock(
            typeId: "core.paragraph",
            fields: [("checked", .bool(true)), ("list_id", .text("checklist")), ("list_type", .text("task"))]
        )
        try await attachToRoot(task2.componentId)
        try await insertSeedText(task2.textIds[0], "All 24 official definitions rendered with per-block isolation")

        // 4. core.blockquote
        let quote = try await createBlock(typeId: "core.blockquote")
        try await attachToRoot(quote.componentId)
        let quotePara = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: quotePara.componentId, target: .slot(parent: quote.componentId, slot: "content"), before: .start, after: .end),
            undoable: false
        )
        try await insertSeedText(quotePara.textIds[0], "Providers store bytes and identity records; the Arca-9 runtime owns collaborative document semantics.")

        // 5. core.callout
        let callout = try await createBlock(
            typeId: "core.callout",
            fields: [("background_color", .text("#ecfdf5")), ("icon", .text("✨")), ("variant", .text("tip"))]
        )
        try await attachToRoot(callout.componentId)
        let calloutPara = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: calloutPara.componentId, target: .slot(parent: callout.componentId, slot: "content"), before: .start, after: .end),
            undoable: false
        )
        try await insertSeedText(calloutPara.textIds[0], "Edit any text block in Replica A and watch Replica B update incrementally via patch-format-v1.")

        // 6. core.details (local-only open toggle via ArcaBlockLocalState)
        let details = try await createBlock(typeId: "core.details")
        try await attachToRoot(details.componentId)
        let detailsSummary = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: detailsSummary.componentId, target: .slot(parent: details.componentId, slot: "summary"), before: .start, after: .end),
            undoable: false
        )
        try await insertSeedText(detailsSummary.textIds[0], "Local-only disclosure toggle (ADR-0023: never mutates CRDT state)")
        let detailsContent = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: detailsContent.componentId, target: .slot(parent: details.componentId, slot: "content"), before: .start, after: .end),
            undoable: false
        )
        try await insertSeedText(detailsContent.textIds[0], "Expanding Replica A leaves Replica B collapsed because details.open lives exclusively in ArcaBlockLocalState.")
        localStateA.setDetailsOpen(true, for: details.componentId)

        // 7 & 8. core.column-group + core.column
        let colGroup = try await createBlock(typeId: "core.column-group")
        try await attachToRoot(colGroup.componentId)
        let colLeft = try await createBlock(typeId: "core.column", fields: [("width", .text("45%"))])
        let colRight = try await createBlock(typeId: "core.column", fields: [("width", .text("55%"))])
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: colLeft.componentId, target: .slot(parent: colGroup.componentId, slot: "columns"), before: .start, after: .end),
            undoable: false
        )
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: colRight.componentId, target: .slot(parent: colGroup.componentId, slot: "columns"), before: .component(colLeft.componentId), after: .end),
            undoable: false
        )
        let colLeftPara = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: colLeftPara.componentId, target: .slot(parent: colLeft.componentId, slot: "content"), before: .start, after: .end),
            undoable: false
        )
        try await insertSeedText(colLeftPara.textIds[0], "Left Column (45%): Embedded local-first Rust core.")
        let colRightPara = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: colRightPara.componentId, target: .slot(parent: colRight.componentId, slot: "content"), before: .start, after: .end),
            undoable: false
        )
        try await insertSeedText(colRightPara.textIds[0], "Right Column (55%): Unified ArcaBlockDataSource supports thin clients too.")

        // 9. core.code-block
        let codeBlock = try await createBlock(typeId: "core.code-block", fields: [("language", .text("swift"))])
        try await attachToRoot(codeBlock.componentId)
        try await insertSeedText(
            codeBlock.textIds[0],
            "registry.register(typeId: \"irrumpe.mention-card\", schemaVersion: 1) { ctx in\n    IrrumpeMentionCardBlockView(context: ctx)\n}"
        )

        // 10. core.equation
        let equation = try await createBlock(typeId: "core.equation")
        try await attachToRoot(equation.componentId)
        try await insertSeedText(equation.textIds[0], "\\forall \\pi \\in S_n,\\quad \\text{Hash}(R_A(\\pi)) = \\text{Hash}(R_B(\\pi))")

        // 11. core.horizontal-rule
        let hr = try await createBlock(typeId: "core.horizontal-rule")
        try await attachToRoot(hr.componentId)

        // Section: Media, Canvas & Structured Data
        let mediaHeading = try await createBlock(typeId: "core.heading", fields: [("level", .int(2))])
        try await attachToRoot(mediaHeading.componentId)
        try await insertSeedText(mediaHeading.textIds[0], "Media, Excalidraw Canvas & Structured Data")

        // 12..16. core.image, core.video, core.audio, core.file, core.media-embed
        let image = try await createBlock(
            typeId: "core.image",
            fields: [("align", .text("center")), ("url", .text("https://arca9.dev/assets/architecture.png")), ("width", .text("360"))]
        )
        try await attachToRoot(image.componentId)
        try await insertSeedText(image.textIds[0], "Figure 1 — Deterministic causal DAG architecture")

        let video = try await createBlock(
            typeId: "core.video",
            fields: [("align", .text("center")), ("provider", .text("vimeo")), ("url", .text("https://arca9.dev/media/sync-walkthrough.mp4")), ("width", .text("420"))]
        )
        try await attachToRoot(video.componentId)
        try await insertSeedText(video.textIds[0], "Native SwiftUI multi-block sync walkthrough")

        let audio = try await createBlock(
            typeId: "core.audio",
            fields: [("align", .text("left")), ("provider", .text("audio")), ("url", .text("https://arca9.dev/media/design-notes.mp3"))]
        )
        try await attachToRoot(audio.componentId)
        try await insertSeedText(audio.textIds[0], "Voice memo: ADR-0023 catalog parity")

        let file = try await createBlock(
            typeId: "core.file",
            fields: [("align", .text("left")), ("name", .text("Arca9-Native-ABI-1.2.pdf")), ("url", .text("https://arca9.dev/specs/abi-1.2.pdf"))]
        )
        try await attachToRoot(file.componentId)
        try await insertSeedText(file.textIds[0], "Normative ABI 1.2 contract specification")

        let embed = try await createBlock(
            typeId: "core.media-embed",
            fields: [("provider", .text("youtube")), ("source_kind", .text("iframe")), ("url", .text("https://arca9.dev/embed/protocol-inspector"))]
        )
        try await attachToRoot(embed.componentId)
        try await insertSeedText(embed.textIds[0], "Interactive protocol inspector embed")

        // 17. core.excalidraw
        let excalidraw = try await createBlock(
            typeId: "core.excalidraw",
            fields: [("app_state", .map([("viewBackgroundColor", .text("#f8fafc"))]))]
        )
        try await attachToRoot(excalidraw.componentId)
        let canvasElements: [(String, ArcaMarkValue)] = [
            ("el-client-a", .map([
                ("backgroundColor", .text("#dbeafe")),
                ("height", .int(54)),
                ("id", .text("el-client-a")),
                ("index", .text("a0")),
                ("strokeColor", .text("#2563eb")),
                ("type", .text("rectangle")),
                ("width", .int(110)),
                ("x", .int(14)),
                ("y", .int(20)),
            ])),
            ("el-relay", .map([
                ("backgroundColor", .text("#dcfce7")),
                ("height", .int(54)),
                ("id", .text("el-relay")),
                ("index", .text("a1")),
                ("strokeColor", .text("#15803d")),
                ("type", .text("ellipse")),
                ("width", .int(92)),
                ("x", .int(164)),
                ("y", .int(20)),
            ])),
            ("el-client-b", .map([
                ("backgroundColor", .text("#f3e8ff")),
                ("height", .int(54)),
                ("id", .text("el-client-b")),
                ("index", .text("a2")),
                ("strokeColor", .text("#7e22ce")),
                ("type", .text("diamond")),
                ("width", .int(88)),
                ("x", .int(292)),
                ("y", .int(20)),
            ])),
            ("el-arrow-1", .map([
                ("height", .int(10)),
                ("id", .text("el-arrow-1")),
                ("index", .text("a3")),
                ("points", .array([.array([.int(0), .int(0)]), .array([.int(34), .int(0)])])),
                ("strokeColor", .text("#0f172a")),
                ("type", .text("arrow")),
                ("width", .int(34)),
                ("x", .int(126)),
                ("y", .int(47)),
            ])),
            ("el-arrow-2", .map([
                ("height", .int(10)),
                ("id", .text("el-arrow-2")),
                ("index", .text("a4")),
                ("points", .array([.array([.int(0), .int(0)]), .array([.int(30), .int(0)])])),
                ("strokeColor", .text("#0f172a")),
                ("type", .text("arrow")),
                ("width", .int(30)),
                ("x", .int(258)),
                ("y", .int(47)),
            ])),
            ("el-label", .map([
                ("fontSize", .int(14)),
                ("height", .int(20)),
                ("id", .text("el-label")),
                ("index", .text("a5")),
                ("strokeColor", .text("#334155")),
                ("text", .text("Replica A  ->  Relay  ->  Replica B")),
                ("type", .text("text")),
                ("width", .int(260)),
                ("x", .int(54)),
                ("y", .int(92)),
            ])),
            ("el-sketch", .map([
                ("height", .int(24)),
                ("id", .text("el-sketch")),
                ("index", .text("a6")),
                ("points", .array([.array([.int(0), .int(8)]), .array([.int(24), .int(0)]), .array([.int(52), .int(14)]), .array([.int(84), .int(4)])])),
                ("strokeColor", .text("#ea580c")),
                ("type", .text("freedraw")),
                ("width", .int(84)),
                ("x", .int(148)),
                ("y", .int(116)),
            ])),
        ]
        for (key, value) in canvasElements {
            _ = try await doc.transactHostStep(
                .setField(componentId: excalidraw.componentId, field: "elements", key: key, value: .set(value)),
                undoable: false
            )
        }

        // 18, 19, 20. core.table + core.table-column + core.table-row (M1-M3 spanned table)
        let table = try await createBlock(typeId: "core.table", fields: [("margin_left", .text("4"))])
        try await attachToRoot(table.componentId)
        let tc1 = try await createBlock(typeId: "core.table-column", fields: [("width", .text("130"))])
        let tc2 = try await createBlock(typeId: "core.table-column", fields: [("width", .text("140"))])
        let tc3 = try await createBlock(typeId: "core.table-column", fields: [("width", .text("120"))])
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: tc1.componentId, target: .slot(parent: table.componentId, slot: "columns"), before: .start, after: .end), undoable: false)
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: tc2.componentId, target: .slot(parent: table.componentId, slot: "columns"), before: .component(tc1.componentId), after: .end), undoable: false)
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: tc3.componentId, target: .slot(parent: table.componentId, slot: "columns"), before: .component(tc2.componentId), after: .end), undoable: false)

        let tr1 = try await createBlock(typeId: "core.table-row", fields: [("height", .text("36"))])
        let tr2 = try await createBlock(typeId: "core.table-row", fields: [("height", .text("36"))])
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: tr1.componentId, target: .slot(parent: table.componentId, slot: "rows"), before: .start, after: .end), undoable: false)
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: tr2.componentId, target: .slot(parent: table.componentId, slot: "rows"), before: .component(tr1.componentId), after: .end), undoable: false)

        _ = try await doc.transactHostStep(
            .setField(
                componentId: tr1.componentId,
                field: "cell_attributes",
                key: tc1.componentId.hex,
                value: .set(.map([
                    ("background", .text("#eef2ff")),
                    ("col_span", .int(2)),
                    ("header", .bool(true)),
                    ("row_span", .int(2)),
                ]))
            ),
            undoable: false
        )
        _ = try await doc.transactHostStep(
            .setField(
                componentId: tr1.componentId,
                field: "cell_attributes",
                key: tc3.componentId.hex,
                value: .set(.map([("header", .bool(true))]))
            ),
            undoable: false
        )

        let cellMerged = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: cellMerged.componentId, target: .slot(parent: tr1.componentId, slot: "cell:\(tc1.componentId.hex)"), before: .start, after: .end), undoable: false)
        try await insertSeedText(cellMerged.textIds[0], "Merged 2×2 Header (M1-M3)")

        let cellR1C3 = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: cellR1C3.componentId, target: .slot(parent: tr1.componentId, slot: "cell:\(tc3.componentId.hex)"), before: .start, after: .end), undoable: false)
        try await insertSeedText(cellR1C3.textIds[0], "Parity")

        let cellR2C3 = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: cellR2C3.componentId, target: .slot(parent: tr2.componentId, slot: "cell:\(tc3.componentId.hex)"), before: .start, after: .end), undoable: false)
        try await insertSeedText(cellR2C3.textIds[0], "100%")

        // 21, 22, 23. core.dataset + core.table-view + core.chart-view
        let dsOutcome = try await doc.transact(
            undoable: false,
            commands: [
                .createDataset(fields: [
                    ArcaDatasetFieldSpec(fieldId: "milestone", fieldType: .text),
                    ArcaDatasetFieldSpec(fieldId: "blocks", fieldType: .int),
                ])
            ]
        )
        guard let datasetId = dsOutcome.created.first(where: { $0.kind == .component })?.id else {
            throw ArcaError.conformanceFailure("Expected created dataset component id")
        }
        try await attachToRoot(datasetId)
        _ = try await doc.transact(
            undoable: false,
            commands: [
                .setDatasetCell(datasetId: datasetId, rowId: "r1", fieldId: "milestone", value: .text("Text")),
                .setDatasetCell(datasetId: datasetId, rowId: "r1", fieldId: "blocks", value: .int(7)),
                .setDatasetCell(datasetId: datasetId, rowId: "r2", fieldId: "milestone", value: .text("Containers")),
                .setDatasetCell(datasetId: datasetId, rowId: "r2", fieldId: "blocks", value: .int(5)),
                .setDatasetCell(datasetId: datasetId, rowId: "r3", fieldId: "milestone", value: .text("Media")),
                .setDatasetCell(datasetId: datasetId, rowId: "r3", fieldId: "blocks", value: .int(6)),
                .setDatasetCell(datasetId: datasetId, rowId: "r4", fieldId: "milestone", value: .text("Data")),
                .setDatasetCell(datasetId: datasetId, rowId: "r4", fieldId: "blocks", value: .int(6)),
            ]
        )

        let tvOutcome = try await doc.transact(undoable: false, commands: [.createTableView(datasetId: datasetId)])
        guard let tableViewId = tvOutcome.created.first(where: { $0.kind == .component })?.id else {
            throw ArcaError.conformanceFailure("Expected created table-view component id")
        }
        try await attachToRoot(tableViewId)

        let cvOutcome = try await doc.transact(
            undoable: false,
            commands: [.createChartView(datasetId: datasetId, labelField: "milestone", valueField: "blocks")]
        )
        guard let chartViewId = cvOutcome.created.first(where: { $0.kind == .component })?.id else {
            throw ArcaError.conformanceFailure("Expected created chart-view component id")
        }
        try await attachToRoot(chartViewId)

        // Section: Custom 131 App-Defined Blocks
        let customHeading = try await createBlock(typeId: "core.heading", fields: [("level", .int(2))])
        try await attachToRoot(customHeading.componentId)
        try await insertSeedText(customHeading.textIds[0], "App-Defined Custom 131 Blocks")

        let galleryBlock = try await createBlock(
            typeId: "irrumpe.gallery",
            fields: [
                ("items", .array([
                    .map([
                        ("accent", .text("#2563eb")),
                        ("caption", .text("Per-block @Observable Isolation")),
                        ("subtitle", .text("Zero sibling invalidations")),
                        ("symbol", .text("square.grid.2x2.fill")),
                    ]),
                    .map([
                        ("accent", .text("#059669")),
                        ("caption", .text("Off-Main-Thread FFI Actor")),
                        ("subtitle", .text("mainThreadTurnCount == 0")),
                        ("symbol", .text("cpu.fill")),
                    ]),
                    .map([
                        ("accent", .text("#7c3aed")),
                        ("caption", .text("Custom 131 Extensibility")),
                        ("subtitle", .text("Zero runtime enums")),
                        ("symbol", .text("puzzlepiece.extension.fill")),
                    ]),
                ])),
                ("layout", .text("grid")),
                ("title", .text("Irrumpe Studio Visual Gallery")),
            ]
        )
        try await attachToRoot(galleryBlock.componentId)

        let mentionCardBlock = try await createBlock(
            typeId: "irrumpe.mention-card",
            fields: [
                ("kind", .text("ADR-0023")),
                ("ref", .text("adrs/0023-block-catalog-and-data-model-parity.md")),
                ("subtitle", .text("24 official definitions + custom 131 registry extensibility without protocol changes.")),
                ("title", .text("Block Catalog & Data Model Parity")),
            ]
        )
        try await attachToRoot(mentionCardBlock.componentId)

        // 24. core.footnote-definition
        let footnote = try await createBlock(
            typeId: "core.footnote-definition",
            fields: [("identifier", .text("parity"))]
        )
        try await attachToRoot(footnote.componentId)
        let footnoteBody = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: footnoteBody.componentId, target: .slot(parent: footnote.componentId, slot: "content"), before: .start, after: .end),
            undoable: false
        )
        try await insertSeedText(footnoteBody.textIds[0], "Verified across all 49 families in catalog-parity-v1-goldens.json on macOS 26 and iOS 26 Simulator.")
    }

    // MARK: - Canonical Custom 131 Manifests

    private static func makeGalleryManifest() -> ArcaMarkValue {
        let itemRecordSchema: ArcaMarkValue = .map([
            ("fields", .map([
                ("accent", .map([("optional", .bool(false)), ("schema", .map([("max_bytes", .int(32)), ("type", .text("text"))]))])),
                ("caption", .map([("optional", .bool(false)), ("schema", .map([("max_bytes", .int(256)), ("type", .text("text"))]))])),
                ("subtitle", .map([("optional", .bool(true)), ("schema", .map([("max_bytes", .int(128)), ("type", .text("text"))]))])),
                ("symbol", .map([("optional", .bool(false)), ("schema", .map([("max_bytes", .int(64)), ("type", .text("text"))]))])),
            ])),
            ("type", .text("record")),
        ])
        return makeCustom131Manifest(
            typeId: "irrumpe.gallery",
            schemaVersion: 1,
            fields: [
                ("items", .map([
                    ("immutable", .bool(false)),
                    ("kind", .text("profile_state")),
                    ("required", .bool(false)),
                    ("state_class", .text("replicated")),
                    ("value_schema", .map([
                        ("items", itemRecordSchema),
                        ("max_items", .int(24)),
                        ("type", .text("array")),
                    ])),
                ])),
                ("layout", .map([
                    ("immutable", .bool(false)),
                    ("kind", .text("profile_state")),
                    ("required", .bool(false)),
                    ("state_class", .text("replicated")),
                    ("value_schema", .map([("max_bytes", .int(32)), ("type", .text("text"))])),
                ])),
                ("title", .map([
                    ("immutable", .bool(false)),
                    ("kind", .text("profile_state")),
                    ("required", .bool(false)),
                    ("state_class", .text("replicated")),
                    ("value_schema", .map([("max_bytes", .int(160)), ("type", .text("text"))])),
                ])),
            ]
        )
    }

    private static func makeMentionCardManifest() -> ArcaMarkValue {
        let textField: (Int64) -> ArcaMarkValue = { maxBytes in
            .map([
                ("immutable", .bool(false)),
                ("kind", .text("profile_state")),
                ("required", .bool(false)),
                ("state_class", .text("replicated")),
                ("value_schema", .map([("max_bytes", .int(maxBytes)), ("type", .text("text"))])),
            ])
        }
        return makeCustom131Manifest(
            typeId: "irrumpe.mention-card",
            schemaVersion: 1,
            fields: [
                ("kind", textField(32)),
                ("ref", textField(160)),
                ("subtitle", textField(256)),
                ("title", textField(160)),
            ]
        )
    }

    private static func makeCustom131Manifest(
        typeId: String,
        schemaVersion: UInt32,
        fields: [(String, ArcaMarkValue)]
    ) -> ArcaMarkValue {
        let cmd: (String, String) -> ArcaMarkValue = { name, runtimeCommand in
            .map([
                ("atomic", .bool(true)),
                ("name", .text(name)),
                ("runtime_command", .text(runtimeCommand)),
            ])
        }
        let commands: [ArcaMarkValue] = [
            cmd("create", "CreateComponent"),
            cmd("attach", "AttachComponent"),
            cmd("move", "MoveComponent"),
            cmd("detach", "DetachComponent"),
            cmd("tombstone", "TombstoneComponent"),
            cmd("restore", "RestoreComponent"),
            cmd("set_field", "SetField"),
        ]
        let manifest: ArcaMarkValue = .map([
            ("anchors", .array([])),
            ("capabilities", .array([.text("core.container")])),
            ("commands", .array(commands)),
            ("fields", .map(fields)),
            ("manifest_format", .int(1)),
            ("migration_policy", .text("explicit_only")),
            ("schema_version", .int(Int64(schemaVersion))),
            ("slots", .map([])),
            ("state_profile", .text("core.generic.v1")),
            ("type_id", .text(typeId)),
        ])
        return .rawCanonicalCbor(ArcaCborCodec.encodeMarkValue(manifest))
    }
}

// MARK: - App-Defined Custom 131 SwiftUI Renderers

@MainActor
private struct IrrumpeGalleryBlockView: View {
    let context: ArcaBlockRenderContext

    private struct GalleryItem: Identifiable {
        let id: Int
        let caption: String
        let subtitle: String
        let symbol: String
        let accent: Color
    }

    private var title: String {
        context.block.stringField("title") ?? "Gallery"
    }

    private var items: [GalleryItem] {
        guard case .array(let rawItems) = context.block.fieldValue("items") else {
            return []
        }
        return rawItems.enumerated().compactMap { idx, entry in
            guard case .map(let pairs) = entry else { return nil }
            let dict = Dictionary(pairs, uniquingKeysWith: { _, last in last })
            let caption: String = if case .text(let t) = dict["caption"] { t } else { "Item \(idx + 1)" }
            let subtitle: String = if case .text(let t) = dict["subtitle"] { t } else { "" }
            let symbol: String = if case .text(let t) = dict["symbol"] { t } else { "photo.fill" }
            let accentHex: String = if case .text(let t) = dict["accent"] { t } else { "#2563eb" }
            return GalleryItem(
                id: idx,
                caption: caption,
                subtitle: subtitle,
                symbol: symbol,
                accent: Color(demoHex: accentHex) ?? .accentColor
            )
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Label(title, systemImage: "photo.on.rectangle.angled")
                    .font(.headline)
                Spacer()
                Text("irrumpe.gallery@1")
                    .font(.system(.caption2, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(.quaternary, in: Capsule())
            }

            let columnCount = min(max(items.count, 1), 3)
            let gridColumns = Array(
                repeating: GridItem(.flexible(minimum: 150), spacing: 10, alignment: .top),
                count: columnCount
            )
            LazyVGrid(columns: gridColumns, alignment: .leading, spacing: 10) {
                ForEach(items) { item in
                    VStack(alignment: .leading, spacing: 6) {
                        ZStack {
                            RoundedRectangle(cornerRadius: 8)
                                .fill(
                                    LinearGradient(
                                        colors: [item.accent.opacity(0.22), item.accent.opacity(0.08)],
                                        startPoint: .topLeading,
                                        endPoint: .bottomTrailing
                                    )
                                )
                                .frame(height: 68)
                            Image(systemName: item.symbol)
                                .font(.title2.weight(.semibold))
                                .foregroundStyle(item.accent)
                        }
                        Text(item.caption)
                            .font(.caption.weight(.semibold))
                            .lineLimit(2)
                            .fixedSize(horizontal: false, vertical: true)
                        if !item.subtitle.isEmpty {
                            Text(item.subtitle)
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    .background(.background, in: RoundedRectangle(cornerRadius: 10))
                    .overlay(
                        RoundedRectangle(cornerRadius: 10)
                            .strokeBorder(item.accent.opacity(0.25), lineWidth: 1)
                    )
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12))
        .overlay(
            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(Color.secondary.opacity(0.2), lineWidth: 1)
        )
    }
}

@MainActor
private struct IrrumpeMentionCardBlockView: View {
    let context: ArcaBlockRenderContext

    private var kind: String {
        context.block.stringField("kind") ?? "REFERENCE"
    }

    private var title: String {
        context.block.stringField("title") ?? "Untitled Reference"
    }

    private var subtitle: String {
        context.block.stringField("subtitle") ?? ""
    }

    private var ref: String? {
        context.block.stringField("ref")
    }

    var body: some View {
        Button {
            context.actions.onActivateMention?(ref ?? title, title)
        } label: {
            HStack(alignment: .center, spacing: 12) {
                RoundedRectangle(cornerRadius: 8)
                    .fill(Color.indigo.opacity(0.16))
                    .frame(width: 40, height: 40)
                    .overlay(
                        Image(systemName: "link.badge.plus")
                            .font(.body.weight(.semibold))
                            .foregroundStyle(.indigo)
                    )

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(kind.uppercased())
                            .font(.system(.caption2, design: .monospaced).weight(.bold))
                            .foregroundStyle(.indigo)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(Color.indigo.opacity(0.12), in: Capsule())

                        Text("irrumpe.mention-card@1")
                            .font(.system(.caption2, design: .monospaced))
                            .foregroundStyle(.secondary)
                    }
                    Text(title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                    if !subtitle.isEmpty {
                        Text(subtitle)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    }
                }

                Spacer()

                Image(systemName: "arrow.up.right.circle.fill")
                    .font(.title3)
                    .foregroundStyle(.indigo.opacity(0.85))
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.background, in: RoundedRectangle(cornerRadius: 10))
            .overlay(
                RoundedRectangle(cornerRadius: 10)
                    .strokeBorder(Color.indigo.opacity(0.32), lineWidth: 1)
            )
        }
        .buttonStyle(.plain)
    }
}

private extension Color {
    init?(demoHex: String) {
        let trimmed = demoHex.trimmingCharacters(in: .whitespacesAndNewlines)
        let hex = trimmed.hasPrefix("#") ? String(trimmed.dropFirst()) : trimmed
        guard hex.count == 6, let value = UInt64(hex, radix: 16) else {
            return nil
        }
        let r = Double((value >> 16) & 0xFF) / 255.0
        let g = Double((value >> 8) & 0xFF) / 255.0
        let b = Double(value & 0xFF) / 255.0
        self.init(red: r, green: g, blue: b)
    }
}
