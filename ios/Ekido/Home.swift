import SwiftUI

struct Home: View {
    var body: some View {
        TabView {
            Work().tabItem { Label("Jobs", systemImage: "square.stack.3d.up") }
            MyDevices().tabItem { Label("My devices", systemImage: "iphone") }
        }
    }
}

/// The team's running jobs and finished models.
struct Work: View {
    @Environment(Account.self) private var account
    @State private var jobs: [Job]?
    @State private var models: [Job] = []
    @State private var problem: String?

    var body: some View {
        @Bindable var account = account
        NavigationStack {
            List {
                if let problem { Text(problem).foregroundStyle(.red) }
                if let jobs {
                    Section("Jobs") {
                        let open = jobs.filter { !$0.ready }  // a finished model is listed once, below
                        if open.isEmpty { Text(jobs.isEmpty ? "No jobs yet. Train a model on ekido.xyz and follow it here." : "Nothing is running.").foregroundStyle(.secondary) }
                        ForEach(open) { row($0) }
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
            .refreshable { await load() }
            .task(id: account.teamId) { jobs = nil; await load() }
            .toolbar {
                Menu {
                    if let teams = account.person?.orgs, teams.count > 1 {
                        Picker("Team", selection: $account.teamId) { ForEach(teams) { Text($0.name).tag(Optional($0.id)) } }
                    }
                    if let email = account.person?.email { Text(email) }
                    Button("Sign out", role: .destructive) { Task { await account.signOut() } }
                } label: { Image(systemName: "person.circle").accessibilityLabel("Account") }
            }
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

    private func load() async {
        do {
            try await account.refresh()
            guard let team = account.team else { problem = nil; return }
            async let running = account.platform.jobs(team: team.id)
            async let finished = account.platform.models(team: team.id)
            let (all, ready) = try await (running, finished)
            guard team.id == account.team?.id else { return }
            (jobs, models, problem) = (all, ready.filter(\.ready), nil)
        } catch is CancellationError {
        } catch {
            account.failed(error)
            problem = error.localizedDescription
        }
    }
}

/// One job, followed while it runs.
struct JobPage: View {
    @Environment(Account.self) private var account
    @Environment(\.scenePhase) private var phase
    @State var job: Job
    @State private var problem: String?

    var body: some View {
        List {
            Section {
                Text(job.stageName).font(.title2.weight(.medium))
                if job.running {
                    if let part = job.part {
                        ProgressView(value: part) { Text(part, format: .percent.precision(.fractionLength(0))) }.tint(Color.saffron)
                    } else {
                        ProgressView()
                    }
                }
                if job.stage == "training", let done = job.stepsDone, let total = job.totalSteps { LabeledContent("Steps", value: "\(done) of \(total)") }
                if let floor = job.quality?.floor { LabeledContent("Score needed", value: floor.formatted(.percent.precision(.fractionLength(0)))) }
                if let score = job.quality?.score { LabeledContent("Score", value: score.formatted(.percent.precision(.fractionLength(0)))) }
            } footer: {
                if let problem { Text(problem).foregroundStyle(.red) }
            }
            if job.ready {
                if job.serving == "ready" { AskModel(job: job) }
                else { Text(job.serving == "pending" ? "Hosting starts in a few minutes." : "This model isn't hosted.").foregroundStyle(.secondary) }
            }
        }
        .navigationTitle(job.title)
        .navigationBarTitleDisplayMode(.inline)
        .task(id: phase) { await follow() }
    }

    /// Every five seconds while something can still change and the screen is in front.
    private func follow() async {
        guard phase == .active else { return }
        repeat {
            do {
                job = try await account.platform.job(job.id)
                problem = nil
            } catch is CancellationError {
                return
            } catch {
                account.failed(error)
                problem = error.localizedDescription
            }
            guard problem != nil || job.running || job.serving == "pending" else { return }
            try? await Task.sleep(for: .seconds(5))
        } while !Task.isCancelled
    }
}

/// Type something, see what your own model says. It needs a key of the team, made once and kept in the Keychain.
struct AskModel: View {
    @Environment(Account.self) private var account
    let job: Job
    @State private var text = ""
    @State private var answer: String?
    @State private var busy = false
    @State private var problem: String?

    private var keyName: String? { account.team.map { "key.\($0.id).\(job.servingKey ?? "test")" } }

    var body: some View {
        let hasKey = keyName.flatMap(Keychain.read) != nil
        Section {
            TextField("Your input", text: $text, axis: .vertical).lineLimit(3...8)
            if !hasKey && account.team?.manages == false {
                Text("Ask an admin of your team to try it first: it needs a key, and only admins can make one.").foregroundStyle(.secondary)
            } else {
                BigButton(title: "Ask", busy: busy, action: ask)
            }
        } header: {
            Text("Ask this model")
        } footer: {
            if let problem { Text(problem).foregroundStyle(.red) }
            else if !hasKey { Text("The first question makes an API key for your team, named “Ekido iPhone app”. You can revoke it on ekido.xyz.") }
        }
        if let answer {
            Section("Answer") { Text(answer.isEmpty ? "The model answered nothing." : answer).textSelection(.enabled) }
        }
    }

    private func ask() {
        let said = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !busy, !said.isEmpty, let team = account.team, let name = keyName else { return }
        busy = true
        problem = nil
        answer = nil
        Task {
            do {
                var key = Keychain.read(name)
                if key == nil {
                    key = try await account.platform.createKey(team: team.id, mode: job.servingKey ?? "test")
                    Keychain.write(name, key)
                }
                answer = try await account.platform.ask(model: job.id, prompt: modelPrompt(task: job.recipeId, value: String(said.prefix(4_000))), key: key!)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
            } catch {
                if (error as? Trouble)?.code == "INVALID_KEY" { Keychain.write(name, nil) }  // revoked: the next try makes a new one
                account.failed(error)
                problem = error.localizedDescription
            }
            busy = false
        }
    }
}

/// What your phones and computers earned, in rupees.
struct MyDevices: View {
    @Environment(Account.self) private var account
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
                        if found.devices.isEmpty { Text("No devices yet. A phone or PC that earns for your account shows up here.").foregroundStyle(.secondary) }
                        ForEach(found.devices) { device in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(device.name ?? "Device")
                                HStack {
                                    Text(device.state.capitalized)
                                    Spacer()
                                    Text(device.totalMilliPaise.map(rupees(milliPaise:)) ?? "Not known now")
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
            .task { await load() }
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
