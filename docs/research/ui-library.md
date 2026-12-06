# A UI library for in-game menus

What the desktop's in-game menus (rebinding, fast-forward speed, undoing a
state load, save slots, fullscreen) and the Lua console are drawn with,
and what the spikes taught. Researched 2026-10-23 on KDE Plasma Wayland
at fractional scaling, with gamescope; the spikes are in `spikes/ui/`,
outside the workspace. The desktop is now SDL3 for the window, renderer
and pads, with egui for the menus and console (the owner's decision,
decision 13 in `docs/decisions.md`).

## Why egui

The menus alone could be hand-drawn into the 240×160 frame (a spike did,
with an 8×8 font: 30×20 characters, enough for menus). The Lua console
(scrolling text buffers, a typed command line, a side panel) is a real
text UI: hand-drawn, that means writing a text toolkit; in egui it's a
`ScrollArea` and a `TextEdit`. So one UI system for both. Pad navigation
through egui's own focus works with a small adapter that turns pad
controls into arrow, Enter and Escape key events. The price, in the
spikes, was about +5 MB of binary and +20 s on a clean build.

A thread hand-over doesn't hitch: under headless gamescope at 1280×800 the
spikes' presents came 16.7 ms apart, p99 17.0 to 17.5 ms, never over
25 ms.

## What the egui spike taught

- egui 0.37 ships **no fonts by default**: without the `default_fonts`
  feature every glyph is a box.
- When the game is paused nothing redraws, so egui's **repaint requests**
  have to be honoured (its layout settles a frame late otherwise: a
  click's result showed only on the next draw).
- **Escape clears egui's focus**, so B has to close the menu before egui
  sees it, and the menu has to set the first item's focus when it opens.
- A slider's value box is a focus stop of its own. Menus for a pad want
  `show_value(false)` or our own row widget (a label, `< value >`) so each
  row is one stop.
- Text needs zoom for a TV or the Deck (the spike used 1.5×), and a dark
  console-like style.
- The Guide button opens Steam's overlay on a desktop with Steam running,
  so the menu shouldn't count on it.

## Options not taken, and why

- **eframe** (egui's own framework, on wgpu). It owns the event loop and
  decides when to repaint. We want the game's frames to drive presents
  and the menu to sit over our own frame. wgpu adds Vulkan, Metal and
  DX12 backends and 5 MB to draw one textured quad.
- **iced 0.14.** It owns the loop (an Elm-style `update`/`view`), has no
  keyboard or pad focus navigation for buttons (only `focus_next`
  operations, aimed at text inputs), and needs a custom shader widget to
  show a frame at a whole scale. It was the largest and slowest to build.
- **slint 1.18.** A declarative `.slint` language with key-event focus
  (`FocusScope`); a pad would be mapped to key events, as with egui. It
  owns the event loop, and the frame goes in as an image copied every
  frame. On Linux it needs fontconfig's development headers to build: it
  failed without them, and its font crate (fontique) doesn't build in
  fontconfig's dlopen mode. Its licence is GPLv3, a royalty-free licence
  that requires attribution, or a paid one.
- **A hand-drawn menu** (winit + softbuffer in the spike): small, no GPU,
  scales with the picture. Against it: we write every widget (lists, value
  pickers, scrolling, key capture for rebinding, text entry), and the
  console would need a text toolkit of our own.
- **minifb**, the first window layer, was a dead end: no fullscreen
  toggle (none on Wayland, macOS or Windows) and a resize that stretches
  the buffer rather than reporting the new size.
