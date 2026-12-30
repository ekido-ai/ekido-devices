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
    let title: String
    let busy: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Group { if busy { ProgressView() } else { Text(title).fontWeight(.medium) } }
                .frame(maxWidth: .infinity, minHeight: 32)
        }
        .buttonStyle(.borderedProminent)
        .tint(Color.saffron)
        .foregroundStyle(Color.ink)
        .disabled(busy)
    }
}

/// Who is signed in.
@MainActor @Observable
final class Account {
    let platform = Platform()
    private(set) var signedIn = false
    private(set) var person: Person?
    var teamId: String?

    var team: Team? { person?.orgs.first { $0.id == teamId } ?? person?.orgs.first }

    init() {
        // The Keychain outlives the app: someone who deleted it and installed it again starts signed out.
        if !UserDefaults.standard.bool(forKey: "installed") {
            Keychain.forgetAll()
            UserDefaults.standard.set(true, forKey: "installed")
        }
        signedIn = platform.session != nil
    }

    func refresh() async throws {
        do { person = try await platform.me() } catch { failed(error); throw error }
    }

    func signIn(email: String, code: String) async throws {
        person = try await platform.signIn(email: email, code: code)
        signedIn = true
    }

    /// Shows the sign-in again once the server says the session is over.
    func failed(_ error: Error) {
        if (error as? Trouble)?.status == 401 && platform.session == nil { forget() }
    }

    func signOut() async {
        await platform.signOut()  // without a connection the iPhone still forgets the session
        forget()
    }

    private func forget() {
        Keychain.forgetAll()
        person = nil
        teamId = nil
        signedIn = false
    }
}
