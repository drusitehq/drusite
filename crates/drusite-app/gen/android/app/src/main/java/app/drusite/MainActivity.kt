package app.drusite

import android.os.Bundle
import android.view.View
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // Drawn edge to edge, the window no longer shrinks for the keyboard (Android 15 and later
    // ignore adjustResize then), so the WebView pans the whole page up to show a focused field,
    // under the status bar. Giving the keyboard's height back as padding shrinks the WebView
    // instead, as on older Android, and the page keeps its top bar in place.
    val content = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
      if (view.paddingBottom != keyboard) view.setPadding(0, 0, 0, keyboard)
      insets
    }
  }
}
