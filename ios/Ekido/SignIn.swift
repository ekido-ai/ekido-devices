import SwiftUI

/// Email in, six digits out, and the digits typed here.
struct SignIn: View {
    @Environment(Account.self) private var account
    @State private var email = ""
    @State private var code = ""
    @State private var sent = false
    @State private var busy = false
    @State private var problem: String?

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    if sent {
                        TextField("Six digits", text: $code)
                            .keyboardType(.numberPad)
                            .textContentType(.oneTimeCode)
                            .font(.title.monospacedDigit())
                            .onChange(of: code) {
                                let digits = String(code.filter { $0.isASCII && $0.isNumber }.prefix(6))
                                if digits != code { code = digits } else if digits.count == 6 { verify() }
                            }
                    } else {
                        TextField("you@company.com", text: $email)
                            .keyboardType(.emailAddress)
                            .textContentType(.emailAddress)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .onSubmit(send)
                    }
                } header: {
                    Text(sent ? "We sent six digits to \(email)" : "Your email")
                } footer: {
                    if let problem { Text(problem).foregroundStyle(.red) }
                }
                Section {
                    if sent {
                        BigButton(title: "Sign in", busy: busy, action: verify)
                        Button("Send again", action: send).disabled(busy)
                        Button("Use another email") { sent = false; code = ""; problem = nil }.disabled(busy)
                    } else {
                        BigButton(title: "Send me the code", busy: busy, action: send)
                    }
                }
            }
            .navigationTitle("Sign in to Ekido")
        }
    }

    private func send() {
        email = email.trimmingCharacters(in: .whitespacesAndNewlines)
        guard email.wholeMatch(of: /[^@\s]{1,64}@[^@\s]{1,253}\.[^@\s]{2,}/) != nil else { problem = "That doesn't look like an email address."; return }
        run {
            try await account.platform.sendCode(to: email)
            sent = true
            code = ""
        }
    }

    private func verify() {
        guard code.count == 6 else { problem = "Type all six digits."; return }
        run {
            do { try await account.signIn(email: email, code: code) } catch {
                code = ""
                throw error
            }
        }
    }

    private func run(_ work: @escaping () async throws -> Void) {
        guard !busy else { return }
        busy = true
        problem = nil
        Task {
            do { try await work() } catch { problem = error.localizedDescription }
            busy = false
        }
    }
}
