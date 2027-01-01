## The parts package

`ink parts` searches the installed catalog under `parts/` in the first
directory of `$INK_PATH` holding one (Top-level forms: Libraries), or where
none is, asks the catalog's server the same search (`catalog` in the answer
says which; `--export` needs one installed). A catalog is a
directory per family, each model beside its record (`NAME.json`), and
each member its families.json names, by its path
(`parts/FAMILY/NAME.ink`, see Top-level forms, Families). It
reads words, not a file; `ink mcp` takes them as {"query": "WORDS"} and
answers a search in its own process, from the catalog it keeps read while
its files are unchanged. `ink parts --help` (`-h`, `help`) prints its usage
as text, with or without a catalog; a leading `list` (alone), `search` or
`info` is no search word.

`ink parts` with no words lists the families and their counts:
`parts_indexed` (every part a search can find), `parts_standalone` (with
files of their own) and `parts_virtual` (members a families.json
generates); `--family F` lists F's parts, with `family_parts`,
`standalone_parts` and `virtual_parts`. A listing loads no model, so it
has no `parts_loaded`; a search and an import-path query say both. A
generated member has no `.ink` or `.json` on disk, yet imports by its path
as any part does: its answers say `"virtual": true` and its
`family_template` (the family file), and in full its `families_index`.

`ink parts WORDS [KEY=VALUE|KEY=LO:HI ...]` finds parts: each its import
path, name, `product` when it is no product you buy, the numbers its
terms matched and its first geometry numbers (`fields`), params, and its
bodies' frames by name. Words match a part's declared identity (names,
makers' and suppliers' numbers, aliases: `DIN 912 M3x12` and
`DIN912-M3x12` alike), inside its words too (`phone` finds the iPhones).
Free-text descriptions and caveats supply no search terms. Secondary
materials can refine a part named in the query. A dimension alone cannot
identify an item mentioned in a material list. Search and info (including
compact info) show a record's `mounting-warning` when present.
For fit dimensions ask `ink parts info PATH`. In `fields`, distinguish an
insert's own `geometry.pilot-d` from its recommended `installation.hole-diameter`.
On an ISO 4762 screw, `dimensions.dk` and `dimensions.k` are the nominal head
diameter and height. On an ISO 4032 nut, `dimensions.s` gives the width
across flats. Record values can differ from the model's construction values.
For equally relevant results, higher `trust.score` comes first, before
pagination. The score out of ten adds source provenance (up to four) and
coverage (up to six for geometry references, frames, mass, supplier, recorded
price and rating rules). Info gives the cited fields and their source
indices. Check estimate notes, the price date and any disputed or missing
mass. A vendor reference alone cannot establish geometric accuracy.
Metric designations such as `M6×10` match the complete size in the
identity. A 10 mm head on an M6×30 screw cannot satisfy that search.
A standalone number matches the record's numbers (not a range: `1500mm` asks one), and with
a unit (`24V`, `30 mm`, `5/8"`) those of that dimension, converted
(a slash is a fraction only as sizes write one, `5/8`, `5/16`; else one
word, no number: `2/3` inch sensor, `12/24 V`); KEY= one of them (`bore=6`, `teeth=18:22`), by path
as written, else in any case; a KEY naming two differing numbers of a
part (a short one two sections', or `X.D` both `x.d` and `x.D`) lists it
under `ambiguous`. Every search reports `exact_matches`; when no part
matches every term, `exact_matches` is 0 and `partial` is true, and the
parts matching some come back, rarer terms first, each with the terms it
misses (`missed`). Pass `--strict` to return only exact matches (empty
`parts` when none matches every term). Parts you buy rank above designs,
references and tests. `ink
parts parts/FAMILY/NAME.ink` (import paths) answers those parts in full:
frames (origin, x and z), and the record's summary: frame-of-reference
(null where the record states none), `record` (its JSON), aliases,
sources and supplier offers (an offer's `params`: the --param values
that make the model the size offered). Search and compact info omit
offers that are discontinued or disputed by the bill of materials. Full
info keeps them with a `purchase-warning` saying why. Where none is left,
the part itself has the `purchase-warning`. Records cite shared sources by id
and shared geometry rows as `geometry-table: FILE#PATH`; shared estimate
methods, source conflicts and model limits are in the family's
notes.json, which a part in full shows as `notes` (its entries under the
record's family and geometry-table). A record whose source's licence is
unsettled (listed in the catalog's held.json) is not found, but its
model still loads and imports.

`ink parts --export FILE` writes what the search reads and shows, for
every part: each part's import path, record summary, words, numbers and
frames, its `hash` (what its model was read from: every file's content),
and the catalog's text files. A part's load is kept from the last export
while the files it read are unchanged. A client keeping what it makes of
a part (a mesh) keys it by the hash and its own version of what it makes.
