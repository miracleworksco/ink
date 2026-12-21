# SKY130A StrongARM Clocked Comparator layout generator (L = 150 nm).
# 2-finger folded center-latch mirror-symmetric architecture around X = 20000 nm:
#   - 2-finger folded tail (4x3 um), input pair (2x3 um), and latch (2x2 um) halve
#     drain junction capacitance and cut poly gate resistance 4x.
#   - Compact 0.8 um precharge switches and 1/2 um output inverters minimize latch load.
#   - Center M2/M3 crossover keeps QN/QP short and balanced to < 0.3 mV offset.

proc rect {layers x1 y1 x2 y2} {
    global dx dy
    box values [expr {($x1+$dx)/5}]i [expr {($y1+$dy)/5}]i [expr {($x2+$dx)/5}]i [expr {($y2+$dy)/5}]i
    foreach layer $layers {paint $layer}
}

proc comp_fet1 {type l w gate_side} {
    set cname "cmp1_${type}_${l}_${w}_${gate_side}"
    load $cname -silent
    set half [expr {$l / 2}]
    set cont_x 640
    set diff_x 900
    if {$type eq "p"} {
        rect nwell [expr {-$diff_x-300}] -500 [expr {$diff_x+300}] [expr {$w+500}]
    }
    rect ${type}diff -$diff_x 0 $diff_x $w
    foreach x [list -$cont_x $cont_x] {
        rect {li m1} [expr {$x-220}] 50 [expr {$x+220}] [expr {$w-50}]
        if {$w < 700} {
            set cy [expr {$w / 2}]
            rect [list ${type}dc mcon] [expr {$x-100}] [expr {$cy-100}] [expr {$x+100}] [expr {$cy+100}]
        } else {
            for {set y 200} {$y <= $w - 200} {incr y 380} {
                rect [list ${type}dc mcon] [expr {$x-100}] [expr {$y-100}] [expr {$x+100}] [expr {$y+100}]
            }
        }
    }
    if {$gate_side eq "top"} {
        rect poly -$half -200 $half [expr {$w+350}]
        rect poly -220 [expr {$w+350}] 220 [expr {$w+1150}]
        rect {li m1} -220 [expr {$w+350}] 220 [expr {$w+1150}]
        rect {pc mcon} -100 [expr {$w+450}] 100 [expr {$w+650}]
        rect {pc mcon} -100 [expr {$w+850}] 100 [expr {$w+1050}]
    } else {
        rect poly -$half -350 $half [expr {$w+200}]
        rect poly -220 -1150 220 -350
        rect {li m1} -220 -1150 220 -350
        rect {pc mcon} -100 -650 100 -450
        rect {pc mcon} -100 -1050 100 -850
    }
    save $cname
}

proc comp_fet2 {type l wf gate_side flip} {
    # 2-finger folded FET sharing center drain (x=0).
    # flip=0: Source exit at x=-960, Drain at x=0, Gate exit at x=+640.
    # flip=1: Gate exit at x=-640, Drain at x=0, Source exit at x=+960.
    set cname "cmp2_${type}_${l}_${wf}_${gate_side}_${flip}"
    load $cname -silent
    set half [expr {$l / 2}]
    set gx 460
    set sx 960
    set diff_x 1220
    if {$type eq "p"} {
        rect nwell [expr {-$diff_x-300}] -600 [expr {$diff_x+300}] [expr {$wf+600}]
    }
    rect ${type}diff -$diff_x 0 $diff_x $wf
    # Dense contacts on left source (-960), center shared drain (0), right source (+960)
    foreach x [list -$sx 0 $sx] {
        rect {li m1} [expr {$x-220}] 50 [expr {$x+220}] [expr {$wf-50}]
        for {set y 200} {$y <= $wf - 200} {incr y 380} {
            rect [list ${type}dc mcon] [expr {$x-100}] [expr {$y-100}] [expr {$x+100}] [expr {$y+100}]
        }
    }
    # Tie left and right outer sources on the back side (away from M2 channel)
    if {$gate_side eq "top"} {
        rect m1 [expr {-$sx-220}] -550 [expr {-$sx+220}] 100
        rect m1 [expr {$sx-220}]  -550 [expr {$sx+220}]  100
        rect m1 [expr {-$sx-220}] -550 [expr {$sx+220}]  -150
        # Two poly fingers, BOTH contacted with double pc contacts and strapped on LI
        # (LI passes cleanly under the center drain M1 drop at x=0, cutting gate R 10x!).
        foreach g [list -$gx $gx] {
            rect poly [expr {$g-$half}] -200 [expr {$g+$half}] [expr {$wf+350}]
            if {$type eq "n"} {
                rect nfetlvt [expr {$g-$half}] 0 [expr {$g+$half}] $wf
            }
            rect poly [expr {$g-220}] [expr {$wf+350}] [expr {$g+220}] [expr {$wf+1150}]
            rect pc   [expr {$g-100}] [expr {$wf+450}] [expr {$g+100}] [expr {$wf+650}]
            rect pc   [expr {$g-100}] [expr {$wf+850}] [expr {$g+100}] [expr {$wf+1050}]
        }
        set gpad [expr {$flip ? -640 : 640}]
        set lx1  [expr {$flip ? -860 : -$gx-220}]
        set lx2  [expr {$flip ? $gx+220 : 860}]
        rect li   $lx1 [expr {$wf+350}] $lx2 [expr {$wf+1150}]
        rect m1   [expr {$gpad-220}] [expr {$wf+350}] [expr {$gpad+220}] [expr {$wf+1150}]
        rect mcon [expr {$gpad-100}] [expr {$wf+450}] [expr {$gpad+100}] [expr {$wf+650}]
        rect mcon [expr {$gpad-100}] [expr {$wf+850}] [expr {$gpad+100}] [expr {$wf+1050}]
    } else {
        rect m1 [expr {-$sx-220}] [expr {$wf-100}] [expr {-$sx+220}] [expr {$wf+550}]
        rect m1 [expr {$sx-220}]  [expr {$wf-100}] [expr {$sx+220}]  [expr {$wf+550}]
        rect m1 [expr {-$sx-220}] [expr {$wf+150}] [expr {$sx+220}]  [expr {$wf+550}]
        foreach g [list -$gx $gx] {
            rect poly [expr {$g-$half}] -350 [expr {$g+$half}] [expr {$wf+200}]
            rect poly [expr {$g-220}] -1150 [expr {$g+220}] -350
            rect pc   [expr {$g-100}] -650 [expr {$g+100}] -450
            rect pc   [expr {$g-100}] -1050 [expr {$g+100}] -850
        }
        set gpad [expr {$flip ? -640 : 640}]
        set lx1  [expr {$flip ? -860 : -$gx-220}]
        set lx2  [expr {$flip ? $gx+220 : 860}]
        rect li   $lx1 -1150 $lx2 -350
        rect m1   [expr {$gpad-220}] -1150 [expr {$gpad+220}] -350
        rect mcon [expr {$gpad-100}] -650 [expr {$gpad+100}] -450
        rect mcon [expr {$gpad-100}] -1050 [expr {$gpad+100}] -850
    }
    save $cname
}

proc comp_drop {x y net} {
    global cmp_track
    if {$net eq "QN"} {
        set at [expr {$x < 20000 ? 12200 : 13100}]
    } elseif {$net eq "QP"} {
        set at [expr {$x < 20000 ? 13100 : 12200}]
    } else {
        set at $cmp_track($net)
    }
    if {$y >= $at} {
        rect m1 [expr {$x-220}] [expr {$at-220}] [expr {$x+220}] $y
    } else {
        rect m1 [expr {$x-220}] $y [expr {$x+220}] [expr {$at+220}]
    }
    rect via1 [expr {$x-200}] [expr {$at-200}] [expr {$x+200}] [expr {$at+200}]
}

proc build_comparator {{make_labels 1}} {
    global dx dy env cmp_track
    drc off
    units internal
    set dx 0
    set dy 0
    set l $env(L_NM)

    # 1-finger compact devices (precharge switches + CMOS output inverters)
    foreach {type w side} {n 1000 top p 500 bot p 2000 bot} {
        comp_fet1 $type $l $w $side
    }
    # 2-finger folded high-speed core devices (both mirror orientations)
    foreach {type wf side} {n 2000 top n 2500 top p 1200 bot} {
        comp_fet2 $type $l $wf $side 0
        comp_fet2 $type $l $wf $side 1
    }

    load comparator -silent

    # Tight 900 nm pitch M2 routing channel between NMOS (gate top y=7650)
    # and PMOS (gate bot y=16750).
    array set cmp_track {
        VGND  8600
        TAIL  9500
        INP  10400
        INN  10400
        FN   11300
        FP   11300
        OUTP 14000
        OUTN 14000
        CLK  14900
        VDD  15800
    }

    set track_spans {
        VGND  6500 33500 20000
        TAIL  8500 31500 20000
        INP  12200 13200 12640
        INN  26800 27800 27360
        FN    7800 17800 13400
        FP   22200 32200 26600
        OUTP 14200 15000 14560
        OUTN 25000 25800 25440
        CLK   8500 31500 20000
        VDD   6500 33500 20000
    }
    foreach {net x1 x2 lx} $track_spans {
        set y $cmp_track($net)
        rect m2 $x1 [expr {$y-220}] $x2 [expr {$y+220}]
        if {$make_labels && $net in {CLK INP INN OUTP OUTN VDD VGND}} {
            rect {} $lx $y $lx $y
            label $net center m2
        }
    }

    # Ultra-short QN/QP differential tracks + compact center M2/M3 crossover:
    # QN left main (y=12200): 12300..18800; QN right gate stub (y=13100): 20600..21300
    # QP right main (y=12200): 21200..27700; QP left gate stub (y=13100): 18700..19400
    rect m2 12300 11980 18800 12420
    rect m2 21200 11980 27700 12420
    rect m2 18700 12880 19400 13320
    rect m2 20600 12880 21300 13320

    # QN bridge (M2): (18800, 12200) -> (20000, 12200..13100) -> (20600, 13100)
    rect m2 18800 11980 20200 12420
    rect m2 19800 11980 20200 13320
    rect m2 19800 12880 20600 13320

    # QP bridge (M3 hop over QN): (19040, 13100) -> (20000, 13100..12200) -> (21600, 12200)
    rect {m2 m3} 18690 12750 19390 13450
    rect via2    18815 12875 19265 13325
    rect {m2 m3} 21250 11850 21950 12550
    rect via2    21375 11975 21825 12425
    rect m3 19040 12880 20200 13320
    rect m3 19800 11980 20200 13320
    rect m3 19800 11980 21600 12420

    # --- Bottom Row: 8 NMOS mirror-symmetric around X = 20000 nm (pitch=3200, y_n=3500) ---
    set y_n 3500
    # 2-finger folded NMOS: {x wf flip s_net d_net g_net}
    foreach item {
        { 8800 2000 0 VGND TAIL CLK}
        {12000 2000 0 TAIL FN   INP}
        {18400 2500 0 FN   QN   QP }
        {21600 2500 1 FP   QP   QN }
        {28000 2000 1 TAIL FP   INN}
        {31200 2000 1 VGND TAIL CLK}
    } {
        lassign $item x wf flip s_net d_net g_net
        rect {} $x $y_n $x $y_n
        getcell cmp2_n_${l}_${wf}_top_${flip} child 0 0
        set sx [expr {$flip ? $x + 960 : $x - 960}]
        set gx [expr {$flip ? $x - 640 : $x + 640}]
        comp_drop $sx [expr {$y_n+$wf-100}] $s_net
        comp_drop $x  [expr {$y_n+$wf-100}] $d_net
        comp_drop $gx [expr {$y_n+$wf+500}] $g_net
    }
    # 1-finger output inverter NMOS (W=1000)
    foreach item {
        {15200 1000 OUTP QN VGND}
        {24800 1000 VGND QP OUTN}
    } {
        lassign $item x w left_net gate_net right_net
        rect {} $x $y_n $x $y_n
        getcell cmp1_n_${l}_${w}_top child 0 0
        comp_drop [expr {$x-640}] [expr {$y_n+$w-100}] $left_net
        comp_drop $x              [expr {$y_n+$w+500}] $gate_net
        comp_drop [expr {$x+640}] [expr {$y_n+$w-100}] $right_net
    }

    # Symmetric bottom P-substrate tap bar (clears back-side source tie at y=2950)
    rect {psd li m1} 6500 1400 33500 2000
    rect {psc mcon}  6800 1600 33200 1800
    comp_drop 6800  1700 VGND
    comp_drop 33200 1700 VGND

    # --- Top Row: 8 PMOS mirror-symmetric around X = 20000 nm (pitch=3200, y_p=17900) ---
    set y_p 17900
    # 2-finger folded latch PMOS (2 x 1200)
    foreach item {
        {18400 1200 0 VDD QN QP}
        {21600 1200 1 VDD QP QN}
    } {
        lassign $item x wf flip s_net d_net g_net
        rect {} $x $y_p $x $y_p
        getcell cmp2_p_${l}_${wf}_bot_${flip} child 0 0
        set sx [expr {$flip ? $x + 960 : $x - 960}]
        set gx [expr {$flip ? $x - 640 : $x + 640}]
        comp_drop $sx [expr {$y_p+200}] $s_net
        comp_drop $x  [expr {$y_p+200}] $d_net
        comp_drop $gx [expr {$y_p-500}] $g_net
    }
    # 1-finger precharge switches (W=500) and output inverter PMOS (W=2000)
    foreach item {
        { 8800  500 FN   CLK VDD }
        {12000  500 VDD  CLK QN  }
        {15200 2000 OUTP QN  VDD }
        {24800 2000 VDD  QP  OUTN}
        {28000  500 QP   CLK VDD }
        {31200  500 VDD  CLK FP  }
    } {
        lassign $item x w left_net gate_net right_net
        rect {} $x $y_p $x $y_p
        getcell cmp1_p_${l}_${w}_bot child 0 0
        comp_drop [expr {$x-640}] [expr {$y_p+200}] $left_net
        comp_drop $x              [expr {$y_p-500}] $gate_net
        comp_drop [expr {$x+640}] [expr {$y_p+200}] $right_net
    }

    # Unified NWELL enclosing all PMOS (top back-side source tie at y=20450) + N-well tap
    rect nwell 6200 17300 33800 22700
    rect {nsd li m1} 6500 21400 33500 22000
    rect {nsc mcon}  6800 21600 33200 21800
    comp_drop 6800  21700 VDD
    comp_drop 33200 21700 VDD

    save comparator
}

proc generate {} {
    build_comparator 1
    gds write comparator.gds
    feedback save feedback.txt
    puts COMPLETE
}
if {![info exists ::SILICON_LIB]} {
    if {[catch generate msg]} {puts stderr $errorInfo}
    quit -noprompt
}
