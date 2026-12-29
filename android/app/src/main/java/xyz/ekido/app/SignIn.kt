package xyz.ekido.app

import android.content.ClipboardManager
import android.content.Intent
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

/** Email in, code out. The code is typed here; the link in the same email can be opened with the app, shared to it, or pasted here. */
@Composable
fun SignIn(account: Account, first: Boolean = false, back: (() -> Unit)? = null, lookAround: () -> Unit = {}, earn: () -> Unit = {}, done: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val keyboard = LocalSoftwareKeyboardController.current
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
            attempt { account.platform.sendLink(to) }.onSuccess { account.store.asked = to; sent = true }.onFailure { error = it }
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
            account.signIn(code, email.trim()).onSuccess { done() }.onFailure { error = it }
            busy = false
        }
    }

    Page(back = back) {
        if (first) {
            Spacer(Modifier.height(28.dp))
            Relay(Modifier.fillMaxWidth().height(130.dp), moving = true)
        }
        if (!sent) {
            Words(stringResource(if (first) R.string.welcome_title else R.string.signin_title), style = if (first) Type.hero else Type.title, top = if (first) 28.dp else 8.dp)
            Words(stringResource(if (first) R.string.welcome_text else R.string.signin_text), color = look.soft, top = 10.dp)
            Spacer(Modifier.height(20.dp))
            Entry(email, stringResource(R.string.email), keyboard = KeyboardType.Email, done = ::send) { email = it; badEmail = false }
            if (badEmail) Words(stringResource(R.string.bad_email), color = look.bad, top = 8.dp)
            Problem(error)
            Spacer(Modifier.height(16.dp))
            Big(stringResource(R.string.send_link), busy = busy, onClick = ::send)
            Words(stringResource(R.string.new_here), style = Type.small, color = look.soft, top = 12.dp)
            if (first) {
                Spacer(Modifier.height(20.dp))
                Quiet(stringResource(R.string.only_earn), onClick = earn)
                Quiet(stringResource(R.string.look_around), onClick = lookAround)
            }
        } else {
            Words(stringResource(R.string.sent_title), style = Type.title, top = if (first) 28.dp else 8.dp)
            Words(stringResource(R.string.sent_text, email.trim()), color = look.soft, top = 10.dp)
            Spacer(Modifier.height(20.dp))
            Big(stringResource(R.string.open_mail)) {
                runCatching { context.startActivity(Intent.makeMainSelectorActivity(Intent.ACTION_MAIN, Intent.CATEGORY_APP_EMAIL).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
            }
            Heading(stringResource(R.string.link_title))
            Words(stringResource(R.string.link_text), color = look.soft)
            Spacer(Modifier.height(12.dp))
            Entry(link, stringResource(R.string.link_label), keyboard = KeyboardType.Number, done = { use(link) }) {
                link = it
                badLink = false
                error = null
                if (Platform.codeIn(it) != null) use(it)  // nothing more to type
            }
            if (badLink) Words(stringResource(R.string.bad_link), color = look.bad, top = 8.dp)
            Problem(error)
            Spacer(Modifier.height(16.dp))
            Big(stringResource(if (link.isBlank()) R.string.paste_link else R.string.sign_in), busy = busy, strong = link.isNotBlank()) {
                if (link.isBlank()) {
                    link = context.getSystemService(ClipboardManager::class.java).primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()?.take(2_000) ?: ""
                    badLink = link.isBlank()
                }
                if (link.isNotBlank()) use(link)
            }
            Spacer(Modifier.height(8.dp))
            Quiet(stringResource(R.string.send_again), enabled = !busy, onClick = ::send)
            Quiet(stringResource(R.string.other_email), enabled = !busy) { account.store.asked = null; sent = false; error = null; link = "" }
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
        Relay(Modifier.fillMaxWidth().height(130.dp), moving = busy)
        Words(stringResource(if (error != null) R.string.link_failed else R.string.arriving_title), style = Type.title, top = 28.dp)
        Words(stringResource(if (error != null) R.string.link_failed_text else R.string.arriving_text), color = look.soft, top = 10.dp)
        Problem(error)
        Spacer(Modifier.height(24.dp))
        if (error == null) Big(stringResource(R.string.sign_in), busy = busy, onClick = ::go)
        Quiet(stringResource(if (error == null) R.string.not_now else R.string.back), onClick = done)
    }
}
