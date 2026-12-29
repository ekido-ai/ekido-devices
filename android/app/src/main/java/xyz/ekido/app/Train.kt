package xyz.ekido.app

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

/** One question, and the answers to it as cards. Each card shows the work itself. */
@Composable
fun Train(account: Account, trail: Trail) {
    val (tasks, again) = rememberTasks(account)
    // The cards take what is left of the screen. On a short screen, or with large letters, they keep their height and the page scrolls.
    BoxWithConstraints(Modifier.fillMaxSize()) { val room = maxHeight
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        Words(stringResource(R.string.home_title), style = Type.hero, top = 12.dp)
        Spacer(Modifier.height(24.dp))
        when {
            tasks == null -> Waiting()
            tasks.isFailure -> Problem(tasks.exceptionOrNull(), again)
            else -> Cards(tasks.getOrThrow(), (room - 176.dp).coerceIn(440.dp, 600.dp)) { trail.go("task/${it.id}") }
        }
        Spacer(Modifier.height(16.dp))
    } }
}

@Composable
private fun Cards(tasks: List<Task>, tall: Dp, open: (Task) -> Unit) {
    if (tasks.isEmpty()) return
    val pages = rememberPagerState { tasks.size }
    val touch = LocalHapticFeedback.current
    var before by remember { mutableIntStateOf(pages.settledPage) }
    LaunchedEffect(pages.settledPage) { if (pages.settledPage != before) { before = pages.settledPage; touch.performHapticFeedback(HapticFeedbackType.TextHandleMove) } }
    HorizontalPager(pages, Modifier.fillMaxWidth(), PaddingValues(start = 16.dp, end = 40.dp), pageSpacing = 12.dp, key = { tasks[it].id }) { page ->
        TaskCard(tasks[page], tall, shown = pages.settledPage == page) { open(tasks[page]) }
    }
    Spacer(Modifier.height(16.dp))
    Row(Modifier.padding(horizontal = 24.dp).clearAndSetSemantics { }, Arrangement.spacedBy(6.dp)) {
        tasks.indices.forEach { Box(Modifier.width(if (it == pages.currentPage) 28.dp else 12.dp).height(5.dp).clip(CircleShape).background(if (it == pages.currentPage) look.ink else look.rest)) }
    }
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
    Press(open, Modifier.fillMaxWidth().height(tall), shape = RoundedCornerShape(32.dp)) {
        Column(Modifier.fillMaxSize().padding(22.dp)) {
            Text(name, color = look.ink, style = Type.title.copy(fontSize = 27.sp, lineHeight = 31.sp), maxLines = 2, minLines = 2, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.height(20.dp))
            if (input.isEmpty()) Spacer(Modifier.weight(1f))
            else Column(Modifier.weight(1f).fillMaxWidth().clearAndSetSemantics { contentDescription = "$input → $answer" }) {
                Box(Modifier.padding(end = 28.dp).clip(RoundedCornerShape(22.dp, 22.dp, 22.dp, 6.dp)).background(look.rest).padding(horizontal = 18.dp, vertical = 14.dp)) {
                    Text(input, color = look.ink, style = Type.body.copy(fontSize = 17.sp), maxLines = 3, overflow = TextOverflow.Ellipsis)
                }
                // Out of the message, and down to the answer.
                Band(Modifier.padding(vertical = 6.dp).fillMaxWidth().height(112.dp), part = if (seen) 1f else 0f)
                Text(
                    answer.take(letters), Modifier.fillMaxWidth(), look.ink.copy(alpha = 0.4f + 0.6f * drawn), maxLines = 4, overflow = TextOverflow.Ellipsis,
                    style = if (answer.length <= 12) Type.hero.copy(fontSize = 52.sp, lineHeight = 54.sp) else Type.body.copy(fontSize = 19.sp, lineHeight = 26.sp, fontWeight = FontWeight.Bold),
                )
            }
            Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.CenterVertically) {
                Text(stringResource(R.string.example_passes, percent(task.floor)), color = look.soft, style = Type.small)
                Box(Modifier.size(52.dp).clip(CircleShape).background(look.saffron), Alignment.Center) { Icon(painterResource(R.drawable.go_on), null, Modifier.size(24.dp), OnSaffron) }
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
        !account.signedIn -> { { Big(stringResource(R.string.sign_in_to_train)) { trail.go("signin") } } }
        account.team != null -> { {
            Words(stringResource(R.string.add_examples_text), Modifier.padding(bottom = 12.dp), Type.small, look.soft)
            Big(stringResource(R.string.add_examples)) { trail.go("site/train?recipe=$id") }
        } }
        else -> null
    }
    Page(taskName(id, task?.title), trail::back, action) {
        if (task == null) { if (tasks == null) Waiting() else Problem(tasks.exceptionOrNull() ?: IOException(), again); return@Page }
        Try(task)
        Heading(stringResource(R.string.you_bring), top = 32.dp)
        Words(stringResource(R.string.sheet_text), color = look.soft)
        Spacer(Modifier.height(14.dp))
        Sheet(task, SAMPLES[id].orEmpty())
        if (task.labels.isNotEmpty()) Words(stringResource(R.string.answers_allowed, task.labels.joinToString(", ")), style = Type.small, color = look.soft, top = 12.dp)
        Heading(stringResource(R.string.the_bar), top = 32.dp)
        Row(Modifier.padding(horizontal = 24.dp), Arrangement.spacedBy(20.dp), Alignment.CenterVertically) {
            Text(percent(task.floor), color = look.ink, style = Type.number)
            Text(stringResource(R.string.bar_or_refund), Modifier.weight(1f), look.soft, style = Type.body)
        }
        Heading(stringResource(R.string.how_title))
        listOf(R.string.how_1, R.string.how_2, R.string.how_3).forEachIndexed { i, step ->
            Row(Modifier.padding(horizontal = 24.dp, vertical = 8.dp), Arrangement.spacedBy(16.dp)) {
                Box(Modifier.size(32.dp).clip(CircleShape).background(look.raised), Alignment.Center) { Text("${i + 1}", color = look.ink, style = Type.small.copy(fontWeight = FontWeight.Bold)) }
                Text(stringResource(step), Modifier.weight(1f).padding(top = 4.dp), look.ink, style = Type.body)
            }
        }
        if (account.signedIn && account.team == null) {
            Spacer(Modifier.height(24.dp))
            if (account.person == null) { if (account.trouble != null) Problem(account.trouble) else Waiting() } else NewTeam(account)
        }
    }
}

/** An untrained model talks on after its answer. For a task with fixed answers only the answer counts: the first one it names. */
private fun label(text: String, labels: List<String>): String =
    labels.mapNotNull { l -> text.indexOf(l, ignoreCase = true).takeIf { it >= 0 }?.let { it to l } }.minByOrNull { it.first }?.second ?: text.lineSequence().first()

/** The task, live: the owner types, and the model on this phone answers. Only where the phone already has a model. */
@Composable
private fun Try(task: Task) {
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
                .onSuccess { got -> val it = if (task.labels.isEmpty()) got else got?.let { a -> a.copy(text = label(a.text, task.labels)) }; if (it == null) problem = R.string.ask_busy else { said = it; touch.performHapticFeedback(HapticFeedbackType.LongPress) } }.onFailure { problem = R.string.ask_failed }
            busy = false
        }
    }
    Spacer(Modifier.height(20.dp))
    Column(Modifier.padding(horizontal = 16.dp).fillMaxWidth().lit(RoundedCornerShape(32.dp)).padding(vertical = 22.dp)) {
        val speak = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            result.data?.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS)?.firstOrNull()?.takeIf { it.isNotBlank() }?.let { text = it.take(600); go() }
        }
        val ears = remember { Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM).putExtra(RecognizerIntent.EXTRA_LANGUAGE, "en-IN") }
        Row(Modifier.padding(start = 22.dp, end = 16.dp).fillMaxWidth(), Arrangement.spacedBy(12.dp)) {
        BasicTextField(text, { text = it.take(600) }, Modifier.weight(1f).padding(top = 8.dp), textStyle = Type.lead.copy(fontSize = 22.sp, lineHeight = 29.sp, color = look.ink), cursorBrush = SolidColor(look.saffron), maxLines = 5)
            Round(R.drawable.speak, stringResource(R.string.speak), fill = look.rest) { runCatching { speak.launch(ears) }.onFailure { problem = R.string.no_voice } }
        }
        Band(Modifier.padding(vertical = 8.dp).fillMaxWidth().height(110.dp), part = if (busy || said != null) 1f else 0f, moving = busy)
        said?.let {
            SelectionContainer(Modifier.padding(horizontal = 22.dp)) {
                Text(it.text.ifEmpty { stringResource(R.string.empty_answer) }, color = look.ink, style = if (it.text.length <= 14) Type.hero.copy(fontSize = 48.sp, lineHeight = 52.sp) else Type.body.copy(fontSize = 19.sp, lineHeight = 27.sp, fontWeight = FontWeight.Bold))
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
private fun Sheet(task: Task, rows: List<Pair<String, String>>) {
    Column(Modifier.padding(horizontal = 16.dp).fillMaxWidth().lit(RoundedCornerShape(20.dp)).semantics(mergeDescendants = true) { }) {
        @Composable
        fun line(left: String, right: String, head: Boolean) = Row(Modifier.fillMaxWidth().background(if (head) look.rest else Color.Transparent).heightIn(min = 44.dp).padding(horizontal = 20.dp, vertical = 12.dp), Arrangement.spacedBy(16.dp)) {
            val style = if (head) Type.small.copy(fontWeight = FontWeight.Bold) else Type.small
            Text(left, Modifier.weight(0.58f), if (head) look.ink else look.soft, style = style, maxLines = 3, overflow = TextOverflow.Ellipsis)
            Text(right, Modifier.weight(0.42f), look.ink, style = style, maxLines = 3, overflow = TextOverflow.Ellipsis)
        }
        line(task.input, task.answer, head = true)
        rows.forEach { (left, right) -> line(left, right, head = false) }
    }
}
