package io.btcsessions.siteview

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.webkit.CookieManager
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import android.window.OnBackInvokedDispatcher
import androidx.activity.result.ActivityResult
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.webkit.ProxyConfig
import androidx.webkit.ProxyController
import androidx.webkit.WebViewFeature
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

private const val TAG = "SessionsSiteView"
private const val EXTRA_URL = "url"
private const val EXTRA_HOSTS = "hosts"
private const val EXTRA_CLOSE_ON = "closeOnPath"
private const val EXTRA_REACHED = "reached"
private const val EXTRA_TOR_PORT = "torPort"
private const val EXTRA_FAILED = "failed"
private const val NO_TOR_HERE = "This phone's web view can't send a page through Tor, so the page wasn't opened. Turn Tor off in Settings, Privacy to sign in."

/** `https` and one of the hosts, or a name under one of them. */
private fun allowed(uri: Uri?, hosts: List<String>): Boolean {
    if (uri == null || uri.scheme != "https" || uri.userInfo != null) return false
    val host = uri.host?.lowercase() ?: return false
    return hosts.any { host == it || host.endsWith(".$it") }
}

private fun hostList(hosts: String): List<String> = hosts.split(",").map { it.trim().lowercase() }.filter { it.isNotEmpty() && it.contains('.') }

@InvokeArg
class OpenArgs {
    var url: String = ""

    /** The site's own hosts, comma separated. The view stays on them. */
    var hosts: String = ""

    /** Close by itself once a page whose path starts with this is reached ("" to stay open). */
    var closeOnPath: String = ""

    /** Tor's SOCKS5 port on this device: the view's traffic goes through it. 0: connect as usual. */
    var torPort: Int = 0
}

@InvokeArg
class SiteArgs {
    var url: String = ""
}

/**
 * One outside site in a view of its own, for signing in on the site's own
 * page. The site's cookies stay in this app's WebView store; the wallet's
 * Rust code reads them to ask the site for the user's own figures.
 */
@TauriPlugin
class SiteViewPlugin(private val activity: Activity) : Plugin(activity) {
    @Command
    fun open(invoke: Invoke) {
        val args = invoke.parseArgs(OpenArgs::class.java)
        val hosts = hostList(args.hosts)
        if (!allowed(Uri.parse(args.url), hosts)) {
            invoke.reject("That page can't be opened here")
            return
        }
        if (args.torPort != 0 && !WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)) {
            // Never a direct connection while Tor is on.
            invoke.reject(NO_TOR_HERE)
            return
        }
        val intent = Intent(activity, SiteViewActivity::class.java).apply {
            putExtra(EXTRA_TOR_PORT, args.torPort)
            putExtra(EXTRA_URL, args.url)
            putExtra(EXTRA_HOSTS, hosts.joinToString(","))
            putExtra(EXTRA_CLOSE_ON, args.closeOnPath)
        }
        try {
            startActivityForResult(invoke, intent, "closed")
        } catch (e: Exception) {
            Log.w(TAG, "open failed", e)
            invoke.reject("Couldn't open the page: ${e.message}")
        }
    }

    @ActivityCallback
    private fun closed(invoke: Invoke, result: ActivityResult) {
        val failed = result.data?.getStringExtra(EXTRA_FAILED)
        if (failed != null) {
            invoke.reject(failed)
            return
        }
        invoke.resolve(JSObject().put("reached", result.data?.getBooleanExtra(EXTRA_REACHED, false) ?: false))
    }

    /** The site's cookies as a `Cookie` header (`a=1; b=2`), sign-in ones included. */
    @Command
    fun cookies(invoke: Invoke) {
        val args = invoke.parseArgs(SiteArgs::class.java)
        try {
            invoke.resolve(JSObject().put("cookies", CookieManager.getInstance().getCookie(args.url) ?: ""))
        } catch (e: Exception) {
            invoke.reject("Couldn't read the sign-in: ${e.message}")
        }
    }

    /** Forget the site on this device: its cookies and what its pages stored. */
    @Command
    fun clear(invoke: Invoke) {
        val args = invoke.parseArgs(SiteArgs::class.java)
        try {
            val cm = CookieManager.getInstance()
            val uri = Uri.parse(args.url)
            val host = uri.host?.lowercase() ?: ""
            val bare = host.removePrefix("www.")
            // A cookie is removed by setting it again, already run out, the way
            // it was set: with no domain, or with one of the site's.
            val domains = listOf(null, host, ".$host", bare, ".$bare").distinct()
            val names = (cm.getCookie(args.url) ?: "").split(";").map { it.substringBefore("=").trim() }.filter { it.isNotEmpty() }
            for (name in names) {
                for (domain in domains) {
                    val scope = if (domain.isNullOrEmpty()) "" else "; Domain=$domain"
                    cm.setCookie(args.url, "$name=; Max-Age=0; Path=/; Secure$scope")
                }
            }
            cm.flush()
            WebStorage.getInstance().deleteOrigin("${uri.scheme}://$host")
            val left = (cm.getCookie(args.url) ?: "").split(";").count { it.isNotBlank() }
            invoke.resolve(JSObject().put("left", left))
        } catch (e: Exception) {
            Log.w(TAG, "clear failed", e)
            invoke.reject("Couldn't sign out: ${e.message}")
        }
    }
}

/**
 * The view itself: a bar that always shows which site is on screen, and the
 * page. A plain WebView: nothing of the wallet is reachable from the page.
 */
class SiteViewActivity : Activity() {
    private var web: WebView? = null
    private var hosts: List<String> = emptyList()
    private var closeOnPath = ""
    private var reached = false
    private var proxied = false
    private var failed: String? = null
    private var siteLabel: TextView? = null
    private val handler = Handler(Looper.getMainLooper())

    private fun dp(v: Int): Int = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v.toFloat(), resources.displayMetrics).toInt()

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // A sign-in page, and card details behind it: no screenshots, no
        // snapshot in the app switcher, no other app drawing over it.
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) setRecentsScreenshotEnabled(false)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) window.setHideOverlayWindows(true)

        val url = intent.getStringExtra(EXTRA_URL) ?: ""
        hosts = hostList(intent.getStringExtra(EXTRA_HOSTS) ?: "")
        closeOnPath = intent.getStringExtra(EXTRA_CLOSE_ON) ?: ""
        if (!allowed(Uri.parse(url), hosts)) {
            done()
            return
        }

        val ground = Color.parseColor("#0d101c")
        val panel = Color.parseColor("#161a2a")
        val accent = Color.parseColor("#f7931a")
        val soft = Color.parseColor("#b8bdcc")

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(panel)
        }
        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(panel)
            setPadding(dp(4), 0, dp(16), 0)
        }
        val close = TextView(this).apply {
            text = "Done"
            setTextColor(accent)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
            typeface = Typeface.DEFAULT_BOLD
            gravity = Gravity.CENTER
            minWidth = dp(64)
            minHeight = dp(48)
            setPadding(dp(12), 0, dp(12), 0)
            isClickable = true
            isFocusable = true
            contentDescription = "Done: back to the wallet"
            setOnClickListener { done() }
        }
        val site = TextView(this).apply {
            setTextColor(soft)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Typeface.MONOSPACE
            gravity = Gravity.END or Gravity.CENTER_VERTICAL
            maxLines = 1
        }
        siteLabel = site
        bar.addView(close, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(52)))
        bar.addView(site, LinearLayout.LayoutParams(0, dp(52), 1f))
        val progress = ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
            max = 100
            isIndeterminate = false
        }
        val view = WebView(this)
        web = view
        view.setBackgroundColor(ground)
        root.addView(bar, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(52)))
        root.addView(progress, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(2)))
        root.addView(view, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
        setContentView(root)

        // Under the status bar, above the keyboard and the navigation bar.
        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val b = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime())
            v.setPadding(b.left, b.top, b.right, b.bottom)
            WindowInsetsCompat.CONSUMED
        }
        WindowInsetsControllerCompat(window, root).apply {
            isAppearanceLightStatusBars = false
            isAppearanceLightNavigationBars = false
        }

        view.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            allowFileAccess = false
            allowContentAccess = false
            setSupportMultipleWindows(false)
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) safeBrowsingEnabled = true
        }
        CookieManager.getInstance().apply {
            setAcceptCookie(true)
            setAcceptThirdPartyCookies(view, false)
        }
        view.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(v: WebView, request: WebResourceRequest): Boolean {
                // Frames inside a page (a card check, say) are the page's business.
                if (!request.isForMainFrame) return false
                if (allowed(request.url, hosts)) return false
                // Anything else leaves for the browser; the view stays on the site.
                outside(request.url)
                return true
            }

            override fun doUpdateVisitedHistory(v: WebView, url: String?, isReload: Boolean) {
                super.doUpdateVisitedHistory(v, url, isReload)
                at(url)
            }

            override fun onPageFinished(v: WebView, url: String?) {
                super.onPageFinished(v, url)
                at(url)
            }
        }
        view.webChromeClient = object : WebChromeClient() {
            override fun onProgressChanged(v: WebView, newProgress: Int) {
                progress.progress = newProgress
                progress.visibility = if (newProgress >= 100) View.INVISIBLE else View.VISIBLE
            }
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT) { back() }
        }
        at(url)
        val torPort = intent.getIntExtra(EXTRA_TOR_PORT, 0)
        if (torPort == 0) {
            view.loadUrl(url)
            return
        }
        // Tor is on: every web view in the app goes through Tor's port while
        // this page is open, and the page loads only once that is in place.
        // (The wallet's own screen loads nothing from the internet.)
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)) {
            failed = NO_TOR_HERE
            done()
            return
        }
        try {
            val config = ProxyConfig.Builder().addProxyRule("socks://127.0.0.1:$torPort").build()
            proxied = true
            ProxyController.getInstance().setProxyOverride(config, { r -> handler.post(r) }, {
                if (!isFinishing && !isDestroyed) view.loadUrl(url)
            })
        } catch (e: Exception) {
            Log.w(TAG, "proxy override failed", e)
            failed = NO_TOR_HERE
            done()
        }
    }

    /** Back to connecting as usual once the page is gone. */
    private fun unproxy() {
        if (!proxied) return
        proxied = false
        try {
            ProxyController.getInstance().clearProxyOverride({ r -> r.run() }, {})
        } catch (e: Exception) {
            Log.w(TAG, "clearing the proxy override failed", e)
        }
    }


    /** Show which site is on screen, and close once the sign-in has landed. */
    private fun at(url: String?) {
        val uri = try {
            Uri.parse(url ?: "")
        } catch (e: Exception) {
            null
        }
        siteLabel?.text = uri?.host ?: ""
        if (reached || closeOnPath.isEmpty() || !allowed(uri, hosts)) return
        if ((uri?.path ?: "").startsWith(closeOnPath)) {
            reached = true
            // A moment for the page to finish setting its cookies.
            handler.postDelayed({ done() }, 900)
        }
    }

    private fun outside(uri: Uri?) {
        if (uri == null || (uri.scheme != "https" && uri.scheme != "http" && uri.scheme != "mailto")) return
        try {
            startActivity(Intent(Intent.ACTION_VIEW, uri))
        } catch (e: Exception) {
            Log.w(TAG, "nothing opens that link", e)
        }
    }

    private fun back() {
        val view = web
        if (view != null && view.canGoBack()) view.goBack() else done()
    }

    @Deprecated("Android 12 and older")
    override fun onBackPressed() {
        back()
    }

    private fun done() {
        try {
            CookieManager.getInstance().flush()
        } catch (e: Exception) {
            Log.w(TAG, "flush failed", e)
        }
        unproxy()
        val result = Intent().putExtra(EXTRA_REACHED, reached)
        failed?.let { result.putExtra(EXTRA_FAILED, it) }
        setResult(RESULT_OK, result)
        finish()
    }

    override fun onDestroy() {
        handler.removeCallbacksAndMessages(null)
        unproxy()
        web?.let {
            it.stopLoading()
            (it.parent as? ViewGroup)?.removeView(it)
            it.destroy()
        }
        web = null
        super.onDestroy()
    }
}
