proc verify {} {
    global env
    drc off
    gds read $env(CELL).gds
    load $env(CELL)
    select top cell
    expand
    flatten flat
    load flat
    select top cell
    if {$env(MODE) eq "drc"} {
        drc style drc(full)
        drc on
        drc check
        drc catchup
        set fp [open magic.txt w]
        foreach {rule boxes} [drc listall why] {
            foreach b $boxes {puts $fp "$rule\t$b"}
        }
        puts $fp "END [cif scale out]"
        close $fp
    } else {
        set index 0
        foreach name $env(PINS) {findlabel $name; port make [incr index]}
        extract all
        ext2spice lvs
        ext2spice subcircuit top on
        ext2spice -o layout.spice
        ext2spice cthresh 0
        if {$env(CELL) in {opamp bandgap comparator ldo osc}} {
            extresist threshold 0
            extresist mindelay 0
            extresist all
            ext2spice extresist on
        } elseif {$env(CELL) eq "sar_adc"} {
            extresist simplify on
            extresist minresist 10000
            extresist threshold 0
            extresist mindelay 0
            extresist all
            ext2spice extresist on
        } elseif {$env(CELL) eq "tt_um_miracleworks_analog"} {
            extresist simplify on
            extresist minresist 4000
            extresist prune 0.5
            extresist threshold 0
            extresist mindelay 0
            extresist all
            ext2spice extresist on
        }
        ext2spice -o pex.spice
    }
    puts COMPLETE
}
if {[catch verify msg]} {puts stderr $errorInfo}
quit -noprompt
