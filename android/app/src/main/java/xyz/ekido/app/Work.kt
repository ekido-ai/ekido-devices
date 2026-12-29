package xyz.ekido.app

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import java.io.IOException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Runs [block] again and again while the screen can be seen. */
@Composable
fun While(key: Any?, seconds: Long, block: suspend () -> Boolean) {
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(key) { owner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { while (block()) delay(seconds * 1000) } }
}

// ---------------------------------------------------------------- home

@Composable
fun Home(account: Account, trail: Trail) {
    While(account.signedIn to account.team?.id, 10) { account.refresh(); account.signedIn }
    val phone = rememberPhone(account.store)
    val running = account.jobs?.filter { it.running }.orEmpty()
    Page {
        Words(stringResource(R.string.app_name), style = Type.lead, top = 20.dp)
        val first = running.firstOrNull()
        if (first != null) {
            Spacer(Modifier.height(20.dp))
            Relay(Modifier.fillMaxWidth().height(120.dp), part = first.part ?: 0.12f, moving = true)
            Words(taskName(first.task, first.title), style = Type.title, top = 20.dp)
            Words(progress(first), color = look.soft, top = 6.dp)
            Quiet(stringResource(R.string.follow)) { trail.go("job/${first.id}") }
            running.drop(1).forEach { job -> Item(taskName(job.task, job.title), progress(job), onClick = { trail.go("job/${job.id}") }) }
        } else {
            Spacer(Modifier.height(20.dp))
            Relay(Modifier.fillMaxWidth().height(120.dp), moving = phone.now.step == Step.WORKING)
            Words(stringResource(R.string.home_title), style = Type.hero, top = 20.dp)
            Words(stringResource(R.string.home_text), color = look.soft, top = 10.dp)
            Spacer(Modifier.height(20.dp))
            Big(stringResource(R.string.train_model)) { trail.open(Tab.TRAIN) }
        }

        if (!account.signedIn) {
            Heading(stringResource(R.string.have_account))
            Words(stringResource(R.string.have_account_text), color = look.soft)
            Quiet(stringResource(R.string.sign_in)) { trail.go("signin") }
        } else {
            Problem(account.trouble)
            account.models?.takeIf { it.isNotEmpty() }?.let { models ->
                Heading(stringResource(R.string.tab_models))
                models.take(3).forEach { ModelItem(it, trail) }
                if (models.size > 3) Quiet(stringResource(R.string.all_models, models.size)) { trail.open(Tab.MODELS) }
            }
        }

        Heading(stringResource(R.string.this_phone))
        if (account.store.deviceId == null) Item(stringResource(R.string.earn_title), stringResource(R.string.earn_short), onClick = { trail.open(Tab.EARN) })
        else Item(WorkService.words(LocalContext.current, phone.now), stringResource(R.string.today), milli(phone.me?.today?.milliPaise ?: 0), look.ink, onClick = { trail.open(Tab.EARN) })

        account.jobs?.filter { !it.running }?.take(5)?.takeIf { it.isNotEmpty() }?.let { past ->
            Heading(stringResource(R.string.earlier))
            past.forEach { job -> Item(taskName(job.task, job.title), stage(job), job.score?.let(::percent), onClick = { trail.go("job/${job.id}") }) }
        }
    }
}

@Composable
private fun stage(job: Job): String = stringResource(when (job.stage) {
    "starting" -> R.string.stage_starting
    "training" -> R.string.stage_training
    "checking" -> R.string.stage_checking
    "passed" -> R.string.stage_passed
    "refunded" -> R.string.stage_refunded
    else -> R.string.stage_cancelled
})

@Composable
private fun progress(job: Job): String {
    val part = job.part
    return if (job.running && part != null) stringResource(R.string.stage_percent, stage(job), Math.round(part * 100)) else stage(job)
}

// ---------------------------------------------------------------- train

@Composable
fun rememberTasks(account: Account): Pair<Result<List<Task>>?, () -> Unit> {
    var tries by remember { mutableStateOf(0) }
    var tasks by remember { mutableStateOf(known?.let { Result.success(it) }) }
    LaunchedEffect(tries) { if (tasks?.isSuccess != true) { tasks = null; tasks = attempt { account.platform.tasks() }.onSuccess { known = it } } }
    return tasks to { tries++ }
}
private var known: List<Task>? = null

@Composable
fun TrainTasks(account: Account, trail: Trail) {
    val (tasks, again) = rememberTasks(account)
    Page(stringResource(R.string.train_title)) {
        Words(stringResource(R.string.train_text), color = look.soft, top = 8.dp)
        Spacer(Modifier.height(20.dp))
        when {
            tasks == null -> Waiting()
            tasks.isFailure -> Problem(tasks.exceptionOrNull(), again)
            else -> { Line(); tasks.getOrThrow().forEach { Item(taskName(it.id, it.title), stringResource(R.string.passes_at, percent(it.floor)), onClick = { trail.go("task/${it.id}") }) } }
        }
        Heading(stringResource(R.string.how_title))
        Words(stringResource(R.string.how_1), top = 8.dp)
        Words(stringResource(R.string.how_2), top = 12.dp)
        Words(stringResource(R.string.how_3), top = 12.dp)
    }
}

@Composable
fun TaskPage(account: Account, trail: Trail, id: String) {
    val (tasks, again) = rememberTasks(account)
    val task = tasks?.getOrNull()?.firstOrNull { it.id == id }
    Page(taskName(id, task?.title), trail::back) {
        if (task == null) { if (tasks == null) Waiting() else Problem(tasks.exceptionOrNull() ?: IOException(), again); return@Page }
        Heading(stringResource(R.string.you_bring), top = 20.dp)
        Words(stringResource(R.string.you_bring_text, task.input, task.answer), color = look.soft)
        if (task.labels.isNotEmpty()) Words(stringResource(R.string.answers_allowed, task.labels.joinToString(", ")), color = look.soft, top = 8.dp)
        val example = Platform.example(id)
        if (example.isNotEmpty()) Note(stringResource(R.string.example, example))
        Heading(stringResource(R.string.the_bar))
        Words(stringResource(R.string.the_bar_text, percent(task.floor)), color = look.soft)
        Spacer(Modifier.height(28.dp))
        when {
            !account.signedIn -> Big(stringResource(R.string.sign_in_to_train)) { trail.go("signin") }
            account.person == null -> if (account.trouble != null) Problem(account.trouble) else Waiting()
            account.team == null -> NewTeam(account)
            else -> {
                Big(stringResource(R.string.add_examples)) { trail.go("site/train?recipe=$id") }
                Words(stringResource(R.string.add_examples_text), style = Type.small, color = look.soft, top = 12.dp)
            }
        }
    }
}

// ---------------------------------------------------------------- models and jobs

@Composable
fun ModelItem(model: Job, trail: Trail) {
    val bar = model.floor?.let { stringResource(R.string.bar_was, percent(it)) }
    val at = day(model.finished)
    Item(taskName(model.task, model.title), listOfNotNull(at, bar).joinToString(" · ").ifEmpty { null }, model.score?.let(::percent), look.ink, onClick = { trail.go("job/${model.id}") })
}

@Composable
fun Models(account: Account, trail: Trail) {
    val scope = rememberCoroutineScope()
    LaunchedEffect(account.signedIn, account.team?.id) { account.refresh() }
    Page(stringResource(R.string.tab_models)) {
        val models = account.models
        when {
            !account.signedIn -> {
                Words(stringResource(R.string.models_signed_out), color = look.soft, top = 8.dp)
                Spacer(Modifier.height(20.dp))
                Big(stringResource(R.string.sign_in)) { trail.go("signin") }
            }
            models == null && account.trouble != null -> Problem(account.trouble) { scope.launch { account.refresh() } }
            account.person != null && account.team == null -> { Words(stringResource(R.string.team_first), color = look.soft, top = 8.dp); Spacer(Modifier.height(16.dp)); NewTeam(account) }
            models == null -> Waiting()
            models.isEmpty() -> {
                Words(stringResource(R.string.no_models), color = look.soft, top = 8.dp)
                Spacer(Modifier.height(20.dp))
                Big(stringResource(R.string.train_model)) { trail.open(Tab.TRAIN) }
            }
            else -> {
                Words(stringResource(R.string.models_text), color = look.soft, top = 8.dp)
                Spacer(Modifier.height(16.dp))
                Line()
                models.forEach { ModelItem(it, trail) }
            }
        }
    }
}

@Composable
fun JobPage(account: Account, trail: Trail, id: String) {
    var job by remember { mutableStateOf(account.jobs?.firstOrNull { it.id == id } ?: account.models?.firstOrNull { it.id == id }) }
    var error by remember { mutableStateOf<Throwable?>(null) }
    var tries by remember { mutableStateOf(0) }
    While(id to tries, 5) {
        attempt { account.platform.job(id) }.onSuccess { job = it; error = null }.onFailure { error = it; account.failed(it) }
        // Hosting starts a few minutes after the pass, so a fresh model is watched until it answers.
        error != null || job?.running != false || job?.serving == "pending"
    }
    val now = job
    Page(taskName(now?.task, now?.title), trail::back) {
        if (now == null) { if (error == null) Waiting() else Problem(error) { tries++ }; return@Page }
        Spacer(Modifier.height(20.dp))
        Relay(Modifier.fillMaxWidth().height(110.dp), part = if (now.stage == "refunded" || now.stage == "cancelled") 0f else now.part ?: 0.12f, moving = now.running)
        Words(progress(now), Modifier.semantics { liveRegion = LiveRegionMode.Polite }, Type.title, top = 20.dp)
        Words(stringResource(when {
            now.stage == "starting" && now.waiting -> R.string.lead_waiting
            now.stage == "starting" -> R.string.lead_starting
            now.stage == "training" -> R.string.lead_training
            now.stage == "checking" -> R.string.lead_checking
            now.stage == "passed" -> R.string.lead_passed
            now.stage == "refunded" -> R.string.lead_refunded
            else -> R.string.lead_cancelled
        }), color = look.soft, top = 6.dp)
        Problem(error)

        Spacer(Modifier.height(24.dp))
        Line()
        if (now.score != null && now.floor != null) Item(stringResource(R.string.quality), stringResource(if (now.passed == true) R.string.bar_passed else R.string.bar_missed, percent(now.floor)), percent(now.score), look.ink)
        else if (now.floor != null) Item(stringResource(R.string.quality), stringResource(R.string.bar_needed, percent(now.floor)))
        if (now.stage == "training" && now.total != null) Item(stringResource(R.string.steps), left(now), stringResource(R.string.of, now.done, now.total), look.ink)
        if (now.stage == "checking" && now.toCheck != null) Item(stringResource(R.string.answers_checked), stringResource(R.string.two_checkers), stringResource(R.string.of, now.checked ?: 0, now.toCheck), look.ink)
        if (now.moved > 0) Item(stringResource(R.string.moved), stringResource(R.string.moved_text), now.moved.toString(), look.ink)
        if (now.payment != null) Item(stringResource(R.string.payment), stringResource(when (now.payment) {
            "CREATED" -> R.string.pay_created
            "HELD" -> R.string.pay_held
            "SETTLED" -> R.string.pay_settled
            "REFUNDED" -> R.string.pay_refunded
            else -> R.string.pay_review
        }), rupees(now.paise), look.ink)

        if (now.ready) {
            Spacer(Modifier.height(24.dp))
            when (now.serving) {
                "ready" -> Big(stringResource(R.string.try_it)) { trail.go("try/$id") }
                "pending" -> Words(stringResource(R.string.hosting_soon), color = look.soft)
                else -> Words(stringResource(R.string.not_hosted), color = look.soft)
            }
            Spacer(Modifier.height(12.dp))
            Download(account, "ekido-model-${id.take(8)}.zip", stringResource(R.string.download_model), strong = now.serving != "ready") { uri, context, progress ->
                context.contentResolver.openOutputStream(uri, "wt")!!.use { account.platform.saveModel(id, it, progress) }
            }
        }
    }
}

@Composable
private fun left(job: Job): String? {
    val seconds = ((job.total ?: return null) - job.done) / (job.speed?.takeIf { it > 0 } ?: return null)
    val minutes = Math.ceil(seconds / 60).toInt().coerceAtLeast(1)
    return pluralStringResource(R.plurals.minutes_left, minutes, minutes)
}

/** Asks where to put the file, then writes it there. */
@Composable
fun Download(account: Account, name: String, label: String, strong: Boolean = false, save: (Uri, android.content.Context, (Long, Long) -> Unit) -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var part by remember { mutableStateOf<Int?>(null) }
    var busy by remember { mutableStateOf(false) }
    var done by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<Throwable?>(null) }
    val choose = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/zip")) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        busy = true
        error = null
        done = false
        scope.launch {
            attempt { save(uri, context) { got, size -> if (size > 0) part = (got * 100 / size).toInt() } }.onSuccess { done = true }.onFailure {
                error = it
                account.failed(it)
                runCatching { android.provider.DocumentsContract.deleteDocument(context.contentResolver, uri) }  // half a file is of no use
            }
            busy = false
            part = null
        }
    }
    Big(if (busy && part != null) stringResource(R.string.downloading_file, part!!) else label, busy = busy, strong = strong) { choose.launch(name) }
    if (busy) Words(stringResource(R.string.keep_open), style = Type.small, color = look.soft, top = 8.dp)
    if (done) Words(stringResource(R.string.saved), color = look.soft, top = 8.dp)
    Problem(error)
}

/** Type something, see what your own model says. It needs a key of the team, which this makes once and keeps on the phone. */
@Composable
fun TryPage(account: Account, id: String, back: () -> Unit) {
    val scope = rememberCoroutineScope()
    val keyboard = LocalSoftwareKeyboardController.current
    val model = account.models?.firstOrNull { it.id == id } ?: account.jobs?.firstOrNull { it.id == id }
    val team = account.team
    var text by rememberSaveable { mutableStateOf("") }
    var answer by rememberSaveable { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<Throwable?>(null) }
    // The list doesn't say which kind of key this model takes, only the job itself does.
    var mode by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(id) { attempt { account.platform.job(id) }.onSuccess { mode = it.servingKey ?: "test" }.onFailure { error = it } }
    val task = model?.task

    fun ask() {
        val kind = mode ?: return
        val owner = team ?: return
        val said = text.trim().ifEmpty { Platform.example(task) }
        if (busy || said.isEmpty()) return
        text = said
        busy = true
        error = null
        answer = null
        keyboard?.hide()
        scope.launch {
            attempt {
                val key = account.store.modelKey(owner.id, kind)
                    ?: account.platform.createKey(owner.id, "Ekido app", kind, listOf("models.predict")).also { account.store.setModelKey(owner.id, kind, it) }
                account.platform.ask(id, Platform.prompt(task, said), key)
            }.onSuccess { answer = it.trim() }.onFailure {
                error = it
                if (it is Trouble && it.code == "INVALID_KEY") account.store.setModelKey(owner.id, kind, null)  // revoked: the next try makes a new one
            }
            busy = false
        }
    }

    val hasKey = team != null && mode != null && account.store.modelKey(team.id, mode!!) != null
    Page(stringResource(R.string.try_it), back) {
        Words(taskName(task, model?.title), color = look.soft, top = 6.dp)
        Spacer(Modifier.height(20.dp))
        Entry(text, Platform.example(task).ifEmpty { stringResource(R.string.your_input) }, lines = 4) { text = it.take(4_000) }
        Spacer(Modifier.height(16.dp))
        if (!hasKey && team?.manages == false) Words(stringResource(R.string.ask_admin), color = look.soft)
        else {
            Big(stringResource(R.string.ask), busy = busy, enabled = mode != null, onClick = ::ask)
            if (!hasKey) Words(stringResource(R.string.key_note), style = Type.small, color = look.soft, top = 12.dp)
        }
        Problem(error)
        answer?.let {
            Heading(stringResource(R.string.answer))
            androidx.compose.foundation.text.selection.SelectionContainer { Note(it.ifEmpty { stringResource(R.string.empty_answer) }, top = 8.dp) }
        }
    }
}
