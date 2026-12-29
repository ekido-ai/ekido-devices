package xyz.ekido.app

import android.content.ClipboardManager
import android.content.Intent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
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
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch

/** Email in, code out. The code is typed here; the link in the same email can be opened with the app, shared to it, or pasted here. */
@Composable
fun SignIn(account: Account, title: String? = null, back: (() -> Unit)? = null, below: @Composable () -> Unit = {}, done: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val keyboard = LocalSoftwareKeyboardController.current
    val touch = LocalHapticFeedback.current
    val here = remember { FocusRequester() }
    var email by rememberSaveable { mutableStateOf(account.store.asked ?: "") }
    var sent by rememberSaveable { mutableStateOf(account.store.asked != null) }
    var link by rememberSaveable { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var badEmail by remember { mutableStateOf(false) }
    var badLink by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<Throwable?>(null) }

    fun send() {
        val to = email.trim()
        error = null
        badEmail = !Regex("[^@\\s]{1,64}@[^@\\s]{1,253}\\.[^@\\s]{2,}").matches(to)
        if (badEmail || busy) return
        busy = true
        keyboard?.hide()
        scope.launch {
            attempt { account.platform.sendLink(to) }.onSuccess { account.store.asked = to; sent = true; link = "" }.onFailure { error = it }
            busy = false
        }
    }

    fun use(text: String) {
        val code = Platform.codeIn(text)
        error = null
        badLink = code == null
        if (code == null || busy) return
        busy = true
        keyboard?.hide()
        scope.launch {
            account.signIn(code, email.trim()).onSuccess { touch.performHapticFeedback(HapticFeedbackType.LongPress); done() }.onFailure { error = it; link = "" }
            busy = false
        }
    }

    // Opened on purpose, so the keyboard comes by itself. Under Models it waits for a touch.
    LaunchedEffect(sent) { if (back != null || sent) runCatching { here.requestFocus() } }
    Page(back = back) {
        if (!sent) {
            Words(title ?: stringResource(R.string.signin_title), style = Type.hero, top = if (back == null) 12.dp else 24.dp)
            BasicTextField(
                email, { email = it.take(320); badEmail = false }, Modifier.padding(horizontal = 24.dp).padding(top = 40.dp).fillMaxWidth().focusRequester(here), enabled = !busy, singleLine = true,
                textStyle = Type.title.copy(fontSize = 26.sp, color = look.ink), cursorBrush = SolidColor(look.saffron), keyboardActions = KeyboardActions(onDone = { send() }),
                keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, keyboardType = KeyboardType.Email, imeAction = ImeAction.Done),
            ) { field ->
                Box(Modifier.heightIn(min = 48.dp), Alignment.CenterStart) {
                    if (email.isEmpty()) Text(stringResource(R.string.email_hint), color = look.soft.copy(alpha = 0.7f), style = Type.title.copy(fontSize = 26.sp), maxLines = 1)
                    field()
                }
            }
            if (badEmail) Words(stringResource(R.string.bad_email), color = look.bad, top = 4.dp)
            Problem(error)
            Spacer(Modifier.height(20.dp))
            Big(stringResource(R.string.send_link), busy = busy, onClick = ::send)
            Words(stringResource(R.string.new_here), style = Type.small, color = look.soft, top = 14.dp)
            below()
        } else {
            Words(stringResource(R.string.sent_title), style = Type.hero, top = if (back == null) 12.dp else 24.dp)
            Words(stringResource(R.string.sent_text, email.trim()), color = look.soft, top = 12.dp)
            Digits(link, !busy, Modifier.padding(top = 28.dp).focusRequester(here)) {
                link = it
                error = null
                badLink = false
                if (it.length == Platform.DIGITS) use(it)
            }
            if (badLink) Words(stringResource(R.string.bad_link), color = look.bad, top = 12.dp)
            Problem(error)
            Spacer(Modifier.height(24.dp))
            Big(stringResource(R.string.open_mail), busy = busy) {
                runCatching { context.startActivity(Intent.makeMainSelectorActivity(Intent.ACTION_MAIN, Intent.CATEGORY_APP_EMAIL).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
            }
            Spacer(Modifier.height(8.dp))
            Big(stringResource(R.string.paste_link), enabled = !busy, strong = false) {
                use(context.getSystemService(ClipboardManager::class.java).primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()?.take(2_000) ?: "")
            }
            Words(stringResource(R.string.link_text), style = Type.small, color = look.soft, top = 12.dp)
            Spacer(Modifier.height(12.dp))
            Quiet(stringResource(R.string.send_again), enabled = !busy, onClick = ::send)
            Quiet(stringResource(R.string.other_email), enabled = !busy) { account.store.asked = null; sent = false; error = null; link = "" }
        }
    }
}

/** Six boxes, one hidden field. */
@Composable
private fun Digits(value: String, enabled: Boolean, modifier: Modifier, change: (String) -> Unit) {
    val name = stringResource(R.string.link_label)
    BasicTextField(
        value, { typed -> change(typed.filter { it in '0'..'9' }.take(Platform.DIGITS)) }, modifier.padding(horizontal = 16.dp).fillMaxWidth().semantics { contentDescription = name }, enabled = enabled, singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Done),
    ) {
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
            repeat(Platform.DIGITS) { i ->
                val next = i == value.length && enabled
                Box(
                    Modifier.weight(1f).height(68.dp).clip(Corner).background(look.raised).border(2.dp, if (next) look.saffron else Color.Transparent, Corner), Alignment.Center,
                ) { Text(value.getOrNull(i)?.toString() ?: "", color = look.ink, style = Type.title) }
            }
        }
    }
}

/**
 * The app was opened by a sign-in link. If this phone asked for one, it signs in at once. Otherwise it asks first: a link sent by
 * somebody else would sign the reader in to that person's account.
 */
@Composable
fun Arriving(account: Account, code: String, done: () -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<Throwable?>(null) }
    fun go() {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            account.signIn(code).onSuccess { done() }.onFailure { error = it }
            busy = false
        }
    }
    LaunchedEffect(code) { if (account.store.asked != null) go() }
    Page {
        Spacer(Modifier.height(28.dp))
        Band(Modifier.fillMaxWidth().height(162.dp), moving = busy)
        Words(stringResource(if (error != null) R.string.link_failed else R.string.arriving_title), style = Type.title, top = 28.dp)
        Words(stringResource(if (error != null) R.string.link_failed_text else R.string.arriving_text), color = look.soft, top = 10.dp)
        Problem(error)
        Spacer(Modifier.height(24.dp))
        if (error == null) Big(stringResource(R.string.sign_in), busy = busy, onClick = ::go)
        Quiet(stringResource(if (error == null) R.string.not_now else R.string.back), onClick = done)
    }
}
