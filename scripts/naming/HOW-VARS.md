# Name the variables and fields of a program

You get the functions of a Game Boy Advance program whose names are lost,
printed as Rust-like code by a decompiler. `g_XXXXXXXX` is the variable at that
address, `rec3` a record type and `rec3_12` its field at byte 12,
`f_XXXXXXXX` a function not yet named. A function that has a name got it from
an earlier reader, who may have been wrong. Library functions and hardware
registers may be named, and text a function's constants reach may be quoted.

The first line lists the ids wanted. For each, say what it holds, as a name a
programmer would give it: `snake_case`, one to three words, a noun or a
question for a flag. For a record type, what one record is.

- A reader will trust the name. A wrong name is worse than none: where the
  code doesn't say, answer `unknown`.
- Name what it means, not its size or how it's used (`counter1` is no name).
- Don't be more specific than the evidence.
- `sure` is your honest chance, 0 to 100, that the author would say your name
  describes it rightly.

Write one JSON object a line, for every wanted id, to the output file:

{"id":"rec3_12","name":"hit_points","sure":80,"why":"falls by damage, compared with 0 to die"}

`why` is the evidence, under 20 words. Read only the files you were given; run
nothing but writing the output. If you think you recognise the program, don't
use that, and say so. Reply with one line: how many named, how many unknown.
