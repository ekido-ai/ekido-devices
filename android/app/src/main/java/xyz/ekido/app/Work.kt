package xyz.ekido.app

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Runs [block] again and again while the screen can be seen. */
@Composable
fun While(key: Any?, seconds: Long, block: suspend () -> Boolean) {
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(key) { owner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { while (block()) delay(seconds * 1000) } }
}

@Composable
fun stage(job: Job): String = stringResource(when (job.stage) {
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

// ---------------------------------------------------------------- models and jobs

/** What trains now, big and saffron, and under it what is finished. Without an account this tab is the sign-in itself. */
@Composable
fun Models(account: Account, trail: Trail) {
    if (!account.signedIn) { SignIn(account, title = stringResource(R.string.models_signed_out), below = { RealJob { trail.go("story") } }) { }; return }
    val scope = rememberCoroutineScope()
    While(account.team?.id, 10) { account.refresh(); account.signedIn }
    val jobs = account.jobs
    val models = account.models
    Page {
        when {
            account.person != null && account.team == null -> { Words(stringResource(R.string.team_first), style = Type.title, top = 12.dp); Spacer(Modifier.height(16.dp)); NewTeam(account) }
            jobs == null || models == null -> if (account.trouble != null) Problem(account.trouble) { scope.launch { account.refresh() } } else Waiting()
            else -> {
                Problem(account.trouble)
                val running = jobs.filter { it.running }
                running.forEach { Running(it) { trail.go("job/${it.id}") } }
                if (models.isEmpty() && running.isEmpty()) {
                    Words(stringResource(R.string.no_models), style = Type.title, top = 12.dp)
                    Band(Modifier.padding(vertical = 32.dp).fillMaxWidth().height(188.dp), part = 0f, thickness = 0.20f)
                    Big(stringResource(R.string.train_model)) { trail.open(Tab.TRAIN) }
                }
                models.forEach { Model(it) { trail.go("job/${it.id}") } }
                val past = jobs.filter { job -> !job.running && models.none { it.id == job.id } }.take(5)
                if (past.isNotEmpty()) {
                    Heading(stringResource(R.string.earlier))
                    Spacer(Modifier.height(8.dp))
                    past.forEach { job -> Item(taskName(job.task, job.title), stage(job), job.score?.let(::percent), onClick = { trail.go("job/${job.id}") }) }
                }
            }
        }
    }
}

@Composable
private fun Running(job: Job, open: () -> Unit) =
    Press(open, Modifier.padding(horizontal = 16.dp, vertical = 6.dp).fillMaxWidth(), shape = CardCorner, fill = look.saffron) {
        Column(Modifier.fillMaxWidth().padding(vertical = 24.dp)) {
            Text(taskName(job.task, job.title), Modifier.padding(horizontal = 24.dp), OnSaffron, style = Type.lead)
            job.part?.let { Text("${Math.round(it * 100)}%", Modifier.padding(horizontal = 24.dp), OnSaffron, style = Type.number) }
            Text(stage(job), Modifier.padding(horizontal = 24.dp), OnSaffron, style = Type.body)
            Band(Modifier.padding(top = 16.dp).fillMaxWidth().height(112.dp), part = job.part ?: 0.12f, moving = true, band = OnSaffron, track = Color(0xFFD94400), second = Color.White)
        }
    }

@Composable
private fun Model(model: Job, open: () -> Unit) =
    Press(open, Modifier.padding(horizontal = 16.dp, vertical = 6.dp).fillMaxWidth(), shape = CardCorner) {
        Row(Modifier.fillMaxWidth().padding(24.dp), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(taskName(model.task, model.title), color = look.ink, style = Type.lead.copy(fontSize = 20.sp))
                val under = listOfNotNull(day(model.finished), model.floor?.let { stringResource(R.string.bar_was, percent(it)) }).joinToString(" · ")
                if (under.isNotEmpty()) Text(under, Modifier.padding(top = 4.dp), look.soft, style = Type.small)
            }
            model.score?.let { Text(percent(it), color = look.ink, style = Type.number.copy(fontSize = 48.sp, lineHeight = 52.sp)) }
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
        val big = now.score ?: now.part?.toDouble()?.takeIf { now.running }
        if (big != null) Words(percent(big), Modifier.semantics { liveRegion = LiveRegionMode.Polite }, Type.number.copy(fontSize = 104.sp, lineHeight = 108.sp, letterSpacing = (-4).sp), top = 16.dp)
        Words(stage(now), style = Type.lead.copy(fontSize = 20.sp), top = if (big == null) 16.dp else 0.dp)
        Band(Modifier.padding(vertical = 20.dp).fillMaxWidth().height(162.dp), part = if (now.stage == "refunded" || now.stage == "cancelled") 0f else now.part ?: 0.12f, moving = now.running, thickness = 0.20f)
        Problem(error)
        Moments(now)
        if (now.floor != null) Note(if (now.score != null) stringResource(if (now.passed == true) R.string.bar_passed else R.string.bar_missed, percent(now.floor)) else stringResource(R.string.bar_needed, percent(now.floor)), top = 28.dp)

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
        // The server makes an invoice only for a payment that is held or settled.
        val order = now.order
        val team = account.team
        if (order != null && team != null && (now.payment == "HELD" || now.payment == "SETTLED")) {
            Spacer(Modifier.height(8.dp))
            Download(account, "ekido-invoice-${id.take(8)}.pdf", stringResource(R.string.get_invoice), kind = "application/pdf") { uri, context, _ ->
                context.contentResolver.openOutputStream(uri, "wt")!!.use { account.platform.saveInvoice(team.id, order, it) }
            }
        }
    }
}

/** Paid, trained, checked, ready: the job as one line, with what happens now in the light. */
@Composable
private fun Moments(job: Job) {
    val at = when (job.stage) { "starting", "training" -> 1; "checking" -> 2; else -> 3 }
    val failed = job.stage == "refunded" || job.stage == "cancelled"
    fun moment(i: Int) = when { i < at || (i == at && job.stage == "passed") -> Moment.DONE; i == at && failed -> Moment.FAILED; i == at -> Moment.NOW; else -> Moment.AHEAD }
    if (job.payment != null) Step(stringResource(R.string.payment), if (job.payment == "CREATED") Moment.AHEAD else Moment.DONE, end = rupees(job.paise)) {
        Under(stringResource(when (job.payment) {
            "CREATED" -> R.string.pay_created
            "HELD" -> R.string.pay_held
            "SETTLED" -> R.string.pay_settled
            "REFUNDED" -> R.string.pay_refunded
            else -> R.string.pay_review
        }))
    }
    Step(stringResource(if (job.stage == "starting") R.string.stage_starting else R.string.stage_training), moment(1), end = job.total?.takeIf { job.stage == "training" }?.let { stringResource(R.string.of, job.done, it) }) {
        if (at == 1) Under(stringResource(when { job.stage == "training" -> R.string.lead_training; job.waiting -> R.string.lead_waiting; else -> R.string.lead_starting }))
        if (job.stage == "training") left(job)?.let { Under(it) }
        if (job.moved > 0) Under(stringResource(R.string.moved_text))
    }
    Step(stringResource(R.string.stage_checking), moment(2), end = job.toCheck?.takeIf { at == 2 }?.let { stringResource(R.string.of, job.checked ?: 0, it) }) { if (at == 2) Under(stringResource(R.string.lead_checking)) }
    Step(if (failed) stage(job) else stringResource(R.string.stage_passed), moment(3), last = true) {
        if (at == 3) Under(stringResource(when (job.stage) { "passed" -> R.string.lead_passed; "refunded" -> R.string.lead_refunded; else -> R.string.lead_cancelled }))
    }
}

@Composable
private fun Under(text: String) = Text(text, Modifier.padding(top = 4.dp), look.soft, style = Type.body)

@Composable
private fun left(job: Job): String? {
    val seconds = ((job.total ?: return null) - job.done) / (job.speed?.takeIf { it > 0 } ?: return null)
    val minutes = Math.ceil(seconds / 60).toInt().coerceAtLeast(1)
    return pluralStringResource(R.plurals.minutes_left, minutes, minutes)
}

/** Asks where to put the file, then writes it there. */
@Composable
fun Download(account: Account, name: String, label: String, strong: Boolean = false, kind: String = "application/zip", save: (Uri, android.content.Context, (Long, Long) -> Unit) -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var part by remember { mutableStateOf<Int?>(null) }
    var busy by remember { mutableStateOf(false) }
    var done by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<Throwable?>(null) }
    val choose = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument(kind)) { uri ->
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
