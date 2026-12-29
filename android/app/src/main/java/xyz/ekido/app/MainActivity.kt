package xyz.ekido.app

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.selection.selectable
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** The whole app: five tabs, and the pages behind them. The work itself runs in [WorkService], with or without this screen. */
class MainActivity : ComponentActivity() {
    private var link by mutableStateOf<String?>(null)

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        enableEdgeToEdge()
        if (state == null) link = linkIn(intent)
        setContent { EkidoTheme { App(Account.of(this), link) { link = null } } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        linkIn(intent)?.let { link = it }
    }

    override fun onStart() {
        super.onStart()
        if (Account.of(this).store.deviceId != null) WorkService.start(this)
    }

    /** The code of a sign-in link that was opened with the app or shared to it. */
    private fun linkIn(intent: Intent): String? = when (intent.action) {
        Intent.ACTION_VIEW -> Platform.tokenIn(intent.dataString)
        Intent.ACTION_SEND -> Platform.tokenIn(intent.getStringExtra(Intent.EXTRA_TEXT))
        else -> null
    }
}

enum class Tab(val label: Int, val icon: Int) {
    HOME(R.string.tab_home, R.drawable.tab_home), TRAIN(R.string.tab_train, R.drawable.tab_train), MODELS(R.string.tab_models, R.drawable.tab_models),
    EARN(R.string.tab_earn, R.drawable.tab_earn), ACCOUNT(R.string.tab_account, R.drawable.tab_account),
}

/** Where the reader is. The first entry is a tab; the others lie on top of it. */
class Trail(start: List<String>) {
    var steps by mutableStateOf(start)
        private set
    val tab get() = Tab.valueOf(steps.first())
    val here get() = steps.last()
    fun open(tab: Tab) { steps = listOf(tab.name) }
    fun go(page: String) { if (here != page) steps = steps + page }
    fun replace(page: String) { steps = steps.dropLast(if (steps.size > 1) 1 else 0) + page }
    fun back() { steps = if (steps.size > 1) steps.dropLast(1) else listOf(Tab.HOME.name) }

    companion object { val Saver = listSaver<Trail, String>({ it.steps }, { Trail(it) }) }
}

@Composable
fun App(account: Account, link: String?, linkUsed: () -> Unit) {
    val trail = rememberSaveable(saver = Trail.Saver) { Trail(listOf(Tab.HOME.name)) }
    var welcome by rememberSaveable { mutableStateOf(!account.store.welcomed && !account.signedIn && account.store.deviceId == null) }
    LaunchedEffect(account.signedIn) { account.refresh() }
    val around = { account.store.welcomed = true; welcome = false }

    Box(Modifier.fillMaxSize().background(look.paper)) {
        when {
            link != null -> Safe { Arriving(account, link) { linkUsed(); around(); trail.open(Tab.HOME) } }
            welcome && !account.signedIn -> Safe { SignIn(account, first = true, lookAround = { around() }, earn = { around(); trail.open(Tab.EARN) }, done = around) }
            else -> {
                BackHandler(trail.steps.size > 1 || trail.tab != Tab.HOME) { trail.back() }
                val whole = trail.here.startsWith("site/")
                Column(Modifier.fillMaxSize()) {
                    val top = WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal)
                    Box(Modifier.weight(1f).fillMaxWidth().windowInsetsPadding(top).then(if (whole) Modifier.windowInsetsPadding(WindowInsets.ime.union(WindowInsets.navigationBars)) else Modifier)) {
                        Show(account, trail)
                    }
                    if (!whole) Tabs(trail)
                }
            }
        }
    }
}

@Composable
private fun Safe(content: @Composable () -> Unit) = Box(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)) { content() }

@Composable
private fun Show(account: Account, trail: Trail) {
    val page = trail.here.substringBefore('/')
    val id = trail.here.substringAfter('/', "")
    val back = trail::back
    // Each page keeps what was typed and where it was scrolled only while it is open.
    androidx.compose.runtime.key(trail.here) {
        when (page) {
            Tab.HOME.name -> Home(account, trail)
            Tab.TRAIN.name -> TrainTasks(account, trail)
            Tab.MODELS.name -> Models(account, trail)
            Tab.EARN.name -> Earn(account.store)
            Tab.ACCOUNT.name -> AccountPage(account, trail)
            "signin" -> SignIn(account, back = back, done = back)
            "task" -> TaskPage(account, trail, id)
            "job" -> JobPage(account, trail, id)
            "try" -> TryPage(account, id, back)
            "team" -> TeamPage(account, back)
            "keys" -> KeysPage(account, back)
            "plan" -> PlanPage(account, back)
            "data" -> DataPage(account, trail)
            "site" -> SitePage(account, "/$id", close = back) { trail.replace("job/$it") }
        }
    }
}

@Composable
private fun Tabs(trail: Trail) {
    Column(Modifier.background(look.paper)) {
        Box(Modifier.fillMaxWidth().height(1.dp).background(look.rest))
        Row(Modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.navigationBars).height(64.dp), Arrangement.SpaceAround) {
            Tab.entries.forEach { tab ->
                val on = trail.tab == tab
                Column(
                    Modifier.weight(1f).fillMaxSize().selectable(on, role = Role.Tab) { trail.open(tab) }, Arrangement.Center, Alignment.CenterHorizontally,
                ) {
                    // The band's saffron marks the tab, so the icon and its name can stay readable ink.
                    Box(Modifier.width(24.dp).height(3.dp).background(if (on) look.saffron else look.paper))
                    Icon(painterResource(tab.icon), null, Modifier.padding(top = 6.dp).size(24.dp), if (on) look.ink else look.soft)
                    Text(
                        stringResource(tab.label), color = if (on) look.ink else look.soft, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        style = Type.small.copy(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = if (on) FontWeight.Bold else FontWeight.Normal),
                    )
                }
            }
        }
    }
}
