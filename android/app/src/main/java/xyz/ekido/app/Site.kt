package xyz.ekido.app

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Message
import android.webkit.CookieManager
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView

/**
 * One page of the site inside the app: bringing the examples, the price and paying. It is the site's own page because that is where names
 * and phone numbers are taken out of a customer's rows before they leave the phone, and where the payment runs. Both exist once this way.
 *
 * Only pages of the site itself start here. The session is given to the site's address alone, and taken away when the page closes.
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
fun SitePage(account: Account, page: String, close: () -> Unit, started: (String) -> Unit) {
    val context = LocalContext.current
    var loading by remember { mutableStateOf(true) }
    var failed by remember { mutableStateOf(false) }
    var waiting by remember { mutableStateOf<ValueCallback<Array<Uri>>?>(null) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        waiting?.onReceiveValue(if (result.resultCode == Activity.RESULT_OK) WebChromeClient.FileChooserParams.parseResult(result.resultCode, result.data) else null)
        waiting = null
    }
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
                else -> true
            }
            override fun onPageStarted(view: WebView, url: String, icon: Bitmap?) { loading = true }
            override fun onPageCommitVisible(view: WebView, url: String) = tidy(view, url)
            override fun onPageFinished(view: WebView, url: String) { loading = false; tidy(view, url) }
            override fun doUpdateVisitedHistory(view: WebView, url: String, again: Boolean) {
                // The site goes to the job's page once it is paid and started. The app has its own page for that.
                val at = Uri.parse(url)
                val parts = at.pathSegments
                if (ours(url) && parts.size == 2 && parts[0] == "jobs" && parts[1] != "new") view.post { started(parts[1]) }
            }
            override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) { if (request.isForMainFrame) failed = true }
        }
        webChromeClient = object : WebChromeClient() {
            override fun onShowFileChooser(view: WebView, callback: ValueCallback<Array<Uri>>, params: FileChooserParams): Boolean {
                waiting?.onReceiveValue(null)
                waiting = callback
                // Phones name a CSV file's type in many ways, so any file can be picked. The page itself refuses what it can't read.
                val any = Intent(Intent.ACTION_GET_CONTENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")
                return runCatching { pick.launch(any) }.isSuccess.also { if (!it) { waiting = null } }
            }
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
        val cookies = CookieManager.getInstance()
        cookies.setAcceptCookie(true)
        account.store.session?.let { cookies.setCookie(BuildConfig.SITE, "${Platform.COOKIE}=$it; Path=/; Secure; HttpOnly; SameSite=Lax") }
        if (frame.childCount == 0) frame.addView(make(), FrameLayout.LayoutParams(-1, -1))
        top()?.loadUrl(BuildConfig.SITE + page)
    }

    DisposableEffect(page) {
        load()
        onDispose {
            waiting?.onReceiveValue(null)
            while (frame.childCount > 0) drop(top()!!)
            Account.forgetSite()
        }
    }
    BackHandler {
        val view = top()
        when {
            frame.childCount > 1 && view != null -> drop(view)
            view?.canGoBack() == true -> view.goBack()
            else -> close()
        }
    }

    Column(Modifier.fillMaxSize().background(look.paper)) {
        Row(Modifier.fillMaxWidth().height(56.dp).padding(start = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(close, Modifier.size(48.dp)) { Icon(painterResource(R.drawable.go_back), stringResource(R.string.back), tint = look.ink) }
            Text(stringResource(R.string.train_model), Modifier.padding(start = 8.dp), look.ink, style = Type.lead)
        }
        if (loading && !failed) Relay(Modifier.fillMaxWidth().height(24.dp), moving = true)
        Box(Modifier.weight(1f).fillMaxWidth()) {
            if (failed) Column { Problem(java.io.IOException()) { load() } } else AndroidView({ frame }, Modifier.fillMaxSize())
        }
    }
}

private fun ours(url: String): Boolean = Uri.parse(url).let { it.scheme == "https" && it.host == Uri.parse(BuildConfig.SITE).host }

/** The app has its own bars, so the site's header and footer are left out. */
private fun tidy(view: WebView, url: String) {
    if (ours(url)) view.evaluateJavascript(
        "if(!document.getElementById('in-app')){const s=document.createElement('style');s.id='in-app';s.textContent='header.header-ember,footer.site-footer{display:none!important}';document.head.append(s)}", null)
}
