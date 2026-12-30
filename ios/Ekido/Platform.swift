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
    var title: String { recipeTitle ?? "Model" }
    var running: Bool { ["starting", "training", "checking"].contains(stage) }
    var ready: Bool { modelReady == true && quality?.passed != false && stage != "refunded" && stage != "cancelled" }

    var stageName: String {
        switch stage {
        case "starting": timing?.waitingForDevice == true ? "Waiting for a device" : "Starting"
        case "training": "Training"
        case "checking": "Checking"
        case "passed": "Ready"
        case "refunded": "Refunded"
        case "cancelled": "Cancelled"
        default: stage.capitalized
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
}

struct Devices: Decodable {
    let devices: [Device]
    let todayMilliPaise: Int
    let totalMilliPaise: Int
    /// False when a service didn't answer, so the sums may be short.
    let complete: Bool
}

/// The server counts in thousandths of a paisa: 100,000 of them are a rupee.
func rupees(milliPaise: Int) -> String {
    (Double(milliPaise) / 100_000).formatted(.currency(code: "INR").locale(Locale(identifier: "en_IN")))
}

/// A model was trained on its task's own prompt, so a plain sentence is put into that shape (the site does the same: try-model.ts).
func modelPrompt(task: String?, value: String) -> String {
    let shapes: [String: (ask: String, input: String, answer: String)] = [
        "ticket-sorter-hinglish": ("Sort this customer support ticket into exactly one category: complaint, order, question, refund or other.", "Ticket", "Category"),
        "invoice-fields": ("Extract vendor, invoice_no, date, total and gstin from this invoice as JSON.", "Invoice", "JSON"),
        "product-descriptions": ("Write a short, friendly product description from these details.", "Product", "Description"),
        "faq-bot-hinglish": ("Answer the customer's question for the clinic, in the language they used.", "Question", "Answer"),
        "review-sentiment": ("Is this review positive, negative or neutral? Answer with one word.", "Review", "Sentiment"),
    ]
    let said = value.trimmingCharacters(in: .whitespacesAndNewlines)
    guard let task, let shape = shapes[task] else { return said }
    return "\(shape.ask)\n\(shape.input): \(said)\n\(shape.answer):"
}

/// The Platform said no, or could not be reached (status 0). `message` is its own sentence.
struct Trouble: LocalizedError {
    let status: Int
    let code: String
    let message: String
    var errorDescription: String? { message }

    static func from(status: Int, body: Data) -> Trouble {
        let answer = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any]
        let inner = answer?["error"] as? [String: Any]
        let code = inner?["code"] as? String ?? answer?["error"] as? String ?? "HTTP_\(status)"
        let message = answer?["detail"] as? String ?? inner?["message"] as? String ?? "Something went wrong. Try again."
        return Trouble(status: status, code: code, message: message)
    }
}

/// A redirect could carry the session or a key somewhere else, so none is followed.
private final class NoRedirect: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest) async -> URLRequest? { nil }
}

final class Platform {
    static let cookie = "ekido_session"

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

    private let urls: URLSession = {
        let setup = URLSessionConfiguration.ephemeral
        setup.httpShouldSetCookies = false  // the session is kept in the Keychain, and sent by hand
        setup.timeoutIntervalForRequest = 60
        return URLSession(configuration: setup, delegate: NoRedirect(), delegateQueue: nil)
    }()

    var session: String? {
        get { Keychain.read("session") }
        set { Keychain.write("session", newValue) }
    }

    func sendCode(to email: String) async throws {
        _ = try await data("POST", "/auth/email/start", ["email": email])
    }

    func signIn(email: String, code: String) async throws -> Person {
        try await get("POST", "/auth/email/verify", ["email": email, "code": code])
    }

    func signOut() async { _ = try? await data("POST", "/auth/logout") }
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
        let answer = try await data(method, path, body, key: key)
        do { return try Self.decoder.decode(T.self, from: answer) } catch {
            throw Trouble(status: 0, code: "UNREADABLE", message: "The server's answer couldn't be read. Update the app or try again.")
        }
    }

    private func data(_ method: String, _ path: String, _ body: [String: Any]? = nil, key: String? = nil) async throws -> Data {
        var request = URLRequest(url: URL(string: Self.site.absoluteString + "/sepolia/v1" + path)!)
        request.httpMethod = method
        let sent = key == nil ? session : nil
        if let key { request.setValue("Bearer \(key)", forHTTPHeaderField: "Authorization") }
        if let sent { request.setValue("\(Self.cookie)=\(sent)", forHTTPHeaderField: "Cookie") }
        if let body {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        let answer: Data, response: URLResponse
        do { (answer, response) = try await urls.data(for: request) } catch {
            if error is CancellationError || (error as? URLError)?.code == .cancelled { throw CancellationError() }
            throw Trouble(status: 0, code: "OFFLINE", message: "Couldn't reach Ekido. Check your connection and try again.")
        }
        guard let http = response as? HTTPURLResponse else { throw Trouble.from(status: 0, body: answer) }
        guard 200..<300 ~= http.statusCode else {
            // The session ended, or was ended elsewhere.
            if http.statusCode == 401, sent != nil, sent == session { session = nil }
            throw Trouble.from(status: http.statusCode, body: answer)
        }
        if key == nil, let headers = http.allHeaderFields as? [String: String],
           let set = HTTPCookie.cookies(withResponseHeaderFields: headers, for: request.url!).first(where: { $0.name == Self.cookie }) {
            session = set.value.isEmpty ? nil : set.value
        }
        return answer
    }
}
