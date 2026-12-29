package xyz.ekido.app

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import kotlin.math.roundToInt

/** The whole app: three places, the pages behind them, and the account in the corner. The work itself runs in [WorkService], with or without this screen. */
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

enum class Tab(val label: Int, val icon: Int) { TRAIN(R.string.tab_train, R.drawable.tab_train), MODELS(R.string.tab_models, R.drawable.tab_models), EARN(R.string.tab_earn, R.drawable.tab_earn) }

/** Where the reader is. The first entry is a tab; the others lie on top of it. */
class Trail(start: List<String>) {
    var steps by mutableStateOf(start)
        private set
    val tab get() = Tab.valueOf(steps.first())
    val here get() = steps.last()
    fun open(tab: Tab) { steps = listOf(tab.name) }
    fun go(page: String) { if (here != page) steps = steps + page }
    fun replace(page: String) { steps = steps.dropLast(if (steps.size > 1) 1 else 0) + page }
    fun back() { steps = if (steps.size > 1) steps.dropLast(1) else listOf(Tab.TRAIN.name) }

    companion object { val Saver = listSaver<Trail, String>({ it.steps }, { Trail(it) }) }
}

@Composable
fun App(account: Account, link: String?, linkUsed: () -> Unit) {
    val trail = rememberSaveable(saver = Trail.Saver) { Trail(listOf(if (account.signedIn) Tab.MODELS.name else Tab.TRAIN.name)) }
    LaunchedEffect(account.signedIn) { account.refresh() }
    var joined by remember { mutableStateOf(account.store.deviceId != null) }
    val phone = rememberPhone(account.store)
    val root = trail.steps.size == 1
    // The phone is earning, and the reader is looking at it: then all of the app is saffron.
    val live = link == null && root && trail.tab == Tab.EARN && joined && phone.now.step == Step.WORKING
    val paper by animateColorAsState(if (live) look.saffron else look.paper, tween(600), label = "paper")
    val dark = isSystemInDarkTheme()
    val view = LocalView.current
    LaunchedEffect(live, dark) {
        WindowCompat.getInsetsController((view.context as Activity).window, view).run { isAppearanceLightStatusBars = live || !dark; isAppearanceLightNavigationBars = live || !dark }
    }

    val lamp = if (live) Color(0xFFFF8A4D) else if (dark) Color(0xFF26323D) else paper
    Box(Modifier.fillMaxSize().background(paper).drawBehind { drawRect(Brush.radialGradient(listOf(lamp, lamp.copy(alpha = 0f)), Offset(size.width * 0.7f, 0f), size.width * 1.25f)) }) {
        if (link != null) { Safe { Arriving(account, link) { linkUsed(); trail.open(Tab.MODELS) } }; return@Box }
        BackHandler(!root || trail.tab != Tab.TRAIN) { trail.back() }
        val whole = trail.here.startsWith("site/")
        val typing = WindowInsets.ime.getBottom(LocalDensity.current) > 0
        Column(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)) {
            if (root) Top(account, live) { trail.go("account") }
            Box(Modifier.weight(1f).fillMaxWidth()) { Show(account, trail, phone, live) { joined = true } }
            if (root && !whole && !typing) Tabs(trail, live)
        }
    }
}

/** The name on the left, the account on the right. */
@Composable
private fun Top(account: Account, live: Boolean, open: () -> Unit) {
    val ink = if (live) OnSaffron else look.ink
    Row(Modifier.fillMaxWidth().padding(start = 24.dp, end = 16.dp, top = 8.dp, bottom = 12.dp), Arrangement.SpaceBetween, Alignment.CenterVertically) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Relay(Modifier.size(28.dp, 20.dp).clip(RoundedCornerShape(2.dp)), thickness = 0.34f, band = if (live) OnSaffron else look.saffron)
            Text(stringResource(R.string.app_name), color = ink, style = Type.lead.copy(fontSize = 20.sp, letterSpacing = (-0.4).sp))
        }
        val name = stringResource(R.string.tab_account)
        Press(open, Modifier.size(44.dp).semantics { contentDescription = name }, shape = CircleShape, fill = if (live) OnSaffron.copy(alpha = 0.12f) else look.raised) {
            val letter = account.person?.email?.firstOrNull()?.uppercase()
            if (letter != null) Text(letter, color = ink, style = Type.lead) else Icon(painterResource(R.drawable.tab_account), null, Modifier.size(22.dp), ink)
        }
    }
}

@Composable
private fun Safe(content: @Composable () -> Unit) = Box(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)) { content() }

@Composable
private fun Show(account: Account, trail: Trail, phone: Phone, live: Boolean, joined: () -> Unit) {
    val page = trail.here.substringBefore('/')
    val id = trail.here.substringAfter('/', "")
    val back = trail::back
    // Each page keeps what was typed and where it was scrolled only while it is open.
    androidx.compose.runtime.key(trail.here) {
        when (page) {
            Tab.TRAIN.name -> Train(account, trail)
            Tab.MODELS.name -> Models(account, trail)
            Tab.EARN.name -> Earn(account.store, phone, live, joined)
            "account" -> AccountPage(account, trail)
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

/** The three places in one bar. The block behind the chosen one slides to it. */
@Composable
private fun Tabs(trail: Trail, live: Boolean) {
    val at by animateFloatAsState(trail.tab.ordinal.toFloat(), spring(dampingRatio = 0.8f, stiffness = 500f), label = "tab")
    val chosen = if (live) OnSaffron else look.ink
    BoxWithConstraints(
        Modifier.padding(horizontal = 16.dp, vertical = 12.dp).fillMaxWidth().height(64.dp).clip(RoundedCornerShape(26.dp)).background(if (live) OnSaffron.copy(alpha = 0.12f) else look.raised).padding(6.dp),
    ) {
        val each = maxWidth / Tab.entries.size
        Box(Modifier.offset { IntOffset((each.toPx() * at).roundToInt(), 0) }.width(each).fillMaxHeight().clip(RoundedCornerShape(20.dp)).background(chosen))
        Row(Modifier.fillMaxSize()) {
            Tab.entries.forEach { tab ->
                val on = trail.tab == tab
                val color by animateColorAsState(if (on) { if (live) Color.White else look.paper } else if (live) OnSaffron else look.soft, label = "tab colour")
                Row(
                    Modifier.weight(1f).fillMaxHeight().selectable(on, remember { MutableInteractionSource() }, null, role = Role.Tab) { trail.open(tab) }, Arrangement.Center, Alignment.CenterVertically,
                ) {
                    Icon(painterResource(tab.icon), null, Modifier.size(22.dp), color)
                    Text(stringResource(tab.label), Modifier.padding(start = 8.dp), color, maxLines = 1, overflow = TextOverflow.Ellipsis, style = Type.small.copy(fontSize = 15.sp, fontWeight = FontWeight.Bold))
                }
            }
        }
    }
}
