package xyz.ekido.app

import android.graphics.RuntimeShader
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.Build
import androidx.annotation.RequiresApi
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ShaderBrush
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay

/**
 * Our mark as a solid thing: the two bands of the sash, straight and at an angle, lit from above. For each point of the picture this
 * works out where it lies on a strip, which way the surface looks there and how the light falls. `tilt` moves the light and shows the side.
 */
private const val SASH = """
uniform float2 size;
uniform float2 tilt;
uniform float part;
uniform float time;
uniform float thick;
uniform float moving;
layout(color) uniform half4 band;
layout(color) uniform half4 track;
layout(color) uniform half4 second;

// One strip, painted over what is already there. d: how far the point is from the strip's middle line, seen straight on.
half4 strip(half4 under, float2 p, float d, float half_, float deep, float2 across, half3 paint, float baton) {
    float px = 1.0 / half_;
    float2 away = float2(tilt.x * 0.9, 1.0 + tilt.y * 0.5) * deep;   // where the side shows
    float back = dot(away, across);

    float fall = abs(d - back * 2.2 - half_ * 0.30) / half_;
    half4 color = mix(under, half4(0.0, 0.0, 0.0, 1.0), half(0.30 * (1.0 - smoothstep(0.30, 1.90, fall))));

    // The side is the strip itself, moved back by anything from nothing to its full depth.
    float edge = clamp((d - half_) / max(back, 0.001), 0.0, 1.0);
    float side = 1.0 - smoothstep(1.0 - px, 1.0 + px, abs(d - back * edge) / half_);
    color = mix(color, half4(paint * half(0.52 - 0.20 * edge), 1.0), half(side));

    float a = d / half_;
    float face = 1.0 - smoothstep(1.0 - px, 1.0 + px, abs(a));
    float bend = a * 0.10 + sign(a) * 0.9 * smoothstep(1.0 - 2.5 * px, 1.0, abs(a));   // flat, with a fine cut edge
    float2 along = float2(across.y, -across.x);
    float wave = 0.16 * sin(p.x / size.x * 3.0 + time * 0.4 + tilt.x * 2.0);   // makes the light travel along it
    float3 n = normalize(float3(across * bend + along * wave, 1.0));
    float3 light = normalize(float3(-0.35 + tilt.x * 1.3, -0.75 + tilt.y * 1.1, 0.85));
    float shine = max(dot(n, normalize(light + float3(0.0, 0.0, 1.0))), 0.0);
    half3 c = paint * half(0.62 + 0.52 * max(dot(n, light), 0.0));
    c += paint * half(0.16 * pow(shine, 14.0));   // satin: a wide, quiet sheen in the band's own colour
    float run = (p.x / size.x - fract(time * 0.22) * 1.5 + 0.25) / 0.09;   // the baton: light along the strip while something works
    c += half3(1.0, 0.92, 0.84) * half(baton * exp(-run * run) * 0.45);
    return mix(color, half4(min(c, half3(1.0)), 1.0), half(face));
}

half4 main(float2 p) {
    float half_ = thick * 0.5;
    float deep = thick * 0.11;
    // Down to the right, as in the mark. The angle is what the picture has room for, and never steeper than the mark's own.
    float room = size.y - thick * 2.5;
    float fall = clamp(room / size.x, 0.0, 1.0);
    float2 across = normalize(float2(-fall, 1.0));
    float d = dot(p - float2(size.x * 0.5, size.y * 0.5 - thick * 0.36), across);

    float end = part * size.x;
    float lit = part >= 0.999 ? 1.0 : (part <= 0.001 ? 0.0 : 1.0 - smoothstep(end - 1.0, end + 1.0, p.x));
    half4 color = strip(half4(0.0), p, d, half_, deep, across, mix(track.rgb, band.rgb, half(lit)), moving * lit);
    // The mark's own proportions: the second band is 0.4 as wide and starts a little inside the first.
    color = strip(color, p, d - thick * 0.6, half_ * 0.4, deep * 0.7, across, second.rgb, 0.0);
    return half4(color.rgb * color.a, color.a);
}
"""

/** How the phone is held, as two small numbers around zero. Stays at zero without the sensor or when animations are off. */
@Composable
private fun rememberTilt(): State<Offset> {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val tilt = remember { mutableStateOf(Offset.Zero) }
    LaunchedEffect(Unit) {
        if (!android.animation.ValueAnimator.areAnimatorsEnabled()) return@LaunchedEffect
        val sensors = context.getSystemService(SensorManager::class.java)
        val gravity = sensors.getDefaultSensor(Sensor.TYPE_GRAVITY) ?: return@LaunchedEffect
        owner.lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            val listener = object : SensorEventListener {
                override fun onSensorChanged(event: SensorEvent) {
                    // Held to read, a phone leans back by about 45 degrees: that is its rest.
                    val to = Offset((event.values[0] / 9.81f).coerceIn(-0.7f, 0.7f), (event.values[1] / 9.81f - 0.7f).coerceIn(-0.6f, 0.4f))
                    tilt.value = tilt.value + (to - tilt.value) * 0.18f
                }
                override fun onAccuracyChanged(sensor: Sensor, accuracy: Int) {}
            }
            sensors.registerListener(listener, gravity, SensorManager.SENSOR_DELAY_UI)
            try { awaitCancellation() } finally { sensors.unregisterListener(listener) }
        }
    }
    return tilt
}

/** The sash at full size: solid on Android 13 and later, and flat before that. [part] is how much of the wide band is lit. */
@Composable
fun Band(modifier: Modifier = Modifier, part: Float = 1f, moving: Boolean = false, band: Color = look.saffron, track: Color = look.rest, second: Color = look.ink, thickness: Float = 0.20f) {
    if (Build.VERSION.SDK_INT >= 33) Solid(modifier, part, moving, band, track, second, thickness) else Flat(modifier, part, band, track, second, thickness)
}

@RequiresApi(33)
@Composable
private fun Solid(modifier: Modifier, part: Float, moving: Boolean, band: Color, track: Color, second: Color, thickness: Float) {
    val shader = remember { RuntimeShader(SASH) }
    val brush = remember { ShaderBrush(shader) }
    val filled by animateFloatAsState(part.coerceIn(0f, 1f), tween(900), label = "band")
    val going by animateFloatAsState(if (moving) 1f else 0f, tween(600), label = "baton")
    val tilt by rememberTilt()
    var time by remember { mutableFloatStateOf(0f) }
    LaunchedEffect(moving) {
        // While it works, 30 pictures a second at most: the phone needs its power for the work.
        while (moving && android.animation.ValueAnimator.areAnimatorsEnabled()) { delay(33); time = (time + 0.033f) % 3_600f }
    }
    Canvas(modifier) {
        shader.setFloatUniform("size", size.width, size.height)
        shader.setFloatUniform("tilt", tilt.x, tilt.y)
        shader.setFloatUniform("part", filled)
        shader.setFloatUniform("time", time)
        shader.setFloatUniform("thick", size.height * thickness)
        shader.setFloatUniform("moving", going)
        shader.setColorUniform("band", band.toArgb())
        shader.setColorUniform("track", track.toArgb())
        shader.setColorUniform("second", second.toArgb())
        drawRect(brush)
    }
}

@Composable
private fun Flat(modifier: Modifier, part: Float, band: Color, track: Color, second: Color, thickness: Float) {
    val filled by animateFloatAsState(part.coerceIn(0f, 1f), tween(900), label = "band")
    Canvas(modifier) {
        val thick = size.height * thickness
        val room = (size.height - thick * 2.5f).coerceIn(0f, size.width)
        fun y(x: Float) = size.height / 2 - thick * 0.36f + (x / size.width - 0.5f) * room
        fun line(color: Color, from: Float, to: Float, wide: Float, low: Float) = drawLine(color, Offset(from, y(from) + low), Offset(to, y(to) + low), wide)
        clipRect {
            line(track, -thick, size.width + thick, thick, 0f)
            if (filled > 0f) line(band, -thick, if (filled >= 0.999f) size.width + thick else size.width * filled, thick, 0f)
            line(second, -thick, size.width + thick, thick * 0.4f, thick * 0.6f)
        }
    }
}
