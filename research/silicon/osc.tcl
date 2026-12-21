# SKY130A Bandgap-Biased Ping-Pong RC Relaxation Oscillator (osc) layout generator.
# All coordinates are integer nanometres on the 5 nm manufacturing grid.
# Floorplan (~149 x 63.3 um, [1.0, 1.885] to [150.0, 65.2] um):
#   - Bottom-left:  Common-centroid A-B-A 3-unit xhigh_po_1p41 divider (l=20 um)
#   - Bottom-mid:   Matched 22x22 um MIM ping-pong ramp caps (Xca, Xcb) + 12x12 um Miller cap (Xccomp)
#   - Bottom-right: Single clean row of all 29 NMOS (gates facing up, collision-free M1 drops) + P-sub tap
#   - Center:       26-track exact-span M2 horizontal routing bus (y = 28.5..52.25 um, 950 nm pitch)
#                   with zero dead stubs on high-Z comparator and ramp nodes
#   - Top:          Single unified-NWELL row of all 46 PMOS (gates facing down) + NWELL tap

proc rect {layers x1 y1 x2 y2} {
    global dx dy
    box values [expr {($x1+$dx)/5}]i [expr {($y1+$dy)/5}]i [expr {($x2+$dx)/5}]i [expr {($y2+$dy)/5}]i
    foreach layer $layers {paint $layer}
}

proc osc_m2_span {net x1 x2} {
    global osc_m2_lo osc_m2_hi
    if {![info exists osc_m2_lo($net)] || $x1 < $osc_m2_lo($net)} {set osc_m2_lo($net) $x1}
    if {![info exists osc_m2_hi($net)] || $x2 > $osc_m2_hi($net)} {set osc_m2_hi($net) $x2}
}

proc osc_fet {type l w gate_top} {
    set suffix [expr {$gate_top ? "t" : "b"}]
    set cname "osc_${type}_${l}_${w}_${suffix}"
    load $cname -silent
    set half [expr {$l / 2}]
    # Ensure >= 180 nm LI/M1 clearance between S/D strips and gate head even at L=150 nm,
    # and >= 85 nm LI enclosure of licon on all 4 sides (li.5 >= 80 nm).
    set cont_x [expr {max($half + 350, 520)}]
    set diff_x [expr {$cont_x + 350}]
    if {$type eq "p"} {
        rect nwell [expr {-$diff_x-300}] -500 [expr {$diff_x+300}] [expr {$w+500}]
    }
    rect ${type}diff -$diff_x 0 $diff_x $w

    # Gate poly + widened head on bus-facing side
    if {$gate_top} {
        rect poly -$half -200 $half [expr {$w + 950}]
        set gh_x [expr {max($half, 220)}]
        rect poly -$gh_x [expr {$w + 300}] $gh_x [expr {$w + 950}]
        set gy [expr {$w + 600}]
    } else {
        rect poly -$half -950 $half [expr {$w + 200}]
        set gh_x [expr {max($half, 220)}]
        rect poly -$gh_x -950 $gh_x -300
        set gy -600
    }
    rect li       -170 [expr {$gy - 170}] 170 [expr {$gy + 170}]
    rect m1       -160 [expr {$gy - 160}] 160 [expr {$gy + 160}]
    rect {pc mcon} -85 [expr {$gy - 85}]   85 [expr {$gy + 85}]

    # S/D contact columns (170 nm licon/mcon, 85 nm LI enclosure on all edges, 75 nm M1 enclosure)
    foreach x [list -$cont_x $cont_x] {
        if {$w < 800} {
            rect li [expr {$x-170}] 0  [expr {$x+170}] $w
            rect m1 [expr {$x-160}] 50 [expr {$x+160}] [expr {$w-50}]
            set cy [expr {$w / 2}]
            rect [list ${type}dc mcon] [expr {$x-85}] [expr {$cy-85}] [expr {$x+85}] [expr {$cy+85}]
        } else {
            rect li [expr {$x-170}] 80  [expr {$x+170}] [expr {$w-80}]
            rect m1 [expr {$x-160}] 100 [expr {$x+160}] [expr {$w-100}]
            for {set y 250} {$y < $w} {incr y 500} {
                rect [list ${type}dc mcon] [expr {$x-85}] [expr {$y-85}] [expr {$x+85}] [expr {$y+85}]
            }
        }
    }
    save $cname
    return $cname
}

proc osc_drop {x y net} {
    global osc_track
    set at $osc_track($net)
    if {$y >= $at} {
        rect m1 [expr {$x-160}] [expr {$at-200}] [expr {$x+160}] $y
    } else {
        rect m1 [expr {$x-160}] $y [expr {$x+160}] [expr {$at+200}]
    }
    rect m1   [expr {$x-180}] [expr {$at-200}] [expr {$x+180}] [expr {$at+200}]
    rect via1 [expr {$x-160}] [expr {$at-160}] [expr {$x+160}] [expr {$at+160}]
    osc_m2_span $net [expr {$x-300}] [expr {$x+300}]
}

proc osc_rise_m3 {x y net} {
    global osc_track
    set at $osc_track($net)
    rect {m1 m2 m3} [expr {$x-380}] [expr {$y-380}] [expr {$x+380}] [expr {$y+380}]
    rect {via1 via2} [expr {$x-200}] [expr {$y-200}] [expr {$x+200}] [expr {$y+200}]
    rect m3 [expr {$x-260}] $y [expr {$x+260}] [expr {$at+380}]
    rect {m2 m3} [expr {$x-380}] [expr {$at-380}] [expr {$x+380}] [expr {$at+380}]
    rect via2 [expr {$x-200}] [expr {$at-200}] [expr {$x+200}] [expr {$at+200}]
    osc_m2_span $net [expr {$x-400}] [expr {$x+400}]
}

proc osc_make_res_unit {l_um} {
    load _osc_res_tmp -silent
    box 0 0 0 0
    magic::gencell sky130::sky130_fd_pr__res_xhigh_po_1p41 r0 l $l_um w 1.41 m 1
    set rcell ""
    foreach c [cellname list allcells] {
        if {[string match "sky130_fd_pr__res_xhigh_po_1p41_*" $c]} {
            set rcell $c
            break
        }
    }
    if {$rcell eq ""} {error "failed to create osc resistor unit cell"}
    load $rcell
    save $rcell
    return $rcell
}

proc build_osc {{make_ports 1}} {
    global dx dy env osc_track osc_m2_lo osc_m2_hi
    drc off
    units internal
    set dx 0
    set dy 0
    array unset osc_m2_lo
    array unset osc_m2_hi

    foreach {type l w gtop} {
        n 2000 4000 1
        n 2000 2000 1
        n 2000 1000 1
        n 1000 4000 1
        n 1000 2000 1
        n 500  2000 1
        n 500  1000 1
        n 300  4000 1
        n 150  4000 1
        n 150  2000 1
        n 150  1000 1
        p 1000 8000 0
        p 6000 600  0
        p 500  6000 0
        p 500  2000 0
        p 500  1000 0
        p 150  4000 0
        p 150  2000 0
    } {
        osc_fet $type $l $w $gtop
    }

    set res_cell [osc_make_res_unit 20.0]

    load osc -silent

    # ------------------------------------------------------------------
    # 1. Assign Y tracks for the 26-track M2 bus (y = 28500..52250 nm, 950 nm pitch).
    #    Each M2 track is painted at the end ONLY over its connected [x_min, x_max] span,
    #    cutting dead parasitic C on VCA/VCB/comparator nodes by 2x-5x.
    #    Top-level interface nets extend to x = 1000 nm on the left edge for clean hookup.
    # ------------------------------------------------------------------
    set y 28500
    foreach net {
        VGND VREF VBUF VNBIAS VTAILO VODIODE VSU
        ENB VCA VCB CMAN CMAO CMBN CMBO
        VMID VGP VTAILA VTAILB CMAB CMBB
        Q QB OUTB OUT EN VDD
    } {
        set osc_track($net) $y
        incr y 950
    }
    foreach pname {EN VREF OUT VDD VGND} {
        osc_m2_span $pname 1000 2400
    }

    # ------------------------------------------------------------------
    # 2. Common-centroid A-B-A 3-unit xhigh_po_1p41 divider (l=20 um)
    # ------------------------------------------------------------------
    set res_yc 14910
    set r_top [expr {$res_yc + 11000}]
    set r_bot [expr {$res_yc - 11000}]
    set r_guard_bot [expr {$res_yc - 12645}]

    proc osc_rx {idx} {return [expr {5500 + $idx * 4200}]}

    for {set i 0} {$i < 3} {incr i} {
        set rx [osc_rx $i]
        rect {} $rx $res_yc $rx $res_yc
        getcell $res_cell child 0 0
        rect mcon [expr {$rx-200}] [expr {$r_guard_bot-85}] [expr {$rx+200}] [expr {$r_guard_bot+85}]
        rect m1   [expr {$rx-300}] [expr {$r_guard_bot-150}] [expr {$rx+300}] [expr {$r_guard_bot+150}]
    }
    rect m1 2700 [expr {$r_guard_bot-150}] [expr {[osc_rx 2]+300}] [expr {$r_guard_bot+150}]
    osc_rise_m3 3000 $r_guard_bot VGND

    osc_rise_m3 [osc_rx 0] $r_top VBUF
    rect m1 [expr {[osc_rx 1]-300}] [expr {$r_top-250}] [expr {[osc_rx 2]+300}] [expr {$r_top+250}]
    osc_rise_m3 [expr {([osc_rx 1] + [osc_rx 2]) / 2}] $r_top VMID
    rect m1 [expr {[osc_rx 1]-250}] $r_guard_bot [expr {[osc_rx 1]+250}] $r_bot
    foreach idx {0 2} {
        set rx [osc_rx $idx]
        rect m1   [expr {$rx-300}] [expr {$r_bot-300}] [expr {$rx+300}] [expr {$r_bot+300}]
        rect via1 [expr {$rx-180}] [expr {$r_bot-180}] [expr {$rx+180}] [expr {$r_bot+180}]
    }
    rect m2 [expr {[osc_rx 0]-300}] [expr {$r_bot-250}] [expr {[osc_rx 2]+300}] [expr {$r_bot+250}]

    # ------------------------------------------------------------------
    # 3. Matched 22x22 um MIM ping-pong ramp caps (Xca, Xcb) & 12x12 um Miller cap (Xccomp)
    # ------------------------------------------------------------------
    foreach {cname x1 y1 side bot_net top_net bot_rx top_rx} {
        Xca    19000  3500 22000 VGND VCA  23000 37000
        Xcb    44000  3500 22000 VGND VCB  48000 62000
        Xccomp 70000  3500 12000 VBUF VGP  73000 79000
    } {
        set x2 [expr {$x1 + $side}]
        set y2 [expr {$y1 + $side}]
        rect m3     [expr {$x1-500}] [expr {$y1-500}] [expr {$x2+500}] [expr {$y2+500}]
        rect mimcap $x1 $y1 $x2 $y2

        set yb $osc_track($bot_net)
        rect m3      [expr {$bot_rx-300}] $y2 [expr {$bot_rx+300}] [expr {$yb+380}]
        rect {m2 m3} [expr {$bot_rx-380}] [expr {$yb-380}] [expr {$bot_rx+380}] [expr {$yb+380}]
        rect via2    [expr {$bot_rx-200}] [expr {$yb-200}] [expr {$bot_rx+200}] [expr {$yb+200}]
        osc_m2_span $bot_net [expr {$bot_rx-400}] [expr {$bot_rx+400}]

        set yt $osc_track($top_net)
        rect mimcc       [expr {$top_rx-250}] [expr {$y2-1250}] [expr {$top_rx+250}] [expr {$y2-750}]
        rect m4          [expr {$top_rx-350}] [expr {$y2-1500}] [expr {$top_rx+350}] [expr {$yt+400}]
        rect {m2 m3 m4}  [expr {$top_rx-400}] [expr {$yt-400}] [expr {$top_rx+400}] [expr {$yt+400}]
        rect {via2 via3} [expr {$top_rx-220}] [expr {$yt-220}] [expr {$top_rx+220}] [expr {$yt+220}]
        osc_m2_span $top_net [expr {$top_rx-400}] [expr {$top_rx+400}]
    }

    # ------------------------------------------------------------------
    # 4. All 46 PMOS in unified-NWELL row above M2 bus (y_p = 54500).
    #    Every adjacent pair satisfies diff_x_i + diff_x_{i+1} + 310 nm <= step (difftap.3 >= 270 nm).
    # ------------------------------------------------------------------
    set y_p 54500
    set x 5000
    set pmos_list {
        {osc_p_6000_600_b  6000 600  VDD    ENB     _VSU1_L 7800}
        {osc_p_6000_600_b  6000 600  _VSU1_R ENB    VSU     5200}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VBUF    2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VBUF    2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VBUF    2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VBUF    2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VBUF    2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VBUF    2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VNBIAS  2800}
        {osc_p_1000_8000_b 1000 8000 VDD VODIODE VODIODE 2800}
        {osc_p_1000_8000_b 1000 8000 VDD VODIODE VODIODE 2800}
        {osc_p_1000_8000_b 1000 8000 VDD VODIODE VGP     2800}
        {osc_p_1000_8000_b 1000 8000 VDD VODIODE VGP     2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VCA     2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VCA     2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VCA     2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VCB     2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VCB     2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VCB     2800}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VTAILA  2700}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VTAILA  2700}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VTAILA  2700}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VTAILA  2700}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     CMAB    2700}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VTAILB  2700}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VTAILB  2700}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VTAILB  2700}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     VTAILB  2700}
        {osc_p_1000_8000_b 1000 8000 VDD VGP     CMBB    2500}
        {osc_p_500_6000_b  500  6000 VTAILA VCA  CMAN    2300}
        {osc_p_500_6000_b  500  6000 VTAILA VCA  CMAN    2300}
        {osc_p_500_6000_b  500  6000 VTAILA VMID CMAO    2300}
        {osc_p_500_6000_b  500  6000 VTAILA VMID CMAO    2300}
        {osc_p_500_6000_b  500  6000 VTAILB VCB  CMBN    2300}
        {osc_p_500_6000_b  500  6000 VTAILB VCB  CMBN    2300}
        {osc_p_500_6000_b  500  6000 VTAILB VMID CMBO    2300}
        {osc_p_500_6000_b  500  6000 VTAILB VMID CMBO    2300}
        {osc_p_500_2000_b  500  2000 VDD    EN   VGP     2300}
        {osc_p_500_1000_b  500  1000 VDD    EN   CMAB    2300}
        {osc_p_500_1000_b  500  1000 VDD    EN   CMBB    2200}
        {osc_p_150_2000_b  150  2000 VDD    EN   ENB     2050}
        {osc_p_150_2000_b  150  2000 VDD    CMAB Q       2050}
        {osc_p_150_2000_b  150  2000 VDD    QB   Q       2050}
        {osc_p_150_2000_b  150  2000 VDD    CMBB QB      2050}
        {osc_p_150_2000_b  150  2000 VDD    Q    QB      2050}
        {osc_p_150_2000_b  150  2000 VDD    EN   QB      2050}
        {osc_p_150_2000_b  150  2000 VDD    Q    OUTB    2050}
        {osc_p_150_4000_b  150  4000 VDD    OUTB OUT     0}
    }
    set p_left [expr {$x - 4000}]
    array set local_x {}
    set pmos_drops {}
    foreach item $pmos_list {
        lassign $item cname l w s g d step
        set cont_x [expr {max($l / 2 + 350, 520)}]
        rect {} $x $y_p $x $y_p
        getcell $cname child 0 0

        if {[string match "_*" $s]} {
            set local_x($s) [expr {$x - $cont_x}]
        } else {
            osc_drop [expr {$x - $cont_x}] [expr {$y_p + 200}] $s
            lappend pmos_drops [list [expr {$x - $cont_x}] [expr {$osc_track($s) - 200}]]
        }
        osc_drop $x [expr {$y_p - 600}] $g
        lappend pmos_drops [list $x [expr {$osc_track($g) - 200}]]
        if {[string match "_*" $d]} {
            set local_x($d) [expr {$x + $cont_x}]
        } else {
            osc_drop [expr {$x + $cont_x}] [expr {$y_p + 200}] $d
            lappend pmos_drops [list [expr {$x + $cont_x}] [expr {$osc_track($d) - 200}]]
        }

        set p_right [expr {$x + $cont_x + 350}]
        if {$step > 0} {incr x $step}
    }

    rect m1 [expr {$local_x(_VSU1_L)-160}] [expr {$y_p + 100}] [expr {$local_x(_VSU1_R)+160}] [expr {$y_p + 500}]

    # Unified NWELL enclosing all 46 PMOS + top NWELL tap bar tied to VDD M2 track
    rect nwell $p_left 54000 [expr {$p_right + 1500}] 65200
    rect {nsd li m1} [expr {$p_left + 400}] 63800 [expr {$p_right - 400}] 64400
    rect {nsc mcon}  [expr {$p_left + 700}] 64000 [expr {$p_right - 700}] 64200
    set ptap_x [expr {$p_right + 700}]
    rect m1 [expr {$p_right - 600}] 63800 [expr {$ptap_x + 180}] 64400
    osc_drop $ptap_x 64100 VDD
    lappend pmos_drops [list $ptap_x [expr {$osc_track(VDD) - 200}]]

    # ------------------------------------------------------------------
    # 5. All 29 NMOS in ONE clean row below M2 bus (y_n = 20000).
    #    Each NMOS advances in 50 nm steps if needed so every upward M1 drop clears
    #    every overlapping downward PMOS M1 drop by >= 580 nm and diff spacing >= 310 nm.
    # ------------------------------------------------------------------
    set y_n 20000
    set x 69500
    set nmos_list {
        {osc_n_2000_4000_t 2000 4000 VGND   VNBIAS VNBIAS 3800}
        {osc_n_2000_4000_t 2000 4000 VGND   VNBIAS VTAILO 3800}
        {osc_n_2000_4000_t 2000 4000 VGND   VNBIAS VTAILO 3800}
        {osc_n_2000_2000_t 2000 2000 VTAILO VBUF   VODIODE 3800}
        {osc_n_2000_2000_t 2000 2000 VTAILO VREF   VGP    3050}
        {osc_n_500_2000_t  500  2000 VGND   ENB    VNBIAS 2500}
        {osc_n_1000_4000_t 1000 4000 VGND   VBUF   VSU    2800}
        {osc_n_1000_2000_t 1000 2000 VGND   ENB    VSU    3300}
        {osc_n_2000_1000_t 2000 1000 VGND   VSU    VGP    2900}
        {osc_n_150_4000_t  150  4000 VGND   Q      VCA    2050}
        {osc_n_150_2000_t  150  2000 VGND   ENB    VCA    2050}
        {osc_n_150_4000_t  150  4000 VGND   QB     VCB    2050}
        {osc_n_150_2000_t  150  2000 VGND   ENB    VCB    2200}
        {osc_n_500_2000_t  500  2000 VGND   CMAN   CMAN   2300}
        {osc_n_500_2000_t  500  2000 VGND   CMAN   CMAO   2300}
        {osc_n_500_1000_t  500  1000 VGND   ENB    CMAO   2200}
        {osc_n_300_4000_t  300  4000 VGND   CMAO   CMAB   2200}
        {osc_n_500_2000_t  500  2000 VGND   CMBN   CMBN   2300}
        {osc_n_500_2000_t  500  2000 VGND   CMBN   CMBO   2300}
        {osc_n_500_1000_t  500  1000 VGND   ENB    CMBO   2200}
        {osc_n_300_4000_t  300  4000 VGND   CMBO   CMBB   2100}
        {osc_n_150_1000_t  150  1000 VGND   EN     ENB    2050}
        {osc_n_150_1000_t  150  1000 VGND   QB     _NN1A_L 2050}
        {osc_n_150_1000_t  150  1000 _NN1A_R CMAB  Q      2050}
        {osc_n_150_1000_t  150  1000 VGND   EN     _NN2B_L 2050}
        {osc_n_150_1000_t  150  1000 _NN2B_R Q     _NN2A_L 2050}
        {osc_n_150_1000_t  150  1000 _NN2A_R CMBB  QB     2050}
        {osc_n_150_1000_t  150  1000 VGND   Q      OUTB   2050}
        {osc_n_150_2000_t  150  2000 VGND   OUTB   OUT    0}
    }
    set n_left ""
    foreach item $nmos_list {
        lassign $item cname l w s g d step
        set cont_x [expr {max($l / 2 + 350, 520)}]

        while {1} {
            set ok 1
            foreach {ox net} [list [expr {$x - $cont_x}] $s $x $g [expr {$x + $cont_x}] $d] {
                if {[string match "_*" $net]} continue
                set ny_max [expr {$osc_track($net) + 200}]
                foreach pd $pmos_drops {
                    lassign $pd px py_min
                    if {abs($ox - $px) < 580 && $ny_max >= ($py_min - 250)} {
                        set ok 0
                        break
                    }
                }
                if {!$ok} break
            }
            if {$ok} break
            incr x 50
        }

        if {$n_left eq ""} {set n_left [expr {$x - $cont_x - 350}]}
        rect {} $x $y_n $x $y_n
        getcell $cname child 0 0

        if {[string match "_*" $s]} {
            set local_x($s) [expr {$x - $cont_x}]
        } else {
            osc_drop [expr {$x - $cont_x}] [expr {$y_n + $w - 200}] $s
        }
        osc_drop $x [expr {$y_n + $w + 600}] $g
        if {[string match "_*" $d]} {
            set local_x($d) [expr {$x + $cont_x}]
        } else {
            osc_drop [expr {$x + $cont_x}] [expr {$y_n + $w - 200}] $d
        }

        set n_right [expr {$x + $cont_x + 350}]
        if {$step > 0} {incr x $step}
    }

    foreach {kl kr} {_NN1A_L _NN1A_R _NN2B_L _NN2B_R _NN2A_L _NN2A_R} {
        rect m1 [expr {$local_x($kl)-160}] [expr {$y_n + 200}] [expr {$local_x($kr)+160}] [expr {$y_n + 600}]
    }

    # P-sub tap bar below NMOS row (y = 18000..18600 nm)
    rect {psd li m1} $n_left 18000 $n_right 18600
    rect {psc mcon}  [expr {$n_left+300}] 18200 [expr {$n_right-300}] 18400
    set ntap_x [expr {$n_right + 800}]
    rect m1 [expr {$n_right - 300}] 18000 [expr {$ntap_x + 180}] 18600
    osc_drop $ntap_x 18300 VGND

    # Paint each M2 bus track strictly over its connected span (zero dead stubs);
    # widen outer VGND and VDD power rails to 900 nm (extending outward) for low IR drop.
    foreach net [array names osc_track] {
        set ty $osc_track($net)
        if {$net eq "VGND"} {
            rect m2 $osc_m2_lo($net) [expr {$ty-660}] $osc_m2_hi($net) [expr {$ty+240}]
        } elseif {$net eq "VDD"} {
            rect m2 $osc_m2_lo($net) [expr {$ty-240}] $osc_m2_hi($net) [expr {$ty+660}]
        } else {
            rect m2 $osc_m2_lo($net) [expr {$ty-240}] $osc_m2_hi($net) [expr {$ty+240}]
        }
    }

    if {$make_ports} {
        foreach {pname idx} {EN 1 VREF 2 OUT 3 VDD 4 VGND 5} {
            set py $osc_track($pname)
            rect {} 1800 $py 1800 $py
            label $pname center m2
            port make $idx
        }
    }

    save osc
}

proc generate {} {
    build_osc 1
    gds write osc.gds
    feedback save feedback.txt
    puts COMPLETE
}
if {![info exists ::SILICON_LIB]} {
    if {[catch generate msg]} {puts stderr $errorInfo}
    quit -noprompt
}
