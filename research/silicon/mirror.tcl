# Integer nanometres, on SKY130's 5 nm grid. Use coordinates relative to
# each device centre and the lower edge of its active area.
proc rect {layers x1 y1 x2 y2} {
    global dx dy
    box values [expr {($x1+$dx)/5}]i [expr {($y1+$dy)/5}]i [expr {($x2+$dx)/5}]i [expr {($y2+$dy)/5}]i
    foreach layer $layers {paint $layer}
}
proc unit {name w} {
    load $name -silent
    rect ndiff -1700 0 1700 $w
    rect poly -1000 -950 1000 [expr {$w+200}]
    foreach x {-1350 1350} {
        rect {li m1} [expr {$x-220}] 100 [expr {$x+220}] [expr {$w-100}]
        for {set y 250} {$y < $w} {incr y 500} {
            rect {ndc mcon} [expr {$x-100}] [expr {$y-100}] [expr {$x+100}] [expr {$y+100}]
        }
    }
    rect {li m1} -600 -850 600 -350
    rect {pc mcon} -400 -700 400 -500
    save $name
}

proc generate {} {
    global dx dy env
    drc off
    units internal
    set dx 0
    set dy 0
    unit nfet 4000
    set outer nfet
    if {$env(FAULT) eq "ratio"} {
        unit small 2000
        set outer small
    }

    load mirror -silent
    set dx 142600
    set dy 2500
    set pitch $env(PITCH)
    foreach x [list -$pitch 0 $pitch] {
        rect {} $x 0 $x 0
        getcell [expr {$x == 0 ? "nfet" : $outer}] child 0 0
        set s [expr {$x-1350}]
        rect m1 [expr {$s-220}] 1000 [expr {$s+220}] 5000
        if {$x != 0 && !($x > 0 && $env(FAULT) eq "open")} {
            rect via1 [expr {$x+1150}] 800 [expr {$x+1550}] 1200
        }
    }
    # Common gate and diode connection, output drain strap on M2.
    rect m1 -$pitch -820 $pitch -380
    rect m1 1130 -820 1570 3000
    rect via1 1150 2400 1550 2800
    rect m2 1100 2350 9910 2850
    rect m2 -9910 750 [expr {$pitch+1600}] 1250
    # Common source strap and distributed substrate taps.
    rect {psd li m1} -6000 4550 6000 5150
    rect {psc mcon} -5700 4750 5700 4950
    rect {} 0 4850 0 4850
    label VGND center m1
    port make 3
    # Tiny Tapeout ua[0] and ua[1], landing pads at the DEF coordinates.
    foreach {x y portname idx} {9660 2600 REF 1 -9660 1000 OUT 2} {
        rect {m2 m3 m4} [expr {$x-400}] [expr {$y-400}] [expr {$x+400}] [expr {$y+400}]
        rect {via2 via3} [expr {$x-250}] [expr {$y-250}] [expr {$x+250}] [expr {$y+250}]
        rect m4 [expr {$x-300}] -2000 [expr {$x+300}] $y
        rect m4 [expr {$x-450}] -2500 [expr {$x+450}] -1500
        rect {} $x -2000 $x -2000
        label $portname center m4
        port make $idx
    }
    if {$env(FAULT) eq "spacing"} {
        rect m2 -3700 1330 -2600 1700
    }
    save mirror
    gds write mirror.gds
    lef write mirror.lef
    feedback save feedback.txt
    puts COMPLETE
}
if {[catch generate msg]} {puts stderr $errorInfo}
quit -noprompt
