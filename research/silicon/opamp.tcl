# Nanometres on the 5 nm manufacturing grid. Vertical M1 drops meet M2 tracks.
proc rect {layers x1 y1 x2 y2} {
    global dx dy
    box values [expr {($x1+$dx)/5}]i [expr {($y1+$dy)/5}]i [expr {($x2+$dx)/5}]i [expr {($y2+$dy)/5}]i
    foreach layer $layers {paint $layer}
}
proc opamp_fet {type w} {
    load $type$w -silent
    if {$type eq "p"} {rect nwell -1500 -500 1500 [expr {$w+500}]}
    rect ${type}diff -1200 0 1200 $w
    rect poly -500 -950 500 [expr {$w+200}]
    foreach x {-850 850} {
        rect {li m1} [expr {$x-220}] 100 [expr {$x+220}] [expr {$w-100}]
        for {set y 250} {$y < $w} {incr y 500} {
            rect [list ${type}dc mcon] [expr {$x-100}] [expr {$y-100}] [expr {$x+100}] [expr {$y+100}]
        }
    }
    rect {li m1} -300 -850 300 -350
    rect {pc mcon} -150 -700 150 -500
    save $type$w
}
proc opamp_drop {x y net} {
    global opamp_track env
    set at $opamp_track($net)
    rect m1 [expr {$x-220}] [expr {$at-220}] [expr {$x+220}] $y
    if {$net ne "OUT" || $x > 25000 || $x in $env(VIAS)} {
        rect via1 [expr {$x-200}] [expr {$at-200}] [expr {$x+200}] [expr {$at+200}]
    }
}
proc build_opamp {{make_labels 1}} {
    global dx dy env opamp_track
    drc off
    units internal
    set dx 0
    set dy 0
    foreach {type w} {n 2000 n 4000 p 3000 p 6000} {opamp_fet $type $w}
    load opamp -silent
    rect nwell 25300 9400 44900 18800
    set y 1000
    foreach net {VGND BIAS TAIL MINUS PLUS DIODE VDD MID OUT} {
        set opamp_track($net) $y
        rect m2 500 [expr {$y-250}] 45500 [expr {$y+250}]
        if {$make_labels} {
            rect {} 800 $y 800 $y
            label $net center m2
        }
        incr y 1000
    }
    set x 2000
    foreach {cell s g d} {
        n4000 VGND BIAS BIAS
        n4000 VGND BIAS TAIL
        n2000 TAIL MINUS DIODE
        n2000 TAIL PLUS MID
        n4000 VGND BIAS OUT
        n4000 VGND BIAS OUT
        n4000 VGND BIAS OUT
        n4000 VGND BIAS OUT
        p3000 VDD DIODE DIODE
        p3000 VDD DIODE MID
        p6000 VDD MID OUT
        p6000 VDD MID OUT
        p6000 VDD MID OUT
        p6000 VDD MID OUT
    } {
        if {$x == 26000} {incr x 200}
        rect {} $x 11000 $x 11000
        getcell $cell child 0 0
        opamp_drop [expr {$x-850}] 11500 $s
        opamp_drop $x 10500 $g
        opamp_drop [expr {$x+850}] 11500 $d
        incr x 3000
    }
    # Tap both wells.
    rect {psd li m1} 1100 15800 23900 16400
    rect {psc mcon} 1400 16000 23600 16200
    opamp_drop 24500 16300 VGND
    rect m1 23500 15800 24600 16300
    rect {nsd li m1} 26100 17700 44000 18300
    rect {nsc mcon} 26400 17900 43700 18100
    opamp_drop 44900 18200 VDD
    rect m1 43500 17700 45000 18200

    # Output on the M3 bottom plate. MID rises above the plate on M4.
    foreach {x y} {21500 9000 23500 8000} {
        rect {m2 m3} [expr {$x-400}] [expr {$y-400}] [expr {$x+400}] [expr {$y+400}]
        rect via2 [expr {$x-250}] [expr {$y-250}] [expr {$x+250}] [expr {$y+250}]
    }
    rect m3 21100 9000 21900 20500
    rect m4 23100 7600 23900 21600
    rect via3 23250 7750 23750 8250
    set dx 23000
    set dy 20000
    set r [expr {$env(SIDE)/2}]
    rect m3 [expr {-$r-500}] -500 [expr {$r+500}] [expr {2*$r+500}]
    rect mimcap -$r 0 $r [expr {2*$r}]
    rect mimcc 250 750 750 1250
    set dx 0
    set dy 0
    if {$env(STUB) > 0} {
        rect m2 5500 4250 6800 [expr {4250+$env(STUB)}]
    }
    save opamp
}
proc generate {} {
    build_opamp 1
    gds write opamp.gds
    feedback save feedback.txt
    puts COMPLETE
}
if {![info exists ::SILICON_LIB]} {
    if {[catch generate msg]} {puts stderr $errorInfo}
    quit -noprompt
}
