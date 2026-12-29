# Contributing to vybe3d

Thanks for helping! vybe3d can only stay public if it stays clean, so these rules come first.

## The clean-room rules (non-negotiable)

Bryce 3D and everything on its CD are copyrighted by their owners. In pull requests, issues,
comments and attachments:

1. **Never submit anything taken from the Bryce CD or the Bryce program.** That includes disc
   images, extracted or converted files (skies, materials, models, terrains, textures, images,
   help files), presets, and screenshots or renders that show Bryce content. Git already ignores
   `*.iso`, `re/extracted/`, `re/bench/`, `re/ghidra/projects/` and `re/ghidra/out/`; keep it that way.
2. **Never submit decompiled or disassembled code**, in code, docs or comments. Reverse
   engineering is only for interoperability: understanding file formats and how algorithms
   behave. Describe what you learn in your own words in `docs/formats/<format>.md`, citing
   offsets and evidence. Then write original Rust from that description.
3. **Don't hardcode data tables from Bryce** (for example, the noise seed). Read them at runtime
   from the user's own copy (`vybe_formats::pe`).
4. **Don't copy Bryce's look.** The UI is our own design: no Bryce artwork, icons or pixel
   layouts.
5. **Tests that need the CD must skip without it.** They read `VYBE_ISO` (default
   `./Bryce3DCD.iso`) or `re/extracted/`, so CI passes without any Bryce content.
6. **Don't link to or ask for copies of Bryce.** Everyone works from a copy they own.

A contribution that breaks these rules will be removed, along with its history if needed.

## Practical bits

- Rust 2024, stable toolchain. `unsafe` is forbidden workspace-wide.
- Before sending a change, run `make lint` (rustfmt and clippy with warnings as errors) and
  `make test`. If it could change how things render, also run `make bench`, which measures
  renders against Bryce's own ([docs/testing.md](docs/testing.md)). Its reports show Bryce
  content, so give the figures but don't attach the pictures.
- Parsers must never panic on bad input: bounds-check everything and return errors.
- Keep dependencies lean and pure-Rust where possible.

By contributing, you agree that your contribution is licensed under the project's dual
MIT / Apache-2.0 license (see [README.md](README.md#license)). You also confirm that it's your
own work and follows the rules above.
