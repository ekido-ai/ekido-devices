package xyz.ekido.app

import android.annotation.SuppressLint
import android.content.Intent
import android.os.Message
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import org.json.JSONObject

/**
 * Razorpay's own checkout for one order. The card or UPI details go to Razorpay and never through our code. This window isn't signed in:
 * the order already belongs to the team, and the server learns of the payment from Razorpay, not from here.
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
fun Checkout(order: Order, what: String, closed: () -> Unit, paid: () -> Unit) {
    val context = LocalContext.current
    var loading by remember { mutableStateOf(true) }
    var failed by remember { mutableStateOf(false) }
    val frame = remember { FrameLayout(context) }

    fun top(): WebView? = frame.getChildAt(frame.childCount - 1) as? WebView
    fun drop(view: WebView) { frame.removeView(view); view.destroy() }

    fun make(): WebView = WebView(context).apply {
        settings.javaScriptEnabled = true
        settings.domStorageEnabled = true
        settings.allowFileAccess = false
        settings.allowContentAccess = false
        settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        settings.setSupportMultipleWindows(true)  // a bank's own page opens in a second window
        settings.javaScriptCanOpenWindowsAutomatically = true
        webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean = when (request.url.scheme) {
                "https" -> false
                "upi" -> { runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, request.url)) }; true }
                // Only our own small page below says these. Saying it falsely gains nothing: the server asks Razorpay.
                "ekido" -> { view.post { when (request.url.schemeSpecificPart) { "paid" -> paid(); "closed" -> closed(); else -> failed = true } }; true }
                else -> true
            }
            override fun onPageFinished(view: WebView, url: String) { loading = false }
            override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) { if (request.isForMainFrame) failed = true }
        }
        webChromeClient = object : WebChromeClient() {
            override fun onCreateWindow(view: WebView, dialog: Boolean, byUser: Boolean, result: Message): Boolean {
                val extra = make()
                frame.addView(extra, FrameLayout.LayoutParams(-1, -1))
                (result.obj as WebView.WebViewTransport).webView = extra
                result.sendToTarget()
                return true
            }
            override fun onCloseWindow(view: WebView) { if (frame.childCount > 1) drop(view) }
        }
    }

    fun load() {
        failed = false
        loading = true
        while (frame.childCount > 0) drop(top()!!)
        frame.addView(make(), FrameLayout.LayoutParams(-1, -1))
        val options = JSONObject().put("key", order.key).put("order_id", order.gateway).put("amount", order.paise).put("currency", order.currency)
            .put("name", "Ekido").put("description", what).put("theme", JSONObject().put("color", "#FE5000"))
        top()?.loadDataWithBaseURL(BuildConfig.SITE + "/", page(options), "text/html", "utf-8", null)
    }

    DisposableEffect(order.id) {
        load()
        onDispose {
            while (frame.childCount > 0) drop(top()!!)
            Account.forgetSite()
        }
    }
    BackHandler { val view = top(); if (frame.childCount > 1 && view != null) drop(view) else closed() }

    Column(Modifier.fillMaxSize()) {
        Round(R.drawable.go_back, stringResource(R.string.back), Modifier.padding(start = 20.dp, top = 12.dp, bottom = 8.dp), onClick = closed)
        if (loading && !failed) Band(Modifier.fillMaxWidth().height(170.dp), moving = true)
        Box(Modifier.weight(1f).fillMaxWidth()) { if (failed) Column { Problem(java.io.IOException()) { load() } } else AndroidView({ frame }, Modifier.fillMaxSize()) }
    }
}

private fun page(options: JSONObject): String = """<!doctype html><meta name="viewport" content="width=device-width,initial-scale=1"><body style="background:#131E29">
<script src="https://checkout.razorpay.com/v1/checkout.js" onerror="location.href='ekido:failed'"></script>
<script>
const o = ${options.toString().replace("<", "\\u003c")};
o.handler = () => { location.href = 'ekido:paid' };
o.modal = { ondismiss: () => { location.href = 'ekido:closed' } };
if (window.Razorpay) new Razorpay(o).open();
</script>"""
