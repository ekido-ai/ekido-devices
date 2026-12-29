package xyz.ekido.app

import androidx.compose.ui.semantics.Role
import androidx.compose.runtime.key
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import android.content.Intent
import android.speech.RecognizerIntent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import kotlinx.coroutines.launch
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.IOException
import kotlinx.coroutines.delay

/** What goes in and what comes out, for each task. The rows are in the style of the sample files in ekido-core/experiments/recipes. */
private val SAMPLES = mapOf(
    "ticket-sorter-hinglish" to listOf("Mera refund abhi tak nahi aaya" to "refund", "Order kab tak pahunchega?" to "question", "Packet toota hua mila" to "complaint"),
    "invoice-fields" to listOf(
        "Sharma Traders, Invoice INV-102, 12/11/2026, Total Rs 4,500" to "vendor: Sharma Traders\ninvoice_no: INV-102\ntotal: 4500",
        "Gupta Stores, Bill G-88, 3/12/2026, Rs 1,250" to "vendor: Gupta Stores\ninvoice_no: G-88\ntotal: 1250",
    ),
    "product-descriptions" to listOf(
        "t-shirt, cotton, navy, size L, ribbed collar" to "This navy cotton t-shirt comes in size L and has a ribbed collar.",
        "desk lamp, aluminium, amber, 24 cm, adjustable arm" to "In amber, this aluminium desk lamp is 24 cm and has an adjustable arm.",
    ),
    "faq-bot-hinglish" to listOf("Clinic kitne baje khulta hai?" to "Clinic subah 9 se shaam 5 baje tak khula hai.", "Appointment kaise lein?" to "Reception par call karke time le sakte hain."),
    "review-sentiment" to listOf("Delivery late thi par product accha hai" to "positive", "Do din mein kharab ho gaya" to "negative", "Theek hai, jaisa photo mein tha" to "neutral"),
)

@Composable
fun rememberTasks(account: Account): Pair<Result<List<Task>>?, () -> Unit> {
    var tries by remember { mutableIntStateOf(0) }
    var tasks by remember { mutableStateOf(known?.let { Result.success(it) }) }
    LaunchedEffect(tries) { if (tasks?.isSuccess != true) { tasks = null; tasks = attempt { account.platform.tasks() }.onSuccess { known = it } } }
    return tasks to { tries++ }
}
private var known: List<Task>? = null

/** The first screen is a tool: choose a task, say something, and the phone answers. Under it is what the owner has open. */
@Composable
fun Train(account: Account, trail: Trail) {
    val context = LocalContext.current
    val (tasks, again) = rememberTasks(account)
    var chosen by rememberSaveable { mutableStateOf("") }
    var asked by remember { mutableStateOf(Asked.last(context)) }
    val drafts = remember { Draft.open(context) }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        val list = tasks?.getOrNull().orEmpty()
        val task = list.firstOrNull { it.id == chosen } ?: list.firstOrNull()
        if (task == null) { if (tasks == null) Waiting() else Problem(tasks.exceptionOrNull() ?: IOException(), again) }
        else {
            Choices(list, task) { chosen = it.id }
            key(task.id) {
                if (remember { Ask.ready(context) }) Try(task) { asked = Asked.add(context, it) }
                else Box(Modifier.padding(horizontal = 16.dp).padding(top = 14.dp)) { TaskCard(task, 400.dp, shown = true) { trail.go("task/${task.id}") } }
            }
            Spacer(Modifier.height(12.dp))
            Big(stringResource(R.string.train_on_yours)) { trail.go("bring/${task.id}") }
            Quiet(stringResource(R.string.about_task)) { trail.go("task/${task.id}") }
        }
        val running = account.jobs.orEmpty().filter { it.running }
        if (running.isNotEmpty() || drafts.isNotEmpty()) {
            Heading(stringResource(R.string.go_on_with), top = 20.dp)
            Spacer(Modifier.height(6.dp))
            running.forEach { job -> Item(taskName(job.task, job.title), stage(job), job.part?.let { "${Math.round(it * 100)}%" }, look.saffronText, onClick = { trail.go("job/${job.id}") }) }
            drafts.forEach { (id, count) -> Item(taskName(id, null), stringResource(R.string.draft_ready, count), onClick = { trail.go("bring/$id") }) }
        }
        if (asked.isNotEmpty()) {
            Heading(stringResource(R.string.you_asked), top = 20.dp)
            Spacer(Modifier.height(6.dp))
            asked.forEach { Item(it.text, taskName(it.task, null), it.answer.lineSequence().first().take(14), look.ink) }
        }
        // Someone with jobs of their own has those under Models.
        if (account.jobs.isNullOrEmpty()) {
            Heading(stringResource(R.string.live_jobs), top = 20.dp)
            Spacer(Modifier.height(6.dp))
            Item(stringResource(R.string.task_products), stringResource(R.string.job_29), "47/60", look.ink, onClick = { trail.go("story") })
            Item(stringResource(R.string.task_reviews), stringResource(R.string.job_27), "76/100", look.soft)
        }
        Spacer(Modifier.height(20.dp))
    }
}

/** The tasks side by side, in one word each. */
@Composable
private fun Choices(tasks: List<Task>, now: Task, choose: (Task) -> Unit) =
    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp), Arrangement.spacedBy(8.dp)) {
        tasks.forEach { task ->
            val on = task.id == now.id
            Box(
                Modifier.heightIn(min = 44.dp).clip(Corner).background(if (on) look.ink else Color.Transparent).border(1.dp, look.ink.copy(alpha = if (on) 0f else 0.16f), Corner)
                    .selectable(on, role = Role.Tab) { choose(task) }.padding(horizontal = 16.dp), Alignment.Center,
            ) { Text(shortName(task), color = if (on) look.paper else look.ink, style = Type.body.copy(fontWeight = FontWeight.Medium), maxLines = 1) }
        }
    }

@Composable
private fun shortName(task: Task): String = when (task.id) {
    "ticket-sorter-hinglish" -> stringResource(R.string.short_tickets)
    "invoice-fields" -> stringResource(R.string.short_invoices)
    "product-descriptions" -> stringResource(R.string.short_products)
    "faq-bot-hinglish" -> stringResource(R.string.short_faq)
    "review-sentiment" -> stringResource(R.string.short_reviews)
    else -> task.title
}

@Composable
private fun TaskCard(task: Task, tall: Dp, shown: Boolean, open: () -> Unit) {
    val name = taskName(task.id, task.title)
    val (input, answer) = SAMPLES[task.id]?.first() ?: ("" to "")
    val still = remember { !android.animation.ValueAnimator.areAnimatorsEnabled() }
    var seen by remember { mutableStateOf(still) }  // it plays once, when the card first comes to the front
    var letters by remember { mutableIntStateOf(if (still) answer.length else 0) }
    LaunchedEffect(shown) {
        if (!shown || letters >= answer.length) return@LaunchedEffect
        delay(200)
        seen = true
        delay(550)
        while (letters < answer.length) { letters += if (answer.length > 24) 2 else 1; delay(28) }
    }
    val drawn by animateFloatAsState(if (seen) 1f else 0f, label = "answer")
    Press(open, Modifier.fillMaxWidth().height(tall), shape = CardCorner) {
        Column(Modifier.fillMaxSize().padding(22.dp)) {
            Text(name, color = look.ink, style = Type.title.copy(fontSize = 22.sp, lineHeight = 28.sp, letterSpacing = (-0.4).sp), maxLines = 2, minLines = 2, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.height(20.dp))
            if (input.isEmpty()) Spacer(Modifier.weight(1f))
            else Column(Modifier.weight(1f).fillMaxWidth().clearAndSetSemantics { contentDescription = "$input → $answer" }) {
                Text(input, Modifier.padding(end = 24.dp), look.soft, style = Type.body.copy(fontSize = 17.sp, lineHeight = 25.sp), maxLines = 3, overflow = TextOverflow.Ellipsis)
                // Out of the message, and down to the answer.
                Band(Modifier.padding(vertical = 10.dp).fillMaxWidth().height(128.dp), part = if (seen) 1f else 0f)
                Text(
                    answer.take(letters), Modifier.fillMaxWidth(), look.ink.copy(alpha = 0.4f + 0.6f * drawn), maxLines = 4, overflow = TextOverflow.Ellipsis,
                    style = if (answer.length <= 12) Type.hero.copy(fontSize = 42.sp, lineHeight = 46.sp) else Type.body.copy(fontSize = 19.sp, lineHeight = 26.sp, fontWeight = FontWeight.Medium),
                )
            }
            Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.CenterVertically) {
                Text(stringResource(R.string.example_passes, percent(task.floor)), color = look.soft, style = Type.small)
                Icon(painterResource(R.drawable.go_on), null, Modifier.size(24.dp), look.saffron)
            }
        }
    }
}

/** What to bring, shown as the file itself, and what it has to reach. */
@Composable
fun TaskPage(account: Account, trail: Trail, id: String) {
    val (tasks, again) = rememberTasks(account)
    val task = tasks?.getOrNull()?.firstOrNull { it.id == id }
    val action: (@Composable ColumnScope.() -> Unit)? = when {
        task == null -> null
        else -> { { Big(stringResource(R.string.add_examples)) { trail.go("bring/$id") } } }
    }
    Page(taskName(id, task?.title), trail::back, action) {
        if (task == null) { if (tasks == null) Waiting() else Problem(tasks.exceptionOrNull() ?: IOException(), again); return@Page }
        Try(task)
        AboutTask(id) { trail.go("story") }
        Heading(stringResource(R.string.you_bring), top = 32.dp)
        Words(stringResource(R.string.sheet_text), color = look.soft)
        Spacer(Modifier.height(14.dp))
        Sheet(task)
        if (task.labels.isNotEmpty()) Words(stringResource(R.string.answers_allowed, task.labels.joinToString(", ")), style = Type.small, color = look.soft, top = 12.dp)
        Heading(stringResource(R.string.the_bar), top = 32.dp)
        Row(Modifier.padding(horizontal = 24.dp), Arrangement.spacedBy(20.dp), Alignment.CenterVertically) {
            Text(percent(task.floor), color = look.ink, style = Type.number)
            Text(stringResource(R.string.bar_or_refund), Modifier.weight(1f), look.soft, style = Type.body)
        }
    }
}

/** An untrained model talks on after its answer. For a task with fixed answers only the answer counts: the first one it names. */
private fun label(text: String, labels: List<String>): String =
    labels.mapNotNull { l -> text.indexOf(l, ignoreCase = true).takeIf { it >= 0 }?.let { it to l } }.minByOrNull { it.first }?.second ?: text.lineSequence().first()

/** The task, live: the owner types, and the model on this phone answers. Only where the phone already has a model. */
@Composable
private fun Try(task: Task, answered: (Question) -> Unit = {}) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val keyboard = LocalSoftwareKeyboardController.current
    val touch = LocalHapticFeedback.current
    val able = remember { Ask.ready(context) }
    if (!able) return
    var text by rememberSaveable { mutableStateOf(Platform.example(task.id)) }
    var said by remember { mutableStateOf<Said?>(null) }
    var problem by remember { mutableStateOf<Int?>(null) }
    var busy by remember { mutableStateOf(false) }
    fun go() {
        if (busy || text.isBlank()) return
        busy = true
        said = null
        problem = null
        keyboard?.hide()
        scope.launch {
            attempt { Ask.ask(context, Platform.prompt(task.id, text), if (task.labels.isEmpty()) 80 else 8) }
                .onSuccess { got -> val it = if (task.labels.isEmpty()) got else got?.let { a -> a.copy(text = label(a.text, task.labels)) }; if (it == null) problem = R.string.ask_busy else { said = it; answered(Question(task.id, text.trim(), it.text)); touch.performHapticFeedback(HapticFeedbackType.LongPress) } }.onFailure { problem = R.string.ask_failed }
            busy = false
        }
    }
    Spacer(Modifier.height(14.dp))
    Column(Modifier.padding(horizontal = 16.dp).fillMaxWidth().lit(CardCorner).padding(vertical = 22.dp)) {
        val speak = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            result.data?.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS)?.firstOrNull()?.takeIf { it.isNotBlank() }?.let { text = it.take(600); go() }
        }
        val ears = remember { Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM).putExtra(RecognizerIntent.EXTRA_LANGUAGE, "en-IN") }
        Row(Modifier.padding(start = 22.dp, end = 16.dp).fillMaxWidth(), Arrangement.spacedBy(12.dp)) {
        BasicTextField(text, { text = it.take(600) }, Modifier.weight(1f).padding(top = 8.dp), textStyle = Type.lead.copy(fontSize = 22.sp, lineHeight = 29.sp, color = look.ink), cursorBrush = SolidColor(look.saffron), maxLines = 5)
            Round(R.drawable.speak, stringResource(R.string.speak)) { runCatching { speak.launch(ears) }.onFailure { problem = R.string.no_voice } }
        }
        Band(Modifier.padding(vertical = 8.dp).fillMaxWidth().height(110.dp), part = if (busy || said != null) 1f else 0f, moving = busy)
        said?.let {
            SelectionContainer(Modifier.padding(horizontal = 22.dp)) {
                Text(it.text.ifEmpty { stringResource(R.string.empty_answer) }, color = look.ink, style = if (it.text.length <= 14) Type.hero.copy(fontSize = 48.sp, lineHeight = 52.sp) else Type.body.copy(fontSize = 19.sp, lineHeight = 27.sp, fontWeight = FontWeight.Medium))
            }
            Text(stringResource(R.string.asked_here, String.format(java.util.Locale.ENGLISH, "%.1f", it.milliseconds / 1000.0)), Modifier.padding(horizontal = 22.dp).padding(top = 10.dp), look.soft, style = Type.small)
        }
        problem?.let { Text(stringResource(it), Modifier.padding(horizontal = 22.dp), look.bad, style = Type.body) }
        Spacer(Modifier.height(18.dp))
        Big(stringResource(R.string.ask_phone), busy = busy, enabled = text.isNotBlank(), light = true, onClick = ::go)
    }
}

/** The first rows of the file someone would bring, with the two column names the server expects. */
@Composable
fun Sheet(task: Task) {
    val rows = SAMPLES[task.id].orEmpty()
    Column(Modifier.padding(horizontal = 16.dp).fillMaxWidth().lit(Corner).semantics(mergeDescendants = true) { }) {
        @Composable
        fun line(left: String, right: String, head: Boolean) = Row(Modifier.fillMaxWidth().background(if (head) look.rest else Color.Transparent).heightIn(min = 44.dp).padding(horizontal = 20.dp, vertical = 12.dp), Arrangement.spacedBy(16.dp)) {
            val style = if (head) Type.small.copy(fontWeight = FontWeight.Medium) else Type.small
            Text(left, Modifier.weight(0.58f), if (head) look.ink else look.soft, style = style, maxLines = 3, overflow = TextOverflow.Ellipsis)
            Text(right, Modifier.weight(0.42f), look.ink, style = style, maxLines = 3, overflow = TextOverflow.Ellipsis)
        }
        line(task.input, task.answer, head = true)
        rows.forEach { (left, right) -> line(left, right, head = false) }
    }
}
