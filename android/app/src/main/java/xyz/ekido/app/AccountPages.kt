package xyz.ekido.app

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PersistableBundle
import android.provider.Settings
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import java.text.NumberFormat
import kotlinx.coroutines.launch

private fun open(context: Context, page: String) { runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(BuildConfig.SITE + page))) } }

@Composable
fun AccountPage(account: Account, trail: Trail) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    LaunchedEffect(account.signedIn) { if (account.person == null) account.refresh() }
    var leaving by remember { mutableStateOf(false) }
    Page(stringResource(R.string.tab_account)) {
        val person = account.person
        if (!account.signedIn) {
            Words(stringResource(R.string.account_signed_out), color = look.soft, top = 8.dp)
            Spacer(Modifier.height(20.dp))
            Big(stringResource(R.string.sign_in)) { trail.go("signin") }
            Spacer(Modifier.height(24.dp))
        } else if (person == null) {
            if (account.trouble == null) Waiting() else Problem(account.trouble) { scope.launch { account.refresh() } }
        } else {
            Words(person.email, color = look.soft, top = 6.dp)
            val team = account.team
            if (team == null) { Heading(stringResource(R.string.new_team)); NewTeam(account) }
            else {
                if (person.teams.size > 1) {
                    Heading(stringResource(R.string.which_team))
                    person.teams.forEach { Choice(it.name, it.id == team.id) { account.choose(it); scope.launch { account.refresh() } } }
                }
                Heading(team.name)
                Line()
                Item(stringResource(R.string.people), role(team.role), onClick = { trail.go("team") })
                Item(stringResource(R.string.keys), stringResource(R.string.keys_short), onClick = { trail.go("keys") })
                Item(stringResource(R.string.plan), stringResource(R.string.plan_short), onClick = { trail.go("plan") })
            }
        }
        Heading(stringResource(R.string.the_app))
        Line()
        if (Build.VERSION.SDK_INT >= 33) Item(stringResource(R.string.language), stringResource(R.string.language_text), onClick = {
            runCatching { context.startActivity(Intent(Settings.ACTION_APP_LOCALE_SETTINGS, Uri.fromParts("package", context.packageName, null))) }
        })
        if (account.signedIn) Item(stringResource(R.string.your_data), stringResource(R.string.your_data_short), onClick = { trail.go("data") })
        Item(stringResource(R.string.help), onClick = { open(context, "/help") })
        Item(stringResource(R.string.privacy), onClick = { open(context, "/privacy") })
        Item(stringResource(R.string.terms), onClick = { open(context, "/terms") })
        if (account.signedIn) {
            Spacer(Modifier.height(24.dp))
            Big(stringResource(R.string.sign_out), busy = leaving, strong = false) { leaving = true; scope.launch { account.signOut(); leaving = false } }
            if (account.store.deviceId != null) Words(stringResource(R.string.sign_out_note), style = Type.small, color = look.soft, top = 12.dp)
        }
        Words(stringResource(R.string.version, BuildConfig.VERSION_NAME), style = Type.small, color = look.soft, top = 24.dp)
    }
}

@Composable
private fun role(role: String): String = stringResource(when (role) { "owner" -> R.string.role_owner; "admin" -> R.string.role_admin; else -> R.string.role_member })

@Composable
fun NewTeam(account: Account) {
    val scope = rememberCoroutineScope()
    var name by rememberSaveable { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<Throwable?>(null) }
    fun make() {
        if (name.isBlank() || busy) return
        busy = true
        error = null
        scope.launch {
            attempt { account.platform.createTeam(name.trim()) }.onSuccess { account.refresh() }.onFailure { error = it }
            busy = false
        }
    }
    Words(stringResource(R.string.new_team_text), color = look.soft)
    Spacer(Modifier.height(12.dp))
    Entry(name, stringResource(R.string.team_name), done = ::make) { name = it.take(80) }
    Problem(error)
    Spacer(Modifier.height(16.dp))
    Big(stringResource(R.string.make_team), busy = busy, enabled = name.isNotBlank(), onClick = ::make)
}

@Composable
private fun Choice(label: String, on: Boolean, choose: () -> Unit) =
    Row(Modifier.fillMaxWidth().selectable(on, role = Role.RadioButton, onClick = choose).padding(horizontal = 24.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        RadioButton(on, null, colors = RadioButtonDefaults.colors(selectedColor = look.saffron, unselectedColor = look.soft))
        Text(label, Modifier.padding(start = 12.dp), look.ink, style = Type.body)
    }

/** A list of the team's that is loaded when the page opens and again after each change. */
private class Loaded<T>(val value: T?, val error: Throwable?, val again: () -> Unit)

@Composable
private fun <T> load(account: Account, call: () -> T): Loaded<T> {
    var tries by remember { mutableStateOf(0) }
    var result by remember { mutableStateOf<Result<T>?>(null) }
    LaunchedEffect(tries) { result = attempt(call).onFailure { account.failed(it) } }
    return Loaded(result?.getOrNull(), result?.exceptionOrNull()) { tries++ }
}

@Composable
fun TeamPage(account: Account, back: () -> Unit) {
    val team = account.team ?: return Page(stringResource(R.string.people), back) { }
    val scope = rememberCoroutineScope()
    val members = load(account) { account.platform.members(team.id) }
    var email by rememberSaveable { mutableStateOf("") }
    var role by rememberSaveable { mutableStateOf("member") }
    var sure by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var sent by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<Throwable?>(null) }
    fun change(call: () -> Unit, after: () -> Unit) {
        if (busy) return
        busy = true
        error = null
        scope.launch { attempt(call).onSuccess { after(); members.again() }.onFailure { error = it }; busy = false }
    }
    Page(stringResource(R.string.people), back) {
        Words(team.name, color = look.soft, top = 6.dp)
        Spacer(Modifier.height(16.dp))
        Line()
        when {
            members.value == null && members.error == null -> Waiting()
            members.value == null -> Problem(members.error, members.again)
            else -> members.value.forEach { member ->
                val me = member.email.equals(account.person?.email, ignoreCase = true)
                Item(if (me) stringResource(R.string.you, member.email) else member.email, if (member.invited) stringResource(R.string.invited, role(member.role)) else role(member.role), tail = if (!team.manages || me) null else ({
                    Quiet(stringResource(if (sure == member.id) R.string.sure else R.string.remove), enabled = !busy) {
                        if (sure == member.id) change({ account.platform.remove(team.id, member.id) }) { sure = null } else sure = member.id
                    }
                }))
            }
        }
        if (!team.manages) { Words(stringResource(R.string.only_admins), color = look.soft, top = 20.dp); return@Page }
        Heading(stringResource(R.string.invite))
        Words(stringResource(R.string.invite_text), color = look.soft)
        Spacer(Modifier.height(12.dp))
        Entry(email, stringResource(R.string.email), keyboard = KeyboardType.Email) { email = it; sent = null }
        Spacer(Modifier.height(8.dp))
        listOf("member", "admin").forEach { Choice(role(it), role == it) { role = it } }
        Problem(error)
        sent?.let { Words(stringResource(R.string.invite_sent, it), color = look.soft, top = 8.dp) }
        Spacer(Modifier.height(12.dp))
        Big(stringResource(R.string.send_invite), busy = busy, enabled = "@" in email) { val to = email.trim(); change({ account.platform.invite(team.id, to, role) }) { sent = to; email = "" } }
    }
}

@Composable
fun KeysPage(account: Account, back: () -> Unit) {
    val team = account.team ?: return Page(stringResource(R.string.keys), back) { }
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val keys = load(account) { account.platform.keys(team.id) }
    var name by rememberSaveable { mutableStateOf("") }
    var secret by remember { mutableStateOf<String?>(null) }  // on purpose not saved anywhere
    var sure by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var copied by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<Throwable?>(null) }
    fun change(call: () -> Unit) {
        if (busy) return
        busy = true
        error = null
        scope.launch { attempt(call).onSuccess { keys.again() }.onFailure { error = it }; busy = false }
    }
    Page(stringResource(R.string.keys), back) {
        Words(stringResource(R.string.keys_text), color = look.soft, top = 6.dp)
        secret?.let { new ->
            Heading(stringResource(R.string.new_key))
            Words(stringResource(R.string.new_key_text), color = look.soft)
            SelectionContainer { Note(new, top = 12.dp) }
            Spacer(Modifier.height(12.dp))
            Big(stringResource(if (copied) R.string.copied else R.string.copy)) { copy(context, new); copied = true }
            Quiet(stringResource(R.string.stored_it)) { secret = null; copied = false }
        }
        Spacer(Modifier.height(16.dp))
        Line()
        when {
            keys.value == null && keys.error == null -> Waiting()
            keys.value == null -> Problem(keys.error, keys.again)
            keys.value.isEmpty() -> Words(stringResource(R.string.no_keys), color = look.soft, top = 16.dp)
            else -> keys.value.forEach { key ->
                val used = day(key.lastUsed)?.let { stringResource(R.string.last_used, it) } ?: stringResource(R.string.never_used)
                Item(key.name, "${key.prefix}… · $used", tail = if (!team.manages) null else ({
                    Quiet(stringResource(if (sure == key.id) R.string.sure else R.string.revoke), enabled = !busy) {
                        if (sure == key.id) { sure = null; change { account.platform.revoke(team.id, key.id) } } else sure = key.id
                    }
                }))
            }
        }
        Problem(error)
        if (!team.manages) { Words(stringResource(R.string.only_admins), color = look.soft, top = 20.dp); return@Page }
        Heading(stringResource(R.string.make_key))
        Words(stringResource(R.string.make_key_text), color = look.soft)
        Spacer(Modifier.height(12.dp))
        Entry(name, stringResource(R.string.key_name)) { name = it.take(60) }
        Spacer(Modifier.height(16.dp))
        Big(stringResource(R.string.make_key), busy = busy, enabled = name.isNotBlank() && secret == null) {
            val called = name.trim()
            change { secret = account.platform.createKey(team.id, called, "test", listOf("models.predict")) }
            name = ""
        }
    }
}

/** Marked as sensitive, so Android doesn't show it in the clipboard preview. */
private fun copy(context: Context, secret: String) {
    val clip = ClipData.newPlainText("Ekido", secret)
    clip.description.extras = PersistableBundle().apply { putBoolean(if (Build.VERSION.SDK_INT >= 33) ClipDescription.EXTRA_IS_SENSITIVE else "android.content.extra.IS_SENSITIVE", true) }
    context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
}

@Composable
fun PlanPage(account: Account, back: () -> Unit) {
    val team = account.team ?: return Page(stringResource(R.string.plan), back) { }
    val context = LocalContext.current
    val plans = load(account) { account.platform.plans() to account.platform.plan(team.id) }
    Page(stringResource(R.string.plan), back) {
        val (all, mine) = plans.value ?: run { if (plans.error == null) Waiting() else Problem(plans.error, plans.again); return@Page }
        Spacer(Modifier.height(16.dp))
        Line()
        val number = NumberFormat.getIntegerInstance(java.util.Locale("en", "IN"))
        all.forEach { plan ->
            val price = if (plan.totalPaise == 0L) stringResource(R.string.free) else stringResource(R.string.a_month, rupees(plan.totalPaise))
            val name = if (plan.id == mine) stringResource(R.string.your_plan, plan.name) else plan.name
            Item(name, stringResource(if (plan.id == "free") R.string.plan_has_once else R.string.plan_has, plan.jobs, number.format(plan.requests), plan.seats), price, look.ink)
        }
        Note(stringResource(R.string.prices_note))
        Quiet(stringResource(R.string.see_pricing)) { open(context, "/pricing") }
    }
}

@Composable
fun DataPage(account: Account, trail: Trail) {
    val scope = rememberCoroutineScope()
    val word = stringResource(R.string.delete_word)
    var typed by rememberSaveable { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<Throwable?>(null) }
    Page(stringResource(R.string.your_data), trail::back) {
        Heading(stringResource(R.string.get_data), top = 20.dp)
        Words(stringResource(R.string.get_data_text), color = look.soft)
        Spacer(Modifier.height(16.dp))
        Download(account, "ekido-my-data.zip", stringResource(R.string.get_data)) { uri, context, _ -> context.contentResolver.openOutputStream(uri, "wt")!!.use(account.platform::saveMyData) }
        Heading(stringResource(R.string.delete_account), top = 40.dp)
        Words(stringResource(R.string.delete_text), color = look.soft)
        Spacer(Modifier.height(12.dp))
        Entry(typed, stringResource(R.string.delete_type, word)) { typed = it }
        Problem(error)
        Spacer(Modifier.height(16.dp))
        Big(stringResource(R.string.delete_account), busy = busy, enabled = typed.trim().equals(word, ignoreCase = true), danger = true) {
            busy = true
            error = null
            scope.launch {
                attempt { account.platform.deleteMe() }.onSuccess { account.clear(); trail.open(Tab.HOME) }.onFailure { error = it }
                busy = false
            }
        }
    }
}
