import Arca9SwiftUI
import SwiftUI

/// One pair per studio, bound to the same two transports that carry document edits.
/// Each mounted editor owns its presence lifetime through arcaPresence(_:).
@MainActor
struct StudioPresence {
    let alice: ArcaPresenceSession
    let bob: ArcaPresenceSession

    init(sessionA: ArcaRelaySyncSession, sessionB: ArcaRelaySyncSession) throws {
        alice = ArcaPresenceSession(
            relay: sessionA, identity: try ArcaPresenceIdentity(name: "Alice", color: "#2563EB")
        )
        bob = ArcaPresenceSession(
            relay: sessionB, identity: try ArcaPresenceIdentity(name: "Bob", color: "#9333EA")
        )
    }

    func stop() async {
        await alice.stop()
        await bob.stop()
    }
}

struct StudioParticipantsButton: View {
    let session: ArcaPresenceSession
    @State private var showingParticipants = false

    var body: some View {
        let count = session.participants.count
        let following = session.followedParticipant
        Button {
            showingParticipants.toggle()
        } label: {
            Label(String(count), systemImage: following == nil ? "person.2" : "scope")
                .font(.caption.monospacedDigit())
                .foregroundStyle(following == nil ? Color.secondary : Color.accentColor)
                .frame(minWidth: 32, minHeight: 18)
        }
        .buttonStyle(.borderless)
        .fixedSize()
        .accessibilityLabel("Participants")
        .accessibilityValue(following.map { "Following \($0.identity.name)" } ?? "\(count) other participants")
        .help(following.map { "Following \($0.identity.name)" } ?? "Show participants and follow a selection")
        .popover(isPresented: $showingParticipants) {
            VStack(alignment: .leading, spacing: 8) {
                Text("Participants").font(.headline)
                if count == 0 {
                    Text(session.sessionId == nil ? "Offline" : "No other participants")
                        .foregroundStyle(.secondary)
                } else {
                    ArcaParticipantList(session: session)
                    Text(following == nil ? "Select a participant to follow." : "Select again to stop following.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            .frame(width: 224, alignment: .leading)
            .padding(14)
        }
    }
}
