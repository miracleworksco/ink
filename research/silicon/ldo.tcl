# SKY130A Bandgap-Referenced Cap-Less Folded-Cascode LDO layout generator.
# All coordinates are integer nanometres on the 5 nm manufacturing grid.
proc rect {layers x1 y1 x2 y2} {
    global dx dy
    box values [expr {($x1+$dx)/5}]i [expr {($y1+$dy)/5}]i [expr {($x2+$dx)/5}]i [expr {($y2+$dy)/5}]i
    foreach layer $layers {paint $layer}
}

proc ldo_fet {type l w} {
    set cname "ldo_${type}_${l}_${w}"
    load $cname -silent
    set half [expr {$l / 2}]
    set diff_x [expr {$half + 700}]
    set cont_x [expr {$half + 350}]
    if {$type eq "p"} {
        rect nwell [expr {-$diff_x-300}] -500 [expr {$diff_x+300}] [expr {$w+500}]
    }
    rect ${type}diff -$diff_x 0 $diff_x $w
    rect poly -$half -950 $half [expr {$w+200}]
    foreach x [list -$cont_x $cont_x] {
        if {$w < 800} {
            rect {li m1} [expr {$x-220}] 50 [expr {$x+220}] [expr {$w-50}]
            set cy [expr {$w / 2}]
            rect [list ${type}dc mcon] [expr {$x-100}] [expr {$cy-100}] [expr {$x+100}] [expr {$cy+100}]
        } else {
            rect {li m1} [expr {$x-220}] 100 [expr {$x+220}] [expr {$w-100}]
            for {set y 250} {$y < $w} {incr y 500} {
                rect [list ${type}dc mcon] [expr {$x-100}] [expr {$y-100}] [expr {$x+100}] [expr {$y+100}]
            }
        }
    }
    rect {li m1} -300 -850 300 -350
    rect {pc mcon} -150 -700 150 -500
    save $cname
}

proc ldo_drop {x y net} {
    global ldo_track
    set at $ldo_track($net)
    if {$y >= $at} {
        rect m1 [expr {$x-220}] [expr {$at-220}] [expr {$x+220}] $y
    } else {
        rect m1 [expr {$x-220}] $y [expr {$x+220}] [expr {$at+220}]
    }
    rect via1 [expr {$x-200}] [expr {$at-200}] [expr {$x+200}] [expr {$at+200}]
}

proc ldo_rise_m3 {x y net} {
    global ldo_track
    set at $ldo_track($net)
    rect {m1 m2 m3} [expr {$x-400}] [expr {$y-400}] [expr {$x+400}] [expr {$y+400}]
    rect {via1 via2} [expr {$x-250}] [expr {$y-250}] [expr {$x+250}] [expr {$y+250}]
    rect m3 [expr {$x-300}] $y [expr {$x+300}] [expr {$at+400}]
    rect {m2 m3} [expr {$x-400}] [expr {$at-400}] [expr {$x+400}] [expr {$at+400}]
    rect via2 [expr {$x-250}] [expr {$at-250}] [expr {$x+250}] [expr {$at+250}]
}

proc ldo_make_res_unit {l_um} {
    load _ldo_res_tmp -silent
    box 0 0 0 0
    magic::gencell sky130::sky130_fd_pr__res_xhigh_po_1p41 r0 l $l_um w 1.41 m 1
    set rcell ""
    foreach c [cellname list allcells] {
        if {[string match "sky130_fd_pr__res_xhigh_po_1p41_*" $c]} {
            set rcell $c
            break
        }
    }
    if {$rcell eq ""} {error "failed to create resistor unit cell"}
    load $rcell
    save $rcell
    return $rcell
}

proc ldo_make_pass_bank {} {
    # 20-finger shared-diffusion PMOS pass bank: L=400 nm, W=10000 nm, pitch=1200 nm.
    # Even S/D columns (k=0,2,...,20) = VDD (source, strapped on top M1+M2).
    # Odd  S/D columns (k=1,3,...,19) = VOUT (drain, strapped on 3 horizontal M2 bars).
    # All 20 poly gates joined on bottom poly+li+m1 spine.
    load ldo_pass_bank_20 -silent
    set pitch 1200
    set w 10000
    set nf 20

    # Unified N-well inside the pass bank cell (required so pdiff stays PMOS on GDS export)
    rect nwell -800 -500 [expr {$nf * $pitch + 800}] [expr {$w + 500}]

    # Continuous shared pdiff
    rect pdiff -500 0 [expr {$nf * $pitch + 500}] $w

    # 20 poly gates + bottom poly spine
    for {set j 0} {$j < $nf} {incr j} {
        set xg [expr {$j * $pitch + 600}]
        rect poly [expr {$xg - 200}] -900 [expr {$xg + 200}] [expr {$w + 300}]
    }
    rect poly 400 -900 [expr {$nf * $pitch - 400}] -400
    rect {li m1} 300 -850 [expr {$nf * $pitch - 300}] -450
    for {set j 0} {$j < $nf} {incr j 2} {
        set xg [expr {$j * $pitch + 600}]
        rect {pc mcon} [expr {$xg - 100}] -750 [expr {$xg + 100}] -550
    }

    # 21 S/D contact columns
    for {set k 0} {$k <= $nf} {incr k} {
        set xk [expr {$k * $pitch}]
        rect li [expr {$xk - 180}] 100 [expr {$xk + 180}] [expr {$w - 100}]
        for {set y 350} {$y <= 9650} {incr y 600} {
            rect {pdc mcon} [expr {$xk - 100}] [expr {$y - 100}] [expr {$xk + 100}] [expr {$y + 100}]
        }
        if {$k % 2 == 0} {
            # VDD source column rises to top VDD M1+M2 bus
            rect m1 [expr {$xk - 180}] 100 [expr {$xk + 180}] 11300
            rect via1 [expr {$xk - 160}] 10740 [expr {$xk + 160}] 11060
        } else {
            # VOUT drain column meets 3 horizontal VOUT M2 bars via via1
            rect m1 [expr {$xk - 180}] 100 [expr {$xk + 180}] [expr {$w - 100}]
            foreach vy {2000 5000 8000} {
                rect m1 [expr {$xk - 240}] [expr {$vy - 240}] [expr {$xk + 240}] [expr {$vy + 240}]
                rect via1 [expr {$xk - 160}] [expr {$vy - 160}] [expr {$xk + 160}] [expr {$vy + 160}]
            }
        }
    }

    # Horizontal VDD M1+M2 bus above the bank (stops at x=24200, clear of right VOUT M3 trunk)
    rect m1 -600 10500 24200 11300
    rect m2 -1600 10500 24200 11300

    # Three horizontal VOUT M2 bars extending right to meet the VOUT M3 trunk
    foreach vy {2000 5000 8000} {
        rect m2 800 [expr {$vy - 300}] 26400 [expr {$vy + 300}]
    }

    save ldo_pass_bank_20
}

proc build_ldo {{make_ports 1} {unity_gain 0}} {
    global dx dy env ldo_track
    drc off
    units internal
    set dx 0
    set dy 0

    set side [expr {$env(MILLER_SIDE) * 1000}]
    set cellname_out [expr {$unity_gain ? "ldo_ug" : "ldo"}]

    # Create MOSFET unit cells
    foreach {type l w} {
        n 2000 4000
        n 1000 4000
        n 4000 1000
        n 2000 1000
        p 2000 6000
        p 2000 3000
        p 1000 6000
        p 4000 1500
        p 8000 600
    } {
        ldo_fet $type $l $w
    }
    ldo_make_pass_bank
    set res_cell [ldo_make_res_unit 20.0]

    load $cellname_out -silent

    # ------------------------------------------------------------------
    # 1. Horizontal M2 routing bus (y = 36000 .. 56000 nm)
    #    Signal tracks at 1000 nm pitch (y = 36000 .. 52000);
    #    Wide low-IR power tracks for VOUT (y = 53600) and VDD (y = 55400).
    # ------------------------------------------------------------------
    set y 36000
    foreach net {VGND VRS VNBIAS VPBIAS VSU1 VSU VNCAS VPCAS VTAIL VFB VREF VP1 VP2 VN1 VN1S VN2S VGATE VSENSE} {
        set ldo_track($net) $y
        if {!$unity_gain || $net ne "VFB"} {
            rect m2 1000 [expr {$y - 250}] 146000 [expr {$y + 250}]
        }
        incr y 1000
    }
    set ldo_track(VOUT) 54400
    rect m2 1000 53900 146000 54900
    set ldo_track(VDD) 56200
    rect m2 1000 55700 146000 56700

    if {$make_ports} {
        foreach {pname px idx} {VREF 1800 1 VSENSE 1800 2 VOUT 30700 3 VDD 4300 4 VGND 1800 5} {
            set py $ldo_track($pname)
            rect {} $px $py $px $py
            label $pname center m2
            port make $idx
        }
    }

    # ------------------------------------------------------------------
    # 2. 40-finger interdigitated PMOS pass device (2x20 banks)
    #    with continuous N-well (VDD) + P-sub (VGND) guard rings
    # ------------------------------------------------------------------
    set px 5200
    set py0 5800
    set py1 19800

    # Unified N-well enclosing both banks and N-well guard ring
    rect nwell 3000 3200 32200 32700

    # Place the two 20-finger PMOS pass banks
    foreach py [list $py0 $py1] {
        rect {} $px $py $px $py
        getcell ldo_pass_bank_20 child 0 0
    }

    # N-well (VDD) guard ring: bottom, top, left, right + central tap strip
    rect {nsd li m1} 3400 3600 31800 4200
    rect {nsc mcon}  3700 3800 31500 4000
    rect {nsd li m1} 3400 31700 31800 32300
    rect {nsc mcon}  3700 31900 31500 32100
    rect {nsd li m1} 3400 3600 4000 32300
    rect {nsc mcon}  3600 3900 3800 32000
    rect {nsd li m1} 31200 3600 31800 32300
    rect {nsc mcon}  31400 3900 31600 32000
    # Central N-well tap strip between Bank 0 VDD bus (17100) and Bank 1 gate (18900)
    rect {nsd li m1} 4000 17500 31200 18100
    rect {nsc mcon}  4300 17700 30900 17900
    # Tie N-well guard ring directly to Bank 0 and Bank 1 VDD M1 buses on left
    rect m1 3400 16300 4800 17100
    rect m1 3400 30300 4800 31100

    # Outer P-sub (VGND) isolation guard ring (600 nm outside N-well)
    rect {psd li m1} 1800 2000 33400 2600
    rect {psc mcon}  2100 2200 33100 2400
    rect {psd li m1} 1800 33300 33400 33900
    rect {psc mcon}  2100 33500 33100 33700
    rect {psd li m1} 1800 2000 2400 33900
    rect {psc mcon}  2000 2300 2200 33600
    rect {psd li m1} 32800 2000 33400 33900
    rect {psc mcon}  33000 2300 33200 33600
    # Tie P-sub guard ring top-left up to VGND M2 track (y = 36000)
    rect m1   1800 33300 2400 36220
    rect via1 1900 35800 2300 36200

    # Heavy VDD M3 vertical trunk (x = 3400..5200) joining Bank 0/1 VDD M2 to VDD M2 bus
    rect m3 3400 16300 5200 56800
    foreach vy [list [expr {$py0 + 10900}] [expr {$py1 + 10900}] $ldo_track(VDD)] {
        rect m2 3400 [expr {$vy - 450}] 5200 [expr {$vy + 450}]
        foreach vx {3850 4750} {
            rect via2 [expr {$vx - 200}] [expr {$vy - 200}] [expr {$vx + 200}] [expr {$vy + 200}]
        }
    }

    # Heavy VOUT M3 vertical trunk (x = 29800..31600) joining all 6 VOUT M2 bars to VOUT M2 bus
    rect m3 29800 [expr {$py0 + 1600}] 31600 55000
    foreach py [list $py0 $py1] {
        foreach dy_bar {2000 5000 8000} {
            set vy [expr {$py + $dy_bar}]
            foreach vx {30250 31150} {
                rect via2 [expr {$vx - 200}] [expr {$vy - 200}] [expr {$vx + 200}] [expr {$vy + 200}]
            }
        }
    }
    rect m2 29800 53900 31600 54900
    foreach vx {30250 31150} {
        rect via2 [expr {$vx - 200}] [expr {$ldo_track(VOUT) - 200}] [expr {$vx + 200}] [expr {$ldo_track(VOUT) + 200}]
    }

    # Pass device VGATE connection: M3 vertical riser at x = 6600 joining Bank 0 & Bank 1 gate M1 to VGATE M2 track
    set gx 6600
    foreach py [list $py0 $py1] {
        set gy [expr {$py - 650}]
        rect {m1 m2 m3} [expr {$gx - 400}] [expr {$gy - 350}] [expr {$gx + 400}] [expr {$gy + 350}]
        rect {via1 via2} [expr {$gx - 200}] [expr {$gy - 200}] [expr {$gx + 200}] [expr {$gy + 200}]
    }
    rect m3 [expr {$gx - 300}] [expr {$py0 - 650}] [expr {$gx + 300}] [expr {$ldo_track(VGATE) + 400}]
    rect {m2 m3} [expr {$gx - 400}] [expr {$ldo_track(VGATE) - 400}] [expr {$gx + 400}] [expr {$ldo_track(VGATE) + 400}]
    rect via2 [expr {$gx - 250}] [expr {$ldo_track(VGATE) - 250}] [expr {$gx + 250}] [expr {$ldo_track(VGATE) + 250}]

    # ------------------------------------------------------------------
    # 3. Matched xhigh_po_1p41 resistor bank (l=20 um)
    #    unity_gain=0 (6 units): [0: R_bias | 1: Rfb2_0, 2: Rfb1_0, 3: Rfb2_1 (B-A-B) | 4: Rz0, 5: Rz1]
    #    unity_gain=1 (5 units): [0: R_bias | 1..3: Rpre0..2 (3-series VOUT preload)  | 4: Rz0 (single)]
    # ------------------------------------------------------------------
    set res_x0 38500
    set res_pitch 4200
    set res_yc 14910
    set r_top [expr {$res_yc + 11000}]
    set r_bot [expr {$res_yc - 11000}]
    set r_guard_bot [expr {$res_yc - 12645}]

    proc ldo_rx {idx} {
        return [expr {38500 + $idx * 4200}]
    }

    set n_res [expr {$unity_gain ? 5 : 6}]
    for {set i 0} {$i < $n_res} {incr i} {
        set rx [ldo_rx $i]
        rect {} $rx $res_yc $rx $res_yc
        getcell $res_cell child 0 0
        rect mcon [expr {$rx - 200}] [expr {$r_guard_bot - 85}] [expr {$rx + 200}] [expr {$r_guard_bot + 85}]
        rect m1   [expr {$rx - 300}] [expr {$r_guard_bot - 150}] [expr {$rx + 300}] [expr {$r_guard_bot + 150}]
    }
    # Horizontal M1 VGND bus joining all resistor guard rings + rising to VGND M2 track
    rect m1 [expr {[ldo_rx 0] - 300}] [expr {$r_guard_bot - 150}] [expr {[ldo_rx [expr {$n_res - 1}]] + 300}] [expr {$r_guard_bot + 150}]
    set rg_tap_x [expr {[ldo_rx 0] - 2200}]
    rect m1 $rg_tap_x [expr {$r_guard_bot - 150}] [ldo_rx 0] [expr {$r_guard_bot + 150}]
    ldo_rise_m3 $rg_tap_x $r_guard_bot VGND

    # i=0: R_bias (VRS top <-> VGND bot)
    ldo_rise_m3 [ldo_rx 0] $r_top VRS
    rect m1 [expr {[ldo_rx 0] - 250}] $r_guard_bot [expr {[ldo_rx 0] + 250}] $r_bot

    if {$unity_gain} {
        # i=1,2,3: 3-series internal preload (VOUT -> NPRE1 -> NPRE2 -> VGND, ~14 uA)
        ldo_rise_m3 [ldo_rx 1] $r_top VOUT
        rect m1 [expr {[ldo_rx 1] - 300}] [expr {$r_bot - 250}] [expr {[ldo_rx 2] + 300}] [expr {$r_bot + 250}]
        rect m1 [expr {[ldo_rx 2] - 300}] [expr {$r_top - 250}] [expr {[ldo_rx 3] + 300}] [expr {$r_top + 250}]
        rect m1 [expr {[ldo_rx 3] - 250}] $r_guard_bot [expr {[ldo_rx 3] + 250}] $r_bot

        # i=4: single nulling resistor Rz0 (VGATE top <-> NMZ bot, ~28.6 kOhm for beta=1.0 PM >= 60 deg)
        ldo_rise_m3 [ldo_rx 4] $r_top VGATE
    } else {
        # i=1,2,3: B-A-B common-centroid feedback divider
        #   i=1 (Rfb2_0): top = NF2, bot = VFB
        #   i=2 (Rfb1_0): top = VSENSE, bot = VFB
        #   i=3 (Rfb2_1): top = NF2, bot = VGND
        # Join i=1 bot & i=2 bot on M1 -> VFB (rise on M3 from midpoint x between i=1 and i=2)
        rect m1 [expr {[ldo_rx 1] - 300}] [expr {$r_bot - 250}] [expr {[ldo_rx 2] + 300}] [expr {$r_bot + 250}]
        set vfb_x [expr {([ldo_rx 1] + [ldo_rx 2]) / 2}]
        ldo_rise_m3 $vfb_x $r_bot VFB

        # i=2 top -> VSENSE (rise directly on M3 at rx(2)!)
        ldo_rise_m3 [ldo_rx 2] $r_top VSENSE

        # i=1 top <-> i=3 top = NF2: rise to M2 at r_top and bridge on M2 at y = 29000 (above resistor guard ring)
        set nf2_y 29000
        foreach idx {1 3} {
            set rx [ldo_rx $idx]
            rect m1   [expr {$rx - 300}] [expr {$r_top - 300}] [expr {$rx + 300}] [expr {$r_top + 300}]
            rect via1 [expr {$rx - 200}] [expr {$r_top - 200}] [expr {$rx + 200}] [expr {$r_top + 200}]
            rect m2   [expr {$rx - 300}] [expr {$r_top - 300}] [expr {$rx + 300}] [expr {$nf2_y + 300}]
        }
        rect m2 [expr {[ldo_rx 1] - 300}] [expr {$nf2_y - 300}] [expr {[ldo_rx 3] + 300}] [expr {$nf2_y + 300}]

        # i=3 bot -> VGND guard bus
        rect m1 [expr {[ldo_rx 3] - 250}] $r_guard_bot [expr {[ldo_rx 3] + 250}] $r_bot

        # i=4,5: Rz0 || Rz1 (top = VGATE, bot = NMZ)
        rect m1 [expr {[ldo_rx 4] - 300}] [expr {$r_top - 250}] [expr {[ldo_rx 5] + 300}] [expr {$r_top + 250}]
        ldo_rise_m3 [ldo_rx 4] $r_top VGATE
        rect m1 [expr {[ldo_rx 4] - 300}] [expr {$r_bot - 250}] [expr {[ldo_rx 5] + 300}] [expr {$r_bot + 250}]
    }

    # ------------------------------------------------------------------
    # 4. Dual 32x32 um SKY130 MIM Compensation Capacitors (Xcm0, Xcm1)
    #    Bottom plates (M3) -> VOUT; Top plates (mimcap/mimcc/M4) -> NMZ.
    # ------------------------------------------------------------------
    set my 2000
    set mx0 66000
    set mx1 [expr {$mx0 + $side + 4000}]
    foreach mx [list $mx0 $mx1] {
        rect m3     [expr {$mx - 500}] [expr {$my - 500}] [expr {$mx + $side + 500}] [expr {$my + $side + 500}]
        rect mimcap $mx $my [expr {$mx + $side}] [expr {$my + $side}]
        # 2x2 mimcc via array on top plate near bottom-left of each cap
        foreach cx [list [expr {$mx + 1200}] [expr {$mx + 2600}]] {
            foreach cy [list [expr {$my + 1200}] [expr {$my + 2600}]] {
                rect mimcc [expr {$cx - 250}] [expr {$cy - 250}] [expr {$cx + 250}] [expr {$cy + 250}]
            }
        }
        rect m4 [expr {$mx + 800}] [expr {$my + 800}] [expr {$mx + 3000}] [expr {$my + 3000}]
    }
    # Join both M3 bottom plates -> VOUT M2 track via vertical M3 straps
    rect m3 [expr {$mx0 + $side}] [expr {$my + $side - 1500}] $mx1 [expr {$my + $side + 500}]
    set vout_cap_x [expr {$mx0 + 2000}]
    rect m3 [expr {$vout_cap_x - 500}] [expr {$my + $side}] [expr {$vout_cap_x + 500}] [expr {$ldo_track(VOUT) + 500}]
    rect m2 [expr {$vout_cap_x - 600}] [expr {$ldo_track(VOUT) - 500}] [expr {$vout_cap_x + 600}] [expr {$ldo_track(VOUT) + 500}]
    rect via2 [expr {$vout_cap_x - 250}] [expr {$ldo_track(VOUT) - 250}] [expr {$vout_cap_x + 250}] [expr {$ldo_track(VOUT) + 250}]

    # Join both M4 top plates together and land on NMZ (Rz bottom M1)
    set nmz_y [expr {$my + 1900}]
    set rz_last_idx [expr {$unity_gain ? 4 : 5}]
    set nmz_drop_x [expr {$unity_gain ? [ldo_rx 5] : [ldo_rx 5] + 2400}]
    set nmz_m4_x1 [expr {$unity_gain ? $nmz_drop_x - 450 : [ldo_rx 5] - 500}]
    rect m4 $nmz_m4_x1 [expr {$nmz_y - 450}] [expr {$mx1 + 3000}] [expr {$nmz_y + 450}]
    rect m1 [ldo_rx $rz_last_idx] [expr {$r_bot - 300}] [expr {$nmz_drop_x + 450}] [expr {$r_bot + 300}]
    rect m4 [expr {$nmz_drop_x - 450}] [expr {$nmz_y - 450}] [expr {$nmz_drop_x + 450}] [expr {$r_bot + 450}]
    rect {m1 m2 m3 m4} [expr {$nmz_drop_x - 450}] [expr {$r_bot - 450}] [expr {$nmz_drop_x + 450}] [expr {$r_bot + 450}]
    rect {via1 via2 via3} [expr {$nmz_drop_x - 250}] [expr {$r_bot - 250}] [expr {$nmz_drop_x + 250}] [expr {$r_bot + 250}]

    # ------------------------------------------------------------------
    # 5. MOSFET row above M2 bus (y_dev = 59500 nm)
    #    Left:  18 NMOS (common-centroid beta-multiplier B-B-A-B-B & diff pair A-B-B-A)
    #    Right: 12 PMOS in unified N-well
    # ------------------------------------------------------------------
    set y_dev 59500
    set x 3500
    # NMOS list: {cell l s g d pitch_after}
    set fb_net [expr {$unity_gain ? "VSENSE" : "VFB"}]
    set nmos_list [list \
        {ldo_n_2000_4000 2000 VRS   VNBIAS VPBIAS 4200} \
        {ldo_n_2000_4000 2000 VRS   VNBIAS VPBIAS 4200} \
        {ldo_n_2000_4000 2000 VGND  VNBIAS VNBIAS 4200} \
        {ldo_n_2000_4000 2000 VRS   VNBIAS VPBIAS 4200} \
        {ldo_n_2000_4000 2000 VRS   VNBIAS VPBIAS 4200} \
        {ldo_n_2000_4000 2000 VGND  VNBIAS VPCAS  5200} \
        {ldo_n_4000_1000 4000 VGND  VNCAS  VNCAS  5200} \
        {ldo_n_2000_4000 2000 VGND  VNBIAS VTAIL  4200} \
        [list ldo_n_2000_4000 2000 VTAIL $fb_net VP1 4200] \
        {ldo_n_2000_4000 2000 VTAIL VREF   VP2    4200} \
        {ldo_n_2000_4000 2000 VTAIL VREF   VP2    4200} \
        [list ldo_n_2000_4000 2000 VTAIL $fb_net VP1 4200] \
        {ldo_n_2000_4000 2000 VGND  VN1    VN1S   4200} \
        {ldo_n_2000_4000 2000 VGND  VN1    VN2S   3800} \
        {ldo_n_1000_4000 1000 VN1S  VNCAS  VN1    3400} \
        {ldo_n_1000_4000 1000 VN2S  VNCAS  VGATE  3400} \
        {ldo_n_1000_4000 1000 VGND  VNBIAS VSU    3800} \
        {ldo_n_2000_1000 2000 VGND  VSU    VPBIAS 0} \
    ]
    set n_left [expr {$x - 1700}]
    foreach item $nmos_list {
        lassign $item cname l s g d step
        set cont_x [expr {$l / 2 + 350}]
        rect {} $x $y_dev $x $y_dev
        getcell $cname child 0 0
        ldo_drop [expr {$x - $cont_x}] [expr {$y_dev + 400}] $s
        ldo_drop $x                    [expr {$y_dev - 500}] $g
        ldo_drop [expr {$x + $cont_x}] [expr {$y_dev + 400}] $d
        set n_right [expr {$x + $l / 2 + 700}]
        if {$step > 0} {incr x $step}
    }
    # Substrate tap bar above NMOS row
    rect {psd li m1} $n_left 65200 $n_right 65800
    rect {psc mcon}  [expr {$n_left + 300}] 65400 [expr {$n_right - 300}] 65600
    ldo_drop [expr {$n_right + 1200}] 65700 VGND
    rect m1 [expr {$n_right - 400}] 65200 [expr {$n_right + 1400}] 65800

    # PMOS list (12 devices in unified N-well)
    set x [expr {$n_right + 4500}]
    set p_left [expr {$x - 2000}]
    set pmos_list {
        {ldo_p_2000_6000 2000 VDD VPBIAS VNBIAS 4200}
        {ldo_p_2000_6000 2000 VDD VPBIAS VPBIAS 4200}
        {ldo_p_2000_6000 2000 VDD VPBIAS VNCAS  5200}
        {ldo_p_4000_1500 4000 VDD VPCAS  VPCAS  5200}
        {ldo_p_2000_6000 2000 VDD VPBIAS VP1    4200}
        {ldo_p_2000_3000 2000 VDD VPBIAS VP1    4200}
        {ldo_p_2000_6000 2000 VDD VPBIAS VP2    4200}
        {ldo_p_2000_3000 2000 VDD VPBIAS VP2    3800}
        {ldo_p_1000_6000 1000 VP1 VPCAS  VN1    3400}
        {ldo_p_1000_6000 1000 VP2 VPCAS  VGATE  7000}
        {ldo_p_8000_600  8000 VDD VGND   VSU1   10400}
        {ldo_p_8000_600  8000 VSU1 VGND  VSU    0}
    }
    foreach item $pmos_list {
        lassign $item cname l s g d step
        set cont_x [expr {$l / 2 + 350}]
        rect {} $x $y_dev $x $y_dev
        getcell $cname child 0 0
        ldo_drop [expr {$x - $cont_x}] [expr {$y_dev + 250}] $s
        ldo_drop $x                    [expr {$y_dev - 500}] $g
        ldo_drop [expr {$x + $cont_x}] [expr {$y_dev + 250}] $d
        set p_right [expr {$x + $l / 2 + 1000}]
        if {$step > 0} {incr x $step}
    }
    # Unified NWELL enclosing all PMOS + top NWELL tap
    rect nwell $p_left 59000 [expr {$p_right + 1600}] 68200
    rect {nsd li m1} [expr {$p_left + 400}] 66800 [expr {$p_right - 400}] 67400
    rect {nsc mcon}  [expr {$p_left + 700}] 67000 [expr {$p_right - 700}] 67200
    ldo_drop [expr {$p_right + 600}] 67300 VDD
    rect m1 [expr {$p_right - 800}] 66800 [expr {$p_right + 800}] 67400

    save $cellname_out
}

proc generate {} {
    build_ldo 1
    gds write ldo.gds
    feedback save feedback.txt
    puts COMPLETE
}
if {![info exists ::SILICON_LIB]} {
    if {[catch generate msg]} {puts stderr $errorInfo}
    quit -noprompt
}
