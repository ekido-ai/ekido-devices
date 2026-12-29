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
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay

/**
 * The band as a solid thing: a lacquered strip with a thickness, lit from above. For each point of the picture this works out where
 * it lies on the strip, which way the surface looks there, and how the light falls on it. `tilt` moves the light and shows the side.
 */
private const val BAND = """
uniform float2 size;
uniform float2 tilt;
uniform float part;
uniform float time;
uniform float thick;
uniform float moving;
uniform float deep;
layout(color) uniform half4 band;
layout(color) uniform half4 track;

float ease(float x) { x = clamp(x, 0.0, 1.0); return x * x * x * (x * (x * 6.0 - 15.0) + 10.0); }
float slope(float x) { x = clamp(x, 0.0, 1.0); return 30.0 * x * x * (x - 1.0) * (x - 1.0); }

// Across the strip: 0 in its middle, 1 at its edge. z: how steep the strip is here.
float3 at(float2 p, float half_) {
    float top = half_ + size.y * 0.05;
    float low = size.y - half_ - deep - size.y * 0.16;
    float t = (p.x / size.x - 0.14) / 0.72;
    float y = mix(low, top, ease(t));
    float k = (top - low) * slope(t) / (0.72 * size.x);
    return float3((p.y - y) / (half_ * sqrt(1.0 + k * k)), y, k);
}

half4 main(float2 p) {
    float half_ = thick * 0.5;
    float2 away = float2(tilt.x * 0.9, 1.0 + tilt.y * 0.5) * deep;   // where the side of the strip shows
    float px = 1.0 / half_;

    // The shadow it throws on the ground behind it.
    float3 s = at(p - away * 1.8 - float2(0.0, half_ * 0.5), half_);
    float shadow = 0.5 * (1.0 - smoothstep(0.35, 1.9, abs(s.x))) * (1.0 - smoothstep(size.y * 0.86, size.y, p.y));
    half4 color = half4(0.0, 0.0, 0.0, half(shadow));

    float end = part * size.x;
    // Its thickness: the same strip again and again, a little further back each time.
    float side = 0.0; float edge = 0.0; float which = 0.0;
    for (int i = 14; i >= 1; i--) {
        float f = float(i) / 14.0;
        float2 q = p - away * f;
        float3 a = at(q, half_);
        float m = 1.0 - smoothstep(1.0 - px, 1.0 + px, abs(a.x));
        if (m > side) { side = m; edge = f; which = a.z; }
    }
    float lit = part >= 0.999 ? 1.0 : 1.0 - smoothstep(end - 1.0, end + 1.0, p.x);
    if (part <= 0.001) lit = 0.0;
    half3 paint = mix(track.rgb, band.rgb, half(lit));
    if (side > 0.0) {
        half3 dark = paint * half(0.50 - 0.22 * edge - 0.10 * which);
        color = mix(color, half4(dark, 1.0), half(side));
    }

    float3 a = at(p, half_);
    float face = 1.0 - smoothstep(1.0 - px, 1.0 + px, abs(a.x));
    if (face > 0.0) {
        float2 across = normalize(float2(-a.z, 1.0));
        float bend = a.x * 0.55 + sign(a.x) * 1.1 * smoothstep(0.80, 1.0, abs(a.x));   // slightly round, with a cut edge
        // A long, slow wave in the surface makes the light travel along it, as on real lacquer.
        float2 along = float2(across.y, -across.x);
        float wave = 0.30 * sin(p.x / size.x * 5.0 + time * 0.5 + tilt.x * 2.0);
        float3 n = normalize(float3(across * bend + along * wave, 1.0));
        float3 light = normalize(float3(-0.35 + tilt.x * 1.3, -0.75 + tilt.y * 1.1, 0.85));
        float3 view = float3(0.0, 0.0, 1.0);
        float day = max(dot(n, light), 0.0);
        float shine = max(dot(n, normalize(light + view)), 0.0);
        half3 c = paint * half(0.52 + 0.62 * day);
        c += half3(1.0, 0.86, 0.74) * half((0.42 * pow(shine, 38.0) + 0.55 * pow(shine, 260.0)) * mix(0.35, 1.0, lit));
        // The baton: light that runs along the strip while something works.
        if (moving > 0.0) {
            float run = fract(time * 0.22) * 1.5 - 0.25;
            float d = (p.x / size.x - run) / 0.09;
            c += half3(1.0, 0.92, 0.84) * half(moving * lit * exp(-d * d) * (1.0 - 0.8 * a.x * a.x));
        }
        color = mix(color, half4(min(c, half3(1.0)), 1.0), half(face));
    }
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

/** The band at full size: solid on Android 13 and later, and the flat [Relay] before that. */
@Composable
fun Band(modifier: Modifier = Modifier, part: Float = 1f, moving: Boolean = false, band: Color = look.saffron, track: Color = look.rest, thickness: Float = 0.24f) {
    if (Build.VERSION.SDK_INT >= 33) Solid(modifier, part, moving, band, track, thickness) else Relay(modifier, part, moving, band, track, thickness = thickness)
}

@RequiresApi(33)
@Composable
private fun Solid(modifier: Modifier, part: Float, moving: Boolean, band: Color, track: Color, thickness: Float) {
    val shader = remember { RuntimeShader(BAND) }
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
        shader.setFloatUniform("deep", size.height * thickness * 0.34f)
        shader.setColorUniform("band", band.toArgb())
        shader.setColorUniform("track", track.toArgb())
        drawRect(brush)
    }
}
