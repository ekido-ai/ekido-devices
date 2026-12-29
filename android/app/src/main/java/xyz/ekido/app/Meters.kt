package xyz.ekido.app

import android.content.Context
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.io.File
import kotlin.math.cos
import kotlin.math.sin
import kotlinx.coroutines.delay

/** One finished round of work, from the phone's own log. */
data class Round(val speed: Float, val npu: Boolean)

/** The last rounds, oldest first. The file is written by [WorkService] after each round. */
fun rounds(context: Context, most: Int = 24): List<Round> = runCatching {
    File(context.filesDir, "speed.csv").readLines().drop(1).takeLast(most).mapNotNull { line ->
        val f = line.split(',')
        val seconds = f[3].toFloat() / 1000
        if (seconds > 0) Round(f[2].toFloat() / seconds, f.getOrNull(6) == "npu") else null
    }
}.getOrDefault(emptyList())

/** Tokens a second, measured from what the engine has really written. Zero while it reads, loads or rests. */
@Composable
fun rememberSpeed(live: Boolean): Float {
    var speed by remember { mutableFloatStateOf(0f) }
    LaunchedEffect(live) {
        var last = Live.written()
        var at = System.nanoTime()
        while (live) {
            delay(400)
            val now = Live.written()
            val time = System.nanoTime()
            // The engine writes in waves, one word for a whole group at a time: the average over a few seconds is what counts.
            val fresh = if (now >= last) (now - last) * 1e9f / (time - at) else 0f
            speed += (fresh - speed) * 0.2f
            last = now
            at = time
        }
        speed = 0f
    }
    return speed
}

private const val TICKS = 57
private const val FULL = 800f  // tokens a second at the end of the scale

/** A dial around whatever is in its middle. The lit part is the speed right now; the small mark is the best round so far. */
@Composable
fun Dial(speed: Float, best: Float, on: Color, off: Color, modifier: Modifier = Modifier, content: @Composable BoxScope.() -> Unit) {
    val shown by animateFloatAsState((speed / FULL).coerceIn(0f, 1f), spring(dampingRatio = 0.7f, stiffness = 60f), label = "dial")
    Box(modifier, Alignment.Center) {
        Canvas(Modifier.matchParentSize()) {
            val r = size.minDimension / 2
            val mark = if (best > 0) ((best / FULL).coerceIn(0f, 1f) * (TICKS - 1)).toInt() else -1
            for (i in 0 until TICKS) {
                val part = i / (TICKS - 1f)
                val angle = Math.toRadians(135.0 + 270.0 * part)
                val way = Offset(cos(angle).toFloat(), sin(angle).toFloat())
                val lit = shown > 0.005f && part <= shown
                val long = when { i == mark -> 0.20f; lit -> 0.15f; else -> 0.10f }
                drawLine(if (lit || i == mark) on else off, center + way * r, center + way * (r * (1 - long)), if (i == mark) 4.dp.toPx() else 3.dp.toPx(), StrokeCap.Round)
            }
        }
        content()
    }
}

/** How fast each of the last rounds was. The bars stand on their own scale, so the best one fills the height. */
@Composable
fun Rounds(rounds: List<Round>, ink: Color, quiet: Color, modifier: Modifier = Modifier) {
    val best = rounds.maxOfOrNull { it.speed } ?: return
    val grown by animateFloatAsState(1f, spring(stiffness = 120f), label = "bars")
    Canvas(modifier.clearAndSetSemantics { }) {
        val gap = 5.dp.toPx()
        val wide = ((size.width + gap) / rounds.size.coerceAtLeast(12) - gap)
        rounds.forEachIndexed { i, round ->
            val tall = (size.height * round.speed / best * grown).coerceAtLeast(wide)
            val x = size.width - (rounds.size - i) * (wide + gap) + gap
            drawRoundRect(if (i == rounds.lastIndex) ink else quiet, Offset(x, size.height - tall), androidx.compose.ui.geometry.Size(wide, tall), androidx.compose.ui.geometry.CornerRadius(wide / 2.6f))
        }
    }
}

enum class Moment { DONE, NOW, AHEAD, FAILED }

/** One moment on a job's line. Only the one that happens now is big, and glows. */
@Composable
fun Step(title: String, moment: Moment, last: Boolean = false, end: String? = null, content: @Composable ColumnScope.() -> Unit = {}) {
    val now = moment == Moment.NOW
    Row(Modifier.padding(start = 24.dp, end = 24.dp).fillMaxWidth().height(IntrinsicSize.Min).semantics(mergeDescendants = true) { }) {
        val saffron = look.saffron
        val dot = when (moment) { Moment.DONE -> look.ink; Moment.NOW -> saffron; Moment.AHEAD -> look.rest; Moment.FAILED -> look.bad }
        Column(Modifier.width(28.dp).fillMaxHeight(), horizontalAlignment = Alignment.CenterHorizontally) {
            Box(Modifier.width(3.dp).height(if (now) 10.dp else 6.dp))
            Box(
                Modifier.size(if (now) 18.dp else 12.dp).drawBehind { if (now) drawCircle(Brush.radialGradient(listOf(saffron.copy(alpha = 0.55f), Color.Transparent), radius = size.width * 2.4f), size.width * 2.4f) }
                    .clip(CircleShape).background(dot),
            )
            if (!last) Box(Modifier.padding(top = 6.dp).width(3.dp).weight(1f).clip(RoundedCornerShape(2.dp)).background(if (moment == Moment.DONE) look.ink.copy(alpha = 0.5f) else look.rest))
        }
        Column(Modifier.weight(1f).padding(start = 16.dp, bottom = if (last) 0.dp else 26.dp)) {
            Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.CenterVertically) {
                Text(title, color = if (moment == Moment.AHEAD) look.soft else look.ink, style = if (now) Type.title.copy(fontSize = Type.title.fontSize * 0.85f) else Type.lead)
                if (end != null) Text(end, color = look.ink, style = Type.figure)
            }
            content()
        }
    }
}
