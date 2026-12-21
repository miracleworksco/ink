"""GDSII to Ink at 1000x. A GDS micron becomes one viewer millimetre."""

import json
import re
import xml.etree.ElementTree as ET
from functools import cache
from pathlib import Path

import klayout.db as k

from eda import TECH, require

# GDS purposes from SKY130A d25. Licon above poly starts higher than diffusion.
LAYERS = {
    (89, 44): "mimcap",
    (65, 20): "alldiff",
    (65, 44): "tap",
    (66, 20): "allpoly",
    (66, 44): "alldiffcont",
    (67, 20): "allli",
    (67, 44): "mcon",
    **{(67 + i, 20): f"allm{i}" for i in range(1, 6)},
    **{(67 + i, 44): f"v{i}" for i in range(1, 5)},
}


def stack():
    tech = (TECH / "magic/sky130A-extract.tech").read_text()
    heights = {
        name: (float(z), float(t))
        for name, z, t in re.findall(r"(?m)^\s*height\s+(\S+)\s+([-\d.]+)\s+([\d.]+)", tech)
    }
    heights["substrate"] = heights["nwell,pwell"]
    heights["tap"] = heights["alldiff"]
    # Magic lists the MIM layers out of order. Stack their PDK thicknesses
    # down from M4 so the top plate sits above its M3 bottom plate.
    for name, above in (("mimcc", "allm4"), ("mimcap", "mimcc")):
        thickness = heights[name][1]
        heights[name] = (round(heights[above][0] - thickness, 6), thickness)
    palette = {
        p.findtext("source"): p.findtext("fill-color")
        for p in ET.parse(TECH / "klayout/tech/sky130A.lyp").iter("properties")
    }
    colors = {name: palette[f"{layer}/{purpose}@1"] for (layer, purpose), name in LAYERS.items()}
    colors.update(mimcc=colors["v3"], pc=colors["alldiffcont"], substrate="#344358")
    return heights, colors


def overlay(findings, heights, top):
    result = {
        "id": "sky130-drc",
        "title": "SKY130 DRC · 1000×",
        "visible": True,
        "witnesses": [],
        "polylines": [],
    }
    for i, f in enumerate(findings):
        require(f["cell"] == top, "witness needs top-level coordinates")
        x, y, u, v = f["bbox_um"]
        metal = re.match(r"m([1-5])\.", f["rule"])
        require(metal, "no stack height mapping for witness " + f["rule"])
        layer = "allm" + metal[1]
        z = round(sum(heights[layer]), 6)
        points = [[x, y, z], [u, y, z], [u, v, z], [x, v, z], [x, y, z]]
        result["polylines"].append({"points_mm": points, "color": [0.95, 0.12, 0.08], "radius_mm": 0.035})
        result["witnesses"].append(
            {
                "id": str(i),
                "label": f["rule"],
                "detail": f["description"] + " · " + f["geometry"],
                "severity": "error",
                "radius_mm": 0.32,
                "geometry": {"kind": "segment", "a_mm": points[0], "b_mm": points[2]},
                "camera_focus": {
                    "target_mm": [(x + u) / 2, (y + v) / 2, z],
                    "radius_mm": max(1, u - x, v - y),
                },
            }
        )
    return result


def convert(path, findings):
    layout = k.Layout()
    layout.read(str(path))
    top = layout.top_cell()
    dbu = layout.dbu
    heights, colors = stack()
    lines = ["; SKY130 inspection 1000x. 1 physical um = 1 viewer mm.", '(import "std")']
    stats = {
        "top": top.name,
        "dbu_um": dbu,
        "scale": 1000,
        "cells": layout.cells(),
        "emitted_cells": 0,
        "instances": 0,
        "stored_shapes": 0,
        "flat_shapes": 0,
        "emitted_shapes": 0,
    }
    layers = {layout.layer(*pair): name for pair, name in LAYERS.items()}

    def um(n):
        return f"{n * dbu:.9f}".rstrip("0").rstrip(".")

    def field(poly):
        if poly.is_box():
            b = poly.bbox()
            return f"(emax (slab-x {um(b.left)} {um(b.right)}) (slab-y {um(b.bottom)} {um(b.top)}))"
        pts = " ".join(f"(vec {um(p.x)} {um(p.y)})" for p in poly.each_point_hull())
        return f"(polygon (vec {pts}))"

    def body(name, material, shapes):
        z, thick = heights[material]
        region = shapes[0] if len(shapes) == 1 else "(min\n  " + "\n  ".join(shapes) + ")"
        metal = 0 if material in ("substrate", "alldiff", "tap", "allpoly") else 0.45
        lines.append(
            f"(body {name} (shape (emax (slab-z {z} {z + thick:.6f}) {region}))"
            f' (attr color "{colors[material]}") (attr metallic {metal}) (attr roughness 0.34))'
        )

    @cache
    def emit(index, mirrored=False):
        # Ink frames are right-handed. Factor reflection into a reusable
        # cell variant, retaining rotation and translation on each instance.
        cell = layout.cell(index)
        name = f"cell{index}" + ("flip" if mirrored else "")
        transform = k.Trans(k.Trans.M0 if mirrored else k.Trans.R0)
        instances = []
        count = 0
        for inst in cell.each_inst():
            require(not inst.is_complex(), "non-orthogonal or scaled reference")
            for t in inst.cell_inst.each_trans():
                t = transform * t
                child, n = emit(inst.cell_index, t.is_mirror())
                count += n
                if n:
                    frame = f"(at (rot-z {90 * t.angle}) (move {um(t.disp.x)} {um(t.disp.y)} 0))"
                    instances.append(f"(instance i{len(instances)} {child} {frame})")
                    stats["instances"] += 1
        groups = {}
        poly = k.Region(cell.shapes(layout.layer(66, 20)))
        plate = k.Region(cell.shapes(layout.layer(89, 44)))
        for layer, material in layers.items():
            for shape in cell.shapes(layer).each():
                if shape.is_text():
                    continue
                p = shape.polygon
                require(p is not None, "unsupported drawing shape")
                kind = material
                if kind == "alldiffcont" and not (k.Region(p) & poly).is_empty():
                    kind = "pc"
                if kind == "v3" and not (k.Region(p) & plate).is_empty():
                    kind = "mimcc"
                polys = (
                    [p] if p.is_box() else list(k.Region(p).decompose_trapezoids_to_region().each())
                )
                for sub in polys:
                    groups.setdefault(kind, []).append(field(sub.transformed(transform)))
                    stats["emitted_shapes"] += 1
                    count += 1
        if count:
            lines.append(f"; {cell.name!r}")
            for material, shapes in groups.items():
                part = name + "-" + material
                body(part, material, shapes)
                instances.append(f"(instance {material} {part})")
            lines.append(f"(assembly {name}\n  " + "\n  ".join(instances) + ")")
            stats["emitted_cells"] += 1
        return name, count

    stats["stored_shapes"] = sum(
        1 for c in layout.each_cell() for l in layers for s in c.shapes(l).each() if not s.is_text()
    )
    root, stats["flat_shapes"] = emit(top.cell_index())
    require(stats["flat_shapes"] > 0, "empty SKY130 stack")
    body("substrate", "substrate", [field(k.Polygon(top.bbox()))])
    lines.append(f"(assembly root (instance silicon substrate) (instance stack {root}))")
    Path("stack.ink").write_text("\n".join(lines) + "\n")
    Path("overlay.json").write_text(json.dumps(overlay(findings, heights, top.name), indent=2))
    return stats | {"witnesses": len(findings)}
