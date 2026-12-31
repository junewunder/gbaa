# Work out a whole program

As in HOW.md (read it first: the rules on wrong names, purpose and evidence
all hold), but you get every function of the program at once, and you name
functions, variables and record types together. Work from what is certain
upward: text, hardware registers and library calls first; then what those
functions must be; then their callers; then the fields and variables they
share; then go back over the functions you passed, now that their neighbours
have names. Go round until nothing changes. A guess built on a guess is weak:
let `sure` say so, and prefer `unknown`.

Output file: one JSON object a line, functions as in HOW.md, then

{"id":"g_03001234","name":"player_lives","type":"i32","sure":70,"why":"..."}
{"struct":"actor","size":40,"where":"array at 0x3001500","fields":[{"off":0,"type":"u8","name":"active","sure":90}],"why":"..."}

for every variable and record you can say something about (leave out the rest).
