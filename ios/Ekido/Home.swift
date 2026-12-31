import SwiftUI

struct Home: View {
    var body: some View {
        TabView {
            Work().tabItem { Label("Jobs", systemImage: "square.stack.3d.up") }
            MyDevices().tabItem { Label("My devices", systemImage: "iphone") }
        }
    }
}

/// Asks again and again until `look` says it is enough: every so many seconds, later and later after an error that can pass, and not at all
/// after one that asking again can't change.
@MainActor
func keepLooking(every seconds: Int, _ look: () async throws -> Bool) async {
    var wait = seconds
    while !Task.isCancelled {
        do {
            guard try await look() else { return }
            wait = seconds
        } catch {
            guard (error as? Trouble)?.mayPass == true else { return }
            wait = min(wait * 2, 60)
        }
        try? await Task.sleep(for: .seconds(wait))
    }
}

/// The team's running jobs and finished models.
struct Work: View {
    @Environment(Account.self) private var account
    @Environment(\.scenePhase) private var phase
    @State private var jobs: [Job]?
    @State private var models: [Job] = []
    @State private var problem: String?
    @State private var deleting = false
    @State private var open: [Job] = []

    var body: some View {
        @Bindable var account = account
        NavigationStack(path: $open) {
            List {
                if let problem { Text(problem).foregroundStyle(.red) }
                if let jobs {
                    Section("Jobs") {
                        let others = jobs.filter { !$0.ready }  // a finished model is listed once, below
                        if others.isEmpty { Text(jobs.isEmpty ? "No jobs yet. Train a model on ekido.xyz and follow it here." : "Nothing is running.").foregroundStyle(.secondary) }
                        ForEach(others) { row($0) }
                    }
                    Section("Models") {
                        if models.isEmpty { Text("No finished model yet.").foregroundStyle(.secondary) }
                        ForEach(models) { row($0) }
                    }
                } else if account.person != nil && account.team == nil {
                    Text("You aren't in a team yet. Create one in Settings on ekido.xyz.")
                } else if problem == nil {
                    ProgressView()
                }
            }
            .navigationTitle(account.team?.name ?? "Ekido")
            .navigationDestination(for: Job.self) { JobPage(job: $0) }
            .refreshable { try? await load() }
            .task(id: phase) {
                guard phase == .active else { return }
                await keepLooking(every: 10) { try await load(); return true }
            }
            .sheet(isPresented: $deleting) { DeleteAccount() }
            .toolbar {
                Menu {
                    if let teams = account.person?.orgs, teams.count > 1 {
                        Picker("Team", selection: $account.teamId) { ForEach(teams) { Text($0.name).tag(Optional($0.id)) } }
                    }
                    if let email = account.person?.email { Text(email) }
                    Button("Sign out") { do { try account.signOut() } catch { problem = error.localizedDescription } }
                    Button("Delete my account", role: .destructive) { deleting = true }
                } label: { Image(systemName: "person.circle").accessibilityLabel("Account") }
            }
        }
        // Another team, or none: what is open belongs to the old one.
        .onChange(of: account.team?.id) { before, _ in
            (jobs, models, open) = (nil, [], [])
            if before != nil { Task { try? await load() } }
        }
    }

    private func row(_ job: Job) -> some View {
        NavigationLink(value: job) {
            VStack(alignment: .leading, spacing: 4) {
                Text(job.title)
                HStack {
                    Text(job.stageName)
                    Spacer()
                    if let score = job.quality?.score { Text(score, format: .percent.precision(.fractionLength(0))) }
                    else if job.running, let part = job.part { Text(part, format: .percent.precision(.fractionLength(0))) }
                }
                .font(.subheadline)
                .foregroundStyle(.secondary)
            }
        }
    }

    private func load() async throws {
        do {
            try await account.refresh()
            guard let team = account.team else { (jobs, models, problem) = (nil, [], nil); return }
            async let running = account.platform.jobs(team: team.id)
            async let finished = account.platform.models(team: team.id)
            let (all, ready) = try await (running, finished)
            guard team.id == account.team?.id else { return }
            (jobs, models, problem) = (all, ready.filter(\.ready), nil)
        } catch let error where !(error is CancellationError) {
            account.failed(error)
            problem = error.localizedDescription
            throw error
        }
    }
}

/// One job, followed while it runs.
struct JobPage: View {
    @Environment(Account.self) private var account
    @Environment(\.scenePhase) private var phase
    @State var job: Job
    @State private var problem: String?
    @State private var tries = 0

    private struct Look: Hashable { let phase: ScenePhase, tries: Int }

    var body: some View {
        List {
            Section {
                VStack(alignment: .leading, spacing: 4) {
                    Text(job.stageName).font(.title2.weight(.medium))
                    if let explanation = job.explanation { Text(explanation).foregroundStyle(.secondary) }
                }
                if job.running {
                    if let part = job.part {
                        ProgressView(value: part) { Text(part, format: .percent.precision(.fractionLength(0))) }.tint(Color.saffron)
                    } else {
                        ProgressView()
                    }
                }
                if job.stage == "training", let done = job.stepsDone, let total = job.totalSteps { LabeledContent("Steps", value: String(localized: "\(done) of \(total)")) }
                if let floor = job.quality?.floor { LabeledContent("Score needed", value: floor.formatted(.percent.precision(.fractionLength(0)))) }
                if let score = job.quality?.score { LabeledContent("Score", value: score.formatted(.percent.precision(.fractionLength(0)))) }
            } footer: {
                if let problem { Text(problem).foregroundStyle(.red) }
            }
            if job.ready && job.stage == "passed" {
                switch job.serving {
                case "ready": AskModel(job: job)
                case "pending": Text("It is being put on a server. This takes a few minutes.").foregroundStyle(.secondary)
                case nil: if problem == nil { LabeledContent("Can you ask it?") { Text("Checking…") } }  // the lists don't say it, only the job itself
                default: Text("This model isn't on our server right now, so you can't ask it here.").foregroundStyle(.secondary)
                }
            }
        }
        .navigationTitle(job.title)
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { tries += 1 }
        .task(id: Look(phase: phase, tries: tries)) { if phase == .active { await keepLooking(every: 5, look) } }
        .task(id: phase) { if phase == .active { try? await account.refresh() } }  // the team or the role may have changed
    }

    /// Says whether something can still change.
    private func look() async throws -> Bool {
        do {
            job = try await account.platform.job(job.id)
            problem = nil
            return job.running || job.serving == "pending"
        } catch let error where !(error is CancellationError) {
            account.failed(error)
            problem = error.localizedDescription
            // The server doesn't know a job of a team this person has left. Then the teams have changed, and that closes this page.
            if (error as? Trouble)?.status == 404 { try? await account.refresh() }
            throw error
        }
    }
}

/// Type something, see what your own model says. It needs a key of the team, made once and kept in the Keychain.
struct AskModel: View {
    @Environment(Account.self) private var account
    let job: Job
    @State private var text = ""
    @State private var answer: String?
    @State private var problem: String?
    @State private var asking: Task<Void, Never>?

    var body: some View {
        let example = exampleInput(task: job.recipeId)
        let tooLong = modelPrompt(task: job.recipeId, value: text).utf8.count > Platform.longestQuestion
        let manages = account.team?.manages == true
        Section {
            if manages {
                TextField("Your text", text: $text, prompt: example.isEmpty ? nil : Text(verbatim: example), axis: .vertical).lineLimit(3...8)
                BigButton(title: "Ask your model", busy: asking != nil) { ask(example) }.disabled(tooLong)
            } else {
                Text("Only an owner or admin of your team can ask it: that needs a key, and members can't make one.").foregroundStyle(.secondary)
            }
        } header: {
            Text("Try it")
        } footer: {
            if tooLong { Text("This is too long for the model. Make it shorter.").foregroundStyle(.red) }
            else if let problem { Text(problem).foregroundStyle(.red) }
            else if manages && !account.hasKey(for: job) {
                Text("The first question makes an API key for your team, named “Ekido iPhone app”. It can only ask your models, and you can revoke it on ekido.xyz.")
            }
        }
        if let answer {
            Section("Its answer") { (answer.isEmpty ? Text("It answered with nothing.") : Text(verbatim: answer)).textSelection(.enabled) }
        }
    }

    /// With an empty field it asks the example that stands there.
    private func ask(_ example: String) {
        if text.allSatisfy(\.isWhitespace) { text = example }
        guard asking == nil, !text.isEmpty else { return }
        problem = nil
        answer = nil
        asking = Task {
            do {
                answer = try await account.ask(job, text).trimmingCharacters(in: .whitespacesAndNewlines)
            } catch is CancellationError {
            } catch {
                account.failed(error)
                problem = error.localizedDescription
            }
            asking = nil
        }
    }
}

/// What your phones and computers earned, in rupees.
struct MyDevices: View {
    @Environment(Account.self) private var account
    @Environment(\.scenePhase) private var phase
    @State private var found: Devices?
    @State private var problem: String?

    var body: some View {
        NavigationStack {
            List {
                if let problem { Text(problem).foregroundStyle(.red) }
                if let found {
                    Section {
                        LabeledContent("Today", value: rupees(milliPaise: found.todayMilliPaise))
                        LabeledContent("In all", value: rupees(milliPaise: found.totalMilliPaise))
                    } footer: {
                        Text(found.complete ? "Test money only." : "Test money only. Some earnings couldn't be loaded, so these may be short.")
                    }
                    Section("Devices") {
                        if found.devices.isEmpty {
                            Text("No devices yet. Open the Ekido app on your phone or computer and sign in there. A phone links itself to your account; on a computer you confirm it. What they earn shows here.").foregroundStyle(.secondary)
                        }
                        ForEach(found.devices) { device in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(device.name ?? String(localized: "A device"))
                                HStack {
                                    Text(device.stateName)
                                    Spacer()
                                    Text(device.totalMilliPaise.map(rupees(milliPaise:)) ?? String(localized: "Not known now"))
                                }
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                            }
                        }
                    }
                } else if problem == nil {
                    ProgressView()
                }
            }
            .navigationTitle("My devices")
            .refreshable { await load() }
            .task(id: phase) { if phase == .active { await load() } }
        }
    }

    private func load() async {
        do { (found, problem) = (try await account.platform.devices(), nil) }
        catch is CancellationError {}
        catch {
            account.failed(error)
            problem = error.localizedDescription
        }
    }
}

/// Apple asks for this in every app that can make an account, and the first sign-in makes one.
struct DeleteAccount: View {
    @Environment(Account.self) private var account
    @Environment(\.dismiss) private var dismiss
    @State private var typed = ""
    @State private var busy = false
    @State private var problem: String?

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text("This removes your account and signs you out everywhere. It can't be undone. Payment records are kept as long as the law asks.")
                    TextField("Type DELETE to go on", text: $typed).textInputAutocapitalization(.characters).autocorrectionDisabled()
                    Button("Delete my account", role: .destructive, action: delete).disabled(busy || typed.trimmingCharacters(in: .whitespaces) != "DELETE")
                } footer: {
                    if let problem { Text(problem).foregroundStyle(.red) }
                }
            }
            .navigationTitle("Delete my account")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
        .interactiveDismissDisabled(busy)
    }

    private func delete() {
        busy = true
        problem = nil
        Task {
            do { try await account.deleteAccount() } catch { problem = error.localizedDescription }
            busy = false
        }
    }
}
