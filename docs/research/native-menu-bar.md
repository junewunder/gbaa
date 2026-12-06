# A native menu bar: macOS and KDE's global menu

research/native-menu-bar, 2026-10-30. The owner wants a real menu bar
(Save State, Load State, Fullscreen, Quit) on macOS and in KDE's global
menu, from our SDL3 window. This is why it is built the way it is
(`crates/desktop/src/menubar.rs` and `menubar/`) and what bit on the way.

SDL can't do it for us, so the menu is built twice: muda on macOS, and our
own `com.canonical.dbusmenu` export over zbus on Linux, plus a pointer
from the window to it. The in-game menu (F10/Escape, egui) stays: the
Deck, GNOME and Windows have no menu bar for us to fill.

## What SDL gives

Nothing usable yet. SDL 3.4 has a **tray** API (`SDL_CreateTray`), which
on Linux dlopens libappindicator/GTK: a status-area icon, not a window's
menu bar. A native menu bar API is SDL PR #13752 (playmer, opened
2025-08, issue #9590). It covers Win32 and Cocoa only, and was still open
for feedback in January 2026 ([forum thread][sdl-forum]). Its author
hasn't settled on a Linux approach, and nobody has mentioned dbusmenu. If
it lands, the macOS half could move onto it; the KDE half would still be
ours.

What SDL does give is each window's native handles as window properties
(`SDL.window.cocoa.window`, `SDL.window.wayland.display` and `.surface`,
`SDL.window.x11.display` and `.window`).

## macOS: NSMenu through muda

SDL's Cocoa backend already builds a main menu in `Cocoa_RegisterApp`
(`src/video/cocoa/SDL_cocoaevents.m`), but only if `[NSApp mainMenu]` is
nil and no `MainMenu.nib` is bundled: an application menu and a Window
menu, none of ours. The NSMenu is global to the app, so **muda** (tauri's
menu crate, 0.19) can replace it with `Menu::init_for_nsapp()`, with no
tao or winit. That has to run after `video.window(...).build()`, because
SDL's `Cocoa_RegisterApp` runs during video init and would otherwise set
its own menu. Ours replaces SDL's whole, so it rebuilds the application
menu from muda's `PredefinedMenuItem`s and the Window menu with
`set_as_windows_menu_for_nsapp()`, after `init_for_nsapp` (registering it
before is silently ignored).

Things to watch for:

- **Main thread only.** muda panics off it on macOS.
- **Events.** A click calls NSMenuItem's action, which AppKit dispatches
  inside `[NSApp sendEvent:]`, and SDL calls that from `SDL_PumpEvents`.
  So `MenuEvent::receiver().try_recv()` once a frame, after the SDL event
  poll, sees it.
- **Key equivalents.** AppKit matches a menu's key equivalents before the
  key reaches SDL. Give an item an accelerator only where AppKit should
  own the key (Cmd+Q, Cmd+H). Leave F1–F5 and F11 as labels in the item's
  text, or our own key handling and the menu would both act on one press.
- **Fullscreen.** Our own item takes the path F11 takes. muda's
  predefined `fullscreen` item calls `toggleFullScreen:` behind our
  settings' back.
- **Dependency hygiene.** muda's default `gtk` feature pulls GTK3 and
  libxdo on Linux, so it is a macOS-only dependency with no default
  features.

Building the items with `objc2-app-kit` instead is about the same size;
muda saves the selector plumbing and its accelerator parsing.
thomashope's `native-menu-bar` C library, suggested on SDL's forum, adds a
C build for what muda already does.

## KDE: dbusmenu plus the appmenu pointer

KDE's global menu (the Global Menu applet, or the title bar's application
menu button) doesn't take a menu from the window system. The app
**exports its menu on the session bus** as `com.canonical.dbusmenu`, the
protocol Canonical made for Unity, and then **tells the window manager
where that is**. Plasma's `appmenu` kded module and the applet read it
from KWin and draw it.

How the window says where its menu is depends on SDL's backend, which
depends on the compositor (`SDL_GetCurrentVideoDriver` says), so both are
needed:

- **Wayland:** KWin's `org_kde_kwin_appmenu_manager` global
  ([protocol][appmenu-xml], KWin only, not Mutter, Sway or Hyprland).
  `create(wl_surface)` gives an `org_kde_kwin_appmenu`, then
  `set_address(service_name, object_path)`. The menu must be on the bus
  before `set_address`. To reach SDL's surface from Rust:
  `wayland_backend::client::Backend::from_foreign_display(display_ptr)`
  (wayland-backend's `client_system` feature, with wayland-sys's `dlopen`
  so we link no system library), then `ObjectId::from_ptr(
  WlSurface::interface(), surface_ptr)` to make SDL's surface a proxy.
  One roundtrip at startup, and nothing to dispatch after.
- **X11 (and Xwayland):** two `UTF8_STRING` properties on the window,
  `_KDE_NET_WM_APPMENU_SERVICE_NAME` and `_KDE_NET_WM_APPMENU_OBJECT_PATH`,
  which KWin and plasma-workspace's `appmenu.cpp` read. `x11rb`'s pure
  Rust connection can set them on SDL's window number, with no Xlib. (The
  older `com.canonical.AppMenu.Registrar.RegisterWindow(xid, path)` also
  works on KDE through kded's importer, but the properties are what Qt
  sets.)

**The dbusmenu export** has no ready crate. `ksni` (the KDE tray crate)
implements it over zbus, but only behind its tray service;
`libdbusmenu-glib` is a GLib C library, and Qt does it inside
`QDBusMenuBar`. A dbusmenu `shortcut` is display only, so there is no
double press on Linux.

zbus serves on its own executor thread; a click reaches the frame loop
through a channel, and the frame loop can't block on it. Quit has to
answer zbus's `Event` call before the window goes: the first export
exited first, and the caller saw "Remote peer disconnected".

The bus side is tested on a private `dbus-daemon`. Seeing the menu in
Plasma's panel needs a KDE desktop, and the macOS menu needs a Mac: as of
2026-10-31 neither had been seen.

[sdl-forum]: https://discourse.libsdl.org/t/sdl3-menu-on-windows-mac-and-linux/65503
[appmenu-xml]: https://wayland.app/protocols/kde-appmenu

Other sources: muda's docs (docs.rs/muda 0.19.3, `init_for_nsapp`, its
winit example); plasma-workspace `appmenu/appmenu.cpp` (the X11 atoms);
KWin's appmenu review D3089 (why the address goes on the window, not by
window id over D-Bus); ksni 0.3.7 `src/dbus_interface.rs` (a zbus
dbusmenu to compare against).
