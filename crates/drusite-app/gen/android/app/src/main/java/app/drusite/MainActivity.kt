package app.drusite

import android.os.Bundle
import android.view.View
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsAnimationCompat
import androidx.core.view.WindowInsetsCompat
import kotlin.math.ceil
import kotlin.math.max

class MainActivity : TauriActivity() {
  private var webView: WebView? = null

  // The room the system bars and the display cutout take at each edge of the WebView, in CSS
  // pixels: top, right, bottom, left. Read by the page at start (`DrusiteInsets.get()`) and pushed
  // to it when it changes (`drusiteInsets(...)`, ui/src/lib/insets.ts).
  @Volatile private var insets = "0,0,0,0"

  override fun onCreate(savedInstanceState: Bundle?) {
    // Started in the splash screen's colour (Theme.drusite_app.Starting); the page's splash
    // covers the window from its first frame, so the app's own theme takes over at once.
    setTheme(R.style.Theme_drusite_app)
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // The bars' icons light, on the splash's purple, until the page says what it shows (the
    // light theme's dark icons a moment early flickered over the splash).
    WindowCompat.getInsetsController(window, window.decorView).apply {
      isAppearanceLightStatusBars = false
      isAppearanceLightNavigationBars = false
    }
    val content = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, all ->
      // Drawn edge to edge, the window no longer shrinks for the keyboard (Android 15 and later
      // ignore adjustResize then), so the WebView pans the whole page up to show a focused field,
      // under the status bar. Giving the keyboard's height back as padding shrinks the WebView
      // instead, as on older Android, and the page keeps its top bar in place.
      val keyboard = all.getInsets(WindowInsetsCompat.Type.ime()).bottom
      if (view.paddingBottom != keyboard) view.setPadding(0, 0, 0, keyboard)

      // The navigation bar (three buttons, the gesture handle, a tablet's taskbar), the status
      // bar and a camera cutout, which the page keeps its controls clear of. Android's WebView
      // doesn't always report them as `env(safe-area-inset-*)`. The keyboard's padding already
      // lifts the page above the navigation bar, so with it up nothing is left at the bottom.
      val bars =
        all.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
      val density = resources.displayMetrics.density
      // Rounded up, so a bar's last partial pixel is never covered.
      fun css(px: Int) = ceil(px / density).toInt()
      val next =
        listOf(bars.top, bars.right, max(0, bars.bottom - keyboard), bars.left).joinToString(",") { css(it).toString() }
      if (next != insets) {
        insets = next
        webView?.evaluateJavascript("window.drusiteInsets&&window.drusiteInsets($next)", null)
      }
      all
    }
    // With an animation callback, Android hands over the keyboard's final insets as it starts to
    // slide in rather than once it's up, so the page shrinks with it instead of a moment after
    // (a sheet at the page's foot sat under the keyboard meanwhile).
    ViewCompat.setWindowInsetsAnimationCallback(
      content,
      object : WindowInsetsAnimationCompat.Callback(DISPATCH_MODE_CONTINUE_ON_SUBTREE) {
        override fun onProgress(
          insets: WindowInsetsCompat,
          running: MutableList<WindowInsetsAnimationCompat>,
        ) = insets
      },
    )
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    this.webView = webView
    // The splash screen's colour until the page draws its splash over it (not white).
    webView.setBackgroundColor(ContextCompat.getColor(this, R.color.splash))
    // Before the first page loads, so the page finds it at start, and again after a reload.
    webView.addJavascriptInterface(InsetsBridge(), "DrusiteInsets")
    webView.addJavascriptInterface(SystemBarsBridge(), "DrusiteSystemBars")
    ViewCompat.requestApplyInsets(findViewById(android.R.id.content))
  }

  inner class InsetsBridge {
    @JavascriptInterface fun get(): String = insets
  }

  // The status bar's and navigation bar's icons, light on a dark page and dark on a light one.
  // enableEdgeToEdge() picks them once, from the system's theme at start; the page knows the
  // theme it shows (Drusite's own choice, or the system's as it changes) and says so
  // (ui/src/core/theme.ts).
  inner class SystemBarsBridge {
    @JavascriptInterface
    fun dark(dark: Boolean) {
      runOnUiThread {
        WindowCompat.getInsetsController(window, window.decorView).apply {
          isAppearanceLightStatusBars = !dark
          isAppearanceLightNavigationBars = !dark
        }
      }
    }
  }
}
