# Short-circuit search

Each frame adds a coloured tile to a grid. Red records the search length,
green the last update, and blue the running count of volatile probes.
An extra probe on a short-circuited path or a missed switch fallthrough
changes later tiles. Both compiler builds run for 600 frames without input.
