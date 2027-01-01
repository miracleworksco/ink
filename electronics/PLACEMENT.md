# How JLCPCB reads the placement file

What `src/placement.ts` is written to, and where it comes from. JLCPCB's
[help page](https://jlcpcb.com/help/article/pick-place-file-for-pcb-assembly) says only that a positive angle is
counterclockwise. It gives no rule for the back of the board (read 25 December 2026).

`t` is how far the part is turned on the board, seen from the front, and `d` is the turn from JLCPCB's drawing of the
part to the footprint. The file's angle is `t + d` on the front and `d - t` on the back.

## The preview: measured in public

- **15 December 2026**, [Seiraiyu/ryucad pull request 1612](https://github.com/Seiraiyu/ryucad/pull/1612). Two boards put through JLCPCB's
  quote to its Component Placements step, nothing ordered. The angle each part needed, placed at 0 / 90 / 180 / 270:

  | Part | Front | Back |
  |---|---|---|
  | 0603 LED, C2286 (`d` = 0) | 0 / 90 / 180 / 270 | 0 / 270 / 180 / 90 |
  | SOT-23-5, C82942 (`d` = 270) | 270 / 0 / 90 / 180 | 270 / 180 / 90 / 0 |
  | SOIC-8, C7593 (`d` = 270) | 270 / 0 / 90 / 180 | 270 / 180 / 90 / 0 |

- **31 October 2026**, [Bouni/kicad-jlcpcb-tools 7dd016d](https://github.com/Bouni/kicad-jlcpcb-tools/commit/7dd016dfcb4a2f53c612ff1cb545ee144b3670bd).
  Two KiCad boards of 47 and 16 parts, a few of them on the back, held to what the preview showed. The same rule. A part sits by its
  drawing's own origin, which on a TO-252 is not the middle of the box round its pads.

Ink's placement file follows the first table.

## The engineers: two reports that they read the back otherwise

- **22 July to 22 August 2025**, [Bouni/kicad-jlcpcb-tools issue 636](https://github.com/Bouni/kicad-jlcpcb-tools/issues/636). JLCPCB
  mailed one customer that the angles on the back were wrong, with mirrored ones. With the sign turned round the preview looked wrong,
  and the customer says [the board was assembled correctly](https://github.com/Bouni/kicad-jlcpcb-tools/issues/636#issuecomment-3214553749).
- **22 August 2025**, [the same issue](https://github.com/Bouni/kicad-jlcpcb-tools/issues/636#issuecomment-3213835378). A second
  customer, whose preview was right, was told by JLCPCB to invert the angles on the back.

The two are not one rule. The first customer turned the sign round before adding the turn between the drawings, which is `t + d`,
the front's own rule. The second turned round the whole angle, which is `t - d`. Both differ from the preview's `d - t` at most angles.
Nobody has measured which one a board is built by, so an export names every part on the back whose turn matters and asks
for its pin 1 to be confirmed with the factory. A written answer from JLCPCB, or a real board, would settle it.

## What the drawing does not settle

The export writes the likeliest place and turn, and names the part to be confirmed, where

- the names on the two sides do not agree which end of a diode, LED or polarized capacitor is which: makers number them from either end (the LED C598364 is numbered from its minus, and its record names neither);
- a name on one pad is the name JLCPCB has on another, whichever way round it is laid;
- a contact comes down on no pad, or more than 0.2 mm off the middle of a hole its size, or a pad has no contact;
- the drawing's origin did not come with it.
