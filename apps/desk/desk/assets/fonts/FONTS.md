# Fonts shipped with the desk

The desk embeds these font files in its binary (`include_bytes!` in
`desk/src/fonts.rs`) and registers them with GPUI before it opens a window.
Every family is under the SIL Open Font License 1.1; the licence text,
with each family's copyright notice, is in [OFL.txt](OFL.txt). Geist Mono's
and IBM Plex Sans's files are byte-for-byte as their projects publish them. Barlow's are its
project's files with one glyph added, the rupee sign (see Coverage);
nothing is subset, renamed or otherwise changed. Barlow and Geist Mono
declare no Reserved Font Name, and the changed files stay under the same
licence. IBM Plex Sans reserves the name "Plex", so its file must stay as
published.

| File | Family | Weight | Copyright | Version | SHA-256 |
| --- | --- | --- | --- | --- | --- |
| `Barlow-Regular.ttf` | Barlow | 400 | 2017 The Barlow Project Authors | 1.422 | `24227d38a600d848381b289e14d6a2aaa58ef84046e5f8e81d117eff3062f7c3` |
| `Barlow-Medium.ttf` | Barlow | 500 | 2017 The Barlow Project Authors | 1.422 | `b20bb8e2d239973e8cc2bd4d05df8e43b47d6002c8dc3bcb751d199bf9017e09` |
| `Barlow-SemiBold.ttf` | Barlow | 600 | 2017 The Barlow Project Authors | 1.422 | `f65a8d6ceb189d3bb97d7398547b3ef95d2b37e485fc43bc572ca4a2c9045f9e` |
| `Barlow-Bold.ttf` | Barlow | 700 | 2017 The Barlow Project Authors | 1.422 | `09c29ad30713a5e1c9e584f1d290be74dfee2bc9ee15f3d2886ac71d43f8eaaf` |
| `GeistMono-Regular.ttf` | Geist Mono | 400 | 2024 The Geist Project Authors | 1.700 | `5a0de4b3d54ab272f76a1d8c84b7fb24c67bbec6591d5300e61c7bc10094b6c8` |
| `GeistMono-Medium.ttf` | Geist Mono | 500 | 2024 The Geist Project Authors | 1.700 | `6fa6a795c17a11bcbef410f52a853e8503f8e25d92762d202d907c54f5c0c0fb` |
| `GeistMono-Bold.ttf` | Geist Mono | 700 | 2024 The Geist Project Authors | 1.700 | `325de0913317e63c9b0084d3f571c6d1c9279e776e9260c62be19e1c12d1be3c` |
| `IBMPlexSans-Regular.ttf` | IBM Plex Sans | 400 | 2018 IBM Corp. | 3.006 | `b47ebd72b5ce53b60f909033ff84d6fc12358cc147e2981f8c321ad3f36246b6` |

The version is the one each file's `name` table gives (name ID 5). The
desk's tests check every embedded file against the SHA-256 in this table.

## Sources

Each file was taken from its upstream font project's GitHub repository, on
the default branch, on 15 December 2026 (IBM Plex Sans on 30 December 2026):

- Barlow: <https://github.com/jpt/barlow>, folder `fonts/ttf/`
  (for example <https://github.com/jpt/barlow/blob/main/fonts/ttf/Barlow-Regular.ttf>),
  with the licence from `OFL.txt` in the same repository.
- Geist Mono: <https://github.com/vercel/geist-font>, folder
  `fonts/GeistMono/ttf/` (for example
  <https://github.com/vercel/geist-font/blob/main/fonts/GeistMono/ttf/GeistMono-Regular.ttf>),
  with the licence from `OFL.txt` and `LICENSE.txt` in the same repository.
- IBM Plex Sans: <https://github.com/IBM/plex>, folder
  `packages/plex-sans/fonts/complete/ttf/`, with the licence from
  `LICENSE.txt` in the same repository.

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
- **IBM Plex Sans, as a stand-in.** GPUI ends the program when it is asked
  for a family the computer lacks and finds none of its own second choices.
  A Linux computer with no fonts installed has none, so there, and only
  there, the desk registers this one of them.
- **Size.** The eight files add about 1.27 MB to the binary.

## Coverage

Barlow as published has no glyph for the rupee sign (U+20B9), and the sign
a system font lends in its place is another width and weight and runs into
its neighbours. So each Barlow file here has the sign added: two bars, a
bowl and a leg, as wide as the file's digits and with its stroke. Where text
holds any other character Barlow lacks, GPUI falls back to a system font for
that character.
