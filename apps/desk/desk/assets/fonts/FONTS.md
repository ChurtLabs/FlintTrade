# Fonts shipped with the desk

The desk embeds these font files in its binary (`include_bytes!` in
`desk/src/fonts.rs`) and registers them with GPUI before it opens a window.
Both families are under the SIL Open Font License 1.1; the licence text,
with each family's copyright notice, is in [OFL.txt](OFL.txt). The files
are byte-for-byte as the upstream font projects publish them: nothing is
subset, renamed or otherwise changed. Neither family declares a Reserved
Font Name.

| File | Family | Weight | Copyright | Version | SHA-256 |
| --- | --- | --- | --- | --- | --- |
| `Barlow-Regular.ttf` | Barlow | 400 | 2017 The Barlow Project Authors | 1.422 | `1da0b65f2389aeafb817e63a18ed30569537bfa9c1d68bb45f12c25691481068` |
| `Barlow-Medium.ttf` | Barlow | 500 | 2017 The Barlow Project Authors | 1.422 | `2f51d2a9de6641d33bc2a7c3e7081c37388587377430cc99c89d0d514c52f687` |
| `Barlow-SemiBold.ttf` | Barlow | 600 | 2017 The Barlow Project Authors | 1.422 | `4921fa2882d1835d2f487b3b1121ba483373726c50f92f5381d078846e36f61d` |
| `Barlow-Bold.ttf` | Barlow | 700 | 2017 The Barlow Project Authors | 1.422 | `aeb8c7772bacd65d1a89021f8874762e7747286c85ce23b396ff0c11a89525d3` |
| `GeistMono-Regular.ttf` | Geist Mono | 400 | 2024 The Geist Project Authors | 1.700 | `5a0de4b3d54ab272f76a1d8c84b7fb24c67bbec6591d5300e61c7bc10094b6c8` |
| `GeistMono-Medium.ttf` | Geist Mono | 500 | 2024 The Geist Project Authors | 1.700 | `6fa6a795c17a11bcbef410f52a853e8503f8e25d92762d202d907c54f5c0c0fb` |
| `GeistMono-Bold.ttf` | Geist Mono | 700 | 2024 The Geist Project Authors | 1.700 | `325de0913317e63c9b0084d3f571c6d1c9279e776e9260c62be19e1c12d1be3c` |

The version is the one each file's `name` table gives (name ID 5). The
desk's tests check every embedded file against the SHA-256 in this table.

## Sources

Each file was taken from its upstream font project's GitHub repository, on
the default branch `main`, on 15 December 2026:

- Barlow: <https://github.com/jpt/barlow>, folder `fonts/ttf/`
  (for example <https://github.com/jpt/barlow/blob/main/fonts/ttf/Barlow-Regular.ttf>),
  with the licence from `OFL.txt` in the same repository.
- Geist Mono: <https://github.com/vercel/geist-font>, folder
  `fonts/GeistMono/ttf/` (for example
  <https://github.com/vercel/geist-font/blob/main/fonts/GeistMono/ttf/GeistMono-Regular.ttf>),
  with the licence from `OFL.txt` and `LICENSE.txt` in the same repository.

The copyright notice above is the one embedded in each font file (name ID
0). The Geist repository's `OFL.txt` currently heads the licence with
"Copyright 2026 The Geist Project Authors" and its `LICENSE.txt` with
"Copyright (c) 2023 Vercel, in collaboration with basement.studio"; both
lines are kept in [OFL.txt](OFL.txt).

## Why these files

- **TrueType, not WOFF or WOFF2.** GPUI's text system takes raw TrueType or
  OpenType data: on Linux it loads fonts into a `fontdb` database, which
  reads TTF, OTF and TTC only, and Core Text and DirectWrite on macOS and
  Windows are given the same bytes. The web font packages' WOFF and WOFF2
  files would not load.
- **Static cuts, not variable fonts.** GPUI picks a weight by choosing a
  face, and its glyph rasterisers do not set a variable font's weight axis,
  so a variable font would draw every weight as its default instance. Hence
  four static Barlow cuts (Regular, Medium, SemiBold, Bold: the weights the
  component library uses) and three Geist Mono cuts (Regular, Medium, and
  Bold for the at-the-money strike in the option chain).
- **No Roboto Flex.** It is published as a variable font only, so for the
  reason above it is not shipped. Nothing in the desk needs it: interface
  text is Barlow and numbers are Geist Mono.
- **Size.** The seven files add about 1.06 MB to the binary.

## Coverage

Barlow has no glyph for the rupee sign (U+20B9). Geist Mono has it, and
every price the desk shows is drawn in the numbers typeface, so the sign
comes from Geist Mono. Where interface text holds a character Barlow lacks,
GPUI falls back to a system font for that character.
