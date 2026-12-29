package xyz.ekido.app

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathMeasure
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.ExperimentalTextApi
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

/** The brand on a phone: white paper, ink, and saffron only where something moves or matters. */
data class Look(val paper: Color, val raised: Color, val ink: Color, val soft: Color, val rest: Color, val saffron: Color, val saffronText: Color, val bad: Color)

private val Light = Look(Color(0xFFFFFFFF), Color(0xFFF6F1E9), Color(0xFF131E29), Color(0xFF4A5661), Color(0xFFE4DFD6), Color(0xFFFE5000), Color(0xFFB83A00), Color(0xFFB3261E))
private val Dark = Look(Color(0xFF141B21), Color(0xFF1F2932), Color(0xFFF3EFE8), Color(0xFFB9C0C6), Color(0xFF33414D), Color(0xFFFE5000), Color(0xFFFF7A3D), Color(0xFFFCA5A5))
private val LocalLook = staticCompositionLocalOf { Light }
val look: Look @Composable get() = LocalLook.current

/** Satoshi, as on the site. It has no Hindi letters and no rupee sign, and Android takes those from its own typeface. */
@OptIn(ExperimentalTextApi::class)
private fun satoshi(weight: FontWeight) = Font(R.font.satoshi, weight, variationSettings = FontVariation.Settings(FontVariation.weight(weight.weight)))
private val Face = FontFamily(satoshi(FontWeight.Normal), satoshi(FontWeight.Medium), satoshi(FontWeight.Bold))
private const val TABULAR = "tnum"

object Type {
    val hero = TextStyle(fontFamily = Face, fontSize = 34.sp, lineHeight = 39.sp, fontWeight = FontWeight.Bold, letterSpacing = (-0.8).sp)
    val title = TextStyle(fontFamily = Face, fontSize = 26.sp, lineHeight = 31.sp, fontWeight = FontWeight.Bold, letterSpacing = (-0.4).sp)
    val lead = TextStyle(fontFamily = Face, fontSize = 18.sp, lineHeight = 24.sp, fontWeight = FontWeight.Bold)
    val body = TextStyle(fontFamily = Face, fontSize = 16.sp, lineHeight = 24.sp)
    val small = TextStyle(fontFamily = Face, fontSize = 14.sp, lineHeight = 20.sp)
    val number = TextStyle(fontFamily = Face, fontSize = 56.sp, lineHeight = 60.sp, fontWeight = FontWeight.Bold, letterSpacing = (-1.5).sp, fontFeatureSettings = TABULAR)
    val figure = TextStyle(fontFamily = Face, fontSize = 18.sp, lineHeight = 24.sp, fontWeight = FontWeight.Bold, fontFeatureSettings = TABULAR)
}

@Composable
fun EkidoTheme(content: @Composable () -> Unit) {
    val dark = isSystemInDarkTheme()
    val l = if (dark) Dark else Light
    val scheme = (if (dark) darkColorScheme() else lightColorScheme()).copy(
        primary = l.ink, onPrimary = l.paper, background = l.paper, surface = l.paper, onBackground = l.ink, onSurface = l.ink, onSurfaceVariant = l.soft,
        outline = l.soft, outlineVariant = l.rest, error = l.bad, secondary = l.saffron, surfaceContainer = l.raised, surfaceContainerHigh = l.raised,
    )
    CompositionLocalProvider(LocalLook provides l) { MaterialTheme(colorScheme = scheme, content = content) }
}

// ---------------------------------------------------------------- the relay

/**
 * The relay: one band running through the screen, as in the logo. It fills with saffron as far as the work has come, and while something
 * is really moving, a light part travels along it like a baton being passed on.
 */
@Composable
fun Relay(modifier: Modifier = Modifier, part: Float = 1f, moving: Boolean = false) {
    val l = look
    val filled by animateFloatAsState(part.coerceIn(0f, 1f), tween(700), label = "relay")
    var at by remember { mutableFloatStateOf(0.35f) }
    val animated = android.animation.ValueAnimator.areAnimatorsEnabled()
    LaunchedEffect(moving) {
        // Twenty pictures a second are enough for this, and the phone may be earning at the same time.
        while (moving && animated) { delay(50); at = (at + 0.0156f) % 1f }
    }
    Canvas(modifier) {
        val thick = size.height * 0.2f
        val low = size.height - thick * 0.8f
        val high = thick * 0.8f
        val track = Path().apply {
            moveTo(-thick, low)
            lineTo(size.width * 0.22f, low)
            cubicTo(size.width * 0.52f, low, size.width * 0.48f, high, size.width * 0.78f, high)
            lineTo(size.width + thick, high)
        }
        drawPath(track, l.rest, style = Stroke(thick))
        val measure = PathMeasure().apply { setPath(track, false) }
        val end = measure.length * filled
        if (end > 0f) drawPath(Path().also { measure.getSegment(0f, end, it, true) }, l.saffron, style = Stroke(thick))
        if (moving && end > thick) {
            val long = (measure.length * 0.16f).coerceAtMost(end * 0.6f)
            val from = at * (end + long) - long
            val baton = Path().also { measure.getSegment(from.coerceAtLeast(0f), (from + long).coerceAtMost(end), it, true) }
            drawPath(baton, Color.White, style = Stroke(thick * 0.24f, cap = StrokeCap.Round))
        }
    }
}

// ---------------------------------------------------------------- pieces every screen uses

@Composable
fun Page(title: String? = null, back: (() -> Unit)? = null, content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxSize().background(look.paper).verticalScroll(rememberScrollState())) {
        if (back != null) IconButton(back, Modifier.padding(start = 8.dp, top = 8.dp).size(48.dp)) {
            Icon(painterResource(R.drawable.go_back), stringResource(R.string.back), tint = look.ink)
        }
        if (title != null) Text(title, Modifier.padding(start = 24.dp, end = 24.dp, top = if (back == null) 28.dp else 8.dp).semantics { heading() }, look.ink, style = Type.title)
        content()
        Spacer(Modifier.height(32.dp))
    }
}

val Side = Modifier.padding(horizontal = 24.dp)

@Composable
fun Words(text: String, modifier: Modifier = Modifier, style: TextStyle = Type.body, color: Color = look.ink, top: Dp = 0.dp) =
    Text(text, modifier.padding(horizontal = 24.dp).padding(top = top), color, style = style)

@Composable
fun Heading(text: String, top: Dp = 32.dp) = Text(text, Side.padding(top = top, bottom = 4.dp).semantics { heading() }, look.ink, style = Type.lead)

@Composable
fun Line() = Box(Side.fillMaxWidth().height(1.dp).background(look.rest))

/** One line of a list: a name, something under it, and what is at the end. */
@Composable
fun Item(title: String, under: String? = null, end: String? = null, endColor: Color = look.soft, onClick: (() -> Unit)? = null, tail: (@Composable () -> Unit)? = null) {
    val tap = if (onClick == null) Modifier else Modifier.clickable(onClick = onClick)
    Column {
        Row(tap.fillMaxWidth().padding(horizontal = 24.dp, vertical = 14.dp).heightIn(min = 28.dp), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(title, color = look.ink, style = Type.body.copy(fontWeight = FontWeight.Medium))
                if (under != null) Text(under, Modifier.padding(top = 2.dp), look.soft, style = Type.small)
            }
            if (end != null) Text(end, color = endColor, style = Type.figure.copy(fontSize = 16.sp))
            if (tail != null) tail()
            if (onClick != null && tail == null) Icon(painterResource(R.drawable.go_on), null, Modifier.size(20.dp), look.soft)
        }
        Line()
    }
}

@Composable
fun Big(label: String, modifier: Modifier = Modifier, busy: Boolean = false, enabled: Boolean = true, strong: Boolean = true, danger: Boolean = false, onClick: () -> Unit) {
    val fill = if (danger) look.bad else look.ink
    Button(
        onClick, modifier.padding(horizontal = 24.dp).fillMaxWidth().heightIn(min = 56.dp), enabled && !busy, RoundedCornerShape(12.dp),
        ButtonDefaults.buttonColors(
            containerColor = if (strong) fill else Color.Transparent, contentColor = if (strong) look.paper else fill,
            disabledContainerColor = if (strong) look.rest else Color.Transparent, disabledContentColor = look.soft,
        ),
        border = if (strong) null else BorderStroke(1.5.dp, if (enabled && !busy) fill else look.rest),
    ) {
        if (busy) { CircularProgressIndicator(Modifier.size(20.dp), look.soft, 2.dp); Spacer(Modifier.width(12.dp)) }
        Text(label, style = Type.lead.copy(fontSize = 17.sp))
    }
}

/** A smaller, quieter choice under a big button. */
@Composable
fun Quiet(label: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) =
    Box(modifier.padding(horizontal = 12.dp).clip(RoundedCornerShape(8.dp)).clickable(enabled, onClick = onClick).padding(horizontal = 12.dp, vertical = 14.dp)) {
        Text(label, color = if (enabled) look.saffronText else look.soft, style = Type.body.copy(fontWeight = FontWeight.Bold))
    }

@Composable
fun Entry(value: String, label: String, modifier: Modifier = Modifier, keyboard: KeyboardType = KeyboardType.Text, lines: Int = 1, done: () -> Unit = {}, change: (String) -> Unit) =
    OutlinedTextField(
        value, change, modifier.padding(horizontal = 24.dp).fillMaxWidth(), label = { Text(label) }, textStyle = Type.body, singleLine = lines == 1, minLines = lines, maxLines = if (lines == 1) 1 else 8,
        shape = RoundedCornerShape(12.dp),
        keyboardOptions = KeyboardOptions(keyboardType = keyboard, imeAction = if (lines == 1) ImeAction.Done else ImeAction.Default, autoCorrectEnabled = keyboard == KeyboardType.Text && lines > 1),
        keyboardActions = KeyboardActions(onDone = { done() }),
        colors = OutlinedTextFieldDefaults.colors(
            focusedBorderColor = look.ink, unfocusedBorderColor = look.soft, focusedLabelColor = look.ink, unfocusedLabelColor = look.soft, cursorColor = look.saffron,
            focusedTextColor = look.ink, unfocusedTextColor = look.ink,
        ),
    )

@Composable
fun Problem(error: Throwable?, retry: (() -> Unit)? = null) {
    if (error == null) return
    Text(reason(error), Side.padding(top = 12.dp).semantics { liveRegion = LiveRegionMode.Polite }, look.bad, style = Type.body)
    if (retry != null) Quiet(stringResource(R.string.retry), onClick = retry)
}

@Composable
fun reason(error: Throwable): String = when {
    error is Trouble && error.code == "SIGN_IN_REQUIRED" -> stringResource(R.string.signed_out)
    error is Trouble && error.status >= 500 && error.code.startsWith("HTTP_") -> stringResource(R.string.unavailable)
    error is Trouble -> error.message ?: stringResource(R.string.unavailable)
    else -> stringResource(R.string.no_net)
}

@Composable
fun Waiting() = Row(Side.fillMaxWidth().padding(vertical = 40.dp), Arrangement.Center) { CircularProgressIndicator(Modifier.size(28.dp), look.saffron, 3.dp) }

/** A quiet box for one thing the reader should not miss. */
@Composable
fun Note(text: String, top: Dp = 20.dp) =
    Box(Modifier.padding(horizontal = 24.dp).padding(top = top).fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(look.raised).padding(16.dp)) { Text(text, color = look.ink, style = Type.small) }

fun rupees(paise: Long): String = java.text.NumberFormat.getCurrencyInstance(java.util.Locale("en", "IN")).format(paise / 100.0)
fun percent(part: Double): String = "${Math.round(part * 100)}%"

/** The names of the tasks in the reader's language. The server's own name for one this app doesn't know yet. */
@Composable
fun taskName(id: String?, fallback: String?): String = when (id) {
    "ticket-sorter-hinglish" -> stringResource(R.string.task_tickets)
    "invoice-fields" -> stringResource(R.string.task_invoices)
    "product-descriptions" -> stringResource(R.string.task_products)
    "faq-bot-hinglish" -> stringResource(R.string.task_faq)
    "review-sentiment" -> stringResource(R.string.task_reviews)
    else -> fallback ?: stringResource(R.string.a_model)
}

@Composable
fun day(iso: String?): String? {
    val at = runCatching { java.time.OffsetDateTime.parse(iso) }.getOrNull() ?: return null
    val locale = LocalConfiguration.current.locales[0]
    return at.atZoneSameInstant(java.time.ZoneId.systemDefault()).format(java.time.format.DateTimeFormatter.ofPattern("d MMM", locale))
}
