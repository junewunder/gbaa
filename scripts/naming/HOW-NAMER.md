# Name the functions of a program

You get functions from a Game Boy Advance program whose names are lost,
printed as Rust-like code by a decompiler. `f_XXXXXXXX` is a function,
`g_XXXXXXXX` a variable at that address, `Ptr::<u16>::at(x)` a raw access,
`a0`, `a1`... parameters. Some files give more beside a function: text its
constants reach, hardware registers and library functions by name, who calls
it, names already proposed for its neighbours (which may be wrong), what it
did when run. Use whatever is there.

For every function in the file, say what it is *for* in the program, as a name
a programmer would give it: `snake_case`, a verb first where it does something,
two to five words.

- A reader will trust the name. A wrong or misleading name is worse than
  none: where the evidence doesn't say, answer `unknown`.
- Name the purpose, not the instructions. If you can only restate the
  mechanics (`set_byte_and_call`), answer `unknown`, unless the mechanics are
  the purpose (`fill_words`).
- Don't be more specific than the evidence: `update_enemies` when you can see
  they are enemies, `update_actors` when you can only see moving things.
- `sure` is your honest chance, 0 to 100, that the author would say your
  name describes the function rightly.

Write one JSON object a line, for every function, to the output file:

{"id":"f_08001234","name":"draw_score","sure":80,"why":"prints a 6-digit number at the top right each frame"}

`why` is the evidence, under 25 words. Read only the files you were given; no
other file, no command except writing the output, no web. If you think you
recognise the program, don't use that, and say so in your reply. Reply with one
line: how many named, how many unknown.
