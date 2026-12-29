# Texture oracle

`oracle.c` runs the texture evaluator of your own installed `Bryce 3D.exe`, to draw the
reference pictures our evaluator (`vybe-materials`) is scored against. The thumbnails saved in
the CD's `.brt` presets can't serve as those: many are older than the preset they're saved
with.

    make bench ARGS="refs textures"

That builds the oracle (it needs `gcc` able to target 32-bit x86; no 32-bit libraries), reads
the program from `re/extracted/prog`, and writes one picture per preset into
`re/bench/references/textures/`. The pictures are Bryce's output: they are gitignored and
must never be committed. Linux on x86 only.

It contains none of Bryce's code or data: it loads the program you give it into memory and
calls it.
