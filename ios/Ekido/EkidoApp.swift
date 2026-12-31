import SwiftUI

@main
struct EkidoApp: App {
    @State private var account = Account()

    var body: some Scene {
        WindowGroup {
            Group {
                if account.signedIn { Home() } else { SignIn() }
            }
            .environment(account)
            .tint(Color.saffronText)
            .onAppear(perform: account.start)
        }
    }
}

extension Color {
    static let saffron = Color(red: 254 / 255, green: 80 / 255, blue: 0)
    static let ink = Color(red: 19 / 255, green: 30 / 255, blue: 41 / 255)
    /// Saffron that can be read as text, on white and on ink.
    static let saffronText = Color(UIColor { $0.userInterfaceStyle == .dark ? UIColor(red: 1, green: 122 / 255, blue: 61 / 255, alpha: 1) : UIColor(red: 184 / 255, green: 58 / 255, blue: 0, alpha: 1) })
}

/// The main button of a screen: saffron with ink on it, since white would be too weak to read.
struct BigButton: View {
    let title: LocalizedStringKey
    let busy: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title).fontWeight(.medium).opacity(busy ? 0 : 1)
                .overlay { if busy { ProgressView() } }
                .frame(maxWidth: .infinity, minHeight: 32)
        }
        .buttonStyle(.borderedProminent)
        .tint(Color.saffron)
        .foregroundStyle(Color.ink)
        .disabled(busy)
        .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
        .accessibilityLabel(Text(title))
        .accessibilityValue(busy ? Text("Working") : Text(verbatim: ""))
    }
}

/// Who is signed in.
@MainActor @Observable
final class Account {
    let platform: Platform
    private(set) var signedIn = false
    private(set) var person: Person?
    var teamId: String?
    /// Questions that wait for their answer.
    private var open: Set<Task<String, Error>> = []

    var team: Team? { person?.orgs.first { $0.id == teamId } ?? person?.orgs.first }

    init(platform: Platform = Platform()) { self.platform = platform }

    /// Not in `init`: iOS can prepare an app while the iPhone is locked, and the Keychain can't be read then.
    func start() {
        // The Keychain outlives the app: someone who deleted it and installed it again starts signed out.
        if !UserDefaults.standard.bool(forKey: "installed") {
            guard (try? Keychain.forgetAll()) != nil else { return }
            UserDefaults.standard.set(true, forKey: "installed")
        }
        signedIn = platform.session != nil
    }

    func refresh() async throws {
        let session = platform.session
        do {
            let me = try await platform.me()
            guard session == platform.session else { throw CancellationError() }
            person = me
            // Somebody who is no longer an owner or admin doesn't keep the team's key either.
            for team in me.orgs where !team.manages { ["test", "live"].forEach { try? Keychain.remove(keyName(team, $0)) } }
        } catch { failed(error); throw error }
    }

    /// With the digits sent to `email`, or with a link. A link for somebody else than the person who typed `email` here is refused.
    func signIn(email: String, code: SignInCode) async throws {
        let (who, session) = try await platform.signIn(email: email, code: code)
        do {
            guard let theirs = who.email, theirs.caseInsensitiveCompare(email) == .orderedSame else {
                throw Trouble(status: 0, code: "OTHER_EMAIL", message: String(localized: "This link is for \(who.email ?? "?"), not for \(email)."))
            }
            try platform.keep(session)
        } catch {
            Task { await platform.end(session) }  // nobody here can use it
            throw error
        }
        person = who
        signedIn = true
    }

    /// Asks a finished model, with a key that can do only that. The key is made once for the team and kept on this iPhone. Signing out stops it.
    func ask(_ model: Job, _ question: String) async throws -> String {
        let work = Task { try await answer(of: model, to: question) }
        open.insert(work)
        defer { open.remove(work) }
        return try await work.value
    }

    private func answer(of model: Job, to question: String) async throws -> String {
        guard let team, team.manages else { throw CancellationError() }
        let session = platform.session, mode = model.servingKey ?? "test", name = keyName(team, mode)
        /// A key must not be saved or used for somebody else, or for another team.
        func stillHere() throws {
            guard session == platform.session, self.team?.id == team.id, !Task.isCancelled else { throw CancellationError() }
        }
        do {
            var key = Keychain.read(name)
            if key == nil {
                key = try await platform.createKey(team: team.id, mode: mode)
                try stillHere()
                try Keychain.write(name, key!)
            }
            let answer = try await platform.ask(model: model.id, prompt: modelPrompt(task: model.recipeId, value: question), key: key!)
            try stillHere()
            return answer
        } catch let trouble as Trouble {
            if trouble.code == "INVALID_KEY" { try? Keychain.remove(name) }  // revoked: the next try makes a new one
            throw trouble
        }
    }

    func hasKey(for model: Job) -> Bool { team.flatMap { Keychain.read(keyName($0, model.servingKey ?? "test")) } != nil }

    private func keyName(_ team: Team, _ mode: String) -> String { "key.\(team.id).\(mode)" }

    /// Only after the server deleted it. When it refuses, it says why, and nothing changes.
    func deleteAccount() async throws {
        do { try await platform.deleteAccount() } catch { failed(error); throw error }
        try forget()
    }

    /// Shows the sign-in again once the server says the session is over.
    func failed(_ error: Error) {
        if (error as? Trouble)?.status == 401 && platform.session == nil { try? forget() }
    }

    /// At once, also without a connection. The server hears it afterwards, also when this iPhone couldn't remove the session: then it is worth
    /// nothing any more.
    func signOut() throws {
        let session = platform.session
        defer { if let session { Task { await platform.end(session) } } }
        try forget()
    }

    /// Only says signed out when nothing is stored any more.
    private func forget() throws {
        open.forEach { $0.cancel() }
        try Keychain.forgetAll()
        person = nil
        teamId = nil
        signedIn = false
    }
}
