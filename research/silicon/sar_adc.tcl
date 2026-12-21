# SKY130A 6-Bit Charge-Redistribution SAR ADC physical layout generator.
# Footprint: ~150 x 76 um (fits cleanly in upper region of tt_analog_1x2.def).
# Architecture:
#   - Bottom-left: Verified StrongARM comparator (comparator.tcl), gated VCM
#     divider (2x sky130_fd_pr__res_xhigh_po_1p41 L=3 um), top-plate TG switch,
#     sample delay chain, and binary-sized bottom-plate analog switches (4x BP5,
#     2x BP4, 1x BP3..0, BPD).
#   - Right: Symmetric 8x8 binary-weighted MIM capacitor DAC (64x 2.4x2.4 um units,
#     32:16:8:4:2:1:1) + 20x20 um MIM VCM decoupling capacitor.
#   - Upper-left (3 standard-cell rows): 14-DFF static CMOS SAR FSM, bit register,
#     2-NOR SR latch, comparator clock gate, and rail-to-rail output buffers.
#   - Strict 3-band Manhattan channel router (Band 0 NMOS-only, Band 1 shared,
#     Band 2 PMOS-only) with formal zero-M1-collision assertion on every FET column.

set _sar_dir [file dirname [info script]]
set _prev_lib [info exists ::SILICON_LIB]
set ::SILICON_LIB 1
source [file join $_sar_dir comparator.tcl]
if {!$_prev_lib} {unset ::SILICON_LIB}

proc sar_rect {layers x1 y1 x2 y2} {
    global dx dy
    box values [expr {($x1+$dx)/5}]i [expr {($y1+$dy)/5}]i [expr {($x2+$dx)/5}]i [expr {($y2+$dy)/5}]i
    foreach layer $layers {paint $layer}
}

proc sar_fet {type w gate_side} {
    # Compact L=150 nm FET cell on 1460 nm column pitch.
    # Pin M1 centers: left S/D = -410, gate = 0, right S/D = +410 nm.
    set cname "sarfet_${type}_${w}_${gate_side}"
    if {$cname in [cellname list allcells]} {return $cname}
    load $cname -silent
    set half 75
    set cx 410
    set diff_x 580
    if {$type eq "p"} {
        sar_rect nwell [expr {-$diff_x-300}] -450 [expr {$diff_x+300}] [expr {$w+450}]
    }
    sar_rect ${type}diff -$diff_x 0 $diff_x $w
    foreach x [list -$cx $cx] {
        sar_rect li [expr {$x-120}] 50 [expr {$x+120}] [expr {$w-50}]
        sar_rect m1 [expr {$x-130}] 50 [expr {$x+130}] [expr {$w-50}]
        if {$w < 800} {
            set cy [expr {$w / 2}]
            sar_rect [list ${type}dc mcon] [expr {$x-100}] [expr {$cy-100}] [expr {$x+100}] [expr {$cy+100}]
        } else {
            for {set y 220} {$y <= $w - 220} {incr y 400} {
                sar_rect [list ${type}dc mcon] [expr {$x-100}] [expr {$y-100}] [expr {$x+100}] [expr {$y+100}]
            }
        }
    }
    if {$gate_side eq "top"} {
        sar_rect poly -$half -150 $half [expr {$w+250}]
        sar_rect poly -210 [expr {$w+250}] 210 [expr {$w+670}]
        sar_rect li   -200 [expr {$w+290}] 200 [expr {$w+630}]
        sar_rect m1   -130 [expr {$w+290}] 130 [expr {$w+630}]
        sar_rect {pc mcon} -100 [expr {$w+360}] 100 [expr {$w+560}]
    } else {
        sar_rect poly -$half -250 $half [expr {$w+150}]
        sar_rect poly -210 -670 210 -250
        sar_rect li   -200 -630 200 -290
        sar_rect m1   -130 -630 130 -290
        sar_rect {pc mcon} -100 -560 100 -360
    }
    save $cname
    return $cname
}

proc sar_make_res3 {} {
    if {"sar_res_xhigh_3u" in [cellname list allcells]} {return "sar_res_xhigh_3u"}
    set before [cellname list allcells]
    load _tmp_sar_res -silent
    box 0 0 0 0
    magic::gencell sky130::sky130_fd_pr__res_xhigh_po_1p41 r0 l 3.0 w 1.41 m 1
    set rcell ""
    foreach c [cellname list allcells] {
        if {[string match "sky130_fd_pr__res_xhigh_po_1p41_*" $c] && ($c ni $before)} {
            set rcell $c
            break
        }
    }
    if {$rcell eq ""} {error "failed to create L=3um xhigh_po resistor cell"}
    load $rcell
    cellname rename $rcell sar_res_xhigh_3u
    save sar_res_xhigh_3u
    return sar_res_xhigh_3u
}

# ----------------------------------------------------------------------
# 3-Band Symbolic Row-Based CMOS Placer & Left-Edge Channel Router
#   Any net that appears in opposite-polarity TG gate pairs (e.g. CLK2/CLKB,
#   SB/SBB, S0..S5/S0_B..S5_B) is automatically split into bottom (N) and
#   top (P) M2 tracks inside a row and unified on its vertical M3 trunk!
# ----------------------------------------------------------------------
proc sar_reset_router {} {
    global SAR_FETS SAR_ROW_Y SAR_ROW_X SAR_COL_PITCH SAR_NET_ROWS SAR_M3_X
    global SAR_ROW_CFG SAR_M3_RESERVED SAR_EXTRA_PINS
    array unset SAR_FETS
    array unset SAR_ROW_Y
    array unset SAR_ROW_X
    array unset SAR_NET_ROWS
    array unset SAR_M3_X
    array unset SAR_ROW_CFG
    array unset SAR_EXTRA_PINS
    set SAR_M3_RESERVED {}
    set SAR_COL_PITCH 1460
}

proc sar_init_row {row x_start y_base n_max p_max} {
    global SAR_ROW_Y SAR_ROW_X SAR_ROW_CFG
    set SAR_ROW_Y($row) $y_base
    set SAR_ROW_X($row) $x_start
    set SAR_ROW_CFG($row) [list $x_start $y_base $n_max $p_max]
}

proc sar_add_extra_pin {row x net} {
    global SAR_EXTRA_PINS SAR_NET_ROWS
    lappend SAR_EXTRA_PINS($row) [list $x $net]
    set SAR_NET_ROWS($net,$row) 1
}

proc sar_place_col {row n_spec p_spec} {
    global SAR_ROW_X SAR_COL_PITCH SAR_FETS
    set x $SAR_ROW_X($row)
    incr SAR_ROW_X($row) $SAR_COL_PITCH
    lappend SAR_FETS($row) [list $x $n_spec $p_spec]
    return $x
}

proc sar_add_inv {row a y {big 0}} {
    set wn [expr {$big ? 1200 : 600}]
    set wp [expr {$big ? 2400 : 1200}]
    sar_place_col $row [list $wn VGND $a $y] [list $wp VDD $a $y]
}

proc sar_add_nand2 {row a b y pfx} {
    set n1 "${pfx}_n1"
    sar_place_col $row [list 1000 $n1 $a $y] [list 1200 VDD $a $y]
    sar_place_col $row [list 1000 VGND $b $n1] [list 1200 VDD $b $y]
}

proc sar_add_nor2 {row a b y pfx} {
    set p1 "${pfx}_p1"
    sar_place_col $row [list 600 VGND $a $y] [list 2000 VDD $a $p1]
    sar_place_col $row [list 600 VGND $b $y] [list 2000 $p1 $b $y]
}

proc sar_add_mux2 {row s sb d0 d1 y} {
    sar_place_col $row [list 600 $d0 $sb $y] [list 1200 $d0 $s $y]
    sar_place_col $row [list 600 $d1 $s  $y] [list 1200 $d1 $sb $y]
}

proc sar_add_dff_r {row clk clkb rn d q qb pfx} {
    set m1 "${pfx}_m1"
    set m2 "${pfx}_m2"
    set m3 "${pfx}_m3"
    set s1 "${pfx}_s1"
    sar_place_col $row [list 600 $d $clkb $m1] [list 1200 $d $clk $m1]
    sar_add_nand2 $row $m1 $rn $m2 "${pfx}_mnd"
    sar_add_inv   $row $m2 $m3 0
    sar_place_col $row [list 600 $m3 $clk $m1] [list 1200 $m3 $clkb $m1]
    sar_place_col $row [list 600 $m2 $clk $s1] [list 1200 $m2 $clkb $s1]
    sar_add_inv   $row $s1 $q 0
    sar_add_nand2 $row $q $rn $qb "${pfx}_snd"
    sar_place_col $row [list 600 $qb $clkb $s1] [list 1200 $qb $clk $s1]
}

proc sar_add_bp_sw {row vin bp sb sbb b_b pfx} {
    set mp "${pfx}_mp"
    set mn "${pfx}_mn"
    sar_place_col $row [list 2000 $vin $sb $bp]  [list 4000 $vin $sbb $bp]
    sar_place_col $row [list 2000 $mn  $b_b $bp] [list 4000 $mp  $b_b $bp]
    sar_place_col $row [list 2000 VGND $sbb $mn] [list 4000 VDD  $sb  $mp]
}

proc sar_via1 {x y} {
    sar_rect m1   [expr {$x - 130}] [expr {$y - 165}] [expr {$x + 130}] [expr {$y + 165}]
    sar_rect m2   [expr {$x - 165}] [expr {$y - 130}] [expr {$x + 165}] [expr {$y + 130}]
    sar_rect via1 [expr {$x - 130}] [expr {$y - 130}] [expr {$x + 130}] [expr {$y + 130}]
}

proc sar_via2 {x y} {
    sar_rect m2   [expr {$x - 280}] [expr {$y - 150}] [expr {$x + 280}] [expr {$y + 150}]
    sar_rect m3   [expr {$x - 280}] [expr {$y - 280}] [expr {$x + 280}] [expr {$y + 280}]
    sar_rect via2 [expr {$x - 150}] [expr {$y - 150}] [expr {$x + 150}] [expr {$y + 150}]
}

proc sar_realize_rows {rows} {
    global SAR_ROW_CFG SAR_ROW_X SAR_COL_PITCH SAR_FETS SAR_EXTRA_PINS SAR_NET_ROWS SAR_M3_X
    global SAR_ROW_TRACK_Y SAR_ROW_XMIN SAR_ROW_XMAX SAR_TOP_Y SAR_M3_RESERVED
    array unset SAR_ROW_TRACK_Y
    array unset SAR_ROW_XMIN
    array unset SAR_ROW_XMAX

    # Right-side M3 power trunks on exact 900 nm grid (2500 + 117*900 = 107800, 108700)
    # Safely right of all digital rows (r1/r2/r3 end <= 105.9 um)!
    set vdd_r  107800
    set vgnd_r 108700

    # Nets that appear in complementary TG gate pairs and therefore get split N (bottom) / P (top)
    # M2 rails inside a row when needed, unified by their vertical M3 trunk!
    set split_nets {CLK2 CLKB SB SBB S5 S5_B S4 S4_B S3 S3_B S2 S2_B S1 S1_B S0 S0_B}

    # Pass 1: Classify every pin in each row into logical net + (N/P) side,
    # and determine which split_nets actually appear on BOTH N and P sides of a conflict column!
    array set row_pins {}
    array set net_has_n {}
    array set net_has_p {}
    array set row_split_active {}

    foreach r $rows {
        lassign $SAR_ROW_CFG($r) x_start y_base n_max p_max
        set x_end [expr {$SAR_ROW_X($r) - $SAR_COL_PITCH}]
        set SAR_ROW_XMIN($r) [expr {$x_start - 950}]
        set SAR_ROW_XMAX($r) [expr {$x_end + 950}]
        set row_pins($r) {}

        # Detect any net that appears in a mismatched (n_net != p_net) column on opposite sides
        foreach item $SAR_FETS($r) {
            lassign $item x n_spec p_spec
            if {[llength $n_spec] == 4 && [llength $p_spec] == 4} {
                lassign $n_spec _ sn gn dn
                lassign $p_spec _ sp gp dp
                foreach {nn pn} [list $sn $sp $gn $gp $dn $dp] {
                    if {$nn ne $pn} {
                        if {$nn in $split_nets} {set row_split_active($r,$nn) 1}
                        if {$pn in $split_nets} {set row_split_active($r,$pn) 1}
                    }
                }
            }
        }

        # Record all pins using sub-track key: if net is split-active in row r,
        # N pins go to "${net}__N" (Band 0) and P pins go to "${net}__P" (Band 2)!
        foreach item $SAR_FETS($r) {
            lassign $item x n_spec p_spec
            if {[llength $n_spec] == 4} {
                lassign $n_spec wn sn gn dn
                foreach {px net} [list [expr {$x - 410}] $sn $x $gn [expr {$x + 410}] $dn] {
                    set tkey [expr {[info exists row_split_active($r,$net)] ? "${net}__N" : $net}]
                    lappend row_pins($r) [list $px N $net $tkey]
                    set net_has_n($r,$tkey) 1
                    set SAR_NET_ROWS($net,$r) 1
                }
            }
            if {[llength $p_spec] == 4} {
                lassign $p_spec wp sp gp dp
                foreach {px net} [list [expr {$x - 410}] $sp $x $gp [expr {$x + 410}] $dp] {
                    set tkey [expr {[info exists row_split_active($r,$net)] ? "${net}__P" : $net}]
                    lappend row_pins($r) [list $px P $net $tkey]
                    set net_has_p($r,$tkey) 1
                    set SAR_NET_ROWS($net,$r) 1
                }
            }
        }
        # Extra pins (e.g. resistor M3 hops in r0)
        if {[info exists SAR_EXTRA_PINS($r)]} {
            foreach ep $SAR_EXTRA_PINS($r) {
                lassign $ep px net
                lappend row_pins($r) [list $px E $net $net]
                set SAR_NET_ROWS($net,$r) 1
            }
        }
        # Tap tie pins safely outside first/last FET S/D (+/-410 -> +/-820 = 410 nm clear!)
        lappend row_pins($r) [list [expr {$SAR_ROW_XMIN($r) + 130}] N VGND VGND]
        lappend row_pins($r) [list [expr {$SAR_ROW_XMAX($r) - 130}] N VGND VGND]
        lappend row_pins($r) [list [expr {$SAR_ROW_XMIN($r) + 130}] P VDD  VDD]
        lappend row_pins($r) [list [expr {$SAR_ROW_XMAX($r) - 130}] P VDD  VDD]
        set net_has_n($r,VGND) 1
        set net_has_p($r,VDD)  1
    }

    # Assign vertical M3 column x-coordinates strictly on 900 nm grid (2500 + k*900)!
    # Any net appearing in >= 2 rows, OR split-active in any row, OR pre-assigned gets an M3 trunk!
    array set net_row_list {}
    foreach key [array names SAR_NET_ROWS] {
        lassign [split $key ","] net r
        lappend net_row_list($net) $r
    }
    set used_m3 [concat [list 2500 3400 $vdd_r $vgnd_r] $SAR_M3_RESERVED]
    foreach n [array names SAR_M3_X] {lappend used_m3 $SAR_M3_X($n)}

    set m3_nets {}
    foreach net [lsort [array names net_row_list]] {
        if {$net in {VDD VGND}} {continue}
        set rlist [lsort -unique $net_row_list($net)]
        set is_split 0
        foreach r $rows {if {[info exists row_split_active($r,$net)]} {set is_split 1}}
        if {[llength $rlist] >= 2 || $is_split || [info exists SAR_M3_X($net)]} {
            lappend m3_nets $net
        }
    }

    foreach net $m3_nets {
        if {[info exists SAR_M3_X($net)]} {continue}
        set rlist [lsort -unique $net_row_list($net)]
        set xs {}
        foreach r $rlist {
            if {[info exists row_pins($r)]} {
                foreach p $row_pins($r) {
                    if {[lindex $p 2] eq $net} {lappend xs [lindex $p 0]}
                }
            }
        }
        set sum 0
        foreach xv $xs {incr sum $xv}
        set x_avg [expr {[llength $xs] ? ($sum / [llength $xs]) : 60000}]
        set needs_r0 [expr {"r0" in $rlist}]
        set xlo [expr {$needs_r0 ? 42100 : 4300}]
        set best_x -1
        set best_d 999999999
        for {set xg $xlo} {$xg <= 106000} {incr xg 900} {
            if {$xg in $used_m3} {continue}
            set d [expr {abs($xg - $x_avg)}]
            if {$d < $best_d} {set best_d $d; set best_x $xg}
        }
        if {$best_x < 0} {error "out of vertical M3 tracks for $net"}
        set SAR_M3_X($net) $best_x
        lappend used_m3 $best_x
    }

    # Pass 2: 3-Band Left-Edge M2 Packing per row!
    #   Band 0: VGND (track 0) + all N-only tkeys (including *_N split tracks)
    #   Band 1: all shared (both N and P) tkeys
    #   Band 2: all P-only tkeys (including *_P split tracks) + VDD (top track)
    array set row_intervals {}
    array set row_tkey_tr {}
    array set row_ntracks {}
    array set row_net_tkeys {}

    foreach r $rows {
        array unset nmin
        array unset nmax
        array unset tkey_base
        foreach p $row_pins($r) {
            lassign $p px side base tkey
            set tkey_base($tkey) $base
            if {![info exists nmin($tkey)] || $px < $nmin($tkey)} {set nmin($tkey) $px}
            if {![info exists nmax($tkey)] || $px > $nmax($tkey)} {set nmax($tkey) $px}
        }
        foreach tkey [array names nmin] {
            set base $tkey_base($tkey)
            lappend row_net_tkeys($r,$base) $tkey
            if {$base eq "VDD"} {
                if {$r ne "r0"} {set nmin($tkey) [expr {min($nmin($tkey), 2500)}]}
                set nmax($tkey) [expr {max($nmax($tkey), $vdd_r)}]
            } elseif {$base eq "VGND"} {
                if {$r ne "r0"} {set nmin($tkey) [expr {min($nmin($tkey), 3400)}]}
                set nmax($tkey) [expr {max($nmax($tkey), $vgnd_r)}]
            } elseif {[info exists SAR_M3_X($base)]} {
                set mx $SAR_M3_X($base)
                if {$mx < $nmin($tkey)} {set nmin($tkey) $mx}
                if {$mx > $nmax($tkey)} {set nmax($tkey) $mx}
            }
        }

        # Partition tkeys into Band 0 (N-only), Band 1 (shared), Band 2 (P-only)
        set band0 {}
        set band1 {}
        set band2 {}
        foreach tkey [lsort [array names nmin]] {
            if {$tkey eq "VGND" || $tkey eq "VDD"} {continue}
            set hn [info exists net_has_n($r,$tkey)]
            set hp [info exists net_has_p($r,$tkey)]
            if {$hn && !$hp} {
                lappend band0 [list $nmin($tkey) $nmax($tkey) $tkey]
            } elseif {$hp && !$hn} {
                lappend band2 [list $nmin($tkey) $nmax($tkey) $tkey]
            } else {
                lappend band1 [list $nmin($tkey) $nmax($tkey) $tkey]
            }
        }

        # Pack VGND at track 0, then Band 0, then Band 1, then Band 2, then VDD at top!
        set cur_tr 0
        set row_tkey_tr($r,VGND) $cur_tr
        incr cur_tr
        set all_ivs [list [list $nmin(VGND) $nmax(VGND) VGND]]

        foreach band [list $band0 $band1 $band2] {
            set sorted [lsort -integer -index 0 $band]
            array unset tr_end
            set band_h 0
            foreach iv $sorted {
                lassign $iv x1 x2 tkey
                set t 0
                while {[info exists tr_end($t)] && $tr_end($t) + 800 > $x1} {incr t}
                set tr_end($t) $x2
                set row_tkey_tr($r,$tkey) [expr {$cur_tr + $t}]
                if {$t >= $band_h} {set band_h [expr {$t + 1}]}
                lappend all_ivs $iv
            }
            incr cur_tr $band_h
        }
        set row_tkey_tr($r,VDD) $cur_tr
        lappend all_ivs [list $nmin(VDD) $nmax(VDD) VDD]
        incr cur_tr

        set row_intervals($r) $all_ivs
        set row_ntracks($r) $cur_tr
    }

    # Pass 3: Stack r1..r3 tightly above comparator (y=23600), verify ZERO M1 collisions, paint!
    # Track pitch = 480 nm (M1 pad +/-165 -> vertical gap 480 - 330 = 150 nm >= 140 nm -> 0 m1.2!)
    set cur_y 23600
    foreach r $rows {
        lassign $SAR_ROW_CFG($r) x_start y_base n_max p_max
        if {$r ne "r0"} {set y_base $cur_y}
        set n_tracks $row_ntracks($r)
        set n_y [expr {$y_base + 1200}]
        set ch_y0 [expr {$n_y + $n_max + 1100}]
        set ch_top [expr {$ch_y0 + ($n_tracks - 1) * 480}]
        set p_y [expr {$ch_top + 1100}]
        set nw_y1 [expr {$p_y - 450}]
        set wt_y1 [expr {$p_y + $p_max + 600}]
        set wt_y2 [expr {$wt_y1 + 600}]
        set nw_y2 [expr {$wt_y2 + 400}]
        if {$r ne "r0"} {
            set cur_y [expr {$nw_y2 + 600}]
            set SAR_TOP_Y $nw_y2
        }
        puts "SAR_ROW $r: tracks=$n_tracks y=[expr {$y_base/1000.0}]..[expr {$nw_y2/1000.0}] um x=[expr {$SAR_ROW_XMIN($r)/1000.0}]..[expr {$SAR_ROW_XMAX($r)/1000.0}] um"

        foreach iv $row_intervals($r) {
            lassign $iv x1 x2 tkey
            set ty [expr {$ch_y0 + $row_tkey_tr($r,$tkey) * 480}]
            set SAR_ROW_TRACK_Y($r,$tkey) $ty
            sar_rect m2 [expr {$x1 - 240}] [expr {$ty - 130}] [expr {$x2 + 240}] [expr {$ty + 130}]
        }

        # Formal zero-M1-collision assertion on EVERY FET column before painting!
        set drop_list {}
        foreach item $SAR_FETS($r) {
            lassign $item x n_spec p_spec
            if {[llength $n_spec] == 4 && [llength $p_spec] == 4} {
                lassign $n_spec _ sn gn dn
                lassign $p_spec _ sp gp dp
                foreach {nn pn} [list $sn $sp $gn $gp $dn $dp] {
                    set nt [expr {[info exists row_split_active($r,$nn)] ? "${nn}__N" : $nn}]
                    set pt [expr {[info exists row_split_active($r,$pn)] ? "${pn}__P" : $pn}]
                    if {$nt ne $pt} {
                        set yn $SAR_ROW_TRACK_Y($r,$nt)
                        set yp $SAR_ROW_TRACK_Y($r,$pt)
                        if {$yn >= $yp} {
                            error "M1 collision in row $r at x=$x: N($nn/$nt)=$yn >= P($pn/$pt)=$yp"
                        }
                    }
                }
            }
            if {[llength $n_spec] == 4} {
                lassign $n_spec wn sn gn dn
                set cell [sar_fet n $wn top]
                sar_rect {} $x $n_y $x $n_y
                getcell $cell child 0 0
                foreach {px py net} [list [expr {$x - 410}] [expr {$n_y + $wn - 100}] $sn $x [expr {$n_y + $wn + 440}] $gn [expr {$x + 410}] [expr {$n_y + $wn - 100}] $dn] {
                    set tk [expr {[info exists row_split_active($r,$net)] ? "${net}__N" : $net}]
                    lappend drop_list [list $px $py $tk]
                }
            }
            if {[llength $p_spec] == 4} {
                lassign $p_spec wp sp gp dp
                set cell [sar_fet p $wp bot]
                sar_rect {} $x $p_y $x $p_y
                getcell $cell child 0 0
                foreach {px py net} [list [expr {$x - 410}] [expr {$p_y + 100}] $sp $x [expr {$p_y - 440}] $gp [expr {$x + 410}] [expr {$p_y + 100}] $dp] {
                    set tk [expr {[info exists row_split_active($r,$net)] ? "${net}__P" : $net}]
                    lappend drop_list [list $px $py $tk]
                }
            }
        }

        set tap_x1 $SAR_ROW_XMIN($r)
        set tap_x2 $SAR_ROW_XMAX($r)
        sar_rect {psd li m1} $tap_x1 $y_base $tap_x2 [expr {$y_base + 600}]
        sar_rect {psc mcon}  [expr {$tap_x1 + 200}] [expr {$y_base + 200}] [expr {$tap_x2 - 200}] [expr {$y_base + 400}]
        lappend drop_list [list [expr {$tap_x1 + 130}] [expr {$y_base + 300}] VGND]
        lappend drop_list [list [expr {$tap_x2 - 130}] [expr {$y_base + 300}] VGND]

        sar_rect nwell [expr {$tap_x1 - 300}] $nw_y1 [expr {$tap_x2 + 300}] $nw_y2
        sar_rect {nsd li m1} $tap_x1 $wt_y1 $tap_x2 $wt_y2
        sar_rect {nsc mcon}  [expr {$tap_x1 + 200}] [expr {$wt_y1 + 200}] [expr {$tap_x2 - 200}] [expr {$wt_y2 - 200}]
        lappend drop_list [list [expr {$tap_x1 + 130}] [expr {$wt_y1 + 300}] VDD]
        lappend drop_list [list [expr {$tap_x2 - 130}] [expr {$wt_y1 + 300}] VDD]

        foreach p $drop_list {
            lassign $p px py tkey
            set ty $SAR_ROW_TRACK_Y($r,$tkey)
            set ylo [expr {$py < $ty ? $py : $ty}]
            set yhi [expr {$py > $ty ? $py : $ty}]
            sar_rect m1 [expr {$px - 130}] [expr {$ylo - 165}] [expr {$px + 130}] [expr {$yhi + 165}]
            sar_via1 $px $ty
        }
    }

    # Step 4: Paint vertical M3 trunks + via2 pads joining all rows & split N/P sub-tracks!
    foreach net $m3_nets {
        set mx $SAR_M3_X($net)
        set ys {}
        foreach r $rows {
            if {[info exists row_net_tkeys($r,$net)]} {
                foreach tk [lsort -unique $row_net_tkeys($r,$net)] {
                    lappend ys $SAR_ROW_TRACK_Y($r,$tk)
                }
            }
        }
        if {[llength $ys] >= 2} {
            set ylo [lindex [lsort -integer $ys] 0]
            set yhi [lindex [lsort -integer $ys] end]
            sar_rect m3 [expr {$mx - 180}] [expr {$ylo - 280}] [expr {$mx + 180}] [expr {$yhi + 280}]
        }
        foreach y $ys {sar_via2 $mx $y}
    }

    # Step 5: Dual-sided vertical M3 power trunks (VDD & VGND)
    foreach {net mx} [list VDD $vdd_r VGND $vgnd_r] {
        set ys {}
        foreach r $rows {lappend ys $SAR_ROW_TRACK_Y($r,$net)}
        set ylo [lindex [lsort -integer $ys] 0]
        set yhi [lindex [lsort -integer $ys] end]
        sar_rect m3 [expr {$mx - 220}] [expr {$ylo - 280}] [expr {$mx + 220}] [expr {$yhi + 280}]
        foreach y $ys {sar_via2 $mx $y}
    }
    foreach {net mx cy} {VDD 2500 15800 VGND 3400 8600} {
        set ys [list $cy]
        foreach r {r1 r2 r3} {lappend ys $SAR_ROW_TRACK_Y($r,$net)}
        set ylo [lindex [lsort -integer $ys] 0]
        set yhi [lindex [lsort -integer $ys] end]
        sar_rect m3 [expr {$mx - 220}] [expr {$ylo - 280}] [expr {$mx + 220}] [expr {$yhi + 280}]
        foreach y $ys {sar_via2 $mx $y}
    }
}

proc build_sar_adc {{make_labels 1}} {
    global dx dy env SAR_M3_X SAR_ROW_TRACK_Y SAR_NET_ROWS SAR_PIN_XY SAR_TOP_Y SAR_M3_RESERVED
    drc off
    units internal
    set dx 0
    set dy 0

    set saved_l [expr {[info exists env(L_NM)] ? $env(L_NM) : ""}]
    set env(L_NM) 150
    build_comparator 0
    if {$saved_l ne ""} {set env(L_NM) $saved_l}

    set res3 [sar_make_res3]
    foreach {type w side} {
        n 600 top  n 1000 top  n 1200 top  n 2000 top
        p 1200 bot p 2000 bot  p 2400 bot  p 4000 bot
    } {
        sar_fet $type $w $side
    }

    load sar_adc -silent
    sar_reset_router

    # ==================================================================
    # 1. StrongARM Comparator at bottom-left: x=2000..29600, y=1400..22700
    # ==================================================================
    set cmp_dx -4200
    sar_rect {} $cmp_dx 0 $cmp_dx 0
    getcell comparator child 0 0

    # ==================================================================
    # 2. Gated VCM Resistor Divider (2x L=3um xhigh_po_1p41) at x=32000, 36000
    # ==================================================================
    set r_hi_x 32000
    set r_lo_x 36000
    set r_yc   11500
    set r_top  [expr {$r_yc + 2500}]
    set r_bot  [expr {$r_yc - 2500}]
    set rgb    [expr {$r_yc - 4145}]
    foreach rx [list $r_hi_x $r_lo_x] {
        sar_rect {} $rx $r_yc $rx $r_yc
        getcell $res3 child 0 0
        sar_rect mcon [expr {$rx-200}] [expr {$rgb-85}]  [expr {$rx+200}] [expr {$rgb+85}]
        sar_rect m1   [expr {$rx-300}] [expr {$rgb-150}] [expr {$rx+300}] [expr {$rgb+150}]
    }
    sar_rect m1 [expr {$r_hi_x-300}] [expr {$rgb-150}] [expr {$r_lo_x+300}] [expr {$rgb+150}]
    sar_rect m1 [expr {29000-130}] [expr {$rgb-150}] [expr {29000+130}] 8765
    sar_via1 29000 8600
    sar_rect m1 28870 [expr {$rgb-150}] [expr {$r_hi_x-200}] [expr {$rgb+150}]

    foreach {tx ty} [list $r_hi_x $r_top $r_hi_x $r_bot $r_lo_x $r_top $r_lo_x $r_bot] {
        sar_rect m1 [expr {$tx-220}] [expr {$ty-220}] [expr {$tx+220}] [expr {$ty+220}]
        sar_via1 $tx $ty
    }
    sar_rect m2 [expr {$r_hi_x-165}] [expr {$r_bot-130}] 34130 [expr {$r_bot+130}]
    sar_rect m2 33870 [expr {$r_bot-130}] 34130 [expr {$r_top+130}]
    sar_rect m2 33870 [expr {$r_top-130}] [expr {$r_lo_x+165}] [expr {$r_top+130}]

    # ==================================================================
    # 3. Analog Switch Row (r0) and 3 Digital SAR FSM Rows (r1, r2, r3)
    # ==================================================================
    sar_init_row r0 41500 1000 2000 4000
    sar_place_col r0 [list 2000 VGND RST_N VCM_LO] [list 4000 VDD RST VCM_HI]
    sar_place_col r0 {}                            [list 4000 VDD RST VCM_HI]
    sar_place_col r0 [list 600 VTOP ST VCM]        [list 1200 VTOP STB VCM]
    sar_place_col r0 [list 2000 VIN SB BPD]        [list 4000 VIN SBB BPD]
    sar_place_col r0 [list 2000 VGND SBB BPD]      {}
    sar_add_inv   r0 S_SMP STB   1
    sar_add_inv   r0 STB   ST    1
    sar_add_inv   r0 ST    SB_D1 0
    sar_add_inv   r0 SB_D1 SB_D2 0
    sar_add_inv   r0 SB_D2 SBB   1
    sar_add_inv   r0 SBB   SB    1
    sar_add_bp_sw r0 VIN BP0 SB SBB B0_B sw0
    sar_add_bp_sw r0 VIN BP1 SB SBB B1_B sw1
    sar_add_bp_sw r0 VIN BP2 SB SBB B2_B sw2
    sar_add_bp_sw r0 VIN BP3 SB SBB B3_B sw3
    sar_add_bp_sw r0 VIN BP4 SB SBB B4_B sw4_0
    sar_add_bp_sw r0 VIN BP4 SB SBB B4_B sw4_1
    sar_add_bp_sw r0 VIN BP5 SB SBB B5_B sw5_0
    sar_add_bp_sw r0 VIN BP5 SB SBB B5_B sw5_1
    sar_add_bp_sw r0 VIN BP5 SB SBB B5_B sw5_2
    sar_add_bp_sw r0 VIN BP5 SB SBB B5_B sw5_3

    set hx_vhi 38500
    set hx_vlo 39400
    set hx_vcm 40300
    sar_add_extra_pin r0 $hx_vhi VCM_HI
    sar_add_extra_pin r0 $hx_vlo VCM_LO
    sar_add_extra_pin r0 $hx_vcm VCM
    # Register CDAC bottom-plate right-exit x_jog coordinates BEFORE left-edge packing
    # so BP5..BP0, BPD extend cleanly to the empty corridor with zero track overlap!
    foreach {bpnet xj} {BP5 109800 BP4 110500 BP3 111200 BP2 111900 BP1 112600 BP0 113300 BPD 114000} {
        sar_add_extra_pin r0 $xj $bpnet
    }

    sar_init_row r1 3000 23600 1200 2400
    sar_init_row r2 3000 39200 1200 2400
    sar_init_row r3 3000 54800 1200 2400

    # Row 1: SR latch (+ deterministic RST pulldown preventing DC metastability) + B5..B2 + D5..D2
    sar_add_nor2  r1 CMP_N QBCMP QCMP  sr_q
    sar_add_nor2  r1 CMP_P QCMP  QBCMP sr_qb
    sar_place_col r1 [list 600 VGND RST QCMP] {}
    sar_add_mux2  r1 S5 S5_B B5 QCMP M5
    sar_add_nor2  r1 S_SMP M5 D_B5_B b5_nr
    sar_add_dff_r r1 CLK2 CLKB RST_N D_B5_B B5_B B5 ffb5
    sar_add_inv   r1 B5_B D5 1
    foreach {k kp} {4 5 3 4 2 3} {
        sar_add_mux2  r1 S$k S${k}_B B$k QCMP M$k
        sar_add_nor2  r1 S$kp M$k P$k b${k}_nr1
        sar_add_nor2  r1 S_SMP P$k D_B$k b${k}_nr2
        sar_add_dff_r r1 CLK2 CLKB RST_N D_B$k B$k B${k}_B ffb$k
        sar_add_inv   r1 B${k}_B D$k 1
    }

    # Row 2: B1, B0 + D1, D0 + S1, S0 + S_DONE + DONE
    foreach {k kp} {1 2 0 1} {
        sar_add_mux2  r2 S$k S${k}_B B$k QCMP M$k
        sar_add_nor2  r2 S$kp M$k P$k b${k}_nr1
        sar_add_nor2  r2 S_SMP P$k D_B$k b${k}_nr2
        sar_add_dff_r r2 CLK2 CLKB RST_N D_B$k B$k B${k}_B ffb$k
        sar_add_inv   r2 B${k}_B D$k 1
    }
    sar_add_dff_r r2 CLK2 CLKB RST_N S2 S1 S1_B ffs1
    sar_add_dff_r r2 CLK2 CLKB RST_N S1 S0 S0_B ffs0
    sar_add_nand2 r2 S_DONE STARTB DN_HB dn_nd
    sar_add_inv   r2 DN_HB  DN_H   0
    sar_add_nor2  r2 S0     DN_H   DN_NB dn_nr
    sar_add_inv   r2 DN_NB  D_DONE 0
    sar_add_dff_r r2 CLK2 CLKB RST_N D_DONE S_DONE S_DONE_B ffdn
    sar_add_inv   r2 S_DONE_B DONE 1

    # Row 3: Clock/Reset/Start/CMP_CLK gen + S_SMP + S5 + S4 + S3 + S2
    sar_add_inv   r3 CLK   CLKB   1
    sar_add_inv   r3 CLKB  CLK2   1
    sar_add_inv   r3 RST_N RST    0
    sar_add_inv   r3 START STARTB 0
    sar_add_nor2  r3 S_SMP S_DONE IDLE_B idle_nr
    sar_add_inv   r3 IDLE_B IDLE  0
    sar_add_nor2  r3 CLK2  IDLE   CMP_CLK0 cmp_nr
    sar_add_inv   r3 CMP_CLK0 CMP_CLK_I 0
    sar_add_inv   r3 CMP_CLK_I CMP_CLK  0
    sar_add_nand2 r3 S_SMP  STARTB SMP_NA smp_n1
    sar_add_nand2 r3 S_DONE START  SMP_NB smp_n2
    sar_add_nand2 r3 SMP_NA SMP_NB D_SMP  smp_n3
    sar_add_inv   r3 D_SMP  D_SMP_B 0
    sar_add_dff_r r3 CLK2 CLKB RST_N D_SMP_B S_SMP_B S_SMP ffsmp
    sar_add_nand2 r3 S_SMP START S5_NB s5_nd
    sar_add_inv   r3 S5_NB D_S5  0
    sar_add_dff_r r3 CLK2 CLKB RST_N D_S5 S5 S5_B ffs5
    sar_add_dff_r r3 CLK2 CLKB RST_N S5 S4 S4_B ffs4
    sar_add_dff_r r3 CLK2 CLKB RST_N S4 S3 S3_B ffs3
    sar_add_dff_r r3 CLK2 CLKB RST_N S3 S2 S2_B ffs2

    # Dedicated M3 x-columns strictly on 900 nm grid (2500 + k*900)!
    set SAR_M3_X(CMP_P)   10600
    set SAR_M3_X(CMP_N)   21400
    set SAR_M3_X(CMP_CLK) 26800
    set SAR_M3_X(VCM)     44800
    set SAR_M3_X(VTOP)    47500
    set SAR_M3_X(VIN)     51100
    set SAR_M3_RESERVED   {43900 45700 46600 48400 50200 52000}

    foreach n {CMP_P CMP_N CMP_CLK} {set SAR_NET_ROWS($n,comp) 1}
    foreach n {CLK RST_N START D0 D1 D2 D3 D4 D5 DONE} {set SAR_NET_ROWS($n,top) 1}

    # Realize all 4 rows with formal zero-M1-collision verification!
    sar_realize_rows {r0 r1 r2 r3}

    # ==================================================================
    # 4. Wire Comparator (CMP_P, CMP_N, CMP_CLK) and VCM Resistors <-> r0
    # ==================================================================
    foreach {net mx cy row_src} {
        CMP_P   10600 14000 r1
        CMP_N   21400 14000 r1
        CMP_CLK 26800 14900 r3
    } {
        set ty $SAR_ROW_TRACK_Y($row_src,$net)
        sar_rect m3 [expr {$mx - 180}] [expr {$cy - 280}] [expr {$mx + 180}] [expr {$ty + 280}]
        sar_via2 $mx $cy
    }

    set ty_vhi $SAR_ROW_TRACK_Y(r0,VCM_HI)
    sar_rect m2 [expr {$r_hi_x - 130}] [expr {$r_top - 130}] [expr {$r_hi_x + 130}] 16530
    sar_rect m2 [expr {$r_hi_x - 130}] 16270 [expr {$hx_vhi + 280}] 16530
    sar_rect m3 [expr {$hx_vhi - 180}] [expr {$ty_vhi - 280}] [expr {$hx_vhi + 180}] 16680
    sar_via2 $hx_vhi 16400
    sar_via2 $hx_vhi $ty_vhi

    set ty_vlo $SAR_ROW_TRACK_Y(r0,VCM_LO)
    sar_rect m2 [expr {$r_lo_x - 165}] [expr {$r_bot - 130}] [expr {$hx_vlo + 280}] [expr {$r_bot + 130}]
    set ylo [expr {min($r_bot, $ty_vlo)}]
    set yhi [expr {max($r_bot, $ty_vlo)}]
    sar_rect m3 [expr {$hx_vlo - 180}] [expr {$ylo - 280}] [expr {$hx_vlo + 180}] [expr {$yhi + 280}]
    sar_via2 $hx_vlo $r_bot
    sar_via2 $hx_vlo $ty_vlo

    set ty_vcm $SAR_ROW_TRACK_Y(r0,VCM)
    sar_rect m2 [expr {$r_lo_x - 165}] [expr {$r_top - 130}] [expr {$hx_vcm + 280}] [expr {$r_top + 130}]
    set ylo [expr {min($r_top, $ty_vcm)}]
    set yhi [expr {max($r_top, $ty_vcm)}]
    sar_rect m3 [expr {$hx_vcm - 180}] [expr {$ylo - 280}] [expr {$hx_vcm + 180}] [expr {$yhi + 280}]
    sar_via2 $hx_vcm $r_top
    sar_via2 $hx_vcm $ty_vcm

    # ==================================================================
    # 5. Symmetric 8x8 Binary-Weighted MIM Capacitor DAC (32:16:8:4:2:1:1)
    #    cdac_x0=116800..148300 (m3 115400..149700), cdac_y0=4500..36000 (m3 3100..37400)
    #    Completely clear of digital rows (x <= 105.9 um) and power trunks (107.8/108.7 um)!
    # ==================================================================
    set cdac_x0 116800
    set cdac_y0 4500
    set cpitch  4500

    for {set col 0} {$col < 8} {incr col} {
        set cx [expr {$cdac_x0 + $col * $cpitch}]
        for {set row 0} {$row < 8} {incr row} {
            set cy [expr {$cdac_y0 + $row * $cpitch}]
            sar_rect m3     [expr {$cx - 1400}] [expr {$cy - 1400}] [expr {$cx + 1400}] [expr {$cy + 1400}]
            sar_rect mimcap [expr {$cx - 1200}] [expr {$cy - 1200}] [expr {$cx + 1200}] [expr {$cy + 1200}]
            sar_rect mimcc  [expr {$cx - 200}]  [expr {$cy - 200}]  [expr {$cx + 200}]  [expr {$cy + 200}]
            sar_rect m4     [expr {$cx - 450}]  [expr {$cy - 450}]  [expr {$cx + 450}]  [expr {$cy + 450}]
        }
        sar_rect m4 [expr {$cx - 400}] [expr {$cdac_y0 - 400}] [expr {$cx + 400}] [expr {$cdac_y0 + 7*$cpitch + 400}]
    }
    set cx_last [expr {$cdac_x0 + 7 * $cpitch}]
    sar_rect m4 [expr {$cdac_x0 - 400}] [expr {$cdac_y0 - 400}] [expr {$cx_last + 400}] [expr {$cdac_y0 + 400}]
    sar_rect m4 [expr {$cdac_x0 - 400}] [expr {$cdac_y0 + 7*$cpitch - 400}] [expr {$cx_last + 400}] [expr {$cdac_y0 + 7*$cpitch + 400}]

    foreach col {0 1 2 3 5 6 7} {
        set cx [expr {$cdac_x0 + $col * $cpitch}]
        sar_rect m3 [expr {$cx - 1400}] [expr {$cdac_y0 - 1400}] [expr {$cx + 1400}] [expr {$cdac_y0 + 7*$cpitch + 1400}]
    }

    # Vertical M1 jogs sit cleanly in the 100% empty corridor x=109800..114200
    # (between VGND_R=108700 and CDAC left M3=115400)!
    foreach {net cols y_bus x_jog} {
        BP5 {0 1 6 7} 1200 109800
        BP4 {2 5}     1800 110500
        BP3 {3}       2400 111200
    } {
        set ty $SAR_ROW_TRACK_Y(r0,$net)
        sar_rect m1 [expr {$x_jog - 130}] [expr {$y_bus - 165}] [expr {$x_jog + 130}] [expr {$ty + 165}]
        sar_via1 $x_jog $ty
        sar_via1 $x_jog $y_bus
        set max_cx 0
        foreach col $cols {
            set cx [expr {$cdac_x0 + $col * $cpitch}]
            if {$cx > $max_cx} {set max_cx $cx}
            sar_rect m3 [expr {$cx - 350}] [expr {$y_bus - 280}] [expr {$cx + 350}] [expr {$cdac_y0 - 1200}]
            sar_via2 $cx $y_bus
        }
        sar_rect m2 [expr {$x_jog - 165}] [expr {$y_bus - 130}] [expr {$max_cx + 280}] [expr {$y_bus + 130}]
    }

    set c4x [expr {$cdac_x0 + 4 * $cpitch}]
    foreach {net vx rows_list y_top x_jog} [list \
        BP2 [expr {$c4x - 960}]  {0 1 6 7} 38600 111900 \
        BP1 [expr {$c4x - 320}]  {2 5}     39200 112600 \
        BP0 [expr {$c4x + 320}]  {4}       39800 113300 \
        BPD [expr {$c4x + 960}]  {3}       40400 114000 \
    ] {
        set ty $SAR_ROW_TRACK_Y(r0,$net)
        set min_vy $y_top
        foreach r_idx $rows_list {
            set cy [expr {$cdac_y0 + $r_idx * $cpitch}]
            set vy [expr {$cy + 1500}]
            if {$vy < $min_vy} {set min_vy $vy}
            sar_rect m3 [expr {$vx - 280}] [expr {$cy + 1000}] [expr {$vx + 280}] [expr {$vy + 280}]
            sar_via2 $vx $vy
            sar_via1 $vx $vy
        }
        sar_rect m1 [expr {$vx - 130}] [expr {$min_vy - 165}] [expr {$vx + 130}] [expr {$y_top + 165}]
        sar_via1 $vx $y_top
        sar_rect m2 [expr {$x_jog - 165}] [expr {$y_top - 130}] [expr {$vx + 165}] [expr {$y_top + 130}]
        sar_rect m1 [expr {$x_jog - 130}] [expr {$ty - 165}] [expr {$x_jog + 130}] [expr {$y_top + 165}]
        sar_via1 $x_jog $y_top
        sar_via1 $x_jog $ty
    }

    # ==================================================================
    # 6. C_vcm (20 x 20 um MIM Decoupling Cap) at x=123000..143000, y=42500..62500
    # ==================================================================
    sar_rect m3     122100 42000 143500 63000
    sar_rect mimcap 123000 42500 143000 62500
    foreach {mx my} {127000 46500 139000 46500 127000 58500 139000 58500} {
        sar_rect mimcc [expr {$mx-200}] [expr {$my-200}] [expr {$mx+200}] [expr {$my+200}]
    }
    sar_rect m4 126000 45500 140000 59500
    set ty_vgnd2 $SAR_ROW_TRACK_Y(r2,VGND)
    sar_rect m2 108700 [expr {$ty_vgnd2 - 130}] 122850 [expr {$ty_vgnd2 + 130}]
    sar_via2 122550 $ty_vgnd2

    # ==================================================================
    # 7. VTOP and VCM Low-RC M4 Analog Routing (ZERO M4 crossings/spacing errors!)
    #    VTOP aligns cleanly with CDAC row 4 center (y = 4500 + 4*4500 = 22500)!
    # ==================================================================
    set ty_vtop $SAR_ROW_TRACK_Y(r0,VTOP)
    sar_rect m4 22700 22100 [expr {$cdac_x0 + 400}] 22900
    sar_rect m4 22700 10000 23500 22900
    sar_rect {m2 m3 m4} 22700 10000 23500 10800
    sar_rect {via2 via3} 22850 10150 23350 10650
    sar_rect m4 47100 [expr {$ty_vtop - 400}] 47900 22900
    sar_rect {m3 m4} 47100 [expr {$ty_vtop - 400}] 47900 [expr {$ty_vtop + 400}]
    sar_rect via3    47250 [expr {$ty_vtop - 250}] 47750 [expr {$ty_vtop + 250}]

    set ty_vcm0 $SAR_ROW_TRACK_Y(r0,VCM)
    sar_rect m4 8100  46100 126500 46900
    sar_rect m4 8100  0     8900   46900
    sar_rect m4 8100  0     45200  800
    sar_rect m4 44400 0     45200  [expr {$ty_vcm0 + 400}]
    sar_rect {m2 m3 m4} 8100 10000 8900 10800
    sar_rect {via2 via3} 8250 10150 8750 10650
    sar_rect {m3 m4} 44400 [expr {$ty_vcm0 - 400}] 45200 [expr {$ty_vcm0 + 400}]
    sar_rect via3    44550 [expr {$ty_vcm0 - 250}] 45050 [expr {$ty_vcm0 + 250}]

    # ==================================================================
    # 8. Top-Level Pin Pads (M3) & Labels (when make_labels == 1)
    # ==================================================================
    array unset SAR_PIN_XY
    set y_top_pin [expr {$SAR_TOP_Y + 800}]
    foreach {pin rsrc} {
        CLK   r3
        RST_N r3
        START r3
        DONE  r2
        D5    r1
        D4    r1
        D3    r1
        D2    r1
        D1    r2
        D0    r2
    } {
        set mx $SAR_M3_X($pin)
        set ty $SAR_ROW_TRACK_Y($rsrc,$pin)
        sar_rect m3 [expr {$mx - 180}] [expr {$ty - 280}] [expr {$mx + 180}] [expr {$y_top_pin + 300}]
        set SAR_PIN_XY($pin) [list $mx $y_top_pin m3]
    }
    set ty_vin $SAR_ROW_TRACK_Y(r0,VIN)
    set vx_vin $SAR_M3_X(VIN)
    sar_rect m3 [expr {$vx_vin - 220}] 2000 [expr {$vx_vin + 220}] [expr {$ty_vin + 280}]
    set SAR_PIN_XY(VIN) [list $vx_vin 2400 m3]

    set SAR_PIN_XY(VDD)  [list 2500 50000 m3]
    set SAR_PIN_XY(VGND) [list 3400 50000 m3]

    if {$make_labels} {
        foreach pin {CLK RST_N START VIN D0 D1 D2 D3 D4 D5 DONE VDD VGND} {
            lassign $SAR_PIN_XY($pin) px py pl
            sar_rect {} $px $py $px $py
            label $pin center $pl
        }
    }

    save sar_adc
}

proc generate {} {
    build_sar_adc 1
    gds write sar_adc.gds
    feedback save feedback.txt
    puts COMPLETE
}
if {![info exists ::SILICON_LIB]} {
    if {[catch generate msg]} {puts stderr $errorInfo}
    quit -noprompt
}
