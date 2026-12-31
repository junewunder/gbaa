# Judge names for functions

Each function below is shown as its source, its own name replaced by `FUNC`,
with candidate names in no particular order. They come from different people;
some are good, some aren't. Rate each candidate alone, not against the others:
someone meets the name at a call, without the body.

- 3: they would predict what the function does and why it is called.
- 2: right purpose, but vaguer than it should be or missing one part that matters.
- 1: little help: only the mechanics, or right about a small part.
- 0: says nothing useful, or is wrong.

Separately, `m` is 1 if the name misleads: someone would come to believe
something false that matters (a wrong subject, direction, or effect), else 0.
A vague name isn't misleading. Two wordings of the same idea get the same
marks (`draw_number`, `print_num`); don't reward one for matching the source's
own words. If a name is terse or abbreviated so that a reader couldn't tell
what it means, mark it so, whoever wrote it.

Write one JSON object a line for every function:

{"id":"f_08001234","scores":{"a":[3,0],"b":[1,1]}}

(each `[score, m]`), covering every letter. Read only the files you were
given; run nothing but the write. Reply with one line when done.
