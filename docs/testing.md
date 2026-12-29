# Testing and accuracy

`make bench` runs everything: the code tests, then a comparison of our renders with Bryce's own
pictures of the same things. It opens a page in the browser that shows it live (each test as it
passes, each render as it's drawn beside Bryce's) and is the report when the run is over.
Nothing is served: the page is a file that reloads its data from disk.

```sh
make bench                              # everything
make bench ARGS="run --quick"           # scenes at half size, no anti-aliasing: a rough check
make bench ARGS="run storm vlx"         # only cases with these in their name
make bench ARGS="run --suite materials" # one suite: scenes, materials or textures
make bench ARGS="run --code"            # only the code tests
make bench ARGS="open"                  # the latest report again
make bench ARGS="runs"                  # the runs kept; `prune --keep 10` deletes older ones
make bench ARGS="accept"                # make the latest scores the baseline
```

Add `--no-open` to leave the browser alone (the page's path is printed). A run fails, with exit
code 1, if a code test fails, a render can't be made, or a score falls more than 0.25 below its
baseline. Renders repeat exactly, so a change in score is always a change in the code.

Everything is kept in `re/bench/`, which git ignores: it's full of Bryce content. **Never commit
it or share a report.**

## What's compared

| Suite | Bryce's picture | Which |
|---|---|---|
| scenes | the original's render of a `.br3` scene, from the reference library | every scene with a reference |
| materials | the original's Materials Lab picture of an installed preset (`prog/Presets`), inside its sphere | every preset captured (`refs materials`) |
| textures | the original's evaluator's picture of a `.brt` preset (`refs textures`), else the thumbnail saved in it | every preset |

Scenes and materials are sampled as Bryce samples them (`formats/shading.md`, "Sampling"),
which the app's own renders don't do: they have their own anti-aliasing setting.

A few presets' pictures depend on what Bryce drew before them (a texture warp with no
amplitude, `formats/texture.md`), so `refs materials` captures each of those in a Bryce session
of its own (`materials.sh` takes `ROW@N` for one preset).

## The score

Each render is compared with Bryce's picture at the same size, pixel for pixel, by a formula
with no judgement in it (`crates/vybe-bench/src/metric.rs`). All figures are 0–100, 100 being
identical.

- **Colour** `= 100 · max(0, 1 − ΔE / 50)`, where ΔE is the mean CIE 1976 (L\*a\*b\*, D65)
  difference over the pixels. A ΔE of about 2.3 is just noticeable, and scores 95.
- **Structure** `= 100 · max(0, SSIM)`: mean structural similarity of the brightness (Rec. 601)
  over 8 × 8 windows, 4 apart, with the usual constants (0.01 and 0.03 of 255). It falls when
  edges, shapes or texture don't line up, even if the colours are right.
- **Area**: the picture is cut into about 40 blocks across (at least 4 pixels each) and each
  block's average colour compared. Off by up to 12 levels in its worst channel a block counts as
  right, by 48 or more as wrong, with a straight line between. It finds missing and misplaced
  things while forgiving grain.
- **Score** `= ∛(colour · structure · area)`. A geometric mean, so a render can't make up for
  failing one part with the others.

A suite's headline is the mean of its scores, over cases whose reference is trusted. The median
and the lowest are given beside it.

**What the numbers mean.** Unrelated scenes from the library score 5.6 on average against each
other. The figure used before (*pixel*: 100 less the mean channel difference) gives those same
pairs 66.6, which is why it was replaced; reports still show it, to compare with older notes.

If the formula changes, raise `metric::VERSION`. Runs and baselines from another version are then
left out of comparisons, so accept a new baseline.

## The reference library

`re/bench/references/` holds the original's renders (PNG) and `library.json`, which records each
one's scene, size, origin and date, with fingerprints of the picture and scene to notice changes.

```sh
make bench ARGS="refs list"                        # what's there, missing or broken
make bench ARGS="refs render"                      # render missing CD scenes with your own Bryce
make bench ARGS="refs materials"                   # capture the Materials Lab picture of each preset
make bench ARGS="refs textures"                    # draw each texture with your Bryce's evaluator
make bench ARGS="refs render --again storm"        # render again, and replace if it differs
make bench ARGS="refs add shot.png --scene my.br3" # add your own; the scene is copied in
make bench ARGS="refs remove storm"                # take one out
make bench ARGS="refs flag storm 'why'"            # don't trust one; `refs unflag` undoes it
```

Quote names with spaces inside `ARGS`, or run `target/release/vybe-bench` directly.
Replaced and removed pictures move to `old/`. A flagged reference is still compared and shown,
but left out of the averages, with its reason in the report. Rendering needs Bryce set up under
Wine: see `re/bryce-wine/README.md`.

## Under plain `cargo test`

`crates/vybe-bench/tests/bryce_accuracy.rs` renders the same cases the quick way and holds each
suite's mean to a floor. Raise the floors as renders improve. The bench leaves these tests out,
since it measures the same.
