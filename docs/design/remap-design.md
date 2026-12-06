# The Controls page, redesigned

Why the menu's Controls page (`desktop::menu::controls`, whose module doc
says what it does) looks as it does. june (2026-10-28): the old remap page
wasn't intuitive. Nobody found how to unbind a control, and "press left to
unbind" got "what does that mean". The mockup is `remap-mock.html`
(rendered: `remap-mock.png`).

## What was wrong with the old page

- A row was `a *   lb rb` with a hidden verb on each direction: A listened
  and **replaced** every control on the row with the one pressed; Left
  dropped the row's line. Neither was on screen; the footer hint named
  keys, not actions.
- `*` meant "set where you're editing", which nobody read.
- "Change for: this game / all games" and "Controls of: pad / keyboard" were
  rows like any other, so it wasn't clear they changed what the list showed.
- Binding a control another button had silently took it from that button.
- Names were the file's (`fast-toggle`, `lstick-up`, `rthumb`).

## What good rebinding screens do

- **Steam Input / Switch remap:** a picture of the pad, each button's
  binding written on it; the list beside it is the same data.
- **Dolphin / RetroArch:** a binding is a box you click; it listens with a
  visible countdown, and a timeout cancels it. RetroArch's "hold to clear"
  is the hidden-key mistake the new page fixes.
- **Modern console games (Forza, Spider-Man, Elden Ring):** a binding slot
  you focus shows its action in the button-prompt bar ("A: Remove");
  conflicts are said out loud ("LB is also on L: swap?"); "Reset to
  default" is a button, never a key.

So every binding is a chip with its own ✕, adding listens in a dialog with
a countdown and a Cancel, a moved control is said in a toast with undo, and
the prompt bar names the action, never just a key. The check was that
someone who hasn't seen the page binds and unbinds a control without being
told how.

june's calls on the first bench test (2026-10-29): tabs switched by left
and right on the top row or a click (no LB/RB or Tab); in "only this game"
mode, only rows the game changed carry a tag (*from every game* on every
row was noise); the directions' together/apart is a switch, off by
default.
