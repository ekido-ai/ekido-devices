import XCTest
@testable import Ekido

/// Answers instead of the server. A held answer waits until the test lets it go, to see what happens in between.
final class StandIn: URLProtocol {
    typealias Answer = (status: Int, body: String, cookie: String?)
    private static let lock = NSLock()
    private static var answers: [String: Answer] = [:]
    private static var held: [String: () -> Void] = [:]
    private static var holding: Set<String> = []
    private static var seen: [(call: String, sent: String)] = []

    static func reset() { lock.withLock { (answers, held, holding, seen) = ([:], [:], [], []) } }
    static func answer(_ call: String, _ status: Int = 200, _ body: String = "{}", cookie: String? = nil) { lock.withLock { answers[call] = (status, body, cookie) } }
    static func hold(_ call: String) { lock.withLock { _ = holding.insert(call) } }
    static func release(_ call: String) { lock.withLock { holding.remove(call); return held.removeValue(forKey: call) }?() }
    /// What came with each of these calls: the key or the cookie.
    static func calls(_ call: String) -> [String] { lock.withLock { seen.filter { $0.call == call }.map(\.sent) } }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func stopLoading() {}

    override func startLoading() {
        let call = "\(request.httpMethod!) \(request.url!.path.replacingOccurrences(of: "/sepolia/v1", with: ""))"
        let send = { [self] in
            let (status, body, cookie) = Self.lock.withLock { Self.answers[call] } ?? (404, #"{"error":"NOT_FOUND","detail":"No such call."}"#, nil)
            let headers = cookie.map { ["Set-Cookie": "ekido_session=\($0); HttpOnly; Path=/; Max-Age=2592000"] }
            client?.urlProtocol(self, didReceive: HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: nil, headerFields: headers)!, cacheStoragePolicy: .notAllowed)
            client?.urlProtocol(self, didLoad: Data(body.utf8))
            client?.urlProtocolDidFinishLoading(self)
        }
        let now = Self.lock.withLock {
            Self.seen.append((call, request.value(forHTTPHeaderField: "Authorization") ?? request.value(forHTTPHeaderField: "Cookie") ?? ""))
            if Self.holding.contains(call) { Self.held[call] = send; return false }
            return true
        }
        if now { send() }
    }
}

@MainActor
final class AccountTests: XCTestCase {
    private let me = #"{"email":"a@b.co","orgs":[{"org_id":"t1","name":"One","role":"owner"},{"org_id":"t2","name":"Two","role":"owner"}]}"#
    private let newKey = "POST /orgs/t1/api-keys", question = "POST /models/m1/predict"
    private var model: Job!

    override func setUp() async throws {
        StandIn.reset()
        try Keychain.forgetAll()
        UserDefaults.standard.set(true, forKey: "installed")
        model = try Platform.decoder.decode(Job.self, from: Data(#"{"job_id":"m1","recipe_id":"review-sentiment","stage":"passed","model_ready":true,"serving":"ready","serving_key":"test"}"#.utf8))
        StandIn.answer("GET /me", 200, me)
        StandIn.answer("POST /auth/logout", 204)
        StandIn.answer(newKey, 201, #"{"secret":"ek_test_1"}"#)
        StandIn.answer(question, 200, #"{"outputs":[" positive"]}"#)
    }

    override func tearDown() async throws {
        Keychain.delete = SecItemDelete
        try Keychain.forgetAll()
    }

    private func signedIn() async throws -> Account {
        try Keychain.write("session", "s1")
        let account = Account(platform: Platform(standIn: StandIn.self))
        account.start()
        try await account.refresh()
        return account
    }

    private func wait(for call: String, _ times: Int = 1) async throws {
        for _ in 0..<500 where StandIn.calls(call).count < times { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(StandIn.calls(call).count, times, call)
    }

    /// The server hears of a sign-out a moment later: wait for it, or the next test sees it.
    private func signOut(_ account: Account, _ times: Int = 1) async throws {
        try account.signOut()
        XCTAssertFalse(account.signedIn)
        XCTAssertNil(account.platform.session)
        try await wait(for: "POST /auth/logout", times)
    }

    private func refusal(_ work: () async throws -> Void) async -> Trouble? {
        do { try await work() } catch { return error as? Trouble }
        return nil
    }

    func testTheKeyIsMadeOnceAndKept() async throws {
        let account = try await signedIn()
        XCTAssertFalse(account.hasKey(for: model))
        _ = try await account.ask(model, "good")
        let answer = try await account.ask(model, "good")
        XCTAssertEqual(answer, " positive")
        XCTAssertEqual(StandIn.calls(newKey), ["ekido_session=s1"])
        XCTAssertEqual(StandIn.calls(question), ["Bearer ek_test_1", "Bearer ek_test_1"])
        XCTAssertTrue(account.hasKey(for: model))
    }

    func testARevokedKeyIsForgotten() async throws {
        let account = try await signedIn()
        StandIn.answer(question, 401, #"{"error":"INVALID_KEY","detail":"Invalid or revoked API key."}"#)
        let trouble = await refusal { _ = try await account.ask(self.model, "good") }
        XCTAssertEqual(trouble?.code, "INVALID_KEY")
        XCTAssertFalse(account.hasKey(for: model))
        XCTAssertTrue(account.signedIn)
    }

    func testSigningOutStopsAKeyThatIsBeingMade() async throws {
        let account = try await signedIn()
        StandIn.hold(newKey)
        let asking = Task { try await account.ask(model, "good") }
        try await wait(for: newKey)
        try await signOut(account)
        StandIn.release(newKey)
        let end = await asking.result
        XCTAssertThrowsError(try end.get()) { XCTAssertTrue($0 is CancellationError, "\($0)") }
        XCTAssertEqual(StandIn.calls("POST /auth/logout"), ["ekido_session=s1"])
        XCTAssertNil(Keychain.read("key.t1.test"))
        XCTAssertEqual(StandIn.calls(question), [])
    }

    func testAKeyIsNotSavedForAnotherTeam() async throws {
        let account = try await signedIn()
        StandIn.hold(newKey)
        let asking = Task { try await account.ask(model, "good") }
        try await wait(for: newKey)
        account.teamId = "t2"
        StandIn.release(newKey)
        let end = await asking.result
        XCTAssertThrowsError(try end.get()) { XCTAssertTrue($0 is CancellationError, "\($0)") }
        XCTAssertNil(Keychain.read("key.t1.test"))
        XCTAssertNil(Keychain.read("key.t2.test"))
        XCTAssertEqual(StandIn.calls(question), [])
    }

    func testALateAnswerDoesNotSignInAgain() async throws {
        let account = try await signedIn()
        StandIn.answer("GET /me", 200, me, cookie: "s2")
        StandIn.hold("GET /me")
        let looking = Task { try await account.refresh() }
        try await wait(for: "GET /me", 2)
        try await signOut(account)
        StandIn.release("GET /me")
        _ = await looking.result
        XCTAssertNil(account.platform.session)
        XCTAssertNil(account.person)
        XCTAssertFalse(account.signedIn)
    }

    func testDigitsAndALinkSignIn() async throws {
        for (times, code) in [SignInCode.digits("123456"), .link(token: "abcdefghijklmnop")].enumerated() {
            let account = Account(platform: Platform(standIn: StandIn.self))
            StandIn.answer("POST /auth/email/verify", 200, me, cookie: "s9")
            try await account.signIn(email: "A@B.co", code: code)
            XCTAssertTrue(account.signedIn)
            XCTAssertEqual(account.platform.session, "s9")
            try await signOut(account, times + 1)
        }
    }

    func testALinkForSomebodyElseIsRefused() async throws {
        let account = Account(platform: Platform(standIn: StandIn.self))
        StandIn.answer("POST /auth/email/verify", 200, me, cookie: "s9")
        let trouble = await refusal { try await account.signIn(email: "me@b.co", code: .link(token: "abcdefghijklmnop")) }
        XCTAssertEqual(trouble?.code, "OTHER_EMAIL")
        XCTAssertFalse(account.signedIn)
        XCTAssertNil(account.platform.session)
        try await wait(for: "POST /auth/logout")
        XCTAssertEqual(StandIn.calls("POST /auth/logout"), ["ekido_session=s9"])
    }

    func testASignInNeedsAPersonAndASession() async throws {
        let account = Account(platform: Platform(standIn: StandIn.self))
        for (body, cookie) in [(me, nil), (me, #""""#), ("{}", "s9")] {
            StandIn.answer("POST /auth/email/verify", 200, body, cookie: cookie)
            let trouble = await refusal { try await account.signIn(email: "a@b.co", code: .digits("123456")) }
            XCTAssertEqual(trouble?.code, "UNREADABLE")
            XCTAssertFalse(account.signedIn)
            XCTAssertNil(account.platform.session)
        }
    }

    func testSignedOutMeansNothingIsStoredAnyMore() async throws {
        let account = try await signedIn()
        Keychain.delete = { _ in errSecInteractionNotAllowed }
        XCTAssertThrowsError(try account.signOut())
        XCTAssertTrue(account.signedIn)
        XCTAssertEqual(account.platform.session, "s1")
        try await wait(for: "POST /auth/logout")  // the server ends it all the same
        Keychain.delete = SecItemDelete
        try await signOut(account, 2)
    }

    func testAnAppInstalledAgainNeverOpensTheOldSession() throws {
        try Keychain.write("session", "old")
        UserDefaults.standard.set(false, forKey: "installed")
        for delete in [{ _ in errSecInteractionNotAllowed }, SecItemDelete] {
            Keychain.delete = delete
            let account = Account(platform: Platform(standIn: StandIn.self))
            account.start()
            XCTAssertFalse(account.signedIn)
        }
        XCTAssertNil(Keychain.read("session"))
        XCTAssertTrue(UserDefaults.standard.bool(forKey: "installed"))
    }

    func testSomebodyWhoIsNoLongerAnAdminLosesTheKey() async throws {
        let account = try await signedIn()
        _ = try await account.ask(model, "good")
        XCTAssertTrue(account.hasKey(for: model))
        StandIn.answer("GET /me", 200, me.replacingOccurrences(of: "owner", with: "member"))
        try await account.refresh()
        XCTAssertFalse(account.hasKey(for: model))
        do { _ = try await account.ask(model, "good"); XCTFail("asked without being allowed") } catch { XCTAssertTrue(error is CancellationError) }
        XCTAssertEqual(StandIn.calls(question).count, 1)
        XCTAssertEqual(StandIn.calls(newKey).count, 1)
    }

    func testAnAccountIsForgottenOnlyAfterTheServerDeletedIt() async throws {
        let account = try await signedIn()
        StandIn.answer("DELETE /me", 409, #"{"error":"JOB_RUNNING","detail":"Your team has 1 job still running."}"#)
        let trouble = await refusal { try await account.deleteAccount() }
        XCTAssertEqual(trouble?.code, "JOB_RUNNING")
        XCTAssertTrue(account.signedIn)
        XCTAssertEqual(account.platform.session, "s1")
        // The server clears its cookie by sending "" in quotes, which must not be kept as a session.
        StandIn.answer("DELETE /me", 202, #"{"status":"scheduled"}"#, cookie: #""""#)
        try await account.deleteAccount()
        XCTAssertFalse(account.signedIn)
        XCTAssertNil(account.platform.session)
    }

    func testAnEndedSessionShowsTheSignIn() async throws {
        let account = try await signedIn()
        StandIn.answer("GET /me", 401, #"{"error":"SIGN_IN_REQUIRED","detail":"Sign in, or send an API key."}"#)
        let trouble = await refusal { try await account.refresh() }
        XCTAssertEqual(trouble?.status, 401)
        XCTAssertFalse(account.signedIn)
        XCTAssertNil(account.platform.session)
    }

    func testTheKeychainPutsANewValueInTheOldOnesPlace() throws {
        try Keychain.write("session", "one")
        try Keychain.write("session", "two")
        XCTAssertEqual(Keychain.read("session"), "two")
        try Keychain.remove("session")
        XCTAssertNil(Keychain.read("session"))
        try Keychain.remove("session")  // what isn't there needs no removing
    }

    func testLookingGoesOnOnlyWhileThatCanHelp() async {
        var looks = 0
        await keepLooking(every: 0) { looks += 1; throw Trouble(status: 404, code: "NOT_FOUND", message: "") }
        XCTAssertEqual(looks, 1)
        looks = 0
        await keepLooking(every: 0) {
            looks += 1
            if looks < 3 { throw Trouble(status: 503, code: "UNAVAILABLE", message: "") }
            return looks < 5
        }
        XCTAssertEqual(looks, 5)
    }
}
