# SKY130A Kuijk CMOS-BJT Bandgap Voltage Reference layout generator.
# All coordinates are integer nanometres on the 5 nm manufacturing grid.
proc rect {layers x1 y1 x2 y2} {
    global dx dy
    box values [expr {($x1+$dx)/5}]i [expr {($y1+$dy)/5}]i [expr {($x2+$dx)/5}]i [expr {($y2+$dy)/5}]i
    foreach layer $layers {paint $layer}
}

# type is n, p, or nlvt (low-threshold NMOS: the gate is painted nfetlvt, which Magic writes with lvtn).
proc fet {type l w} {
    set cname "${type}_${l}_${w}"
    set lvt [expr {$type eq "nlvt"}]
    if {$lvt} {set type n}
    load $cname -silent
    set half [expr {$l / 2}]
    set diff_x [expr {$half + 700}]
    set cont_x [expr {$half + 350}]
    if {$type eq "p"} {
        rect nwell [expr {-$diff_x-300}] -500 [expr {$diff_x+300}] [expr {$w+500}]
    }
    rect ${type}diff -$diff_x 0 $diff_x $w
    rect poly -$half -950 $half [expr {$w+200}]
    if {$lvt} {rect nfetlvt -$half 0 $half $w}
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

proc drop {x y net} {
    global track
    set at $track($net)
    if {$y >= $at} {
        rect m1 [expr {$x-220}] [expr {$at-220}] [expr {$x+220}] $y
    } else {
        rect m1 [expr {$x-220}] $y [expr {$x+220}] [expr {$at+220}]
    }
    rect via1 [expr {$x-200}] [expr {$at-200}] [expr {$x+200}] [expr {$at+200}]
}

proc rise_m3 {x y net} {
    global track
    set at $track($net)
    rect {m1 m2 m3} [expr {$x-400}] [expr {$y-400}] [expr {$x+400}] [expr {$y+400}]
    rect {via1 via2} [expr {$x-250}] [expr {$y-250}] [expr {$x+250}] [expr {$y+250}]
    rect m3 [expr {$x-300}] $y [expr {$x+300}] [expr {$at+400}]
    rect {m2 m3} [expr {$x-400}] [expr {$at-400}] [expr {$x+400}] [expr {$at+400}]
    rect via2 [expr {$x-250}] [expr {$at-250}] [expr {$x+250}] [expr {$at+250}]
}

proc make_res_unit {l_um} {
    load _res_tmp -silent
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

proc build_bandgap {{make_ports 1}} {
    global dx dy env track
    drc off
    units internal
    set dx 0
    set dy 0

    # Create MOSFET unit cells
    foreach {type l w} {
        n 4000 4000
        nlvt 1000 6000
        n 1000 4000
        n 2000 1000
        p 2000 6000
        p 1500 6000
        p 8000 600
    } {
        fet $type $l $w
    }

    # Create matched xhigh_po_1p41 resistor unit cell
    set res_cell [make_res_unit 20.0]

    load bandgap -silent
    set pnp_path "/foss/pdks/sky130A/libs.ref/sky130_fd_pr/mag/sky130_fd_pr__rf_pnp_05v5_W3p40L3p40"

    # ------------------------------------------------------------------
    # 1. M2 horizontal routing bus (y = 30000 .. 41000 nm, 1000 nm pitch)
    # ------------------------------------------------------------------
    #    The slot after VD1 is left empty so every other track keeps its position.
    set y 30000
    foreach net {VGND VA VB VD1 {} VNBIAS VGP VTAIL VSU VREF VSU1 VDD} {
        if {$net ne ""} {
            set track($net) $y
            rect m2 1000 [expr {$y-250}] 102000 [expr {$y+250}]
        }
        incr y 1000
    }
    if {$make_ports} {
        # Top-level port labels on M2 (VDD, VGND, VREF)
        foreach {pname idx} {VREF 1 VDD 2 VGND 3} {
            set py $track($pname)
            rect {} 1800 $py 1800 $py
            label $pname center m2
            port make $idx
        }
    }

    # ------------------------------------------------------------------
    # 2. 3x3 common-centroid vertical PNP array (Q1 center, 8x Q2 perimeter)
    #    Each W3p40L3p40 is 6700 x 6700 nm, pitch 7500 nm.
    # ------------------------------------------------------------------
    set pnp_x0 2000
    set pnp_y0 2000
    set pnp_pitch 7500
    for {set row 0} {$row < 3} {incr row} {
        set py [expr {$pnp_y0 + $row * $pnp_pitch}]
        for {set col 0} {$col < 3} {incr col} {
            set px [expr {$pnp_x0 + $col * $pnp_pitch}]
            rect {} $px $py $px $py
            getcell $pnp_path child 0 0

            # Tie Base (li y=5490..5755) + Collector (li y=6075..6570) to M1 VGND
            rect mcon [expr {$px+3150}] [expr {$py+5535}] [expr {$px+3550}] [expr {$py+5705}]
            rect mcon [expr {$px+3150}] [expr {$py+6250}] [expr {$px+3550}] [expr {$py+6420}]
            rect m1   [expr {$px+2900}] [expr {$py+5470}] [expr {$px+3800}] [expr {$py+6500}]

            # Emitter center M1 pad is [1825..4875], center (3350, 3350)
            set ex [expr {$px + 3350}]
            set ey [expr {$py + 3350}]
            if {$row == 1 && $col == 1} {
                # Center Q1 emitter -> VA via M1->via1->M2->via2->M3
                rect {m1 m2 m3} [expr {$ex-400}] [expr {$ey-400}] [expr {$ex+400}] [expr {$ey+400}]
                rect {via1 via2} [expr {$ex-250}] [expr {$ey-250}] [expr {$ex+250}] [expr {$ey+250}]
            } else {
                # Perimeter Q2 emitters -> VE2 ring on M2
                rect m1   [expr {$ex-350}] [expr {$ey-350}] [expr {$ex+350}] [expr {$ey+350}]
                rect via1 [expr {$ex-200}] [expr {$ey-200}] [expr {$ex+200}] [expr {$ey+200}]
            }
        }
        # Horizontal M1 VGND strap joining all 3 PNPs in this row
        rect m1 1000 [expr {$py+5900}] [expr {$pnp_x0 + 2*$pnp_pitch + 3800}] [expr {$py+6450}]
    }
    # Vertical M1 VGND spine along left of PNP array up to VGND M2 track
    rect m1 1000 [expr {$pnp_y0 + 5900}] 1600 [expr {$track(VGND) + 250}]
    rect via1 1100 [expr {$track(VGND) - 200}] 1500 [expr {$track(VGND) + 200}]

    # Q2 VE2 ring on M2 (connects all 8 perimeter emitters)
    set qx0 [expr {$pnp_x0 + 3350}]
    set qx2 [expr {$pnp_x0 + 2*$pnp_pitch + 3350}]
    set qy0 [expr {$pnp_y0 + 3350}]
    set qy2 [expr {$pnp_y0 + 2*$pnp_pitch + 3350}]
    rect m2 [expr {$qx0-250}] [expr {$qy0-250}] [expr {$qx2+250}] [expr {$qy0+250}]
    rect m2 [expr {$qx0-250}] [expr {$qy2-250}] [expr {$qx2+250}] [expr {$qy2+250}]
    rect m2 [expr {$qx0-250}] [expr {$qy0-250}] [expr {$qx0+250}] [expr {$qy2+250}]
    rect m2 [expr {$qx2-250}] [expr {$qy0-250}] [expr {$qx2+250}] [expr {$qy2+250}]

    # Q1 VA routing on M3 straight up over Q2 ring to VA M2 track
    set q1x [expr {$pnp_x0 + $pnp_pitch + 3350}]
    set q1y [expr {$pnp_y0 + $pnp_pitch + 3350}]
    rect m3 [expr {$q1x-300}] $q1y [expr {$q1x+300}] [expr {$track(VA)+400}]
    rect {m2 m3} [expr {$q1x-400}] [expr {$track(VA)-400}] [expr {$q1x+400}] [expr {$track(VA)+400}]
    rect via2 [expr {$q1x-250}] [expr {$track(VA)-250}] [expr {$q1x+250}] [expr {$track(VA)+250}]

    # ------------------------------------------------------------------
    # 3. Matched 9-unit xhigh_po_1p41 resistor bank (l=20 um)
    #    Cell local coords: centered at (0,0), guard y=[-12910..+12910],
    #    top M1 R1 center (0, +11000), bot M1 R2 center (0, -11000).
    #    Order: [R2a1, R2a2, R2a3 | R1_0, R1_1, R1_2 | R2b1, R2b2, R2b3]
    # ------------------------------------------------------------------
    set res_x0 29500
    set res_pitch 4200
    set res_yc 14910
    set r_top [expr {$res_yc + 11000}]
    set r_bot [expr {$res_yc - 11000}]
    set r_guard_bot [expr {$res_yc - 12645}]

    for {set i 0} {$i < 9} {incr i} {
        set rx [expr {$res_x0 + $i * $res_pitch}]
        rect {} $rx $res_yc $rx $res_yc
        getcell $res_cell child 0 0
        # Guard ring bottom substrate contact to VGND M1 bus
        rect mcon [expr {$rx-200}] [expr {$r_guard_bot-85}] [expr {$rx+200}] [expr {$r_guard_bot+85}]
        rect m1   [expr {$rx-300}] [expr {$r_guard_bot-150}] [expr {$rx+300}] [expr {$r_guard_bot+150}]
    }
    # Horizontal M1 VGND bus joining all 9 resistor guard rings + tying to VGND spine via M2
    set rg_left [expr {$res_x0 - 300}]
    set rg_right [expr {$res_x0 + 8 * $res_pitch + 300}]
    rect m1 $rg_left [expr {$r_guard_bot-150}] $rg_right [expr {$r_guard_bot+150}]
    # Connect resistor guard VGND up to VGND M2 track via M3 (zero M1 collision)
    set vgnd_tap_x [expr {$res_x0 - 2100}]
    rect m1 $vgnd_tap_x [expr {$r_guard_bot-150}] $res_x0 [expr {$r_guard_bot+150}]
    rise_m3 $vgnd_tap_x $r_guard_bot VGND

    # Helper for resistor center X
    proc rx_of {idx} {
        return [expr {29500 + $idx * 4200}]
    }

    # R2a serpentine (i = 0, 1, 2): VREF -> [0] -> NA1 -> [1] -> NA2 -> [2] -> VA
    rise_m3 [rx_of 0] $r_top VREF
    rect m1 [expr {[rx_of 0]-300}] [expr {$r_bot-250}] [expr {[rx_of 1]+300}] [expr {$r_bot+250}]
    rect m1 [expr {[rx_of 1]-300}] [expr {$r_top-250}] [expr {[rx_of 2]+300}] [expr {$r_top+250}]
    rise_m3 [rx_of 2] $r_bot VA

    # R1 parallel (i = 3, 4, 5): VB (top) <-> VE2 (bot)
    rect m1 [expr {[rx_of 3]-300}] [expr {$r_top-250}] [expr {[rx_of 5]+300}] [expr {$r_top+250}]
    rise_m3 [rx_of 4] $r_top VB
    rect m1 [expr {[rx_of 3]-300}] [expr {$r_bot-250}] [expr {[rx_of 5]+300}] [expr {$r_bot+250}]
    # Connect R1 bot (VE2) to Q2 VE2 M2 ring at y = qy0 (5350 nm)!
    set x3 [rx_of 3]
    rect m1   [expr {$x3-350}] [expr {$r_bot-350}] [expr {$x3+350}] [expr {$r_bot+350}]
    rect via1 [expr {$x3-200}] [expr {$r_bot-200}] [expr {$x3+200}] [expr {$r_bot+200}]
    rect m2   [expr {$x3-250}] [expr {$r_bot-250}] [expr {$x3+250}] [expr {$qy0+250}]
    rect m2   [expr {$qx2-250}] [expr {$qy0-250}] [expr {$x3+250}] [expr {$qy0+250}]

    # R2b serpentine (i = 6, 7, 8): VREF -> [6] -> NB1 -> [7] -> NB2 -> [8] -> VB
    rise_m3 [rx_of 6] $r_top VREF
    rect m1 [expr {[rx_of 6]-300}] [expr {$r_bot-250}] [expr {[rx_of 7]+300}] [expr {$r_bot+250}]
    rect m1 [expr {[rx_of 7]-300}] [expr {$r_top-250}] [expr {[rx_of 8]+300}] [expr {$r_top+250}]
    rise_m3 [rx_of 8] $r_bot VB

    # ------------------------------------------------------------------
    # 3b. 12x12 um SKY130 MIM Miller compensation capacitor (VGP <-> VREF)
    #     Placed in open bay x=68000..80000, y=10000..22000 nm.
    #     Bottom plate (M3) -> VREF; top plate (mimcap via mimcc+M4) -> VGP.
    # ------------------------------------------------------------------
    set mx 74000
    set my 10000
    set mr 6000
    rect m3     [expr {$mx-$mr-500}] [expr {$my-500}] [expr {$mx+$mr+500}] [expr {$my+2*$mr+500}]
    rect mimcap [expr {$mx-$mr}]     $my              [expr {$mx+$mr}]     [expr {$my+2*$mr}]
    # Bottom plate (M3) straight up to VREF M2 track at x = 70000
    rect m3      69600 [expr {$my+2*$mr}] 70400 [expr {$track(VREF)+400}]
    rect {m2 m3} 69600 [expr {$track(VREF)-400}] 70400 [expr {$track(VREF)+400}]
    rect via2    69750 [expr {$track(VREF)-250}] 70250 [expr {$track(VREF)+250}]
    # Top plate (mimcc -> M4) straight up to VGP M2 track at x = 76000
    rect mimcc   75750 [expr {$my+2*$mr-1250}] 76250 [expr {$my+2*$mr-750}]
    rect m4      75600 [expr {$my+2*$mr-1500}] 76400 [expr {$track(VGP)+450}]
    rect {m2 m3 m4} 75550 [expr {$track(VGP)-450}] 76450 [expr {$track(VGP)+450}]
    rect {via2 via3} 75750 [expr {$track(VGP)-250}] 76250 [expr {$track(VGP)+250}]

    # ------------------------------------------------------------------
    # 4. MOSFET row above M2 bus (y_dev = 43500 nm)
    #    Left: 6 NMOS (x = 4500 .. 28000 nm): tail mirror, LVT input pair, startup
    #    Right: 14 PMOS in unified nwell (x = 32500 .. 94500 nm)
    # ------------------------------------------------------------------
    set y_dev 43500
    set x 5000
    # NMOS list: {cell l s g d pitch_after}
    set nmos_list {
        {n_4000_4000 4000 VGND VNBIAS VNBIAS 6400}
        {n_4000_4000 4000 VGND VNBIAS VTAIL  5000}
        {nlvt_1000_6000 1000 VTAIL VB VD1    3400}
        {nlvt_1000_6000 1000 VTAIL VA VGP    3400}
        {n_1000_4000 1000 VGND VREF   VSU    4000}
        {n_2000_1000 2000 VGND VSU    VGP    0}
    }
    set n_left [expr {$x - 2700}]
    foreach item $nmos_list {
        lassign $item cname l s g d step
        set cont_x [expr {$l / 2 + 350}]
        rect {} $x $y_dev $x $y_dev
        getcell $cname child 0 0
        drop [expr {$x - $cont_x}] [expr {$y_dev + 400}] $s
        drop $x                    [expr {$y_dev - 500}] $g
        drop [expr {$x + $cont_x}] [expr {$y_dev + 400}] $d
        set n_right [expr {$x + $l / 2 + 700}]
        if {$step > 0} {incr x $step}
    }
    # Substrate tap bar above NMOS row
    rect {psd li m1} $n_left 50800 $n_right 51400
    rect {psc mcon}  [expr {$n_left+300}] 51000 [expr {$n_right-300}] 51200
    drop [expr {$n_right + 1200}] 51300 VGND
    rect m1 [expr {$n_right - 400}] 50800 [expr {$n_right + 1400}] 51400

    # PMOS list: {cell l s g d pitch_after}: mirror load, tail bias, output, startup
    set x 33500
    set pmos_list {
        {p_2000_6000 2000 VDD   VD1  VD1    4400}
        {p_2000_6000 2000 VDD   VD1  VD1    4400}
        {p_2000_6000 2000 VDD   VD1  VGP    4400}
        {p_2000_6000 2000 VDD   VD1  VGP    4200}
        {p_1500_6000 1500 VDD   VGP  VNBIAS 3800}
        {p_1500_6000 1500 VDD   VGP  VNBIAS 3800}
        {p_1500_6000 1500 VDD   VGP  VREF   3800}
        {p_1500_6000 1500 VDD   VGP  VREF   3800}
        {p_1500_6000 1500 VDD   VGP  VREF   3800}
        {p_1500_6000 1500 VDD   VGP  VREF   3800}
        {p_1500_6000 1500 VDD   VGP  VREF   3800}
        {p_1500_6000 1500 VDD   VGP  VREF   7200}
        {p_8000_600  8000 VDD   VGND VSU1  10400}
        {p_8000_600  8000 VSU1  VGND VSU   0}
    }
    set p_left [expr {$x - 2000}]
    foreach item $pmos_list {
        lassign $item cname l s g d step
        set cont_x [expr {$l / 2 + 350}]
        rect {} $x $y_dev $x $y_dev
        getcell $cname child 0 0
        drop [expr {$x - $cont_x}] [expr {$y_dev + 250}] $s
        drop $x                    [expr {$y_dev - 500}] $g
        drop [expr {$x + $cont_x}] [expr {$y_dev + 250}] $d
        set p_right [expr {$x + $l / 2 + 1000}]
        if {$step > 0} {incr x $step}
    }
    # Unified NWELL enclosing all PMOS + top NWELL tap
    rect nwell $p_left 43000 [expr {$p_right + 1600}] 52200
    rect {nsd li m1} [expr {$p_left + 400}] 50800 [expr {$p_right - 400}] 51400
    rect {nsc mcon}  [expr {$p_left + 700}] 51000 [expr {$p_right - 700}] 51200
    drop [expr {$p_right + 600}] 51300 VDD
    rect m1 [expr {$p_right - 800}] 50800 [expr {$p_right + 800}] 51400

    save bandgap
}

proc generate {} {
    build_bandgap 1
    gds write bandgap.gds
    feedback save feedback.txt
    puts COMPLETE
}
if {![info exists ::SILICON_LIB]} {
    if {[catch generate msg]} {puts stderr $errorInfo}
    quit -noprompt
}
