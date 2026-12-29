package xyz.ekido.app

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
private data class Ready(val charger: Boolean, val wifi: Boolean, val cool: Boolean)

private fun ready(context: Context): Ready {
    val battery = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
    val net = context.getSystemService(ConnectivityManager::class.java)
    return Ready((battery?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) ?: 0) != 0, net.activeNetwork != null && !net.isActiveNetworkMetered, (battery?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0) ?: 0) < 400)
}

/** The phone's own side of Ekido: today's money, one button, and what is missing when it can't work. While it works, all of it is saffron. */
@Composable
fun Earn(store: Store, phone: Phone, live: Boolean, joined: () -> Unit) {
    if (store.deviceId == null) { Join(store, joined); return }
    val context = LocalContext.current
    val touch = LocalHapticFeedback.current
    var paused by remember { mutableStateOf(store.paused) }
    var ready by remember { mutableStateOf(ready(context)) }
    While(Unit, 2) { ready = ready(context); true }
    val now = if (paused) Now(Step.PAUSED) else phone.now
    val out = now.step == Step.BLOCKED || now.step == Step.TOO_OLD
    val ink = if (live) OnSaffron else look.ink
    val soft = if (live) OnSaffron else look.soft
    val block = if (live) OnSaffron.copy(alpha = 0.12f) else look.raised
    val today = milli(phone.me?.today?.milliPaise ?: 0)
    val rows = phone.me?.today?.rows ?: 0
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        Words(WorkService.words(context, now), Modifier.semantics { liveRegion = LiveRegionMode.Polite }, Type.lead.copy(fontSize = 20.sp), ink, top = 12.dp)
        val big = when { today.length <= 5 -> 104.sp; today.length <= 6 -> 88.sp; else -> 68.sp }
        Words(today, style = Type.number.copy(fontSize = big, lineHeight = big, letterSpacing = (-4).sp), color = ink, top = 28.dp)
        Words(stringResource(R.string.today) + " · " + pluralStringResource(R.plurals.rows, rows.coerceAtMost(Int.MAX_VALUE.toLong()).toInt(), rows), color = soft, top = 4.dp)
        Spacer(Modifier.height(20.dp))
        Box(Modifier.fillMaxWidth(), Alignment.Center) {
            Relay(Modifier.fillMaxWidth().height(200.dp), moving = live, band = if (live) OnSaffron else look.raised, track = look.raised, baton = look.saffron, thickness = 0.24f)
            if (!out) Press(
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
            }
        }
        Spacer(Modifier.height(20.dp))
        Row(Modifier.padding(horizontal = 16.dp).fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
            Need(stringResource(R.string.need_charger), ready.charger, live, block, Modifier.weight(1f))
            Need(stringResource(R.string.need_wifi), ready.wifi, live, block, Modifier.weight(1f))
            Need(stringResource(R.string.need_cool), ready.cool, live, block, Modifier.weight(1f))
        }
        Row(Modifier.padding(horizontal = 16.dp).padding(top = 8.dp).fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
            Sum(stringResource(R.string.week), milli(phone.me?.week?.milliPaise ?: 0), ink, soft, block, Modifier.weight(1f))
            Sum(stringResource(R.string.total), milli(phone.me?.total?.milliPaise ?: 0), ink, soft, block, Modifier.weight(1f))
        }
        Words(stringResource(R.string.test_money), style = Type.small, color = soft, top = 16.dp)
        Text(stringResource(R.string.proof_title), Side.padding(top = 32.dp, bottom = 4.dp).semantics { heading() }, ink, style = Type.lead)
        Words(stringResource(R.string.proof_text), color = soft)
        Spacer(Modifier.height(32.dp))
    }
}

@Composable
private fun Need(name: String, met: Boolean, live: Boolean, block: Color, modifier: Modifier) {
    val said = stringResource(if (met) R.string.need_met else R.string.need_missing)
    Column(modifier.clip(RoundedCornerShape(20.dp)).background(block).semantics(mergeDescendants = true) { stateDescription = said }.padding(16.dp)) {
        val ink = if (live) OnSaffron else look.ink
        val soft = look.soft
        Canvas(Modifier.size(22.dp)) {
            if (met) {
                drawCircle(ink)
                val tick = Path().apply { moveTo(size.width * 0.29f, size.height * 0.52f); lineTo(size.width * 0.44f, size.height * 0.67f); lineTo(size.width * 0.72f, size.height * 0.36f) }
                drawPath(tick, if (ink == OnSaffron) Color.White else OnSaffron, style = Stroke(2.dp.toPx(), cap = StrokeCap.Round))
            } else drawCircle(soft, size.minDimension / 2 - 1.dp.toPx(), style = Stroke(2.dp.toPx()))
        }
        Text(name, Modifier.padding(top = 12.dp), if (met) ink else soft, style = Type.body.copy(fontWeight = FontWeight.Bold), maxLines = 1)
    }
}

@Composable
private fun Sum(name: String, amount: String, ink: Color, soft: Color, block: Color, modifier: Modifier) =
    Column(modifier.clip(RoundedCornerShape(20.dp)).background(block).semantics(mergeDescendants = true) { }.padding(16.dp)) {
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
            }.onFailure { problem = if (it is Refused && it.code == "INVITE_INVALID") R.string.join_bad else R.string.join_offline }
            busy = false
        }
    }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        Words(stringResource(R.string.join_title), style = Type.hero, top = 12.dp)
        Relay(Modifier.padding(vertical = 28.dp).fillMaxWidth().height(150.dp), moving = true, thickness = 0.24f)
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
