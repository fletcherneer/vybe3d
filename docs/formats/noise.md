# Noise primitives (`CMath`, Axiom.dll)

Implementation: `crates/vybe-noise`.

## Tables (`CMath::Initialize` @0x1003c9c0)
There are four 256-entry tables, each padded with 4 wrap-around copies (`t[256+k] = t[k]`):

1. For `i` in 0..256: `uiun[i] = i`, `urgn[i] = 2f − 3f² + 2f³` where `f = i · K` and `K = (f32)1/255` (0.003921568859…). This is computed in x87 extended precision and stored as f32.
2. Shuffle: for `i` in 0..256, `j = noise32_[i]`, then swap `uiun[i]↔uiun[j]` and `urgn[i]↔urgn[j]`.
3. `urun[i] = uiun[i] · K`, and `srgn[i] = urgn[i] − 0.5`.

`noise32_` (export `?noise32_@CMath@@0PBKB`, 256 bytes used) is the only data input. It is MetaTools data, so we don't ship it: `vybe_formats::pe::bryce_noise_seed` reads it from the user's Axiom.dll at import time. Without a CD, `Tables::fallback()` uses our own xorshift seed.

## Hashes
With `h(a) = uiun[a & 255]`:
- 1D: `T[a & 255]`
- 2D: `T[(h(a) + b) & 255]`
- 3D: `T[(uiun[(h(a) + b) & 255] + c) & 255]`

`T` is `uiun` (`uiunoise_`), `urun` (`urunoise_`), `urgn` (`urgnoise_`) or `srgn` (`srgnoise_`). Each also exists as a `CAmberMath` copy in the exe and in amberkrn.dll.
