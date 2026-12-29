package xyz.ekido.app

import android.Manifest
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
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

/** The phone's own side of Ekido: is it working, what did it earn, and one button to pause. */
@Composable
fun Earn(store: Store) {
    var joined by remember { mutableStateOf(store.deviceId != null) }
    if (!joined) { Join(store) { joined = true }; return }
    val context = LocalContext.current
    val phone = rememberPhone(store)
    var paused by remember { mutableStateOf(store.paused) }
    val now = if (paused) Now(Step.PAUSED) else phone.now
    val out = now.step == Step.BLOCKED || now.step == Step.TOO_OLD
    Page {
        Spacer(Modifier.height(32.dp))
        Relay(Modifier.fillMaxWidth().height(150.dp), part = if (now.step == Step.WORKING) 1f else 0f, moving = now.step == Step.WORKING)
        Words(WorkService.words(context, now), Modifier.semantics { liveRegion = LiveRegionMode.Polite }, Type.title, top = 20.dp)
        Words(stringResource(R.string.today), color = look.soft, top = 24.dp)
        Words(milli(phone.me?.today?.milliPaise ?: 0), style = Type.number)
        val rows = phone.me?.today?.rows ?: 0
        Words(pluralStringResource(R.plurals.rows, rows.coerceAtMost(Int.MAX_VALUE.toLong()).toInt(), rows), color = look.soft)
        Spacer(Modifier.height(24.dp))
        if (!out) Big(stringResource(if (paused) R.string.resume else R.string.pause), strong = paused) {
            paused = !paused
            store.paused = paused
            WorkService.start(context, if (paused) WorkService.PAUSE else WorkService.RESUME)
        }
        Spacer(Modifier.height(24.dp))
        Line()
        Item(stringResource(R.string.week), end = milli(phone.me?.week?.milliPaise ?: 0), endColor = look.ink)
        Item(stringResource(R.string.total), end = milli(phone.me?.total?.milliPaise ?: 0), endColor = look.ink)
        Note(stringResource(R.string.test_money))
        Heading(stringResource(R.string.when_title))
        Words(stringResource(R.string.when_text), color = look.soft)
        Heading(stringResource(R.string.proof_title))
        Words(stringResource(R.string.proof_text), color = look.soft)
    }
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
    Page {
        Spacer(Modifier.height(32.dp))
        Relay(Modifier.fillMaxWidth().height(130.dp), moving = true)
        Words(stringResource(R.string.join_title), style = Type.hero, top = 24.dp)
        Words(stringResource(R.string.join_text), color = look.soft, top = 10.dp)
        Spacer(Modifier.height(24.dp))
        Entry(code, stringResource(R.string.join_hint), keyboard = KeyboardType.Ascii, done = ::go) { code = it.take(80); problem = null }
        problem?.let { Words(stringResource(it), color = look.bad, top = 8.dp) }
        Spacer(Modifier.height(16.dp))
        Big(stringResource(R.string.join_button), busy = busy, onClick = ::go)
        Words(stringResource(R.string.join_where), style = Type.small, color = look.soft, top = 12.dp)
        Heading(stringResource(R.string.before_title))
        Words(stringResource(R.string.join_small), color = look.soft)
    }
}
