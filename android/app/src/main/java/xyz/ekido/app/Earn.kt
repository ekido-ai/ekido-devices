package xyz.ekido.app

import androidx.compose.ui.res.painterResource
import androidx.compose.material3.Icon
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.clickable
import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.os.BatteryManager
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale
import kotlinx.coroutines.launch

data class Phone(val now: Now, val me: Me?)

/** What this phone does right now, kept up to date while it is shown. */
@Composable
fun rememberPhone(store: Store): Phone {
    var phone by remember { mutableStateOf(Phone(Live.now, Live.me)) }
    While(Unit, 1) { phone = Phone(if (store.paused) Now(Step.PAUSED) else Live.now, Live.me); true }
    return phone
}

/** 250 thousandths of a paisa for a row: 100,000 of them are one rupee. */
fun milli(milliPaise: Long): String = String.format(Locale.ENGLISH, "₹%d.%02d", milliPaise / 100_000, milliPaise % 100_000 / 1_000)

/** What the phone has to be for work to start. Read from the phone itself, so the screen can show what is missing. */
private data class Ready(val charger: Boolean, val wifi: Boolean, val degrees: Int, val percent: Int) { val cool get() = degrees < 40 }

private fun ready(context: Context): Ready {
    val battery = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
    val net = context.getSystemService(ConnectivityManager::class.java)
    return Ready((battery?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) ?: 0) != 0, net.activeNetwork != null && !net.isActiveNetworkMetered, (battery?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0) ?: 0) / 10, battery?.getIntExtra(BatteryManager.EXTRA_LEVEL, 0) ?: 0)
}

private fun rows(phone: Phone): Long = phone.me?.today?.rows ?: 0

/** The phone's own side of Ekido: today's money, one button, and what is missing when it can't work. While it works, all of it is saffron. */
@Composable
fun Earn(store: Store, phone: Phone, live: Boolean, more: () -> Unit, joined: () -> Unit) {
    if (store.deviceId == null) { Join(store, joined); return }
    val context = LocalContext.current
    val touch = LocalHapticFeedback.current
    var paused by remember { mutableStateOf(store.paused) }
    var ready by remember { mutableStateOf(ready(context)) }
    While(Unit, 2) { ready = ready(context); true }
    val speed = rememberSpeed(live)
    val rounds = remember(rows(phone)) { rounds(context) }
    val best = rounds.maxOfOrNull { it.speed } ?: 0f
    val now = if (paused) Now(Step.PAUSED) else phone.now
    val out = now.step == Step.BLOCKED || now.step == Step.TOO_OLD
    val ink = if (live) OnSaffron else look.ink
    val soft = if (live) OnSaffron else look.soft
    val block = if (live) OnSaffron.copy(alpha = 0.12f) else look.raised
    val today = milli(phone.me?.today?.milliPaise ?: 0)
    val rows = rows(phone)
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        Words(WorkService.words(context, now), Modifier.semantics { liveRegion = LiveRegionMode.Polite }, Type.lead.copy(fontSize = 20.sp), ink, top = 12.dp)
        val big = when { today.length <= 5 -> 104.sp; today.length <= 6 -> 88.sp; else -> 68.sp }
        Words(today, style = Type.number.copy(fontSize = big, lineHeight = big, letterSpacing = (-4).sp), color = ink, top = 28.dp)
        Words(stringResource(R.string.today) + " · " + pluralStringResource(R.plurals.rows, rows.coerceAtMost(Int.MAX_VALUE.toLong()).toInt(), rows), color = soft, top = 4.dp)
        Spacer(Modifier.height(20.dp))
        Box(Modifier.fillMaxWidth(), Alignment.Center) {
            Band(Modifier.fillMaxWidth().height(256.dp), moving = live, band = if (live) OnSaffron else look.raised, track = look.raised, second = if (live) Color.White else look.rest, thickness = 0.20f)
            Dial(speed, best, ink, if (live) OnSaffron.copy(alpha = 0.25f) else look.rest, Modifier.size(232.dp)) { if (!out) Press(
                {
                    paused = !paused
                    store.paused = paused
                    touch.performHapticFeedback(HapticFeedbackType.LongPress)
                    WorkService.start(context, if (paused) WorkService.PAUSE else WorkService.RESUME)
                },
                Modifier.size(104.dp), shape = CircleShape, fill = if (live) Color.White else if (paused) look.saffron else look.ink,
            ) {
                val name = stringResource(if (paused) R.string.resume else R.string.pause)
                val drawn = if (live || paused) OnSaffron else look.paper
                Canvas(Modifier.size(36.dp).semantics { contentDescription = name }) {
                    if (paused) drawPath(Path().apply { moveTo(size.width * 0.2f, 0f); lineTo(size.width, size.height / 2); lineTo(size.width * 0.2f, size.height); close() }, drawn)
                    else for (x in listOf(0.12f, 0.6f)) drawRoundRect(drawn, Offset(size.width * x, 0f), Size(size.width * 0.28f, size.height), CornerRadius(size.width * 0.08f))
                }
            } }
            if (live && speed >= 1f) Row(Modifier.align(Alignment.BottomCenter), Arrangement.spacedBy(5.dp), Alignment.Bottom) {
                Text("${speed.toInt()}", color = ink, style = Type.figure.copy(fontSize = 26.sp, lineHeight = 30.sp))
                Text(stringResource(R.string.speed_unit), color = soft, style = Type.small, modifier = Modifier.padding(bottom = 3.dp))
            }
        }
        Spacer(Modifier.height(20.dp))
        Row(Modifier.padding(horizontal = 16.dp).fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
            Need(stringResource(R.string.need_charger), "${ready.percent}%", ready.charger, live, block, Modifier.weight(1f))
            Need(stringResource(R.string.need_wifi), "", ready.wifi, live, block, Modifier.weight(1f))
            Need(stringResource(R.string.need_cool), "${ready.degrees}°", ready.cool, live, block, Modifier.weight(1f))
        }
        Row(Modifier.padding(horizontal = 16.dp).padding(top = 8.dp).fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
            Sum(stringResource(R.string.week), milli(phone.me?.week?.milliPaise ?: 0), ink, soft, block, Modifier.weight(1f))
            Sum(stringResource(R.string.total), milli(phone.me?.total?.milliPaise ?: 0), ink, soft, block, Modifier.weight(1f))
        }
        if (rounds.isNotEmpty()) Column(Modifier.padding(horizontal = 16.dp).padding(top = 8.dp).fillMaxWidth().lit(Corner, block).padding(16.dp)) {
            Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.Bottom) {
                Column {
                    Text(stringResource(R.string.rounds_title), color = soft, style = Type.small)
                    Text(stringResource(R.string.rounds_best, best.toInt()), Modifier.padding(top = 2.dp), ink, style = Type.figure.copy(fontSize = 22.sp, lineHeight = 28.sp))
                }
            }
            Rounds(rounds, if (live) OnSaffron else look.saffron, if (live) OnSaffron.copy(alpha = 0.35f) else look.rest, Modifier.padding(top = 16.dp).fillMaxWidth().height(96.dp))
        }
        rounds.takeLast(5).reversed().forEach { Done(it, ink, soft) }
        Box(Modifier.padding(horizontal = 24.dp).fillMaxWidth().height(1.dp).background(ink.copy(alpha = 0.10f)))
        Row(Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = more).padding(horizontal = 24.dp, vertical = 18.dp), Arrangement.SpaceBetween, Alignment.CenterVertically) {
            Text(stringResource(R.string.how_earning), color = ink, style = Type.lead)
            Icon(painterResource(R.drawable.go_on), null, Modifier.size(20.dp), soft)
        }
        Words(stringResource(R.string.test_money), style = Type.small, color = soft, top = 0.dp)
        Spacer(Modifier.height(32.dp))
    }
}

@Composable
private fun Need(name: String, value: String, met: Boolean, live: Boolean, block: Color, modifier: Modifier) {
    val said = stringResource(if (met) R.string.need_met else R.string.need_missing)
    Column(modifier.lit(Corner, block).semantics(mergeDescendants = true) { stateDescription = said }.padding(16.dp)) {
        val ink = if (live) OnSaffron else look.ink
        val soft = look.soft
        Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.CenterVertically) { Canvas(Modifier.size(22.dp)) {
            if (met) {
                drawCircle(ink)
                val tick = Path().apply { moveTo(size.width * 0.29f, size.height * 0.52f); lineTo(size.width * 0.44f, size.height * 0.67f); lineTo(size.width * 0.72f, size.height * 0.36f) }
                drawPath(tick, if (ink == OnSaffron) Color.White else OnSaffron, style = Stroke(2.dp.toPx(), cap = StrokeCap.Round))
            } else drawCircle(soft, size.minDimension / 2 - 1.dp.toPx(), style = Stroke(2.dp.toPx()))
        }
            Text(value, color = if (met) ink else soft, style = Type.figure)
        }
        Text(name, Modifier.padding(top = 12.dp), if (met) ink else soft, style = Type.body.copy(fontWeight = FontWeight.Medium), maxLines = 1)
    }
}

@Composable
private fun Sum(name: String, amount: String, ink: Color, soft: Color, block: Color, modifier: Modifier) =
    Column(modifier.lit(Corner, block).semantics(mergeDescendants = true) { }.padding(16.dp)) {
        Text(name, color = soft, style = Type.small)
        Text(amount, Modifier.padding(top = 2.dp), ink, style = Type.figure.copy(fontSize = 22.sp, lineHeight = 28.sp))
    }

@Composable
private fun Join(store: Store, joined: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val keyboard = LocalSoftwareKeyboardController.current
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { }
    var code by rememberSaveable { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<Int?>(null) }
    fun go() {
        if (code.isBlank() || busy) return
        busy = true
        problem = null
        keyboard?.hide()
        scope.launch {
            attempt { Api(store).join(code) }.onSuccess {
                if (Build.VERSION.SDK_INT >= 33) ask.launch(Manifest.permission.POST_NOTIFICATIONS)
                WorkService.start(context)
                joined()
                Account.of(context).addThisPhone()
            }.onFailure { problem = if (it is Refused && it.code == "INVITE_INVALID") R.string.join_bad else R.string.join_offline }
            busy = false
        }
    }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        Words(stringResource(R.string.join_title), style = Type.hero, top = 12.dp)
        Band(Modifier.padding(vertical = 28.dp).fillMaxWidth().height(188.dp), moving = true, thickness = 0.20f)
        Entry(code, stringResource(R.string.join_hint), keyboard = KeyboardType.Ascii, done = ::go) { code = it.take(80); problem = null }
        problem?.let { Words(stringResource(it), color = look.bad, top = 8.dp) }
        Spacer(Modifier.height(12.dp))
        Big(stringResource(R.string.join_button), busy = busy, enabled = code.isNotBlank(), onClick = ::go)
        Words(stringResource(R.string.join_where), style = Type.small, color = look.soft, top = 12.dp)
        Words(stringResource(R.string.join_text), color = look.soft, top = 28.dp)
        Words(stringResource(R.string.join_small), style = Type.small, color = look.soft, top = 12.dp)
        Spacer(Modifier.height(32.dp))
    }
}

/** One finished round of work: when, how much, how fast. */
@Composable
private fun Done(round: Round, ink: Color, soft: Color) =
    Row(Modifier.padding(horizontal = 24.dp).fillMaxWidth().heightIn(min = 52.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        val locale = androidx.compose.ui.platform.LocalConfiguration.current.locales[0]
        val at = java.time.Instant.ofEpochSecond(round.at).atZone(java.time.ZoneId.systemDefault()).format(java.time.format.DateTimeFormatter.ofPattern("d MMM, h:mm a", locale))
        Column(Modifier.weight(1f)) {
            Text(pluralStringResource(R.plurals.rows, round.rows, round.rows), color = ink, style = Type.body)
            Text(at, color = soft, style = Type.small)
        }
        Text("${round.speed.toInt()} ${stringResource(R.string.speed_unit)}", color = soft, style = Type.small)
    }
