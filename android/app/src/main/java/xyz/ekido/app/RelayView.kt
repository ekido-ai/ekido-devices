package xyz.ekido.app

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PathMeasure
import android.view.View
import android.view.animation.LinearInterpolator

/** The relay: one saffron band running through the screen. While the phone works, a light part travels along it, like a baton being passed on. */
class RelayView(context: Context) : View(context) {
    private val band = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE; strokeCap = Paint.Cap.BUTT }
    private val baton = Paint(band).apply { color = context.getColor(R.color.paper); strokeCap = Paint.Cap.ROUND }
    private val track = Path()
    private val part = Path()
    private val measure = PathMeasure()
    private var at = 0f
    private val runner = ValueAnimator.ofFloat(0f, 1f).apply {
        duration = 3200
        repeatCount = ValueAnimator.INFINITE
        interpolator = LinearInterpolator()
        addUpdateListener { at = it.animatedValue as Float; invalidate() }
    }

    var working = false
        set(value) {
            field = value
            band.color = context.getColor(if (value) R.color.saffron else R.color.rest)
            // With animations switched off in the phone's settings, the colour alone says it.
            if (value && isAttachedToWindow && ValueAnimator.areAnimatorsEnabled()) { if (!runner.isStarted) runner.start() } else runner.cancel()
            invalidate()
        }

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        working = false
    }

    override fun onAttachedToWindow() { super.onAttachedToWindow(); working = working }
    override fun onDetachedFromWindow() { runner.cancel(); super.onDetachedFromWindow() }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        val thick = h * 0.2f
        band.strokeWidth = thick
        baton.strokeWidth = thick * 0.24f
        val high = thick * 0.8f
        val low = h - thick * 0.8f
        track.reset()
        track.moveTo(-thick, low)
        track.lineTo(w * 0.22f, low)
        track.cubicTo(w * 0.52f, low, w * 0.48f, high, w * 0.78f, high)
        track.lineTo(w + thick, high)
        measure.setPath(track, false)
    }

    override fun onDraw(canvas: Canvas) {
        canvas.drawPath(track, band)
        if (!working) return
        val length = measure.length
        val size = length * 0.16f
        val from = if (runner.isStarted) at * (length + size) - size else length * 0.42f
        part.reset()
        measure.getSegment(from.coerceAtLeast(0f), (from + size).coerceAtMost(length), part, true)
        canvas.drawPath(part, baton)
    }
}
