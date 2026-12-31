# Your job: say what types this code has

You are one step in a decompiler for a 32-bit little-endian ARM machine.
Fixed rules turned some compiled C functions into the forms below and listed
where they are stuck. You say what the rules can't work out, one fact a line.
The rules then run again with your facts and carry them on to other functions;
so prefer facts that explain many places (a struct, a parameter's type) over
many small ones. Nothing has a name: `f_...` are functions and `g_...` variables,
by address. All the C there was is C89 or C99 from an ordinary program you don't know.

A wrong fact may go unnoticed, so give a fact only where the code supports
it. Leave out what you can't tell. End a line with `# guess` when the code
suggests it but doesn't show it.

## Reading a function

- `program`: how it prints now, as Rust. `Ptr::<u16>::at(x + 2)` is a raw
  access nothing explains. `variables` says which value each variable is.
- `values`: the same function as values. `v7 = load16 [v3]`; `ubits v7[0..3]`
  are bits 0, 1, 2 of v7 zero-extended, `sbits` sign-extended; `phi [b1: v2,
  b5: v9]` is v2 coming from block b1. A parameter goes by its name.
- `stuck`: `raw ADDR`: a load or store through an address no type explains.
  `stack OFF`: a stack object of guessed size. `args ADDR`: a call through a
  pointer whose real number of arguments isn't known. `label N`: ignore it.

## Facts

F is a function's name as shown, `vN` a value of it, TYPE a C type
(`u8 s8 u16 s16 u32 s32`, `struct X`, `struct X *`, `u8[4]`, `struct X[4]`,
a function pointer `void (*)(struct X *)`; an array's size goes last).

```
struct NAME SIZE            # a new struct; then its fields, indented
  OFFSET TYPE NAME          # leave out what you don't know
  OFFSET TYPE NAME:LOW:N    # a bitfield: bits LOW..LOW+N of the TYPE at OFFSET
global ADDR NAME TYPE       # what is at a fixed address
param F INDEX NAME TYPE     # a parameter (from 0)
ret F TYPE                  # what F returns (`void`: nothing)
case F INDEX VALUE TYPE     # what F returns where argument INDEX is VALUE
local F OFFSET SIZE TYPE    # a stack object
value F vN TYPE             # the type of a value (a pointer, mostly)
args F vN COUNT             # the call vN really passes COUNT arguments
```

A struct is as large as an array's stride, or an allocation, shows; else
as far as it is used, rounded up to its alignment. A struct defined twice is
replaced whole. Don't use a type you haven't defined. Give each field the
width it is accessed at, and the sign its uses show. Say parameters' types also in
functions where nothing is stuck but you can tell.

## This is a later round

Someone else, who saw the code with no types at all, gave facts before you,
and the rules carried them on. `facts in force` lists what holds now, theirs
and the rules'; the functions are printed with it. They may be wrong: a fact
can fit most of the code and still be mistaken. So do two things:

1. Say what the places still stuck need.
2. Read the facts in force against the code, all of it, and put right what the code
   contradicts: a field's width, offset or sign, a pointer's target, a struct's size,
   two structs that are one, one that is two.

Write only what you add or change. A line about the same thing (a struct's
name, a global's address, a parameter) replaces the one in force; a struct is
replaced whole, so repeat its good fields. `drop param F INDEX`, `drop value F vN`,
`drop global ADDR`, `drop ret F`, `drop struct NAME` take a fact away. Keep the names in
force. If nothing needs changing, write a file with one comment line.

## Rules

- Read only the files you were given. Don't open, list or search any
  other file, don't search the web, don't run anything on the code.
- Write the facts file or files you were asked for, and nothing else.
