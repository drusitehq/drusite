## 1.6.3

**Nothing hides behind Android's navigation bar any more.** On tablets with a taskbar or the
three-button bar, and on phones in landscape, the app now keeps clear of the system's bars.

- **Fixed: the account button was under the navigation bar on Android tablets.** With three-button
  navigation, or a tablet's taskbar showing, the sidebar's last row (who you're signed in as, and
  whether you're synced) was faded out behind the bar or hidden by it. The sidebar now ends above
  the bar, and its colour runs on underneath it.
- **The same for everything else at the screen's edges:** the end of a page, a canvas's toolbar,
  the Ask panel's question box, Updates, dialogs, menus and messages near the bottom. The Ask panel
  beside a page no longer puts its header under the status bar.
- **Phones in landscape** keep the sidebar, the top bar's buttons and a canvas's controls clear of
  the camera cutout on one side and the navigation bar on the other.
- **It follows the device as it changes:** turning it, switching between gesture and three-button
  navigation, a taskbar shown or hidden, the keyboard opening. With the keyboard up, the formatting
  bar sits right on it.

Android's WebView doesn't always tell a page where its bars are, so the app now passes their sizes
in itself. On iPad the sidebar's last row also keeps clear of the home indicator now; iPhone is
unchanged.
