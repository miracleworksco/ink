; Materials and fluids: plain IR data, engineering reference inputs.
; Every scalar cites a source ID below; full title/maker/revision/URL/hash and
; per-property conditions are in std/material-sources.json, following catalog
; source manifests. UNSOURCED is an explicit open gap, not validated data.
; Units: E/strength MPa, density g/mm3 (written kg/m3), k/conductivity W/m K,
; capacity J/kg K, viscosity Pa s. Temper, product form and temperature matter.
; Strength is a specification minimum only where labelled so. Datasheet typical
; strength is NOT a guaranteed allowable: a claim that reads one by get is an
; estimate, naming it (typical_strengths). Evidence labels are returned by
; (material NAME).
; Printed values apply only to the named process/direction.
; Compatibility aliases resolve silently; lookup retains the requested name and
; adds canonical-name. Another spelling of one of these, in any case, is that
; material; a name of none, or of several (nylon), warns. See std/README.md.

; pla: Prusament PLA, FFF horizontal ISO 527-1 specimens; MK3, 0.20 mm layers, 100% rectilinear infill, 2 perimeters. See source p3 for full process; not across-layer Z strength.
(def pla-prusament-fff-horizontal (data
  (class "plastic")
  (condition "Prusament PLA, FFF horizontal ISO 527-1 specimens; MK3, 0.20 mm layers, 100% rectilinear infill, 2 perimeters. See source p3 for full process; not across-layer Z strength.")
  (evidence "std/material-sources.json#pla-prusament-fff-horizontal")
  (strength-kind "yield: datasheet typical")
  (E 2300) ; prusa-pla; typical; p2, tensile modulus; E ±100 MPa; yield ±3 MPa
  (nu 0.36) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1240kg/m3) ; prusa-pla; typical; p2, ISO 1183; filament/material density, not infill-adjusted.
  (yield 51) ; prusa-pla; datasheet typical; p2, tensile yield; E ±100 MPa; yield ±3 MPa
  (k 0.13) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (capacity 1800) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
))
(def pla pla-prusament-fff-horizontal) ; accepted compatibility alias

; petg: Prusament PETG, FFF horizontal ISO 527-1 specimens; MK3, 0.20 mm layers, 100% rectilinear infill, 2 perimeters. See source p3 for full process; not across-layer Z strength.
(def petg-prusament-fff-horizontal (data
  (class "plastic")
  (condition "Prusament PETG, FFF horizontal ISO 527-1 specimens; MK3, 0.20 mm layers, 100% rectilinear infill, 2 perimeters. See source p3 for full process; not across-layer Z strength.")
  (evidence "std/material-sources.json#petg-prusament-fff-horizontal")
  (strength-kind "yield: datasheet typical")
  (E 1500) ; prusa-petg; typical; p2, tensile modulus; E ±100 MPa; yield ±2 MPa
  (nu 0.38) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1270kg/m3) ; prusa-petg; typical; p2, ISO 1183; filament/material density, not infill-adjusted.
  (yield 47) ; prusa-petg; datasheet typical; p2, tensile yield; E ±100 MPa; yield ±2 MPa
  (k 0.2) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (capacity 1200) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
))
(def petg petg-prusament-fff-horizontal) ; accepted compatibility alias

; abs: Ensinger TECARAN ABS grey, machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.
(def abs-tecaran-stock (data
  (class "plastic")
  (condition "Ensinger TECARAN ABS grey, machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#abs-tecaran-stock")
  (strength-kind "yield: datasheet typical")
  (E 1700) ; ensinger-manual; typical; p88; tensile modulus ISO 527-2, density ISO 1183.
  (nu 0.35) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1040kg/m3) ; ensinger-manual; typical; p88; tensile modulus ISO 527-2, density ISO 1183.
  (yield 32) ; ensinger-manual; datasheet typical; p88, ISO 527-2; maker explicitly says these are not minimum values.
  (k 0.17) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (capacity 1400) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
))
(def abs abs-tecaran-stock) ; accepted compatibility alias

; nylon-pa12: Ensinger TECAMID 12 natural, machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.
(def pa12-tecamid12-stock (data
  (class "plastic")
  (condition "Ensinger TECAMID 12 natural, machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#pa12-tecamid12-stock")
  (strength-kind "yield: datasheet typical")
  (E 1800) ; ensinger-manual; typical; p91; tensile modulus ISO 527-2, density ISO 1183.
  (nu 0.39) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1020kg/m3) ; ensinger-manual; typical; p91; tensile modulus ISO 527-2, density ISO 1183.
  (yield 54) ; ensinger-manual; datasheet typical; p91, ISO 527-2; maker explicitly says these are not minimum values.
  (k 0.3) ; ensinger-manual; typical; p91, ISO 22007-4:2008; specific heat converted J/g K to J/kg K.
  (capacity 1800) ; ensinger-manual; typical; p91, ISO 22007-4:2008; specific heat converted J/g K to J/kg K.
))
(def nylon-pa12 pa12-tecamid12-stock) ; accepted compatibility alias
(def pa12 pa12-tecamid12-stock) ; accepted compatibility alias

; polycarbonate: Ensinger TECANAT natural, machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.
(def pc-tecanat-stock (data
  (class "plastic")
  (condition "Ensinger TECANAT natural, machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#pc-tecanat-stock")
  (strength-kind "yield: datasheet typical")
  (E 2200) ; ensinger-manual; typical; p92; tensile modulus ISO 527-2, density ISO 1183.
  (nu 0.37) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1190kg/m3) ; ensinger-manual; typical; p92; tensile modulus ISO 527-2, density ISO 1183.
  (yield 69) ; ensinger-manual; datasheet typical; p92, ISO 527-2; maker explicitly says these are not minimum values.
  (k 0.25) ; ensinger-manual; typical; p92, ISO 22007-4:2008; specific heat converted J/g K to J/kg K.
  (capacity 1300) ; ensinger-manual; typical; p92, ISO 22007-4:2008; specific heat converted J/g K to J/kg K.
))
(def polycarbonate pc-tecanat-stock) ; accepted compatibility alias

; polypropylene: Ensinger tecafine-pp, unfilled machined stock shapes; datasheet values, not valid for prints.
(def polypropylene-tecafine-pp-stock (data
  (class "plastic")
  (condition "Ensinger tecafine-pp, unfilled machined stock shapes; datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#polypropylene-tecafine-pp-stock")
  (strength-kind "yield: datasheet typical")
  (E 1400) ; ensinger-pp; typical; ISO 527-2 tensile modulus
  (nu 0.42) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 900kg/m3) ; ensinger-pp; typical; ISO 1183
  (yield 32) ; ensinger-pp; datasheet typical; ISO 527-2 tensile strength at yield; no guaranteed minimum.
  (k 0.2) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (capacity 1920) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
))
(def polypropylene polypropylene-tecafine-pp-stock) ; accepted compatibility alias

; hdpe: Ensinger tecafine-pe300, unfilled machined stock shapes; datasheet values, not valid for prints.
(def hdpe-tecafine-pe300-stock (data
  (class "plastic")
  (condition "Ensinger tecafine-pe300, unfilled machined stock shapes; datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#hdpe-tecafine-pe300-stock")
  (strength-kind "yield: datasheet typical")
  (E 1100) ; ensinger-hdpe; typical; ISO 527-2 tensile modulus
  (nu 0.42) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 960kg/m3) ; ensinger-hdpe; typical; ISO 1183
  (yield 23) ; ensinger-hdpe; datasheet typical; ISO 527-2 tensile strength at yield; no guaranteed minimum.
  (k 0.46) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (capacity 1900) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
))
(def hdpe hdpe-tecafine-pe300-stock) ; accepted compatibility alias

; pet: Ensinger tecapet-white, unfilled machined stock shapes; datasheet values, not valid for prints.
(def pet-tecapet-white-stock (data
  (class "plastic")
  (condition "Ensinger tecapet-white, unfilled machined stock shapes; datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#pet-tecapet-white-stock")
  (strength-kind "yield: datasheet typical")
  (E 3100) ; ensinger-pet; typical; ISO 527-2 tensile modulus
  (nu 0.37) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1360kg/m3) ; ensinger-pet; typical; ISO 1183
  (yield 79) ; ensinger-pet; datasheet typical; ISO 527-2 tensile strength at yield; no guaranteed minimum.
  (k 0.31) ; ensinger-pet; typical; ISO 22007-4:2008
  (capacity 1200) ; ensinger-pet; typical; ISO 22007-4:2008; J/g K converted to J/kg K.
))
(def pet pet-tecapet-white-stock) ; accepted compatibility alias

; nylon-pa66: Ensinger TECAMID 66 natural, machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.
(def pa66-tecamid66-stock (data
  (class "plastic")
  (condition "Ensinger TECAMID 66 natural, machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#pa66-tecamid66-stock")
  (strength-kind "yield: datasheet typical")
  (E 3500) ; ensinger-manual; typical; p90; tensile modulus ISO 527-2, density ISO 1183.
  (nu 0.39) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1150kg/m3) ; ensinger-manual; typical; p90; tensile modulus ISO 527-2, density ISO 1183.
  (yield 84) ; ensinger-manual; datasheet typical; p90, ISO 527-2; maker explicitly says these are not minimum values.
  (k 0.36) ; ensinger-manual; typical; p90, ISO 22007-4:2008; specific heat converted J/g K to J/kg K.
  (capacity 1500) ; ensinger-manual; typical; p90, ISO 22007-4:2008; specific heat converted J/g K to J/kg K.
))
(def nylon-pa66 pa66-tecamid66-stock) ; accepted compatibility alias
(def pa66 pa66-tecamid66-stock) ; accepted compatibility alias

; pom: Ensinger TECAFORM AH natural, machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.
(def pom-c-tecaform-ah-stock (data
  (class "plastic")
  (condition "Ensinger TECAFORM AH natural, machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#pom-c-tecaform-ah-stock")
  (strength-kind "yield: datasheet typical")
  (E 2800) ; ensinger-manual; typical; p88; tensile modulus ISO 527-2, density ISO 1183.
  (nu 0.35) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1410kg/m3) ; ensinger-manual; typical; p88; tensile modulus ISO 527-2, density ISO 1183.
  (yield 67) ; ensinger-manual; datasheet typical; p88, ISO 527-2; maker explicitly says these are not minimum values.
  (k 0.39) ; ensinger-manual; typical; p88, ISO 22007-4:2008; specific heat converted J/g K to J/kg K.
  (capacity 1400) ; ensinger-manual; typical; p88, ISO 22007-4:2008; specific heat converted J/g K to J/kg K.
))
(def pom pom-c-tecaform-ah-stock) ; accepted compatibility alias
(def acetal pom-c-tecaform-ah-stock) ; accepted compatibility alias

; ptfe: Ensinger tecaflon-ptfe, unfilled machined stock shapes; datasheet values, not valid for prints.
(def ptfe-tecaflon-ptfe-stock (data
  (class "plastic")
  (condition "Ensinger tecaflon-ptfe, unfilled machined stock shapes; datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#ptfe-tecaflon-ptfe-stock")
  (E 500) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (nu 0.46) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 2150kg/m3) ; ensinger-ptfe; typical; ISO 1183
  ; removed yield: UNSOURCED; unsourced; Removed: maker reports tensile strength, not yield; legacy yield 10 MPa had no source.
  (k 0.2) ; ensinger-ptfe; typical; ISO 22007-4:2008
  (capacity 1000) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
))
(def ptfe ptfe-tecaflon-ptfe-stock) ; accepted compatibility alias

; peek: Ensinger tecapeek-natural, unfilled machined stock shapes; datasheet values, not valid for prints.
(def peek-tecapeek-natural-stock (data
  (class "plastic")
  (condition "Ensinger tecapeek-natural, unfilled machined stock shapes; datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#peek-tecapeek-natural-stock")
  (strength-kind "yield: datasheet typical")
  (E 4200) ; ensinger-peek; typical; ISO 527-2 tensile modulus
  (nu 0.4) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1310kg/m3) ; ensinger-peek; typical; ISO 1183
  (yield 116) ; ensinger-peek; datasheet typical; ISO 527-2 tensile strength at yield; no guaranteed minimum.
  (k 0.27) ; ensinger-peek; typical; ISO 22007-4:2008
  (capacity 1100) ; ensinger-peek; typical; ISO 22007-4:2008; J/g K converted to J/kg K.
))
(def peek peek-tecapeek-natural-stock) ; accepted compatibility alias

; nylon-pa6-mc901: MC901 cast PA6, absolutely dry reference values; KHK Tables 11.1–11.2. Not printed.
(def nylon-pa6-mc901 (data
  (class "plastic")
  (condition "MC901 cast PA6, absolutely dry reference values; KHK Tables 11.1–11.2. Not printed.")
  (evidence "std/material-sources.json#nylon-pa6-mc901")
  (E 3432) ; khk-plastic; typical; Table 11.1: ASTM D638 E, D792 density, nu no standard; Table 11.2: ASTM C177 k, capacity 1.67 kJ/kg K converted to J/kg K.
  (nu 0.4) ; khk-plastic; typical; Table 11.1: ASTM D638 E, D792 density, nu no standard; Table 11.2: ASTM C177 k, capacity 1.67 kJ/kg K converted to J/kg K.
  (density 1160kg/m3) ; khk-plastic; typical; Table 11.1: ASTM D638 E, D792 density, nu no standard; Table 11.2: ASTM C177 k, capacity 1.67 kJ/kg K converted to J/kg K.
  (k 0.23) ; khk-plastic; typical; Table 11.1: ASTM D638 E, D792 density, nu no standard; Table 11.2: ASTM C177 k, capacity 1.67 kJ/kg K converted to J/kg K.
  (capacity 1670) ; khk-plastic; typical; Table 11.1: ASTM D638 E, D792 density, nu no standard; Table 11.2: ASTM C177 k, capacity 1.67 kJ/kg K converted to J/kg K.
))

; tpu: Polymaker PolyFlex TPU95 filament reference density. Small-strain E and other legacy properties remain unsourced; no as-printed strength is supplied.
(def tpu-polyflex95-reference (data
  (class "plastic")
  (condition "Polymaker PolyFlex TPU95 filament reference density. Small-strain E and other legacy properties remain unsourced; no as-printed strength is supplied.")
  (evidence "std/material-sources.json#tpu-polyflex95-reference")
  (E 26) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (nu 0.48) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1200kg/m3) ; polymaker-tds-tpu95; typical; ISO 1183
  (k 0.19) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (capacity 1800) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
))
(def tpu tpu-polyflex95-reference) ; accepted compatibility alias

; pmma: PLEXIGLAS GS 0F00/0Z09 cast acrylic (PMMA) sheet at 23 C and 50% relative humidity. Not extruded XT, impact-modified Resist or a print.
(def pmma-plexiglas-gs-cast (data
  (class "plastic")
  (condition "Roehm PLEXIGLAS GS 0F00/0Z09 cast acrylic (PMMA) sheet; typical values at 23 C and 50% relative humidity. Not extruded XT, impact-modified Resist or a print. Brittle: tensile is short-term strength at break, and the maker's maximum safety stress is 5 to 10 MPa.")
  (evidence "std/material-sources.json#pmma-plexiglas-gs-cast")
  (strength-kind "tensile: datasheet typical")
  (E 3300) ; roehm-plexiglas-gs; typical; p4, short-term tensile modulus, ISO 527-2/1B/1.
  (nu 0.37) ; roehm-plexiglas-gs; typical; p4, ISO 527-1, 5% per min to 2% dilatation, 23 C.
  (density 1190kg/m3) ; roehm-plexiglas-gs; typical; p4, 1.19 g/cm3, ISO 1183.
  (tensile 80) ; roehm-plexiglas-gs; datasheet typical; p4, 23 C, ISO 527-2/1B/5; extruded XT is 72 MPa.
  (k 0.19) ; roehm-plexiglas-gs; typical; p5, DIN 52612.
  (capacity 1470) ; roehm-plexiglas-gs; typical; p5, 1.47 J/g K converted to J/kg K; no test standard given.
))
(def pmma pmma-plexiglas-gs-cast) ; accepted compatibility alias
(def acrylic pmma-plexiglas-gs-cast) ; accepted compatibility alias

; polystyrene: Unfilled polystyrene, unspecified grade/process; legacy physical values are unsourced.
(def polystyrene-unfilled-unspecified (data
  (class "plastic")
  (condition "Unfilled polystyrene, unspecified grade/process; legacy physical values are unsourced.")
  (evidence "std/material-sources.json#polystyrene-unfilled-unspecified")
  (E 3200) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (nu 0.34) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1050kg/m3) ; nist-thermal; typical; p19, solid polystyrene at 20 C; unspecified grade. Not foam.
  ; removed tensile: UNSOURCED; unsourced; Removed unsourced legacy tensile strength 45 MPa.
  (k 0.15) ; nist-thermal; typical; p19, solid polystyrene at 20 C; unspecified grade. Not foam.
  (capacity 1160) ; nist-thermal; typical; p19, solid polystyrene at 20 C; unspecified grade. Not foam.
))
(def polystyrene polystyrene-unfilled-unspecified) ; accepted compatibility alias

; aluminum-6061: 6061-T6 extrusion, Hydro specified mechanical limits, wall <=25 mm. Physical properties typical; capacity at 100 C, other physical values at 20–25 C.
(def aluminum-6061-t6-extrusion (data
  (class "metal")
  (condition "6061-T6 extrusion, Hydro specified mechanical limits, wall <=25 mm. Physical properties typical; capacity at 100 C, other physical values at 20–25 C.")
  (evidence "std/material-sources.json#aluminum-6061-t6-extrusion")
  (strength-kind "yield: specification minimum; tensile: specification minimum")
  (E 68900) ; nasa-6061; typical; Summary density 2.70 g/cm3; §7.21 nu; §7.222 modulus 10 million psi converted and rounded to 68.9 GPa.
  (nu 0.33) ; nasa-6061; typical; Summary density 2.70 g/cm3; §7.21 nu; §7.222 modulus 10 million psi converted and rounded to 68.9 GPa.
  (density 2700kg/m3) ; nasa-6061; typical; Summary density 2.70 g/cm3; §7.21 nu; §7.222 modulus 10 million psi converted and rounded to 68.9 GPa.
  (yield 240) ; hydro-6061; specification minimum; Extruded mechanical property limits, T6/T6511; minimum Rp0.2.
  (tensile 260) ; hydro-6061; specification minimum; Extruded mechanical property limits, T6/T6511; minimum ultimate.
  (k 167) ; hydro-6061; typical; Typical thermal conductivity at 25 C.
  (capacity 896) ; kaiser-6061; typical; 6061 physical table, specific heat at 100 C; not a 20 C measurement.
))
(def aluminum-6061 aluminum-6061-t6-extrusion) ; accepted compatibility alias

; aluminum-6063: 6063-T5 extruded profiles, wall <=25 mm; lowest EN 755-2:2016 minimum across this wall range. Physical constants typical 20 C; T6 physical table used for E/density/capacity.
(def aluminum-6063-t5-extrusion (data
  (class "metal")
  (condition "6063-T5 extruded profiles, wall <=25 mm; lowest EN 755-2:2016 minimum across this wall range. Physical constants typical 20 C; T6 physical table used for E/density/capacity.")
  (evidence "std/material-sources.json#aluminum-6063-t5-extrusion")
  (strength-kind "yield: specification minimum; tensile: specification minimum")
  (E 69000) ; hydro-6063-en; typical; p2 typical physical constants at 20 C, T6 row; E/density/capacity used also for T5 as stated in condition.
  (nu 0.33) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 2700kg/m3) ; hydro-6063-en; typical; p2 typical physical constants at 20 C, T6 row; E/density/capacity used also for T5 as stated in condition.
  (yield 110) ; hydro-6063-en; specification minimum; p1 EN 755-2:2016 minimum Rp0.2, lowest of <=10 and >10–25 mm bands.
  (tensile 160) ; hydro-6063-en; specification minimum; p1 EN 755-2:2016 minimum Rm, lowest of <=10 and >10–25 mm bands.
  (k 209) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (capacity 901) ; hydro-6063-en; typical; p2 typical physical constants at 20 C, T6 row; E/density/capacity used also for T5 as stated in condition.
))
(def aluminum-6063 aluminum-6063-t5-extrusion) ; accepted compatibility alias

; aluminum-6063-t6: 6063-T6 extruded profiles, wall <=25 mm; lowest EN 755-2:2016 minimum across this wall range. Physical constants typical 20 C; T6 physical table used for E/density/capacity.
(def aluminum-6063-t6-extrusion (data
  (class "metal")
  (condition "6063-T6 extruded profiles, wall <=25 mm; lowest EN 755-2:2016 minimum across this wall range. Physical constants typical 20 C; T6 physical table used for E/density/capacity.")
  (evidence "std/material-sources.json#aluminum-6063-t6-extrusion")
  (strength-kind "yield: specification minimum; tensile: specification minimum")
  (E 69000) ; hydro-6063-en; typical; p2 typical physical constants at 20 C, T6 row; E/density/capacity used also for T5 as stated in condition.
  (nu 0.33) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 2700kg/m3) ; hydro-6063-en; typical; p2 typical physical constants at 20 C, T6 row; E/density/capacity used also for T5 as stated in condition.
  (yield 160) ; hydro-6063-en; specification minimum; p1 EN 755-2:2016 minimum Rp0.2, lowest of <=10 and >10–25 mm bands.
  (tensile 195) ; hydro-6063-en; specification minimum; p1 EN 755-2:2016 minimum Rm, lowest of <=10 and >10–25 mm bands.
  (k 201) ; hydro-6063-en; typical; p2 T6, typical at 20 C.
  (capacity 901) ; hydro-6063-en; typical; p2 typical physical constants at 20 C, T6 row; E/density/capacity used also for T5 as stated in condition.
))
(def aluminum-6063-t6 aluminum-6063-t6-extrusion) ; accepted compatibility alias

; aluminum-6005a-t5: 6005A-T5 extrusion, wall <=25 mm; Hydro North American limits; physical properties typical at 20–25 C.
(def aluminum-6005a-t5-extrusion (data
  (class "metal")
  (condition "6005A-T5 extrusion, wall <=25 mm; Hydro North American limits; physical properties typical at 20–25 C.")
  (evidence "std/material-sources.json#aluminum-6005a-t5-extrusion")
  (strength-kind "yield: specification minimum; tensile: specification minimum")
  (E 70000) ; hydro-6005a-en; typical; p2 typical physical constants at 20 C; T6 physical row used as reference for T5/T61.
  (nu 0.33) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 2710kg/m3) ; hydro-6005a-en; typical; p2 typical physical constants at 20 C; T6 physical row used as reference for T5/T61.
  (yield 215) ; hydro-6005a-na; specification minimum; Extruded mechanical property limits, <=25 mm.
  (tensile 260) ; hydro-6005a-na; specification minimum; Extruded mechanical property limits, <=25 mm, minimum ultimate.
  (k 193) ; hydro-6005a-na; typical; Extruded physical table, T5, 25 C.
  (capacity 898) ; hydro-6005a-en; typical; p2 typical physical constants at 20 C; T6 physical row used as reference for T5/T61.
))
(def aluminum-6005a-t5 aluminum-6005a-t5-extrusion) ; accepted compatibility alias

; aluminum-6005a-t61: 6005A-T61 extrusion, wall <=25 mm; Hydro North American limits; physical properties typical at 20–25 C.
(def aluminum-6005a-t61-extrusion (data
  (class "metal")
  (condition "6005A-T61 extrusion, wall <=25 mm; Hydro North American limits; physical properties typical at 20–25 C.")
  (evidence "std/material-sources.json#aluminum-6005a-t61-extrusion")
  (strength-kind "yield: specification minimum; tensile: specification minimum")
  (E 70000) ; hydro-6005a-en; typical; p2 typical physical constants at 20 C; T6 physical row used as reference for T5/T61.
  (nu 0.33) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 2710kg/m3) ; hydro-6005a-en; typical; p2 typical physical constants at 20 C; T6 physical row used as reference for T5/T61.
  (yield 240) ; hydro-6005a-na; specification minimum; Extruded mechanical property limits, <=25 mm.
  (tensile 260) ; hydro-6005a-na; specification minimum; Extruded mechanical property limits, <=25 mm, minimum ultimate.
  (k 188) ; hydro-6005a-na; typical; Extruded physical table, T61, 25 C.
  (capacity 898) ; hydro-6005a-en; typical; p2 typical physical constants at 20 C; T6 physical row used as reference for T5/T61.
))
(def aluminum-6005a-t61 aluminum-6005a-t61-extrusion) ; accepted compatibility alias

; aluminum-5052: 5052-H32 sheet, thickness >0.63 through 50 mm; BlueScope mechanical limits. Physical legacy values except where sourced remain unsourced.
(def aluminum-5052-h32-sheet (data
  (class "metal")
  (condition "5052-H32 sheet, thickness >0.63 through 50 mm; BlueScope mechanical limits. Physical legacy values except where sourced remain unsourced.")
  (evidence "std/material-sources.json#aluminum-5052-h32-sheet")
  (strength-kind "yield: specification minimum")
  (E 70300) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (nu 0.33) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 2680kg/m3) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (yield 160) ; bluescope-5052; specification minimum; p3 mechanical property specification, minimum yield.
  (k 138) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (capacity 880) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
))
(def aluminum-5052 aluminum-5052-h32-sheet) ; accepted compatibility alias

; aluminum-7075: Bare 7075-T6 sheet, 0.008–0.249 in thick. Yield is lowest minimum across that range; density/capacity typical alloy data; k is T651 plate reference, not measured T6 sheet.
(def aluminum-7075-t6-sheet (data
  (class "metal")
  (condition "Bare 7075-T6 sheet, 0.008–0.249 in thick. Yield is lowest minimum across that range; density/capacity typical alloy data; k is T651 plate reference, not measured T6 sheet.")
  (evidence "std/material-sources.json#aluminum-7075-t6-sheet")
  (strength-kind "yield: specification minimum; tensile: specification minimum")
  (E 71700) ; nasa-7075; typical; §7.21 nu; §7.222 typical modulus10.4 million psi converted and rounded to71.7 GPa.
  (nu 0.33) ; nasa-7075; typical; §7.21 nu; §7.222 typical modulus10.4 million psi converted and rounded to71.7 GPa.
  (density 2800kg/m3) ; kaiser-7075; typical; p2, density at 20 C, specific heat at 100 C, k for T651 at 20 C (explicit temper proxy).
  (yield 434) ; kaiser-sheet-plate; specification minimum; Table 7.2, 63 ksi minimum in thinnest band; 63*6.894757293=434.3697 MPa, conservatively rounded down.
  (tensile 510) ; kaiser-sheet-plate; specification minimum; Table 7.2, 74 ksi minimum in thinnest band; 74*6.894757293=510.2120 MPa, conservatively rounded down.
  (k 130) ; kaiser-7075; typical; p2, density at 20 C, specific heat at 100 C, k for T651 at 20 C (explicit temper proxy).
  (capacity 960) ; kaiser-7075; typical; p2, density at 20 C, specific heat at 100 C, k for T651 at 20 C (explicit temper proxy).
))
(def aluminum-7075 aluminum-7075-t6-sheet) ; accepted compatibility alias

; steel: SSAB ASTM A36 hot rolled plate, thickness 2.54–152 mm. Typical physical references: maker E/nu/density and generic-steel handbook thermal values.
(def steel-a36-hot-rolled-plate (data
  (class "metal")
  (condition "SSAB ASTM A36 hot rolled plate, thickness 2.54–152 mm. Typical physical references: maker E/nu/density and generic-steel handbook thermal values.")
  (evidence "std/material-sources.json#steel-a36-hot-rolled-plate")
  (strength-kind "yield: specification minimum; tensile: specification minimum")
  (E 200000) ; ssab-questions; typical; Questions 3,10,17; approximate room-temperature values for SSAB steels, not a certificate for a particular A36 heat.
  (nu 0.3) ; ssab-questions; typical; Questions 3,10,17; approximate room-temperature values for SSAB steels, not a certificate for a particular A36 heat.
  (density 7850kg/m3) ; ssab-questions; typical; Questions 3,10,17; approximate room-temperature values for SSAB steels, not a certificate for a particular A36 heat.
  (yield 248) ; ssab-a36; specification minimum; 36 ksi required minimum; 36*6.894757293=248.2113 MPa, conservatively rounded down.
  (tensile 399) ; ssab-a36; specification minimum; 58 ksi, lower end of the required range; 58*6.894757293=399.8959 MPa, conservatively rounded down.
  (k 62) ; nist-thermal; typical; p16, generic steel thermal reference at 20 C; not a measured A36 heat. Density7850kg/m3.
  (capacity 480) ; nist-thermal; typical; p16, generic steel thermal reference at 20 C; not a measured A36 heat. Density7850kg/m3.
))
(def steel steel-a36-hot-rolled-plate) ; accepted compatibility alias

; stainless-304: Outokumpu Core 304/4301 hot rolled plate/sheet, EN 10088-2 limits in source Table 5. Not cold worked.
(def stainless-304-4301-hot-rolled (data
  (class "metal")
  (condition "Outokumpu Core 304/4301 hot rolled plate/sheet, EN 10088-2 limits in source Table 5. Not cold worked.")
  (evidence "std/material-sources.json#stainless-304-4301-hot-rolled")
  (strength-kind "yield: specification minimum; tensile: specification minimum")
  (E 200000) ; outokumpu-core; typical; Physical properties table, typical 20 C except k/capacity as tabulated.
  (nu 0.265) ; nasa-snp; typical; p229, SS304 room-temperature reference; not a certificate for Outokumpu product.
  (density 7900kg/m3) ; outokumpu-core; typical; Physical properties table, typical 20 C except k/capacity as tabulated.
  (yield 210) ; outokumpu-core; specification minimum; Table 5 hot rolled strip/plate minimum Rp0.2.
  (tensile 520) ; outokumpu-core; specification minimum; Table 5 hot rolled strip/plate, lower end of the Rm range.
  (k 15) ; outokumpu-core; typical; Physical properties table, typical 20 C except k/capacity as tabulated.
  (capacity 500) ; outokumpu-core; typical; Physical properties table, typical 20 C except k/capacity as tabulated.
))
(def stainless-304 stainless-304-4301-hot-rolled) ; accepted compatibility alias

; copper: KME Cu-ETP annealed physical reference at 20 C. No tensile yield minimum supplied: removed legacy 70 MPa, and no universal safety factor is available.
(def copper-cu-etp-annealed (data
  (class "metal")
  (condition "KME Cu-ETP annealed physical reference at 20 C. No tensile yield minimum supplied: removed legacy 70 MPa, and no universal safety factor is available.")
  (evidence "std/material-sources.json#copper-cu-etp-annealed")
  (E 130000) ; kme-c110; typical; Physical properties at 20 C, annealed.
  (nu 0.34) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 8920kg/m3) ; kme-c110; typical; Physical properties at 20 C, annealed.
  ; removed yield: UNSOURCED; unsourced; Removed unsourced70 MPa. KME R220 gives <=140 MPa informational maximum, not a minimum.
  (k 394) ; kme-c110; typical; Physical properties at 20 C, annealed.
  (capacity 394) ; kme-c110; typical; Physical properties at 20 C, annealed.
))
(def copper copper-cu-etp-annealed) ; accepted compatibility alias

; brass: Wieland C26000 H01 quarter-hard rod, diameter <=2.5 in stocked range. Yield is minimum at 0.5% extension, not0.2% proof stress. Physical values are maker references; nu remains unsourced.
(def brass-c26000-h01-rod (data
  (class "metal")
  (condition "Wieland C26000 H01 quarter-hard rod, diameter <=2.5 in stocked range. Yield is minimum at 0.5% extension, not0.2% proof stress. Physical values are maker references; nu remains unsourced.")
  (evidence "std/material-sources.json#brass-c26000-h01-rod")
  (strength-kind "yield: specification minimum; tensile: specification minimum")
  (E 110317) ; wieland-c260; typical; Physical properties table,20 C, maker republishes CDA physical facts.
  (nu 0.34) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 8530kg/m3) ; wieland-c260; typical; Physical properties table,20 C, maker republishes CDA physical facts.
  (yield 140) ; wieland-c260; specification minimum; H01 rod >1 inch, lowest minimum across stocked diameter range <=2.5 in; ASTM B927/B927M-23.
  (tensile 315) ; wieland-c260; specification minimum; H01 rod >1 inch, lowest minimum across stocked diameter range <=2.5 in; ASTM B927/B927M-23.
  (k 121.2) ; wieland-c260; typical; Physical properties table,20 C, maker republishes CDA physical facts.
  (capacity 377.1) ; wieland-c260; typical; Physical properties table,20 C, maker republishes CDA physical facts.
))
(def brass brass-c26000-h01-rod) ; accepted compatibility alias

; cast-iron: KIPP EN-GJL-200 grey cast iron reference. Not an equivalence claim for FC200 or ASTM class30. Listed strength ranges are typical, not certified design allowables.
(def cast-iron-en-gjl-200 (data
  (class "metal")
  (condition "KIPP EN-GJL-200 grey cast iron reference. Not an equivalence claim for FC200 or ASTM class30. Listed strength ranges are typical, not certified design allowables.")
  (evidence "std/material-sources.json#cast-iron-en-gjl-200")
  (strength-kind "tensile: datasheet typical; compressive: datasheet typical")
  (E 88000) ; kipp-iron; typical; Density7.15g/cm3; E lower endpoint of 88–113 GPa range.
  (nu 0.26) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 7150kg/m3) ; kipp-iron; typical; Density7.15g/cm3; E lower endpoint of 88–113 GPa range.
  (tensile 200) ; kipp-iron; datasheet typical; Lower endpoint of 200–300 MPa maker range; no product/thickness-specific minimum.
  (compressive 720) ; kipp-iron; datasheet typical; Maker compressive strength; no guaranteed minimum.
  (k 50) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (capacity 460) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
))
(def cast-iron cast-iron-en-gjl-200) ; accepted compatibility alias

; tungsten-carbide: Goodfellow WC94-Co6 rod. Physical ranges are reference values; no guaranteed strength supplied.
(def wc94-co6-goodfellow-rod (data
  (class "cemented-carbide")
  (condition "Goodfellow WC94-Co6 rod. Physical ranges are reference values; no guaranteed strength supplied.")
  (evidence "std/material-sources.json#wc94-co6-goodfellow-rod")
  (E 600000) ; goodfellow-wc6co; typical; Maker physical properties: nu upper endpoint0.21–0.22; k lower endpoint60–80 at 20 C; capacity lower endpoint200–480 at 25 C. Scalar endpoints are not uncertainty bounds propagated by ink.
  (nu 0.22) ; goodfellow-wc6co; typical; Maker physical properties: nu upper endpoint0.21–0.22; k lower endpoint60–80 at 20 C; capacity lower endpoint200–480 at 25 C. Scalar endpoints are not uncertainty bounds propagated by ink.
  (density 14950kg/m3) ; goodfellow-wc6co; typical; Maker physical properties: nu upper endpoint0.21–0.22; k lower endpoint60–80 at 20 C; capacity lower endpoint200–480 at 25 C. Scalar endpoints are not uncertainty bounds propagated by ink.
  ; removed compressive: UNSOURCED; unsourced; Removed unsourced legacy strength; no guaranteed value for this named rod.
  ; removed bending: UNSOURCED; unsourced; Removed unsourced legacy strength; no guaranteed value for this named rod.
  (k 60) ; goodfellow-wc6co; typical; Maker physical properties: nu upper endpoint0.21–0.22; k lower endpoint60–80 at 20 C; capacity lower endpoint200–480 at 25 C. Scalar endpoints are not uncertainty bounds propagated by ink.
  (capacity 200) ; goodfellow-wc6co; typical; Maker physical properties: nu upper endpoint0.21–0.22; k lower endpoint60–80 at 20 C; capacity lower endpoint200–480 at 25 C. Scalar endpoints are not uncertainty bounds propagated by ink.
))
(def tungsten-carbide wc94-co6-goodfellow-rod) ; accepted compatibility alias

; glass: Annealed soda-lime silicate glass, AGC SUNMAX reference per EN572. Bending is characteristic45 MPa, not tensile and not a design allowable.
(def glass-soda-lime-annealed-en572 (data
  (class "glass")
  (condition "Annealed soda-lime silicate glass, AGC SUNMAX reference per EN572. Bending is characteristic45 MPa, not tensile and not a design allowable.")
  (evidence "std/material-sources.json#glass-soda-lime-annealed-en572")
  (strength-kind "bending: datasheet")
  (E 70000) ; agc-soda-lime; typical; Physical and mechanical properties per EN572.
  (nu 0.2) ; agc-soda-lime; typical; Physical and mechanical properties per EN572.
  (density 2500kg/m3) ; agc-soda-lime; typical; Physical and mechanical properties per EN572.
  ; removed tensile: agc-soda-lime; datasheet; Misnamed: source45MPa is characteristic bending strength.
  (k 1) ; agc-soda-lime; typical; Physical and mechanical properties per EN572.
  (capacity 720) ; agc-soda-lime; typical; Physical and mechanical properties per EN572.
  (bending 45) ; agc-soda-lime; datasheet; EN572 characteristic bending strength, before design/surface/duration factors.
))
(def glass glass-soda-lime-annealed-en572) ; accepted compatibility alias

; borosilicate-glass: SCHOTT BOROFLOAT33 flat borosilicate glass. Bending25 MPa per DIN52292T1, no tensile limit.
(def glass-borofloat33-schott (data
  (class "glass")
  (condition "SCHOTT BOROFLOAT33 flat borosilicate glass. Bending25 MPa per DIN52292T1, no tensile limit.")
  (evidence "std/material-sources.json#glass-borofloat33-schott")
  (strength-kind "bending: datasheet")
  (E 64000) ; schott-borofloat-pdf; typical; E/nu at 20 C; k at 90 C; capacity averaged20–100 C.
  (nu 0.2) ; schott-borofloat-pdf; typical; E/nu at 20 C; k at 90 C; capacity averaged20–100 C.
  (density 2230kg/m3) ; schott-borofloat-pdf; typical; E/nu at 20 C; k at 90 C; capacity averaged20–100 C.
  ; removed tensile: UNSOURCED; unsourced; Removed45MPa borrowed from soda-lime bending; not borosilicate tensile.
  (k 1.2) ; schott-borofloat-pdf; typical; E/nu at 20 C; k at 90 C; capacity averaged20–100 C.
  (capacity 830) ; schott-borofloat-pdf; typical; E/nu at 20 C; k at 90 C; capacity averaged20–100 C.
  (bending 25) ; schott-borofloat-pdf; datasheet; DIN52292T1 bending strength; characteristic/reference, not a design allowable.
))
(def borosilicate-glass glass-borofloat33-schott) ; accepted compatibility alias

; water: NIST water, liquid293.15K at 1bar; reference thermophysical values.
(def water-liquid-20c-1bar (data
  (class "liquid")
  (condition "NIST water, liquid293.15K at 1bar; reference thermophysical values.")
  (evidence "std/material-sources.json#water-liquid-20c-1bar")
  (viscosity 0.0010016) ; nist-water; typical; Query293.15K,1bar. Cp4.18406J/gK converted to4184.06J/kgK.
  (density 998.207kg/m3) ; nist-water; typical; Query293.15K,1bar. Cp4.18406J/gK converted to4184.06J/kgK.
  (conductivity 0.598012) ; nist-water; typical; Query293.15K,1bar. Cp4.18406J/gK converted to4184.06J/kgK.
  (capacity 4184.06) ; nist-water; typical; Query293.15K,1bar. Cp4.18406J/gK converted to4184.06J/kgK.
))
(def water water-liquid-20c-1bar) ; accepted compatibility alias

; air: Legacy air reference, unspecified humidity/pressure; all four values unsourced. Supply measured/validated data for flow.
(def air-unspecified-reference (data
  (class "gas")
  (condition "Legacy air reference, unspecified humidity/pressure; all four values unsourced. Supply measured/validated data for flow.")
  (evidence "std/material-sources.json#air-unspecified-reference")
  (viscosity 1.81e-5) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 1.204kg/m3) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (conductivity 0.026) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (capacity 1005) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
))
(def air air-unspecified-reference) ; accepted compatibility alias

; oil: Legacy unspecified oil reference; no viscosity grade, maker or temperature. All four values unsourced; not a named real oil.
(def oil-unspecified-reference (data
  (class "liquid")
  (condition "Legacy unspecified oil reference; no viscosity grade, maker or temperature. All four values unsourced; not a named real oil.")
  (evidence "std/material-sources.json#oil-unspecified-reference")
  (viscosity 0.1) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (density 880kg/m3) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (conductivity 0.13) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
  (capacity 1900) ; UNSOURCED; unsourced; Legacy physical reference value; no qualifying source located.
))
(def oil oil-unspecified-reference) ; accepted compatibility alias

; stainless-17-4ph: Cleveland-Cliffs ARMCO 17-4 PH bar, solution treated and aged to Condition H1025 (552 C, 4 h, air cool), up to 200 mm.
(def stainless-17-4ph-h1025-bar (data
  (class "metal")
  (condition "Cleveland-Cliffs ARMCO 17-4 PH (UNS S17400) bar, Condition H1025, up to 200 mm (8 in). Yield is the bulletin's minimum acceptable for material specifications (Table 3). Density is the H900 value (H1025 is not tabulated; H1075 is 7.81 g/cm3); k is the lowest tabulated temperature, 149 C, H900.")
  (evidence "std/material-sources.json#stainless-17-4ph-h1025-bar")
  (strength-kind "yield: specification minimum")
  (E 201000) ; armco-17-4ph; typical; Table 7, H1025 modulus in tension, 201 GPa (29 Mpsi).
  (nu 0.291) ; armco-17-4ph; typical; Poisson's ratio stated beside Table 8.
  (density 7800kg/m3) ; armco-17-4ph; typical; Table 17, H900 7.80 g/cm3; H1025 not tabulated, H1075 7.81 g/cm3.
  (yield 1000) ; armco-17-4ph; specification minimum; Table 3, H1025 bar up to 200 mm, 0.2% YS 1000 MPa (145 ksi).
  (k 17.9) ; armco-17-4ph; typical; Table 17, H900 at 149 C, the lowest tabulated temperature.
  (capacity 460) ; armco-17-4ph; typical; Table 17, 0-100 C, Conditions A and H900.
))
(def stainless-17-4ph stainless-17-4ph-h1025-bar) ; accepted compatibility alias
(def "17-4ph" stainless-17-4ph-h1025-bar) ; accepted compatibility alias, a string: 17-4ph reads as a number

; bronze: Wieland Concast C93200 (SAE 660) leaded tin bearing bronze, continuous cast; ASTM B505/B505M-23 mechanical minimums.
(def bronze-c93200-continuous-cast (data
  (class "metal")
  (condition "Wieland Concast C93200 (SAE 660) continuous-cast bearing bronze, ASTM B505/B505M-23. Yield is minimum at 0.5% extension under load, not 0.2% proof stress. Physical values are maker references at 20 C; nu remains absent: no qualifying source located.")
  (evidence "std/material-sources.json#bronze-c93200-continuous-cast")
  (strength-kind "yield: specification minimum; tensile: specification minimum")
  (E 100000) ; concast-c932; typical; Physical properties, modulus of elasticity in tension 100000 MPa (14500 ksi).
  (density 8910kg/m3) ; concast-c932; typical; Physical properties, 8.91 g/cm3 at 20 C.
  (yield 138) ; concast-c932; specification minimum; Mechanical properties per ASTM B505/B505M-23, 138 MPa (20 ksi) at 0.5% extension under load.
  (tensile 241) ; concast-c932; specification minimum; Mechanical properties per ASTM B505/B505M-23, minimum tensile strength.
  (k 58.2) ; concast-c932; typical; Physical properties, 20 C.
  (capacity 377.1) ; concast-c932; typical; Physical properties, 20 C (the source prints the unit as J/kg).
))
(def bronze bronze-c93200-continuous-cast) ; accepted compatibility alias
(def c932 bronze-c93200-continuous-cast) ; accepted compatibility alias
(def bearing-bronze bronze-c93200-continuous-cast) ; accepted compatibility alias

; walnut: black walnut (Juglans nigra) clear wood at 12% moisture content, USDA FPL Wood Handbook FPL-GTR-282 chapter 5.
(def walnut-black-12pct-mc (data
  (class "wood")
  (condition "Black walnut (Juglans nigra), small clear specimens at 12% moisture content, USDA FPL Wood Handbook (FPL-GTR-282) Table 5-3a. Wood is orthotropic: E is the static-bending modulus along the grain. Density is specific gravity 0.55 (ovendry weight, volume at 12% MC) times 1.12 for the water held at 12% MC. No strength: clear-wood averages are not lumber allowables. nu, k and capacity are absent: not in the source.")
  (evidence "std/material-sources.json#walnut-black-12pct-mc")
  (E 11600) ; wood-handbook-ch5; typical; Table 5-3a, walnut black, 12%, modulus of elasticity 11600 MPa (static bending, along grain).
  (density 616kg/m3) ; wood-handbook-ch5; typical; Table 5-3a, walnut black, 12%, specific gravity 0.55 x 1.12 (moisture) x 1000 kg/m3.
))
(def walnut walnut-black-12pct-mc) ; accepted compatibility alias
(def black-walnut walnut-black-12pct-mc) ; accepted compatibility alias

; silicone: Wacker ELASTOSIL R 401/60 S, peroxide-cured solid VMQ silicone rubber, 60 Shore A, BfR XV and FDA 21 CFR 177.2600 food contact.
(def silicone-vmq-elastosil-r401-60s (data
  (class "elastomer")
  (condition "Wacker ELASTOSIL R 401/60 S solid silicone rubber (VMQ), 60 Shore A, cured with curing agent E; listed for BfR XV and FDA 21 CFR 177.2600 food contact. Density is the maker's guide value. E is UNSOURCED: estimated from the 60 Shore A hardness by Gent's relation, not measured. No strength: elastomer tensile at break is not a yield.")
  (evidence "std/material-sources.json#silicone-vmq-elastosil-r401-60s")
  (E 3.6) ; UNSOURCED; unsourced; Gent's Shore A relation at the source's 60 Shore A; no measured small-strain modulus located.
  (density 1150kg/m3) ; wacker-elastosil; typical; Solid silicone rubber table, R 401/60 S specific gravity 1.15 (ISO 1183-1A).
))
(def silicone silicone-vmq-elastosil-r401-60s) ; accepted compatibility alias

; nylon-pa6: Ensinger TECAMID 6 natural, extruded PA 6 machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.
(def pa6-tecamid6-stock (data
  (class "plastic")
  (condition "Ensinger TECAMID 6 natural, extruded PA 6 machined stock shapes; specimens directly after machining under German standard climate. Datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#pa6-tecamid6-stock")
  (strength-kind "yield: datasheet typical")
  (E 3300) ; ensinger-manual; typical; p90; tensile modulus DIN EN ISO 527-2.
  (density 1140kg/m3) ; ensinger-manual; typical; p90; density DIN EN ISO 1183.
  (yield 78) ; ensinger-manual; datasheet typical; p90; tensile strength at yield DIN EN ISO 527-2; maker explicitly says these are not minimum values.
  (k 0.37) ; ensinger-manual; typical; p90; ISO 22007-4:2008.
  (capacity 1600) ; ensinger-manual; typical; p90; ISO 22007-4:2008; specific heat 1.6 J/g K converted to J/kg K.
))
(def nylon-pa6 pa6-tecamid6-stock) ; accepted compatibility alias
(def pa6 pa6-tecamid6-stock) ; accepted compatibility alias

; bronze-sae841: National Bronze SAE 841 (ASTM B438 Grade 1 Type II / MPIF CT-1000-K26) oil-impregnated sintered bronze, 19% min oil porosity.
(def bronze-sae841-sintered (data
  (class "metal")
  (condition "National Bronze SAE 841 (ASTM B438 Grade 1 Type II / MPIF CT-1000-K26) oil-impregnated sintered bronze, 19% min oil porosity by volume. Density is the midpoint of the 6.4-6.8 g/cm3 specification range. E is UNSOURCED: no primary elastic modulus in source. No tensile yield supplied.")
  (evidence "std/material-sources.json#bronze-sae841-sintered")
  (E 65000) ; UNSOURCED; unsourced; Typical porous sintered Cu-10Sn reference; no primary modulus in source.
  (density 6600kg/m3) ; nationalbronze-841; typical; Midpoint of 6.4-6.8 g/cm3 range for SAE 841 / ASTM B438 Grade 1 Type II.
))
(def bronze-sae841 bronze-sae841-sintered) ; accepted compatibility alias
(def sae-841-bronze bronze-sae841-sintered) ; accepted compatibility alias
(def sintered-bronze-841 bronze-sae841-sintered) ; accepted compatibility alias

; nbr: Freudenberg Sealing Technologies 70 NBR NB704816 sulfur-cured black nitrile rubber, 70 Shore A.
(def nbr-fst-nb704816 (data
  (class "elastomer")
  (condition "Freudenberg Sealing Technologies 70 NBR NB704816 sulfur-cured black nitrile rubber (NBR), 70 +/- 5 Shore A, laboratory 2 mm sheet test pieces. Density is typical ISO 2781 A at 23 C (nominal range 1.23 +/- 0.03 g/cm3). E is UNSOURCED: estimated from 70 Shore A hardness by Gent's relation, not measured. No strength: elastomer tensile at break is not a yield.")
  (evidence "std/material-sources.json#nbr-fst-nb704816")
  (E 5.5) ; UNSOURCED; unsourced; Gent's Shore A relation at the source's 70 Shore A; no measured small-strain modulus located.
  (density 1230kg/m3) ; fst-nbr-nb704816; typical; Physical properties table, ISO 2781 A at 23 C, 1.23 +/- 0.03 g/cm3.
))
(def nbr nbr-fst-nb704816) ; accepted compatibility alias
(def buna-n nbr-fst-nb704816) ; accepted compatibility alias
(def nitrile-rubber nbr-fst-nb704816) ; accepted compatibility alias

; fkm: Parker O-Ring Division V0747-75 fluorocarbon elastomer (FKM / Viton), 75 Shore A, ASTM D2000 M2HK810 platens.
(def fkm-parker-v0747-75 (data
  (class "elastomer")
  (condition "Parker O-Ring Division V0747-75 fluorocarbon elastomer (FKM / Viton), 75 +/- 5 Shore A, ASTM D2000 M2HK810 platens (Report KT2156). Density is specific gravity 1.83 +/- 0.02. E is UNSOURCED: estimated from 75 Shore A hardness by Gent's relation, not measured. No strength: elastomer tensile at break is not a yield.")
  (evidence "std/material-sources.json#fkm-parker-v0747-75")
  (E 7.0) ; UNSOURCED; unsourced; Gent's Shore A relation at the source's 75 Shore A; no measured small-strain modulus located.
  (density 1830kg/m3) ; parker-v0747-75; typical; Report KT2156 original physicals, 0747-75 platens, specific gravity 1.83 +/- 0.02.
))
(def fkm fkm-parker-v0747-75) ; accepted compatibility alias
(def viton fkm-parker-v0747-75) ; accepted compatibility alias
(def fluoroelastomer fkm-parker-v0747-75) ; accepted compatibility alias

; stainless-440c: Aalco EN 1.4125 / AISI 440C (UNS S44004) martensitic stainless steel bar, up to 100 mm.
(def stainless-440c-bar (data
  (class "metal")
  (condition "Aalco EN 1.4125 / AISI 440C (UNS S44004) martensitic stainless steel bar, EN 10088-3:2005 up to 100 mm. Physical constants are typical reference values. No yield supplied: proof stress varies widely with heat treatment (448-1900 MPa).")
  (evidence "std/material-sources.json#stainless-440c-bar")
  (E 200000) ; aalco-440c; typical; Physical properties table, modulus of elasticity 200 GPa.
  (density 7650kg/m3) ; aalco-440c; typical; Physical properties table, density 7.65 g/cm3.
  (k 24.2) ; aalco-440c; typical; Physical properties table, thermal conductivity 24.2 W/m K.
))
(def stainless-440c stainless-440c-bar) ; accepted compatibility alias
(def ss440c stainless-440c-bar) ; accepted compatibility alias

; stainless-420: Aalco EN 1.4021 / AISI 420 martensitic stainless steel bar, up to 160 mm.
(def stainless-420-bar (data
  (class "metal")
  (condition "Aalco EN 1.4021 / AISI 420 martensitic stainless steel bar, EN 10088-3:2005 up to 160 mm. Physical constants are typical reference values. No yield supplied: proof stress depends on heat-treated temper (500-600 MPa range).")
  (evidence "std/material-sources.json#stainless-420-bar")
  (E 200000) ; aalco-420; typical; Physical properties table, modulus of elasticity 200 GPa.
  (density 7750kg/m3) ; aalco-420; typical; Physical properties table, density 7.75 g/cm3.
  (k 24.9) ; aalco-420; typical; Physical properties table, thermal conductivity 24.9 W/m K.
))
(def stainless-420 stainless-420-bar) ; accepted compatibility alias
(def ss420 stainless-420-bar) ; accepted compatibility alias

; uhmw-pe: Ensinger TECAFINE PE 1000 natural, unfilled UHMW-PE machined stock shapes. Datasheet values, not valid for prints.
(def uhmw-pe-tecafine-pe1000-stock (data
  (class "plastic")
  (condition "Ensinger TECAFINE PE 1000 natural, unfilled ultra-high-molecular-weight polyethylene (PE-UHMW) machined stock shapes. Datasheet values, not valid for prints.")
  (evidence "std/material-sources.json#uhmw-pe-tecafine-pe1000-stock")
  (strength-kind "yield: datasheet typical")
  (E 700) ; ensinger-uhmw; typical; DIN EN ISO 527-1 tensile modulus.
  (density 930kg/m3) ; ensinger-uhmw; typical; ISO 1183 density 0.93 g/cm3.
  (yield 19) ; ensinger-uhmw; datasheet typical; DIN EN ISO 527-1 tensile strength at yield; no guaranteed minimum.
))
(def uhmw-pe uhmw-pe-tecafine-pe1000-stock) ; accepted compatibility alias
(def uhmw uhmw-pe-tecafine-pe1000-stock) ; accepted compatibility alias

; pvc: Georg Fischer Piping Systems PVC-U unplasticized rigid polyvinyl chloride, EN ISO 15493.
(def pvc-u-gfps-pipe (data
  (class "plastic")
  (condition "Georg Fischer Piping Systems unplasticized polyvinyl chloride (PVC-U / rigid PVC) piping material per EN ISO 15493. E is the specification's >2400 N/mm2 threshold (EN ISO 527-1). No yield supplied.")
  (evidence "std/material-sources.json#pvc-u-gfps-pipe")
  (E 2400) ; gfps-pvcu; typical; Section 2.2, tensile E-modulus >2400 N/mm2 (EN ISO 527-1).
  (density 1380kg/m3) ; gfps-pvcu; typical; Section 2.2, density 1.38 g/cm3 (ISO 1183-1).
))
(def pvc pvc-u-gfps-pipe) ; accepted compatibility alias
(def rigid-pvc pvc-u-gfps-pipe) ; accepted compatibility alias
(def pvc-u pvc-u-gfps-pipe) ; accepted compatibility alias

; aluminum-adc12: NADCA ANSI/AA 383.0 (JIS H 5302 ADC12 equivalent) die-cast aluminum alloy, as-cast separately die-cast specimens.
(def aluminum-adc12-die-cast (data
  (class "metal")
  (condition "NADCA ANSI/AA 383.0 (JIS H 5302 ADC12 equivalent) aluminum die casting alloy, Table A-3-2 typical as-cast values for separately die-cast specimens, not cut from production castings.")
  (evidence "std/material-sources.json#aluminum-adc12-die-cast")
  (strength-kind "yield: datasheet typical; tensile: datasheet typical")
  (E 71000) ; nadca-a383; typical; Table A-3-2, Young's modulus 71 GPa (10.3 Mpsi).
  (nu 0.33) ; nadca-a383; typical; Table A-3-2, Poisson's ratio 0.33.
  (density 2740kg/m3) ; nadca-a383; typical; Table A-3-2, density 2.74 g/cm3 (0.099 lb/in3).
  (yield 150) ; nadca-a383; datasheet typical; Table A-3-2, typical 0.2% offset yield strength 150 MPa (22 ksi) on separately die-cast bars.
  (tensile 310) ; nadca-a383; datasheet typical; Table A-3-2, typical ultimate tensile strength 310 MPa (45 ksi), separately cast specimens.
  (k 96.2) ; nadca-a383; typical; Table A-3-2, thermal conductivity 96.2 W/m K.
  (capacity 963) ; nadca-a383; typical; Table A-3-2, specific heat 963 J/kg C.
))
(def aluminum-adc12 aluminum-adc12-die-cast) ; accepted compatibility alias
(def adc12 aluminum-adc12-die-cast) ; accepted compatibility alias
(def aluminum-a383 aluminum-adc12-die-cast) ; accepted compatibility alias

; g10-fr4: Atlas Fibre FR-4 / NEMA G-10 (MIL-I-24768/27 Type GEE-F) woven fiberglass epoxy laminate.
(def g10-fr4-atlas-laminate (data
  (class "composite")
  (condition "Atlas Fibre FR-4 (MIL-I-24768/27 Type GEE-F / NEMA G-10/FR-4) woven fiberglass epoxy laminate. Orthotropic thermoset composite: density is specific gravity 1.85; E is UNSOURCED typical laminate flexural modulus (~2.7 Mpsi); brittle fracture strengths are not isotropic yield.")
  (evidence "std/material-sources.json#g10-fr4-atlas-laminate")
  (E 18600) ; UNSOURCED; unsourced; Typical NEMA G-10/FR-4 flexural modulus (~2.7 Mpsi); source does not tabulate E.
  (density 1850kg/m3) ; atlas-fr4; typical; Physical data table, specific gravity 1.85.
))
(def g10-fr4 g10-fr4-atlas-laminate) ; accepted compatibility alias
(def fr4 g10-fr4-atlas-laminate) ; accepted compatibility alias
(def garolite-g10 g10-fr4-atlas-laminate) ; accepted compatibility alias

(def stainless-316-ati (data
  (class "metal")
  (condition "ATI 316 (UNS S31600) austenitic stainless steel.")
  (evidence "std/material-sources.json#stainless-316-ati")
  (strength-kind "tensile: specification minimum")
  (density 8027kg/m3) ; ati-316-316l; typical; p7, Physical Properties, density 8.027 g/cm3.
  (tensile 515) ; ati-316-316l; specification minimum; Annealed plate, sheet and strip, minimum required by ASTM A240.
))
(def stainless-316 stainless-316-ati)

(def stainless-316l-ati (data
  (class "metal")
  (condition "ATI 316L (UNS S31603) low-carbon austenitic stainless steel.")
  (evidence "std/material-sources.json#stainless-316l-ati")
  (strength-kind "tensile: specification minimum")
  (density 8030kg/m3) ; ati-316l-product; typical; UNS S31603 product data, Density table, 8.03 g/cm3.
  (tensile 485) ; ati-316-316l; specification minimum; Annealed plate, sheet and strip, minimum required by ASTM A240.
))
(def stainless-316l stainless-316l-ati)

(def stainless-321-ati (data
  (class "metal")
  (condition "ATI 321 (UNS S32100) titanium-stabilized austenitic stainless steel.")
  (evidence "std/material-sources.json#stainless-321-ati")
  (density 7920kg/m3) ; ati-321; typical; p4, Density table, ATI 321 row, 7.92 g/cm3.
))
(def stainless-321 stainless-321-ati)

(def bronze-c51000-wieland (data
  (class "metal")
  (condition "Wieland Concast C51000 phosphor bronze, continuous cast and drawn.")
  (evidence "std/material-sources.json#bronze-c51000-wieland")
  (density 8860kg/m3) ; wieland-c510; typical; p4, Physical Properties table, density 8.86 g/cm3 at 20 C.
))
(def bronze-c51000 bronze-c51000-wieland)

; Family names and designations that identify stock, but give no grade-specific
; properties. These do not redirect (material ...) to a representative grade.
; A designation may name a metal family directly, e.g. 6061 is aluminum.
(def stock-classes (data
  (carbon-steel steel) (mild-steel steel) (steel-1018 steel)
  (aluminum aluminum) (aluminium aluminum) (stainless metal) (stainless-steel metal)
  (titanium metal) (iron metal) (zinc metal) (magnesium metal) (chromoly metal)
  ("6061" aluminum) ("7075" aluminum) ("5052" aluminum) ("5052-h32" aluminum)
  (rubber elastomer) (ceramic ceramic) (ferrite ceramic) (neodymium metal)
  (g10 composite) (pcb composite) (carbon-fiber composite) (carbon-fibre composite) (cfrp composite)
  (wood wood) (mdf wood) (plywood wood)
  (alu aluminum) (zamak metal) ("6063" aluminum) ("6082" aluminum) ("6005" aluminum) ("5083" aluminum) ("2024" aluminum)
  ("304" steel) ("316" steel) ("303" steel) ("420" steel) ("440c" steel) ("1018" steel)
  ("1045" steel) ("4130" steel) ("4140" steel) (spcc steel) (s235 steel) (s355 steel) ("42crmo4" steel) (en1 steel)
  (resin plastic) (plastic plastic) (nylon plastic) (asa plastic) (pe plastic) (tpe elastomer)
  (pei plastic) (pps plastic) (ldpe plastic) (pa plastic) (pa11 plastic) (hips plastic)
  (polyamide plastic) (pbt plastic) (lcp plastic) (ppa plastic) (phenolic plastic) (vinyl plastic) (polyester plastic)
  (polyphenylene plastic) (thermoplastic plastic) (polymer plastic) (polyacetal plastic)
  (elastomer elastomer) (epdm elastomer) (polyurethane elastomer) (pur elastomer) (neoprene elastomer) (chloroprene elastomer) (hnbr elastomer)
))

(def other-names (data
  (aluminium-6061 aluminum-6061)
  (al6061 aluminum-6061)
  (aluminum-6061-t6 aluminum-6061)
  (aluminum-6063-t5 aluminum-6063)
  (aluminum-5052-h32 aluminum-5052)
  (aluminum-7075-t6 aluminum-7075)
  (a36 steel)
  (steel-a36 steel)
  (astm-a36 steel)
  (aluminium-7075 aluminum-7075)
  (al7075 aluminum-7075)
  (ss304 stainless-304)
  (plexiglas pmma)
  (plexiglass pmma)
  (perspex pmma)
  (pc polycarbonate)
  (aluminium-6063 aluminum-6063)
  (aluminium-5052 aluminum-5052)
  (pp polypropylene)
  (nylon-66 nylon-pa66)
  (delrin pom)
  (ps polystyrene)
  (borosilicate borosilicate-glass)
  (soda-lime-glass glass)
  (carbide tungsten-carbide)
  ("17-4-ph" stainless-17-4ph)
  ("17-4" stainless-17-4ph)
  (s17400 stainless-17-4ph)
  (stainless-630 stainless-17-4ph)
  (c93200 bronze)
  (sae-660 bronze)
  (vmq silicone)
  (silicone-rubber silicone)
  (nylon-6 nylon-pa6)
  (pa-6 nylon-pa6)
  (polyamide-6 nylon-pa6)
  (sae-841 bronze-sae841)
  ("841-bronze" bronze-sae841)
  (oilite bronze-sae841)
  (nitrile nbr)
  (buna nbr)
  ("440c" stainless-440c)
  (aisi-440c stainless-440c)
  ("420" stainless-420)
  (aisi-420 stainless-420)
  (pe-uhmw uhmw-pe)
  (pe1000 uhmw-pe)
  (uhmwpe uhmw-pe)
  (upvc pvc)
  (polyvinyl-chloride pvc)
  (aluminium-adc12 aluminum-adc12)
  (a383 aluminum-adc12)
  (g10 g10-fr4)
  (g-10 g10-fr4)
  (fr-4 g10-fr4)))

; Source bibliography (individual facts; source documents are not vendored).
; prusa-pla: Prusa Polymers, Technical datasheet: Prusament PLA by Prusa Polymers. v1.1, 16-02-2022.
; https://prusament.com/wp-content/uploads/2022/10/PLA_Prusament_TDS_2021_10_EN.pdf
; prusa-petg: Prusa Polymers, Technical datasheet: Prusament PETG by Prusa Polymers. v1.1, 16-02-2022.
; https://storage.googleapis.com/prusa3d-content-prod-14e8-wordpress-prusament-prod/2023/10/9f8d2165-tds_prusament-petg_n_en.pdf
; ensinger-manual: Ensinger, Engineering plastics — The Manual. 10/12, E9911075A011GB.
; https://www.ensingerplastics.com/en-us/-/media/ensinger/files/document-teaser-files/brochures/shapes/engineering-plastics-manual-english.ashx
; ensinger-pet: Ensinger, TECAPET white material data. Undated live maker page; retrieved 2026-11-12.
; https://www.ensingerplastics.com/en/shapes/tecapet-white
; ensinger-peek: Ensinger, TECAPEEK natural material data. Undated live maker page; retrieved 2026-11-12.
; https://www.ensingerplastics.com/en/shapes/peek-tecapeek-natural
; ensinger-pp: Ensinger, TECAFINE PP natural material data. Undated live maker page; retrieved 2026-11-12.
; https://www.ensingerplastics.com/en-gb/shapes/tecafine-pp-natural
; ensinger-hdpe: Ensinger, TECAFINE PE 300 natural material data. Undated live maker page; retrieved 2026-11-12.
; https://www.ensingerplastics.com/en-sg/shapes/polyethylene-tecafine-pe-300-natural
; ensinger-ptfe: Ensinger, TECAFLON PTFE natural material data. Undated live maker page; retrieved 2026-11-12.
; https://www.ensingerplastics.com/en-gb/shapes/tecaflon-ptfe-natural
; khk-plastic: KHK, Gear Technical Reference: Design of Plastic Gears. Undated live page; retrieved 2026-11-12.
; https://khkgears.net/new/gear_knowledge/gear_technical_reference/design-of-plastic-gears.html
; polymaker-tds-tpu95: Polymaker, PolyFlex TPU95 Technical Data Sheet. v5.5, 2025-12-29.
; https://polymaker.com/wp-content/uploads/TDS_Polymaker_PolyFlex-TPU95_V5.5_2025_12_29_EN.pdf
; hydro-6061: Hydro, Alloy 6061. 2019/01 (2/2019).
; https://www.hydro.com/Document/Index?id=560718&name=Alloy+6061.pdf
; nasa-6061: NASA / R. F. Muraca and J. S. Whittick, Materials data handbook: Aluminum alloy 6061. NASA CR-123772, 2nd edition, May 1972.
; https://ntrs.nasa.gov/api/citations/19720022808/downloads/19720022808.pdf
; hydro-6005a-en: Hydro, Werkstoffdatenblatt: EN AW-6005A, Stranggepresste Profile. Rev.4, 03/2023.
; https://www.hydro.com/globalassets/08-about-hydro/hydro-worldwide/austria/nenzing/datenblatter-legierungen/hydro-en-aw-6005a/
; hydro-6005a-na: Hydro, Alloy 6005A. 2019/02 (3/2019).
; https://www.hydro.com/globalassets/01-products--services/extruded-profiles/americas/ena-resources/alloy-data-sheets/hydro_2019_data_sheet_6005a_revise_1.pdf
; hydro-6063-en: Hydro, Werkstoffdatenblatt: EN AW-6063, Stranggepresste Profile. Rev.4, 03/2023.
; https://www.hydro.com/globalassets/08-about-hydro/hydro-worldwide/austria/nenzing/datenblatter-legierungen/hydro-en-aw-6063/
; bluescope-5052: BlueScope Distribution, Aluminium 5052 Data Sheet. Undated; October 2022 URL edition.
; https://www.bluescopedistribution.com.au/wp-content/uploads/2022/10/Aluminium-5052-Data-Sheet-BlueScope-Distribution.pdf
; kaiser-sheet-plate: Kaiser Aluminum, Aluminum Sheet & Plate. KA-SP-AA5/6-1.09, January 2009.
; https://online.kaiseraluminum.com/depot/PublicProductInformation/Document/1010/Kaiser_Aluminum_Sheet___Plate.pdf
; kaiser-7075: Kaiser Aluminum, Sheet Coil & Plate Alloy 7075 — Technical Data. Rev.05/06.
; https://online.kaiseraluminum.com/depot/PublicProductInformation/Document/1017/Kaiser_Aluminum_7075_Sheet_Coil_and_Plate.pdf
; ssab-a36: SSAB, ASTM A36 — Mechanical Properties. Undated live maker page; retrieved 2026-11-12.
; https://www.ssab.com/en-us/brands-and-products/commercial-steel/structural-steel/astm-a36
; outokumpu-core: Outokumpu, Core range datasheet. 1560EN:4, November2022.
; https://www.outokumpu.com/-/media/files/products/core/outokumpu-core-range-datasheet.pdf?modified=20251117111909&revision=025e9931-a1d5-4c8f-8ff5-f881d38916da
; kme-c110: KME, Cu-ETP: Material data sheet. 01/2021.
; https://www.kme.com/fileadmin/DOWNLOADCENTER/COPPER%20DIVISON/4%20Industrial%20Rolled/3_Datasheets/Datasheets_NEW_2021/Cu-ETP_01_2021_e.pdf
; wieland-c260: Wieland Concast, Alloy C26000: 70/30 Brass. Mechanical properties per ASTM B927/B927M-23.
; https://www.concast.com/files/C26000.pdf
; kipp-iron: KIPP, EN-GJL-200 material properties. Undated live maker page; retrieved 2026-11-12.
; https://www.kippusa.com/en-us/en-gjl-200
; goodfellow-wc6co: Goodfellow, Tungsten Carbide-Cobalt Rod | WC94-Co6. Undated live maker page; retrieved 2026-11-12.
; https://www.goodfellow.com/usa/tungsten-carbide-cobalt-rod-group
; agc-soda-lime: AGC Glass Europe, SUNMAX Premium: Product factsheet. 08/2020.
; https://www.agc-yourglass.com/sites/default/files/agc_docs/Factsheet_Sunmax_0820_EN.pdf
; schott-borofloat-pdf: SCHOTT, BOROFLOAT 33 — Technical Data. Undated PDF mirrored by Edmund Optics; retrieved 2026-11-12.
; https://www.edmundoptics.com/ViewDocument/schott-borofloat-technical-data-sheet-english.pdf
; nist-water: NIST, NIST Chemistry WebBook SRD69: water, thermophysical properties. Live query293.15K,1bar; retrieved2026-11-12.
; https://webbook.nist.gov/cgi/fluid.cgi?Action=Data&Wide=on&ID=C7732185&Type=IsoBar&Digits=6&P=1&TLow=293.15&THigh=293.15&TInc=1&RefState=DEF&TUnit=K&PUnit=bar&DUnit=kg%2Fm3&HUnit=kJ%2Fkg&WUnit=m%2Fs&VisUnit=Pa*s&STUnit=N%2Fm
; ssab-questions: SSAB, 20 questions about steel. Undated live maker reference; retrieved 2026-11-12.
; https://www.ssab.com/en/support/product-material-data/steel/20-questions
; nasa-7075: NASA / R. F. Muraca and J. S. Whittick, Materials data handbook: Aluminum alloy7075. NASA CR-123773, 2nd edition, May1972.
; https://ntrs.nasa.gov/api/citations/19720022809/downloads/19720022809.pdf
; nasa-snp: NASA, Space Nuclear Propulsion Material Property Handbook. SNP-HDBK-0008, revision3.1, 08/05/2024.
; https://ntrs.nasa.gov/api/citations/20240004217/downloads/SNP-HDBK-0008_SNP-Material-Handbook.pdf?attachment=true
; nist-thermal: NBS / Daniel Gross, Data Sources for Parameters Used in Predictive Modeling of Fire Growth and Smoke Spread. NBSIR85-3223, September1985.
; https://tsapps.nist.gov/publication/get_pdf.cfm?pub_id=101567
; kaiser-6061: Kaiser Aluminum, Sheet Coil & Plate Alloy 6061 — Technical Data. Rev. 05/06.
; https://online.kaiseraluminum.com/depot/PublicProductInformation/Document/1015/Kaiser_Aluminum_5052_Sheet_Coil_and_Plate.pdf
; armco-17-4ph: Cleveland-Cliffs, ARMCO 17-4 PH Stainless Steel Product Data Bulletin (Euro). October 2022.
; https://www.aksteel.nl/files/downloads/clf_datasheet_armco_17-4_ph_pdb_euro_102022_89.pdf
; concast-c932: Wieland Concast, C93200 continuous cast: Leaded tin bronze. Mechanical properties per ASTM B505/B505M-23.
; https://www.concast.com/files/C93200.pdf
; wood-handbook-ch5: USDA Forest Products Laboratory / C. A. Senalik and B. Farber, Wood Handbook chapter 5: Mechanical properties of wood. FPL-GTR-282, 2021.
; https://research.fs.usda.gov/download/treesearch/62244.pdf
; wacker-elastosil: Wacker Chemie, Solid and liquid silicone rubber: product overview. 6858en/08.25.
; https://www.wacker.com/h/medias/6858-EN.pdf
; nationalbronze-841: National Bronze Mfg., SAE 841 Bronze Bearings (ASTM B438 Grade 1 Type II / MPIF CT-1000-K26). Undated live maker page; retrieved 2026-12-10.
; http://www.nationalbronze.com/sae-841-bronze-bearings.php
; fst-nbr-nb704816: Freudenberg Sealing Technologies, Material Datasheet 70 NBR NB704816. Version 03, 25.04.2025.
; https://products.fst.com/medialibrary/materialdatasheets/70%20NBR%20NB704816_en.pdf
; parker-v0747-75: Parker O-Ring Division, Material Report KT2156: Evaluation of Parker Compounds V1164-75 and V0747-75. 11/22/91, mirrored by Global O-Ring.
; https://www.globaloring.com/wp-content/uploads/2025/07/Parker-V0747-75.pdf
; aalco-440c: Aalco Metals, Stainless Steel 1.4125 / 440C Bar Datasheet (EN 10088-3:2005). Undated live datasheet; retrieved 2026-12-10.
; https://www.aalco.co.uk/datasheets/Stainless-Steel-14125-440C-Bar_312.ashx
; aalco-420: Aalco Metals, Stainless Steel 1.4021 / 420 Bar Datasheet (EN 10088-3:2005). Undated live datasheet; retrieved 2026-12-10.
; https://www.aalco.co.uk/datasheets/Stainless-Steel-14021-420-Bar_311.ashx
; ensinger-uhmw: Ensinger, TECAFINE PE 1000 natural material data. Undated live maker page; retrieved 2026-12-10.
; https://www.ensingerplastics.com/en-gb/shapes/polyethylene-tecafine-pe-1000-natural
; gfps-pvcu: Georg Fischer Piping Systems, System Specification for PVC-U metric piping systems. April 2023.
; https://www.gfps.com/content/dam/gfps/com/specifications/en/gfps-system-specification-pvcu-metric-en.pdf
; nadca-a383: NADCA, Product Specification Standards for Die Castings, Sec. 3 Table A-3-2 (Aluminum Die Casting Alloys: 383.0 / ADC12). 1994, mirrored by Auto Cast Inc.
; https://autocastinc.com/wp-content/uploads/2017/05/Aluminum.pdf
; atlas-fr4: Atlas Fibre, FR-4 MIL-I-24768/27 Type GEE-F Glass Epoxy Datasheet. 2024.
; https://www.atlasfibre.com/wp-content/uploads/2024/07/fr4-datasheet-2024.pdf
; ati-316-316l: ATI, ATI 316, ATI 316L, ATI 317, ATI 317L Technical Data Sheet. Version 1, 2014-02-18.
; https://www.atimaterials.com/Products/Documents/datasheets/stainless-specialty-steel/austenitic/ati_316_316l_317_317l_tds_en2_v1.pdf
; ati-321: ATI, ATI 321, ATI 347, ATI 348 Technical Data Sheet. Version 1, 2014-02-18.
; https://www.atimaterials.com/Products/Documents/datasheets/stainless-specialty-steel/austenitic/ati_321_347_348_tds_en2_v1.pdf
; wieland-c510: Wieland Concast, C51000 Continuous cast and drawn. Undated datasheet; mechanical properties cite ASTM B139/B139M-12(2017).
; https://www.concast.com/files/C51000.pdf
; ati-316l-product: ATI, ATI 316L Austenitic Stainless Steel. Undated manufacturer product data.
; https://www.atimaterials.com/Products/ati-316l
; roehm-plexiglas-gs: Roehm GmbH, PLEXIGLAS GS / PLEXIGLAS XT product description. Ref. No. 211-1, 04/25.
; https://www.plexiglas.de/files/plexiglas-content/pdf/technische-informationen/211-1-EN-PLEXIGLAS-GS-XT.pdf
