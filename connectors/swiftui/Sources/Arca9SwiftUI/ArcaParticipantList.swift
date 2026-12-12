import SwiftUI

extension EnvironmentValues {
    @Entry var arcaPresenceSession: ArcaPresenceSession?
}

public extension View {
    /// Apply once to a document or standalone editor. Pass manageLifecycle: false when
    /// the host owns start/stop, for example when displaying several views of one session.
    func arcaPresence(_ session: ArcaPresenceSession, manageLifecycle: Bool = true) -> some View {
        environment(\.arcaPresenceSession, session)
            .modifier(ArcaPresenceLifecycle(session: session, managed: manageLifecycle))
    }
}

private struct ArcaPresenceLifecycle: ViewModifier {
    let session: ArcaPresenceSession
    let managed: Bool
    @Environment(\.scenePhase) private var phase
    @State private var running: ArcaPresenceSession?

    func body(content: Content) -> some View {
        content
            .onChange(of: managed && phase != .background ? ObjectIdentifier(session) : nil, initial: true) {
                _, key in
                bind(key == nil ? nil : session)
            }
            .onAppear { if managed && phase != .background { bind(session) } }
            .onDisappear { bind(nil) }
    }

    private func bind(_ next: ArcaPresenceSession?) {
        guard next !== running else { return }
        if let previous = running {
            Task { @MainActor in
                if running !== previous { await previous.stop() }
            }
        }
        running = next
        next?.start()
    }
}

/// Remote participants, keyed by relay session. The optional callback lets a host
/// scroll a lazy block into view, including when the followed peer changes texts.
public struct ArcaParticipantList: View {
    public let session: ArcaPresenceSession
    private let onFollow: (@MainActor (ArcaParticipant?) -> Void)?

    public init(session: ArcaPresenceSession, onFollow: (@MainActor (ArcaParticipant?) -> Void)? = nil) {
        self.session = session
        self.onFollow = onFollow
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(session.participants) { peer in
                let following = peer.id == session.following
                Button {
                    session.follow(following ? nil : peer.id)
                } label: {
                    HStack {
                        Image(systemName: peer.identity.kind == .agent ? "cpu" : "person.fill")
                            .foregroundStyle(ArcaRichTextAttributes.parseSwiftUIColor(peer.identity.color) ?? .primary)
                            .accessibilityLabel(peer.identity.kind == .agent ? "Agent" : "Person")
                        Text(verbatim: peer.identity.name)
                            .lineLimit(1)
                        if peer.isIdle { Text("Idle").font(.caption).foregroundStyle(.secondary) }
                        Spacer()
                        Image(systemName: following ? "scope" : "location")
                            .foregroundStyle(following ? Color.accentColor : .secondary)
                    }
                    .padding(.vertical, 4)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint(following ? "Stop following" : "Follow selection")
                .accessibilityAddTraits(following ? .isSelected : [])
                .help(following ? "Stop following" : "Follow selection")
            }
        }
        .onChange(of: session.followedParticipant, initial: true) { _, peer in onFollow?(peer) }
    }
}
