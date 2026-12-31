# Judge names for variables and fields

Each item below is one variable, or one field of a record, shown by its
declaration and lines that use it in the source, its own name replaced by
`VAR`, with candidate names in no particular order. (Another thing that had
the same name may read `VAR` too.) They come from different people; some are
good, some aren't. Rate each candidate alone, not against the others: someone
meets the name in code, without the declaration.

- 3: they would predict what it holds and what it's for.
- 2: right purpose, but vaguer than it should be or missing one part that matters.
- 1: little help: only the mechanics, or right about a small part.
- 0: says nothing useful, or is wrong.

Separately, `m` is 1 if the name misleads: someone would come to believe
something false that matters (a wrong subject or meaning), else 0.
A vague name isn't misleading. Two wordings of the same idea get the same
marks (`hp`, `hit_points`); don't reward one for matching the source's
own words. If a name is terse or abbreviated so that a reader couldn't tell
what it means, mark it so, whoever wrote it.

Write one JSON object a line for every item:

{"id":"ll:rec3_12","scores":{"a":[3,0],"b":[1,1]}}

(each `[score, m]`), covering every letter. Read only the files you were
given; run nothing but the write. Reply with one line when done.
