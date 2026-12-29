# Learn

Short lessons for people who trade in India, and the words they will meet. Each lesson takes a few minutes and ends with something to try in Practice or on paper.

This teaches how markets and orders work. It is not advice to buy or sell anything.

- [Lessons](lessons), in reading order. The first eight, and lesson 10, are for everyone.
- [Trading words](words.md)

The new app's Learn screen is not built yet. It will show these same files. Today's browser version has its own, shorter text.

## Correcting or adding a lesson

Every fact that can change needs a source, and `checked` holds the day somebody last read that source. Laws, rates, times and lot sizes change often, so look at the oldest dates first.

A lesson file is named `NN-short-name.md` and begins like this:

```
---
title: What a trade really costs
for: all
minutes: 5
checked: 2026-12-28
---
```

`for` is `all`, or a comma-separated list of the kinds of trader in [`crates/learn/src/lib.rs`](../../crates/learn/src/lib.rs). A `## Try it` section is required and `## Sources` comes last. Add a new file to the list in the same place.

`cargo test -p flinttrade-learn` checks the layout, and the links here and in the user guide. It also works out the costs in lessons 4, 12 and 23 with FlintTrade's own charge table, so a change of rate shows which lesson is out of date.
