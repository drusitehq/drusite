package app.drusite

import android.os.Bundle
import android.view.View
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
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
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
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
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    this.webView = webView
    // Before the first page loads, so the page finds it at start, and again after a reload.
    webView.addJavascriptInterface(InsetsBridge(), "DrusiteInsets")
    ViewCompat.requestApplyInsets(findViewById(android.R.id.content))
  }

  inner class InsetsBridge {
    @JavascriptInterface fun get(): String = insets
  }
}
