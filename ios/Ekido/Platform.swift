import Foundation

// The account's calls: docs/api/v1.yaml in ekido-core. The same calls as the Android app's Platform.kt.

struct Team: Decodable, Identifiable, Equatable {
    let orgId: String
    let name: String
    let role: String
    var id: String { orgId }
    var manages: Bool { role != "member" }
}

struct Person: Decodable {
    let email: String?
    let orgs: [Team]
}

struct Job: Decodable, Identifiable, Hashable {
    struct Quality: Decodable, Hashable { let floor: Double?; let score: Double?; let passed: Bool? }
    struct Progress: Decodable, Hashable { let done: Int?; let total: Int? }
    struct Timing: Decodable, Hashable { let waitingForDevice: Bool?; let checkProgress: Progress? }

    let jobId: String?
    let modelId: String?
    let recipeId: String?
    let recipeTitle: String?
    let stage: String
    let stepsDone: Int?
    let totalSteps: Int?
    let quality: Quality?
    let timing: Timing?
    let modelReady: Bool?
    let serving: String?
    let servingKey: String?

    var id: String { jobId ?? modelId ?? "" }
    var title: String { translated("task.\(recipeId ?? "")", recipeTitle ?? String(localized: "Model")) }
    var running: Bool { ["starting", "training", "checking"].contains(stage) }
    var ready: Bool { modelReady == true && quality?.passed != false && stage != "refunded" && stage != "cancelled" }
    private var waiting: Bool { timing?.waitingForDevice == true }

    var stageName: String {
        switch stage {
        case "starting": waiting ? String(localized: "Waiting for a device") : String(localized: "Starting")
        case "training": String(localized: "Training")
        case "checking": String(localized: "Checking")
        case "passed": String(localized: "Ready")
        case "refunded": String(localized: "Refunded")
        case "cancelled": String(localized: "Cancelled")
        default: stage.capitalized
        }
    }

    /// What that means for the person whose job it is.
    var explanation: String? {
        switch stage {
        case "starting": waiting
            ? String(localized: "Waiting for a device to join. Your money is safe: if nothing starts in time, it is refunded.")
            : String(localized: "Finding a device to train on.")
        case "training": String(localized: "Training on your examples. You can close the app; the work goes on.")
        case "checking": String(localized: "Separate checkers are testing it on examples it never saw.")
        case "passed": String(localized: "It passed its quality bar.")
        case "refunded": quality?.score == nil
            ? String(localized: "It couldn't be finished, so you get everything back.")
            : String(localized: "It missed its quality bar, so you get everything back.")
        case "cancelled": String(localized: "This job was cancelled.")
        default: nil
        }
    }

    /// How far the step it is in has come, or nil when nobody can tell.
    var part: Double? {
        func share(_ done: Int?, _ total: Int?) -> Double? {
            guard let total, total > 0 else { return nil }
            return min(max(Double(done ?? 0) / Double(total), 0), 1)
        }
        return switch stage {
        case "training": share(stepsDone, totalSteps)
        case "checking": share(timing?.checkProgress?.done, timing?.checkProgress?.total)
        case "passed": 1
        default: nil
        }
    }
}

struct Device: Decodable, Identifiable {
    let id: String
    let name: String?
    let platform: String?
    let state: String
    let todayMilliPaise: Int?
    let totalMilliPaise: Int?

    var stateName: String {
        switch state {
        case "online": String(localized: "Online")
        case "offline": String(localized: "Offline")
        case "blocked": String(localized: "Blocked")
        default: String(localized: "Can't check now")
        }
    }
}

struct Devices: Decodable {
    let devices: [Device]
    let todayMilliPaise: Int
    let totalMilliPaise: Int
    /// False when a service didn't answer, so the sums may be short.
    let complete: Bool
}

/// The server counts in thousandths of a paisa: 100,000 of them are a rupee.
/// Sixteen short answers earn less than a paisa, so small amounts show every decimal they have, like the other apps.
func rupees(milliPaise: Int) -> String {
    (Decimal(milliPaise) / 100_000).formatted(.currency(code: "INR").locale(Locale(identifier: "en_IN")).precision(.fractionLength(2...5)))
}

/// A model was trained on its task's own prompt, so a plain sentence is put into that shape (the site does the same: try-model.ts).
private let shapes: [String: (ask: String, input: String, answer: String, example: String)] = [
    "ticket-sorter-hinglish": ("Sort this customer support ticket into exactly one category: complaint, order, question, refund or other.", "Ticket", "Category", "Mera refund abhi tak nahi aaya"),
    "invoice-fields": ("Extract vendor, invoice_no, date, total and gstin from this invoice as JSON.", "Invoice", "JSON", "Sharma Traders, Invoice INV-102, 12/11/2026, Total Rs 4,500, GSTIN 27ABCDE1234F1Z5"),
    "product-descriptions": ("Write a short, friendly product description from these details.", "Product", "Description", "name: t-shirt; material: cotton; colour: navy; size: L; feature: ribbed collar"),
    "faq-bot-hinglish": ("Answer the customer's question for the clinic, in the language they used.", "Question", "Answer", "Clinic kitne baje khulta hai?"),
    "review-sentiment": ("Is this review positive, negative or neutral? Answer with one word.", "Review", "Sentiment", "Delivery late thi par product accha hai"),
]

func modelPrompt(task: String?, value: String) -> String {
    let said = value.trimmingCharacters(in: .whitespacesAndNewlines)
    guard let task, let shape = shapes[task] else { return said }
    return "\(shape.ask)\n\(shape.input): \(said)\n\(shape.answer):"
}

func exampleInput(task: String?) -> String { task.flatMap { shapes[$0]?.example } ?? "" }

/// What somebody can type or paste from the sign-in email.
enum SignInCode: Equatable {
    case digits(String), link(token: String)

    /// Six digits, spaces allowed, or a sign-in link of our own site anywhere in the text.
    init?(_ text: String) {
        let packed = text.filter { !$0.isWhitespace }
        if packed.count == 6, packed.allSatisfy({ $0.isASCII && $0.isNumber }) { self = .digits(packed); return }
        guard let link = text.range(of: Platform.site.absoluteString + "/login/verify?token=") else { return nil }
        let token = text[link.upperBound...].prefix { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }
        guard 16...200 ~= token.count else { return nil }
        self = .link(token: String(token))
    }
}

/// The server speaks English. The string catalog has its tasks and refusals in the other languages, by their code. What isn't there stays as it is.
private func translated(_ code: String, _ english: String) -> String {
    let found = Bundle.main.localizedString(forKey: code, value: nil, table: nil)
    return found == code ? english : found
}

/// The Platform said no, or could not be reached (status 0). `message` is its own sentence.
struct Trouble: LocalizedError {
    let status: Int
    let code: String
    let message: String
    var errorDescription: String? { message }
    /// Whether asking the same again later can help.
    var mayPass: Bool { code == "OFFLINE" || status == 408 || status == 429 || status >= 500 }

    static func from(status: Int, body: Data) -> Trouble {
        let answer = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any]
        let inner = answer?["error"] as? [String: Any]
        let code = inner?["code"] as? String ?? answer?["error"] as? String ?? "HTTP_\(status)"
        let own = answer?["detail"] as? String ?? inner?["message"] as? String
        return Trouble(status: status, code: code, message: own.map { translated("error.\(code)", $0) }
            ?? (status >= 500 ? String(localized: "Ekido isn't available right now. Nothing of yours is lost. Try again in a minute.") : String(localized: "Something went wrong. Try again.")))
    }
}

/// A redirect could carry the session or a key somewhere else, so none is followed.
private final class NoRedirect: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest) async -> URLRequest? { nil }
}

final class Platform {
    static let cookie = "ekido_session"
    /// The most a model takes in one question, in bytes and with its task's words around it (ekido-inference: MAX_PROMPT).
    static let longestQuestion = 8_000

    static var site: URL {
        #if DEBUG
        // A stand-in on the developer's computer, for the simulator: SIMCTL_CHILD_EKIDO_SITE=http://127.0.0.1:8040
        if let other = ProcessInfo.processInfo.environment["EKIDO_SITE"], let url = URL(string: other) { return url }
        #endif
        return URL(string: "https://ekido.xyz")!
    }

    static let decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }()

    private let urls: URLSession

    /// `standIn` answers in the tests, instead of the server.
    init(standIn: URLProtocol.Type? = nil) {
        let setup = URLSessionConfiguration.ephemeral
        setup.httpShouldSetCookies = false  // the session is kept in the Keychain, and sent by hand
        setup.timeoutIntervalForRequest = 60
        if let standIn { setup.protocolClasses = [standIn] }
        urls = URLSession(configuration: setup, delegate: NoRedirect(), delegateQueue: nil)
    }

    var session: String? { Keychain.read("session") }

    func sendCode(to email: String) async throws {
        _ = try await data("POST", "/auth/email/start", ["email": email])
    }

    /// Who signed in, and their session. It is only kept by `keep`, after a look at who that is. No other answer brings a session: one could come
    /// after the sign-out.
    func signIn(email: String, code: SignInCode) async throws -> (person: Person, session: String) {
        let sent = switch code {
        case .digits(let digits): ["email": email, "code": digits]
        case .link(let token): ["token": token]
        }
        let (answer, response) = try await data("POST", "/auth/email/verify", sent)
        let person: Person = try read(answer)
        let cookies = HTTPCookie.cookies(withResponseHeaderFields: response.allHeaderFields as? [String: String] ?? [:], for: Self.site)
        // The server takes a session away with an empty value in quotes, and the quotes are read as part of it.
        guard let session = cookies.first(where: { $0.name == Self.cookie })?.value, session.contains(where: { $0 != "\"" }) else { throw Self.unreadable }
        return (person, session)
    }

    func keep(_ session: String) throws { try Keychain.write("session", session) }

    /// Ends a session that this iPhone has forgotten already.
    func end(_ session: String) async { _ = try? await data("POST", "/auth/logout", session: session) }
    func deleteAccount() async throws { _ = try await data("DELETE", "/me") }
    func me() async throws -> Person { try await get("GET", "/me") }
    func jobs(team: String) async throws -> [Job] { try await get("GET", "/orgs/\(part(team))/jobs") }
    func job(_ id: String) async throws -> Job { try await get("GET", "/jobs/\(part(id))") }
    func models(team: String) async throws -> [Job] { try await get("GET", "/orgs/\(part(team))/models") }
    func devices() async throws -> Devices { try await get("GET", "/me/devices") }

    /// A key that can only ask models. The Platform shows it this once.
    func createKey(team: String, mode: String) async throws -> String {
        struct Made: Decodable { let secret: String }
        let made: Made = try await get("POST", "/orgs/\(part(team))/api-keys", ["name": "Ekido iPhone app", "mode": mode, "scopes": ["models.predict"]])
        return made.secret
    }

    /// Asks a hosted model. Uses its own key, never the session.
    func ask(model: String, prompt: String, key: String) async throws -> String {
        struct Said: Decodable { let outputs: [String] }
        let said: Said = try await get("POST", "/models/\(part(model))/predict", ["inputs": [prompt]], key: key)
        return said.outputs.first ?? ""
    }

    private func part(_ value: String) -> String {
        value.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(CharacterSet(charactersIn: "-_"))) ?? ""
    }

    private func get<T: Decodable>(_ method: String, _ path: String, _ body: [String: Any]? = nil, key: String? = nil) async throws -> T {
        try read(try await data(method, path, body, key: key).0)
    }

    private func read<T: Decodable>(_ answer: Data) throws -> T {
        do { return try Self.decoder.decode(T.self, from: answer) } catch { throw Self.unreadable }
    }

    private static var unreadable: Trouble {
        Trouble(status: 0, code: "UNREADABLE", message: String(localized: "The server's answer couldn't be read. Update the app or try again."))
    }

    private func data(_ method: String, _ path: String, _ body: [String: Any]? = nil, key: String? = nil, session old: String? = nil) async throws -> (Data, HTTPURLResponse) {
        var request = URLRequest(url: URL(string: Self.site.absoluteString + "/sepolia/v1" + path)!)
        request.httpMethod = method
        let sent = key == nil ? old ?? session : nil
        if let key { request.setValue("Bearer \(key)", forHTTPHeaderField: "Authorization") }
        if let sent { request.setValue("\(Self.cookie)=\(sent)", forHTTPHeaderField: "Cookie") }
        if let body {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        let answer: Data, response: URLResponse
        do { (answer, response) = try await urls.data(for: request) } catch {
            if error is CancellationError || (error as? URLError)?.code == .cancelled { throw CancellationError() }
            throw Trouble(status: 0, code: "OFFLINE", message: String(localized: "Couldn't reach Ekido. Check your connection and try again."))
        }
        guard let http = response as? HTTPURLResponse else { throw Trouble.from(status: 0, body: answer) }
        guard 200..<300 ~= http.statusCode else {
            // The session ended, or was ended elsewhere.
            if http.statusCode == 401, sent != nil, sent == session { try? Keychain.remove("session") }
            throw Trouble.from(status: http.statusCode, body: answer)
        }
        return (answer, http)
    }
}
