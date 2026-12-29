package xyz.ekido.app

import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.IOException
import java.net.URL
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private const val LARGEST = 20_000_000

/** From a customer's examples to a running job: bring them, see what is taken out, see the price, pay. */
@Composable
fun BringPage(account: Account, trail: Trail, id: String) {
    val (tasks, again) = rememberTasks(account)
    val task = tasks?.getOrNull()?.firstOrNull { it.id == id }
    if (task == null) { Page(null, trail::back) { if (tasks == null) Waiting() else Problem(tasks.exceptionOrNull() ?: IOException(), again) }; return }

    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val draft = remember(id) { Draft(context, id) }
    var clean by remember { mutableStateOf<List<Clean>?>(null) }
    var fault by remember { mutableStateOf<Fault?>(null) }
    var error by remember { mutableStateOf<Throwable?>(null) }
    var busy by remember { mutableStateOf(false) }
    var typing by rememberSaveable { mutableStateOf(false) }
    var price by remember { mutableStateOf<Price?>(null) }
    var order by remember { mutableStateOf<Order?>(null) }
    var starting by remember { mutableStateOf(false) }

    LaunchedEffect(draft.rows) {
        clean = null
        val rows = draft.rows
        attempt { Bring.clean(rows, task) }.onSuccess { clean = it }.onFailure { error = it }
    }
    fun take(text: String) { val (rows, bad) = Bring.read(text, task); fault = bad; if (bad == null) draft.set(rows) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        error = null
        fault = null
        scope.launch {
            attempt {
                val bytes = context.contentResolver.openInputStream(uri)!!.use { it.readBytesUpTo(LARGEST) }
                String(bytes)
            }.onSuccess(::take).onFailure { error = it }
        }
    }
    fun demo() {
        error = null
        fault = null
        scope.launch { attempt { URL(BuildConfig.SITE + "/demo/kirana-20-20.csv").openConnection().apply { connectTimeout = 15_000; readTimeout = 30_000 }.getInputStream().use { String(it.readBytesUpTo(1_000_000)) } }.onSuccess(::take).onFailure { error = it } }
    }
    fun ask() {
        val values = clean ?: return
        val team = account.team
        if (!account.signedIn || team == null) { trail.go(if (account.signedIn) "account" else "signin"); return }
        if (busy) return
        busy = true
        error = null
        scope.launch {
            attempt {
                val (train, test) = Bring.parted(draft.rows, values)
                val counts = values.flatMap { it.removed.entries }.groupBy({ it.key }, { it.value }).mapValues { it.value.sum() }
                account.platform.price(team.id, account.platform.upload(team.id, task, train, test, counts))
            }.onSuccess { price = it }.onFailure { error = it; account.failed(it) }
            busy = false
        }
    }
    val late = stringResource(R.string.paid_late)
    val slow = stringResource(R.string.pay_slow)
    /** The server learns of the payment from Razorpay itself, never from this phone. So it is asked until it knows. */
    fun paid(paid: Order, price: Price) {
        val team = account.team ?: return
        order = null
        starting = true
        scope.launch {
            var asked = false
            var job: String? = null
            for (i in 0 until 180) {
                if (!asked && i >= 60) break
                val now = attempt { account.platform.order(paid.id) }.getOrNull()
                job = now?.job
                if (job != null) break
                if (now?.error == "QUOTE_EXPIRED") { error = Trouble(0, "QUOTE_EXPIRED", late); break }
                if (!asked && now?.status == "HELD") {
                    asked = true
                    val begun = attempt { account.platform.start(team.id, price.id) }
                    begun.onSuccess { job = it }.onFailure { if (it is Trouble) error = it }
                    if (job != null || error != null) break
                }
                delay(2_000)
            }
            starting = false
            val started = job
            if (started != null) { draft.set(emptyList()); account.refresh(); trail.replace("job/$started") } else if (error == null) error = Trouble(0, "SLOW", slow)
        }
    }

    order?.let { o -> Checkout(o, taskName(id, task.title), closed = { order = null }) { paid(o, price!!) }; return }
    if (starting) {
        BackHandler { }  // the money is on its way: leaving now would only hide what happens to it
        Page { Words(stringResource(R.string.starting_job), style = Type.hero, top = 40.dp); Band(Modifier.padding(vertical = 40.dp).fillMaxWidth().height(220.dp), moving = true); Words(stringResource(R.string.starting_text), color = look.soft) }
        return
    }
    price?.let { p ->
        BackHandler { price = null }
        PricePage(p, busy, error, back = { price = null }) {
            busy = true
            error = null
            scope.launch { attempt { account.platform.pay(p.id) }.onSuccess { order = it }.onFailure { error = it }; busy = false }
        }
        return
    }
    if (typing) { BackHandler { typing = false }; TypeOne(task, draft.rows.size, close = { typing = false }) { draft.set(draft.rows.filter { it.test == null } + it) }; return }

    val rows = draft.rows
    val values = clean
    val faults = if (values == null || rows.isEmpty()) emptyList() else remember(values) { Bring.faults(rows, values, task) }
    Page(null, trail::back, bottom = if (rows.isEmpty()) null else { {
        Big(stringResource(R.string.see_price), busy = busy || values == null, enabled = faults.isEmpty(), onClick = ::ask)
        Words(stringResource(R.string.only_clean), style = Type.small, color = look.soft, top = 10.dp)
    } }) {
        if (rows.isEmpty()) {
            Words(stringResource(R.string.bring_title), style = Type.hero, top = 20.dp)
            Words(stringResource(R.string.sheet_text), color = look.soft, top = 12.dp)
            Spacer(Modifier.height(20.dp))
            Sheet(task)
        } else {
            Words("${rows.size}", style = Type.number.copy(fontSize = 104.sp, lineHeight = 108.sp, letterSpacing = (-4).sp), top = 12.dp)
            Words(stringResource(R.string.examples_ready), style = Type.lead)
            Removed(values)
        }
        fault?.let { Words(says(it, task), color = look.bad, top = 16.dp) }
        faults.take(5).forEach { Words(says(it, task), color = look.bad, top = 12.dp) }
        if (faults.size > 5) Words(stringResource(R.string.more_faults, faults.size - 5), color = look.bad, top = 12.dp)
        Problem(error)
        Spacer(Modifier.height(20.dp))
        Big(stringResource(if (rows.isEmpty()) R.string.choose_file else R.string.other_file), strong = rows.isEmpty()) { pick.launch(arrayOf("*/*")) }
        Spacer(Modifier.height(8.dp))
        Big(stringResource(R.string.type_them), strong = false) { typing = true }
        if (rows.isEmpty() && id == "ticket-sorter-hinglish") Quiet(stringResource(R.string.use_demo), onClick = ::demo)
        if (rows.isNotEmpty() && values != null) {
            Heading(stringResource(R.string.what_is_sent))
            Spacer(Modifier.height(10.dp))
            values.take(30).forEachIndexed { i, v -> Row1(v) { draft.set(draft.rows.filterIndexed { at, _ -> at != i }) } }
            if (values.size > 30) Words(stringResource(R.string.and_more, values.size - 30), color = look.soft, top = 8.dp)
            Quiet(stringResource(R.string.start_over)) { draft.set(emptyList()) }
        }
    }
}

/** What was taken out, by kind. This is the promise of the page, so it is said even when nothing was found. */
@Composable
private fun Removed(values: List<Clean>?) {
    if (values == null) { Words(stringResource(R.string.cleaning), color = look.soft, top = 12.dp); return }
    val counts = values.flatMap { it.removed.entries }.groupBy({ it.key }, { it.value }).mapValues { it.value.sum() }
    Words(stringResource(if (counts.isEmpty()) R.string.none_removed else R.string.were_removed), color = look.soft, top = 12.dp)
    if (counts.isNotEmpty()) FlowRow(Modifier.padding(horizontal = 24.dp).padding(top = 10.dp), Arrangement.spacedBy(8.dp), Arrangement.spacedBy(8.dp)) {
        counts.entries.sortedByDescending { it.value }.forEach { (kind, n) ->
            Text("$n  ${kindName(kind)}", Modifier.lit(CircleShape).padding(horizontal = 14.dp, vertical = 8.dp), look.ink, style = Type.small.copy(fontWeight = FontWeight.Medium))
        }
    }
}

@Composable
private fun kindName(kind: String): String = stringResource(when (kind) {
    "NAME" -> R.string.kind_name
    "PHONE" -> R.string.kind_phone
    "EMAIL" -> R.string.kind_email
    "ADDRESS" -> R.string.kind_address
    "UPI_ID" -> R.string.kind_upi
    else -> R.string.kind_id
})

@Composable
private fun Row1(row: Clean, remove: () -> Unit) =
    Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp).fillMaxWidth().lit(Corner).padding(start = 20.dp, top = 14.dp, bottom = 14.dp, end = 8.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(row.input, color = look.soft, style = Type.small, maxLines = 3, overflow = TextOverflow.Ellipsis)
            Text(row.answer, Modifier.padding(top = 4.dp), look.ink, style = Type.body.copy(fontWeight = FontWeight.Medium), maxLines = 3, overflow = TextOverflow.Ellipsis)
        }
        val name = stringResource(R.string.remove)
        Box(Modifier.size(44.dp).clip(CircleShape).clickable(onClickLabel = name, role = Role.Button, onClick = remove), Alignment.Center) { Text("×", color = look.soft, style = Type.lead.copy(fontSize = 24.sp)) }
    }

/** One example after another, fast: the labels are buttons, and the field is ready again after each one. */
@Composable
private fun TypeOne(task: Task, have: Int, close: () -> Unit, add: (Example) -> Unit) {
    var input by rememberSaveable { mutableStateOf("") }
    var answer by rememberSaveable { mutableStateOf("") }
    fun keep(with: String) { if (input.isNotBlank() && with.isNotBlank()) { add(Example(input.trim(), with.trim())); input = ""; answer = "" } }
    Page(null, close, bottom = if (task.labels.isEmpty()) { { Big(stringResource(R.string.add_it), enabled = input.isNotBlank() && answer.isNotBlank()) { keep(answer) } } } else null) {
        Words(if (have < Bring.ROWS) stringResource(R.string.typed_of, have, Bring.ROWS) else "$have", style = Type.hero, top = 16.dp)
        Box(Modifier.padding(horizontal = 24.dp).padding(top = 16.dp, bottom = 24.dp).fillMaxWidth().height(8.dp).clip(CircleShape).background(look.rest)) {
            Box(Modifier.fillMaxWidth((have / Bring.ROWS.toFloat()).coerceIn(0f, 1f)).height(8.dp).clip(CircleShape).background(look.saffron))
        }
        Entry(input, Platform.example(task.id).ifEmpty { task.input }, lines = 3) { input = it.take(8_000) }
        if (task.labels.isEmpty()) { Spacer(Modifier.height(12.dp)); Entry(answer, stringResource(R.string.right_answer), lines = 3) { answer = it.take(8_000) } }
        else {
            Heading(stringResource(R.string.right_answer), top = 24.dp)
            FlowRow(Modifier.padding(horizontal = 16.dp).padding(top = 8.dp), Arrangement.spacedBy(8.dp), Arrangement.spacedBy(8.dp)) {
                task.labels.forEach { label -> Press({ keep(label) }, enabled = input.isNotBlank(), shape = Corner) { Text(label, Modifier.padding(horizontal = 20.dp, vertical = 16.dp), if (input.isNotBlank()) look.ink else look.soft, style = Type.lead) } }
            }
        }
    }
}

@Composable
private fun PricePage(price: Price, busy: Boolean, error: Throwable?, back: () -> Unit, pay: () -> Unit) = Page(null, back, bottom = {
    Big(stringResource(R.string.pay, rupees(price.total)), busy = busy, onClick = pay)
    Words(stringResource(R.string.test_pay), style = Type.small, color = look.soft, top = 10.dp)
}) {
    Words(stringResource(R.string.the_price), style = Type.lead, color = look.soft, top = 20.dp)
    val total = rupees(price.total)
    val big = if (total.length <= 7) 76.sp else 56.sp
    Words(total, style = Type.number.copy(fontSize = big, lineHeight = big), top = 4.dp)
    Band(Modifier.padding(vertical = 16.dp).fillMaxWidth().height(170.dp))
    Item(stringResource(R.string.price_training), end = rupees(price.training), endColor = look.ink)
    Item(stringResource(R.string.price_gst), end = rupees(price.gst), endColor = look.ink)
    Item(stringResource(R.string.price_time), stringResource(R.string.price_time_text), stringResource(R.string.minutes, price.minutes), look.ink)
    Note(price.terms.ifEmpty { stringResource(R.string.refund_promise) } + "\n" + stringResource(R.string.refund_promise))
    Problem(error)
}

@Composable
private fun says(fault: Fault, task: Task): String = when (fault.what) {
    Wrong.TOO_FEW -> stringResource(R.string.wrong_few, Bring.ROWS)
    Wrong.TOO_FEW_TEST -> stringResource(R.string.wrong_test, Bring.TEST_ROWS)
    Wrong.NO_TRAIN -> stringResource(R.string.wrong_train)
    Wrong.EMPTY -> stringResource(R.string.wrong_empty, fault.row)
    Wrong.LONG -> stringResource(R.string.wrong_long, fault.row)
    Wrong.LABEL -> stringResource(R.string.wrong_label, fault.row, task.labels.joinToString(", "))
    Wrong.LEAK -> stringResource(R.string.wrong_leak, fault.row)
    Wrong.COLUMNS -> stringResource(R.string.wrong_columns, task.input, task.answer)
    Wrong.QUOTE -> stringResource(R.string.wrong_quote)
    Wrong.NO_ROWS -> stringResource(R.string.wrong_rows)
    Wrong.TOO_MANY -> stringResource(R.string.wrong_many)
}
