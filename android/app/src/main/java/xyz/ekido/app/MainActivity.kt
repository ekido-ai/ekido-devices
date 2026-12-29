package xyz.ekido.app

import android.Manifest
import android.app.Activity
import android.content.Context
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.content.res.ColorStateList
import android.os.Build
import android.os.Bundle
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import java.util.Locale

/** One screen: is it working, what did it earn today, and one button to pause. Before that: the invite. */
class MainActivity : Activity() {
    private lateinit var store: Store
    private lateinit var page: LinearLayout

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        store = Store(this)
        page = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        val scroll = ScrollView(this).apply { isFillViewport = true; setBackgroundColor(getColor(R.color.paper)); addView(page, MATCH_PARENT, MATCH_PARENT) }
        scroll.setOnApplyWindowInsetsListener { view, insets ->
            if (Build.VERSION.SDK_INT >= 30) {
                val safe = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
                view.setPadding(safe.left, safe.top, safe.right, safe.bottom)
            } else {
                @Suppress("DEPRECATION")
                view.setPadding(insets.systemWindowInsetLeft, insets.systemWindowInsetTop, insets.systemWindowInsetRight, insets.systemWindowInsetBottom)
            }
            insets
        }
        setContentView(scroll)
        if (store.deviceId == null) invite() else home()
    }

    override fun onStart() {
        super.onStart()
        if (store.deviceId != null) WorkService.start(this)
    }

    override fun onStop() {
        Live.listener = null
        super.onStop()
    }

    override fun onResume() {
        super.onResume()
        if (store.deviceId != null) { Live.listener = ::refresh; refresh() }
    }

    // ---------------------------------------------------------------- joining

    private fun invite() {
        page.removeAllViews()
        page.addView(RelayView(this), LinearLayout.LayoutParams(MATCH_PARENT, dp(120)).apply { topMargin = dp(40) })
        page.addView(text(R.string.join_title, 32f, bold = true), side(top = 32))
        page.addView(text(R.string.join_text, 17f, R.color.soft), side(top = 12))
        val code = EditText(this).apply {
            hint = getString(R.string.join_hint)
            contentDescription = getString(R.string.join_hint)
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
            textSize = 18f
            setTextColor(getColor(R.color.ink))
            setHintTextColor(getColor(R.color.soft))
            background = box(R.color.paper, R.color.ink)
            setPadding(dp(16), dp(14), dp(16), dp(14))
        }
        page.addView(code, side(top = 28))
        val problem = text(R.string.join_text, 15f, R.color.bad).apply { visibility = View.GONE; accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE }
        page.addView(problem, side(top = 10))
        val go = button(R.string.join_button, strong = true)
        page.addView(go, side(top = 20))
        page.addView(text(R.string.join_small, 14f, R.color.soft), side(top = 24, bottom = 32))
        go.setOnClickListener {
            if (code.text.isBlank()) return@setOnClickListener
            go.isEnabled = false
            problem.visibility = View.GONE
            (getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager).hideSoftInputFromWindow(code.windowToken, 0)
            Thread {
                val result = runCatching { Api(store).join(code.text.toString()) }
                runOnUiThread {
                    go.isEnabled = true
                    val error = result.exceptionOrNull()
                    if (error == null) {
                        if (Build.VERSION.SDK_INT >= 33) requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
                        home()
                        WorkService.start(this)
                        Live.listener = ::refresh
                    } else {
                        problem.setText(if (error is Refused && error.code == "INVITE_INVALID") R.string.join_bad else R.string.join_offline)
                        problem.visibility = View.VISIBLE
                    }
                }
            }.start()
        }
    }

    // ---------------------------------------------------------------- the main screen

    private lateinit var relay: RelayView
    private lateinit var status: TextView
    private lateinit var today: TextView
    private lateinit var todayRows: TextView
    private lateinit var week: TextView
    private lateinit var total: TextView
    private lateinit var pause: Button

    private fun home() {
        page.removeAllViews()
        page.addView(text(R.string.app_name, 20f, bold = true), side(top = 20))
        relay = RelayView(this)
        page.addView(relay, LinearLayout.LayoutParams(MATCH_PARENT, dp(170)).apply { topMargin = dp(28) })
        status = text(R.string.starting, 22f, bold = true).apply { accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE; minLines = 2 }
        page.addView(status, side(top = 24))
        page.addView(text(R.string.today, 16f, R.color.soft), side(top = 24))
        today = text(R.string.nothing_yet, 60f, bold = true).apply { includeFontPadding = false; fontFeatureSettings = "tnum" }
        page.addView(today, side(top = 4))
        todayRows = text(R.string.nothing_yet, 16f, R.color.soft)
        page.addView(todayRows, side(top = 6))
        week = line(R.string.week, top = 28)
        total = line(R.string.total, top = 0)
        page.addView(View(this), LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        pause = button(R.string.pause, strong = false)
        pause.setOnClickListener {
            val stop = !store.paused
            store.paused = stop
            WorkService.start(this, if (stop) WorkService.PAUSE else WorkService.RESUME)
            refresh()
        }
        page.addView(pause, side(top = 28))
        page.addView(text(R.string.test_money, 14f, R.color.soft), side(top = 16, bottom = 24))
    }

    private fun refresh() {
        val now = if (store.paused) Now(Step.PAUSED) else Live.now
        relay.working = now.step == Step.WORKING
        status.text = WorkService.words(this, now)
        val me = Live.me
        today.text = rupees(me?.today?.milliPaise ?: 0)
        todayRows.text = rows(me?.today?.rows ?: 0)
        week.text = rupees(me?.week?.milliPaise ?: 0)
        total.text = rupees(me?.total?.milliPaise ?: 0)
        pause.setText(if (store.paused) R.string.resume else R.string.pause)
        pause.visibility = if (now.step == Step.BLOCKED || now.step == Step.TOO_OLD) View.GONE else View.VISIBLE
    }

    private fun rows(count: Long) = resources.getQuantityString(R.plurals.rows, count.coerceAtMost(Int.MAX_VALUE.toLong()).toInt(), count)

    // ---------------------------------------------------------------- pieces of the page

    private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()

    private fun side(top: Int = 0, bottom: Int = 0) = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(24), dp(top), dp(24), dp(bottom)) }

    private fun text(id: Int, size: Float, color: Int = R.color.ink, bold: Boolean = false) = TextView(this).apply {
        setText(id)
        textSize = size
        setTextColor(getColor(color))
        if (bold) typeface = Typeface.create("sans-serif", Typeface.BOLD)
        setLineSpacing(0f, 1.15f)
    }

    private fun line(label: Int, top: Int): TextView {
        val value = text(R.string.nothing_yet, 18f, bold = true).apply { fontFeatureSettings = "tnum" }
        val row = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(52)
            addView(text(label, 17f), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(value)
        }
        page.addView(View(this).apply { setBackgroundColor(getColor(R.color.rest)) }, side(top).apply { height = dp(1) })
        page.addView(row, side())
        return value
    }

    private fun box(fill: Int, edge: Int) = GradientDrawable().apply {
        setColor(getColor(fill))
        setStroke(dp(2), getColor(edge))
        cornerRadius = dp(8).toFloat()
    }

    private fun button(label: Int, strong: Boolean) = Button(this).apply {
        setText(label)
        isAllCaps = false
        textSize = 18f
        typeface = Typeface.create("sans-serif", Typeface.BOLD)
        minHeight = dp(56)
        stateListAnimator = null
        setTextColor(getColor(if (strong) R.color.paper else R.color.ink))
        background = RippleDrawable(ColorStateList.valueOf(getColor(R.color.rest)), box(if (strong) R.color.ink else R.color.paper, R.color.ink), null)
    }

    companion object {
        /** 250 thousandths of a paisa for a row: 100,000 of them are one rupee. */
        fun rupees(milliPaise: Long): String = String.format(Locale.ENGLISH, "₹%d.%02d", milliPaise / 100_000, milliPaise % 100_000 / 1_000)
    }
}
