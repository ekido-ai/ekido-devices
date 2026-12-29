package xyz.ekido.app

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.IntOffset
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.ripple
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.Role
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
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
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

/** The brand on a phone. Colour is a state: ink and paper at rest, saffron for what moves or will move when touched. See DESIGN.md. */
data class Look(val paper: Color, val raised: Color, val ink: Color, val soft: Color, val rest: Color, val saffron: Color, val saffronText: Color, val bad: Color)

private val Light = Look(Color(0xFFFFFFFF), Color(0xFFF5F0E8), Color(0xFF131E29), Color(0xFF4A5661), Color(0xFFE2DACD), Color(0xFFFE5000), Color(0xFFB83A00), Color(0xFFB3261E))
private val Dark = Look(Color(0xFF0D1319), Color(0xFF19222B), Color(0xFFF7F3EC), Color(0xFFA9B3BB), Color(0xFF2B3844), Color(0xFFFE5000), Color(0xFFFF7A3D), Color(0xFFFCA5A5))
private val LocalLook = staticCompositionLocalOf { Light }
val look: Look @Composable get() = LocalLook.current
/** What is written on saffron: ink in both themes. White on it would be too weak to read. */
val OnSaffron = Color(0xFF131E29)

/** Satoshi, as on the site. It has no Hindi letters and no rupee sign, and Android takes those from its own typeface. */
@OptIn(ExperimentalTextApi::class)
private fun satoshi(weight: FontWeight) = Font(R.font.satoshi, weight, variationSettings = FontVariation.Settings(FontVariation.weight(weight.weight)))
private val Face = FontFamily(satoshi(FontWeight.Normal), satoshi(FontWeight.Medium), satoshi(FontWeight.Bold))
private const val TABULAR = "tnum"

object Type {
    val hero = TextStyle(fontFamily = Face, fontSize = 40.sp, lineHeight = 42.sp, fontWeight = FontWeight.Bold, letterSpacing = (-1.4).sp)
    val title = TextStyle(fontFamily = Face, fontSize = 32.sp, lineHeight = 36.sp, fontWeight = FontWeight.Bold, letterSpacing = (-0.9).sp)
    val lead = TextStyle(fontFamily = Face, fontSize = 18.sp, lineHeight = 24.sp, fontWeight = FontWeight.Bold)
    val body = TextStyle(fontFamily = Face, fontSize = 16.sp, lineHeight = 24.sp)
    val small = TextStyle(fontFamily = Face, fontSize = 14.sp, lineHeight = 20.sp)
    val number = TextStyle(fontFamily = Face, fontSize = 72.sp, lineHeight = 76.sp, fontWeight = FontWeight.Bold, letterSpacing = (-2.5).sp, fontFeatureSettings = TABULAR)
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
fun Relay(modifier: Modifier = Modifier, part: Float = 1f, moving: Boolean = false, band: Color = look.saffron, track: Color = look.rest, baton: Color = Color.White, thickness: Float = 0.2f, falls: Boolean = false) {
    val filled by animateFloatAsState(part.coerceIn(0f, 1f), tween(700), label = "relay")
    var at by remember { mutableFloatStateOf(0.35f) }
    val animated = android.animation.ValueAnimator.areAnimatorsEnabled()
    LaunchedEffect(moving) {
        // Twenty pictures a second are enough for this, and the phone may be earning at the same time.
        while (moving && animated) { delay(50); at = (at + 0.0156f) % 1f }
    }
    Canvas(modifier) {
        val thick = size.height * thickness
        val bottom = size.height - thick * 0.8f
        val low = if (falls) thick * 0.8f else bottom  // where it comes in
        val high = if (falls) bottom else thick * 0.8f  // where it goes out
        val way = Path().apply {
            moveTo(-thick, low)
            lineTo(size.width * 0.22f, low)
            cubicTo(size.width * 0.52f, low, size.width * 0.48f, high, size.width * 0.78f, high)
            lineTo(size.width + thick, high)
        }
        drawPath(way, track, style = Stroke(thick))
        val measure = PathMeasure().apply { setPath(way, false) }
        val end = measure.length * filled
        if (end > 0f) drawPath(Path().also { measure.getSegment(0f, end, it, true) }, band, style = Stroke(thick))
        if (moving && end > thick) {
            val long = (measure.length * 0.16f).coerceAtMost(end * 0.6f)
            val from = at * (end + long) - long
            val light = Path().also { measure.getSegment(from.coerceAtLeast(0f), (from + long).coerceAtMost(end), it, true) }
            drawPath(light, baton, style = Stroke(thick * 0.24f, cap = StrokeCap.Round))
        }
    }
}

// ---------------------------------------------------------------- pieces every screen uses

/** [bottom] stays in reach of the thumb while the rest scrolls. */
@Composable
fun Page(title: String? = null, back: (() -> Unit)? = null, bottom: (@Composable ColumnScope.() -> Unit)? = null, content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxSize()) {
        if (back != null) Round(R.drawable.go_back, stringResource(R.string.back), Modifier.padding(start = 20.dp, top = 12.dp), onClick = back)
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
            if (title != null) Text(title, Modifier.padding(start = 24.dp, end = 24.dp, top = 20.dp).semantics { heading() }, look.ink, style = Type.title)
            content()
            Spacer(Modifier.height(32.dp))
        }
        if (bottom != null) Column(Modifier.fillMaxWidth().padding(top = 12.dp, bottom = 16.dp), content = bottom)
    }
}

/** Light falls from above: a surface is a little brighter at its top, and its upper edge catches it. */
@Composable
fun Modifier.lit(shape: Shape, fill: Color = look.raised): Modifier {
    val glow = if (look.paper.luminance() < 0.5f) Color.White else Color.Transparent
    return clip(shape).background(fill).background(Brush.verticalGradient(listOf(glow.copy(alpha = glow.alpha * 0.055f), Color.Transparent)))
        .border(1.dp, Brush.verticalGradient(listOf(glow.copy(alpha = glow.alpha * 0.16f), glow.copy(alpha = glow.alpha * 0.02f))), shape)
}

/** Gives way a little under the finger. */
@Composable
fun Press(onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true, shape: Shape = RoundedCornerShape(20.dp), fill: Color = look.raised, content: @Composable BoxScope.() -> Unit) {
    val touch = remember { MutableInteractionSource() }
    val down by touch.collectIsPressedAsState()
    val scale by animateFloatAsState(if (down) 0.97f else 1f, spring(dampingRatio = 0.6f, stiffness = 700f), label = "press")
    Box(
        modifier.graphicsLayer { scaleX = scale; scaleY = scale }.lit(shape, fill).clickable(touch, ripple(color = look.ink), enabled, role = Role.Button, onClick = onClick),
        Alignment.Center, content = content,
    )
}

/** A round button with a picture on it. [name] is read aloud. */
@Composable
fun Round(icon: Int, name: String, modifier: Modifier = Modifier, fill: Color = look.raised, onClick: () -> Unit) =
    Press(onClick, modifier.size(48.dp), shape = CircleShape, fill = fill) { Icon(painterResource(icon), name, Modifier.size(24.dp), look.ink) }

val Side = Modifier.padding(horizontal = 24.dp)

@Composable
fun Words(text: String, modifier: Modifier = Modifier, style: TextStyle = Type.body, color: Color = look.ink, top: Dp = 0.dp) =
    Text(text, modifier.padding(horizontal = 24.dp).padding(top = top), color, style = style)

@Composable
fun Heading(text: String, top: Dp = 32.dp) = Text(text, Side.padding(top = top, bottom = 4.dp).semantics { heading() }, look.ink, style = Type.lead)

/** One block of a list: a name, something under it, and what is at the end. */
@Composable
fun Item(title: String, under: String? = null, end: String? = null, endColor: Color = look.soft, onClick: (() -> Unit)? = null, tail: (@Composable () -> Unit)? = null) {
    val inside: @Composable BoxScope.() -> Unit = {
        Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).padding(horizontal = 20.dp, vertical = 14.dp), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(title, color = look.ink, style = Type.body.copy(fontSize = 17.sp, fontWeight = FontWeight.Bold))
                if (under != null) Text(under, Modifier.padding(top = 2.dp), look.soft, style = Type.small)
            }
            if (end != null) Text(end, color = endColor, style = Type.figure)
            if (tail != null) tail()
            if (onClick != null && tail == null) Icon(painterResource(R.drawable.go_on), null, Modifier.size(20.dp), look.soft)
        }
    }
    val place = Modifier.padding(horizontal = 16.dp, vertical = 4.dp).fillMaxWidth()
    if (onClick != null) Press(onClick, place, content = inside) else Box(place.lit(RoundedCornerShape(20.dp)), content = inside)
}

/** The main button of a screen is saffron: touching it sets something moving. The others ([strong] = false) are quiet blocks. */
@Composable
fun Big(label: String, modifier: Modifier = Modifier, busy: Boolean = false, enabled: Boolean = true, strong: Boolean = true, danger: Boolean = false, light: Boolean = false, onClick: () -> Unit) {
    val on = enabled && !busy
    val fill = when { !on || !strong -> look.raised; danger -> look.bad; light -> look.ink; else -> look.saffron }
    val text = when { !on -> look.soft; !strong -> if (danger) look.bad else look.ink; danger || light -> look.paper; else -> OnSaffron }
    Key(onClick, modifier.padding(horizontal = 16.dp).fillMaxWidth(), on, fill) {
        Row(Modifier.padding(horizontal = 20.dp, vertical = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            if (busy) { CircularProgressIndicator(Modifier.size(20.dp), look.soft, 2.dp); Spacer(Modifier.width(12.dp)) }
            Text(label, color = text, style = Type.lead)
        }
    }
}

/** A key with an edge: it stands [KEY] above the page, goes down with the finger, and clicks. */
@Composable
private fun Key(onClick: () -> Unit, modifier: Modifier, enabled: Boolean, fill: Color, content: @Composable BoxScope.() -> Unit) {
    val touch = remember { MutableInteractionSource() }
    val down by touch.collectIsPressedAsState()
    val haptic = LocalHapticFeedback.current
    val sunk by animateDpAsState(if (down) KEY - 1.dp else 0.dp, spring(dampingRatio = 0.55f, stiffness = 1_400f), label = "key")
    LaunchedEffect(down) { if (down) haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove) }
    val shape = RoundedCornerShape(20.dp)
    Box(modifier.clickable(touch, null, enabled, role = Role.Button, onClick = onClick)) {
        Box(Modifier.matchParentSize().padding(top = KEY).clip(shape).background(lerp(fill, Color.Black, 0.45f)))
        Box(
            Modifier.offset { IntOffset(0, sunk.roundToPx()) }.padding(bottom = KEY).fillMaxWidth().heightIn(min = 58.dp).clip(shape).background(fill)
                .background(Brush.verticalGradient(listOf(Color.White.copy(alpha = 0.20f), Color.Transparent, Color.Black.copy(alpha = 0.06f))))
                .border(1.dp, Brush.verticalGradient(listOf(Color.White.copy(alpha = 0.45f), Color.Transparent)), shape),
            Alignment.Center, content = content,
        )
    }
}
private val KEY = 6.dp

/** A smaller, quieter choice under a big button. */
@Composable
fun Quiet(label: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) =
    Box(modifier.padding(horizontal = 12.dp).clip(RoundedCornerShape(8.dp)).clickable(enabled, onClick = onClick).padding(horizontal = 12.dp, vertical = 14.dp)) {
        Text(label, color = if (enabled) look.saffronText else look.soft, style = Type.body.copy(fontWeight = FontWeight.Bold))
    }

@Composable
fun Entry(value: String, label: String, modifier: Modifier = Modifier, keyboard: KeyboardType = KeyboardType.Text, lines: Int = 1, done: () -> Unit = {}, change: (String) -> Unit) =
    OutlinedTextField(
        value, change, modifier.padding(horizontal = 16.dp).fillMaxWidth(), label = { Text(label) }, textStyle = Type.body, singleLine = lines == 1, minLines = lines, maxLines = if (lines == 1) 1 else 8,
        shape = RoundedCornerShape(20.dp),
        keyboardOptions = KeyboardOptions(keyboardType = keyboard, imeAction = if (lines == 1) ImeAction.Done else ImeAction.Default, autoCorrectEnabled = keyboard == KeyboardType.Text && lines > 1),
        keyboardActions = KeyboardActions(onDone = { done() }),
        colors = OutlinedTextFieldDefaults.colors(
            focusedBorderColor = look.ink, unfocusedBorderColor = Color.Transparent, focusedContainerColor = look.raised, unfocusedContainerColor = look.raised, focusedLabelColor = look.ink, unfocusedLabelColor = look.soft, cursorColor = look.saffron,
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
    Box(Modifier.padding(horizontal = 16.dp).padding(top = top).fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(look.raised).padding(20.dp)) { Text(text, color = look.ink, style = Type.small) }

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
