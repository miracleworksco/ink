## ink share

`ink share FILE --out FILE.inkb [--meta FILE.json] [--verify FILE.json] [--target T] [--grid N] [--no-fit]`
writes a compressed native `.inkb` scene bundle (`INKB` version 3, gzipped)
and compact share metadata for the standalone WebGPU viewer.

Legacy tessellated GLB export (`.glb` / `.gltf`) has been removed: passing a `.glb`
output path returns an error. WebGPU draws the scene live with part picking,
live section cuts (`setSlicePlane`), native motion playback (`setTime` / `setPlaying`),
and a read-only Parts / BOM drawer.

By default, shares fit large assemblies for a page-sized view. The coarsest
cell spans at most 1/128 of the model or 4 mm, whichever is smaller, when
that allows cells at least four times the usual size. The fitter targets
1% of that cell and falls back to the original formula in difficult regions.
Fine details can differ under magnification. Shares also limit how many
copies of a paint formula are stored. An explicit `--grid` uses the regular
fit and paint settings, and `--no-fit` skips fitting. These page defaults
do not affect checks, STEP export, or the live viewer.

### Output files

- `--out FILE.inkb` (default `out/<stem>.inkb`): compressed `INKB` v3 bundle
  (`ink_viewport::bundle::encode(..., Frame::Gzipped)`). Contains SDF
  formulas, fitted surface trees, materials/looks, and motion tables / moment
  programs.
- `--meta FILE.json` (optional): compact JSON sidecar beside `share.inkb` with:
  - `format`: `"inkb"`, `version`: `ink_share::VERSION`, `name`, `target`, `bytes`, `geo_bytes`, `bounds`
  - `bom`: grouped bought & custom parts with counts, MPN/manufacturer/supplier/material, datasheet/source URLs, and exact `instance_indices`
  - `motion`: time span, duration, sample count, moving instances, deforming bodies (or `null` when still)
  - `verification`: verification badge summary from declared `(assert ...)` / `(require ...)` checks, or from an attached `--verify FILE.json` report. The JSON of `ink interfere MODEL.ink`, or of an `ink verify verify` manifest, counts as one check, verified only where its verdict is `passed`. Numeric `passed` and `failed` counts can also be supplied together at the top level or in `summary`. The caller must supply a report for this exact design.
  - `preview`: static fallback thumbnail filename (`"preview.png"`) for link previews and browsers without WebGPU
- The same metadata object is returned in the command's JSON stdout answer along with `out`, `open_ms`, and `encode_ms`.

The share version reported by `ink --version` changes whenever an update
alters what `ink share` produces for an unchanged model.
