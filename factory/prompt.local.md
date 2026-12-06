# gbaa's own rules for loop sessions

- **Evidence is measured on the tree that lands.** Your evidence names the
  commit each number or route run was measured at. After you merge main,
  run `git diff --stat <that commit> HEAD -- . ':!tracker'`. If the merge
  changed anything the card's check depends on (the lifter, codegen,
  runtime, a game's holes or bars), run the card's check again on the
  merged head, slow or not, and give that run's numbers. If it changed
  nothing the check depends on, say so in the evidence. The loop's review
  sends a unit back for numbers taken before the last merge: it was the
  most common reason it did.
