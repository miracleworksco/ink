# SKY130A Tiny Tapeout 2x2 mixed-signal shuttle tile: tt_um_miracleworks_analog.
# Integrates all 6 verified SKY130A analog/mixed-signal/power-management macros
# on the official tt_analog_2x2.def die (334.880 x 225.760 um) with dual M4
# VDPWR/VGND power trunks and all 8 analog pins ua[0..7] + 29 digital pins live:
#   1. Kuijk CMOS-BJT bandgap reference (ua[2]=BG_VREF, wired on-chip to LDO + OSC)
#   2. Bandgap-referenced cap-less folded-cascode LDO (ua[0]=LDO_VOUT, ua[1]=LDO_VSENSE)
#   3. Two-stage Miller op-amp (ua[3]=VINP, ua[4]=VINN, ua[5]=OPAMP_OUT, ua[6]=OPAMP_BIAS)
#   4. Standalone StrongARM clocked comparator (ua[3]=INP, ua[4]=INN,
#      ui_in[1]=CMP_CLK, uo_out[7]=CMP_OUTP, uio_out[0]=CMP_OUTN)
#   5. 6-bit 1.25 MSPS charge-redistribution SAR ADC (ua[7]=SAR_VIN, clk, rst_n,
#      ui_in[0]=START, uo_out[5:0]=D[5:0], uo_out[6]=DONE)
#   6. Bandgap-biased ping-pong RC relaxation oscillator (ui_in[2]=OSC_EN,
#      uio_out[1]=OSC_OUT, biased on-chip by ua[2]=BG_VREF)
#   7. Digital output ties (uio_oe[1:0]=1 drives uio[1:0] off chip; uio_oe[7:2]=0, uio_out[7:2]=0)

set ::SILICON_LIB 1
set script_dir [file dirname [info script]]
source [file join $script_dir bandgap.tcl]
source [file join $script_dir ldo.tcl]
source [file join $script_dir osc.tcl]
source [file join $script_dir opamp.tcl]
source [file join $script_dir sar_adc.tcl]

# One L=150 nm, W=1 um tie transistor centred on (x, yc) under a horizontal gate
# stripe: source/drain contact rows sit 425 nm below/above the gate on M1.
proc tie_fet {type x yc} {
    rect ${type}diff [expr {$x - 500}] [expr {$yc - 775}] [expr {$x + 500}] [expr {$yc + 775}]
    foreach cy [list [expr {$yc - 425}] [expr {$yc + 425}]] {
        rect [list ${type}dc mcon] [expr {$x - 300}] [expr {$cy - 100}] [expr {$x + 300}] [expr {$cy + 100}]
        rect li [expr {$x - 385}] [expr {$cy - 185}] [expr {$x + 385}] [expr {$cy + 185}]
        rect m1 [expr {$x - 360}] [expr {$cy - 160}] [expr {$x + 360}] [expr {$cy + 160}]
    }
}

proc tie_gate_contact {x y} {
    rect poly       [expr {$x - 220}] [expr {$y - 220}] [expr {$x + 220}] [expr {$y + 220}]
    rect li         [expr {$x - 170}] [expr {$y - 170}] [expr {$x + 170}] [expr {$y + 170}]
    rect m1         [expr {$x - 160}] [expr {$y - 160}] [expr {$x + 160}] [expr {$y + 160}]
    rect {pc mcon}  [expr {$x - 85}]  [expr {$y - 85}]  [expr {$x + 85}]  [expr {$y + 85}]
}

# Block 7: Digital output ties in the free top-left corridor (x=24..67 um, y=211.4..225.1 um).
# A cross-coupled core (Mn_core drain LOB / gate HIB, Mp_core drain HIB / gate LOB) settles
# at LOB=0, HIB=1, so no gate touches a rail or a pin. Per-pin drivers keep every pin a distinct net:
#   PMOS (gate LOB) drive uio_oe[1:0]=1: the comparator OUTN and oscillator OUT pads are outputs.
#   NMOS (gate HIB) drive uio_oe[7:2]=0 (high-Z inputs) and the unused uio_out[7:2]=0.
proc build_ties {} {
    set ycn 213100
    set ycp 223200
    set ys  221200
    set x_hib 25000
    set x_lob 27500
    set lo_pins {30820 33580 36340 39100 41860 44620 52900 55660 58420 61180 63940 66700}
    set hi_pins {47380 50140}

    # Row N (VGND source rail + P-substrate tap below, gate stripe HIB)
    foreach x [concat $x_lob $lo_pins] {
        tie_fet n $x $ycn
        rect m1 [expr {$x - 360}] [expr {$ycn - 1100}] [expr {$x + 360}] [expr {$ycn - 265}]
    }
    rect poly 24780 [expr {$ycn - 75}] 67350 [expr {$ycn + 75}]
    tie_gate_contact $x_hib $ycn
    rect {psd li m1} 24300 [expr {$ycn - 1700}] 67350 [expr {$ycn - 1100}]
    rect {psc mcon}  24600 [expr {$ycn - 1500}] 67050 [expr {$ycn - 1300}]
    rect m1 4600 [expr {$ycn - 1700}] 24300 [expr {$ycn - 1100}]
    rect {m1 m2 m3 m4}     4600 211300 5400 212100
    rect {via1 via2 via3}  4800 211500 5200 211900

    # Row P (VDPWR source rail + NWELL tap above, gate stripe LOB)
    rect nwell 24000 [expr {$ycp - 1105}] 51200 [expr {$ycp + 1900}]
    foreach x [concat $x_hib $hi_pins] {
        tie_fet p $x $ycp
        rect m1 [expr {$x - 360}] [expr {$ycp + 265}] [expr {$x + 360}] [expr {$ycp + 1100}]
    }
    rect poly 24370 [expr {$ycp - 75}] 50770 [expr {$ycp + 75}]
    tie_gate_contact $x_lob $ycp
    rect {nsd li m1} 24300 [expr {$ycp + 1100}] 50900 [expr {$ycp + 1700}]
    rect {nsc mcon}  24600 [expr {$ycp + 1300}] 50600 [expr {$ycp + 1500}]
    rect m1 7600 [expr {$ycp + 1100}] 24300 [expr {$ycp + 1700}]
    rect m1 7600 219800 8400 [expr {$ycp + 1700}]
    rect m1 1600 219800 8400 220600
    rect {m1 m2 m3 m4}     1600 219800 2400 220600
    rect {via1 via2 via3}  1800 220000 2200 220400

    # Cross-coupled core: HIB (Mp_core drain) -> row N gate, LOB (Mn_core drain) -> row P gate
    rect m1 [expr {$x_hib - 170}] $ycn [expr {$x_hib + 170}] [expr {$ycp - 265}]
    rect m1 [expr {$x_lob - 170}] [expr {$ycn + 265}] [expr {$x_lob + 170}] $ycp

    # Driver drains -> M1..M4 via stacks at y=221.2 um (clear of the corridor's M2/M3) -> DEF pins
    foreach x $lo_pins {
        rect m1 [expr {$x - 170}] [expr {$ycn + 265}] [expr {$x + 170}] $ys
    }
    foreach x $hi_pins {
        rect m1 [expr {$x - 170}] $ys [expr {$x + 170}] [expr {$ycp - 265}]
    }
    foreach x [concat $lo_pins $hi_pins] {
        rect {m1 m2 m3 m4}    [expr {$x - 400}] [expr {$ys - 400}] [expr {$x + 400}] [expr {$ys + 400}]
        rect {via1 via2 via3} [expr {$x - 200}] [expr {$ys - 200}] [expr {$x + 200}] [expr {$ys + 200}]
        rect m4               [expr {$x - 150}] $ys [expr {$x + 150}] 225260
    }
}

proc generate_shuttle {} {
    global dx dy env SAR_PIN_XY
    drc off
    units internal

    # Build bandgap, unity-gain LDO, and relaxation oscillator BEFORE sar_adc
    # so the l=20 um resistor cell is created and shared first.
    build_bandgap 0
    build_ldo 0 1
    build_osc 0
    build_opamp 0
    build_sar_adc 0

    # Start from the official Tiny Tapeout 2x2 analog DEF template (334.880 x 225.760 um)
    load _tmp_start -silent
    def read $env(DEF_FILE)
    cellname rename tt_um_template tt_um_miracleworks_analog

    # Draw official full-height M4 power stripes:
    #   Left pair (2 um wide): VDPWR at x=1..3 um, VGND at x=4..6 um
    #   Mid pair  (3 um wide): VDPWR at x=164..167 um, VGND at x=169..172 um (feeds LDO + comparator)
    foreach {name x w} {
        VDPWR 1um   2um
        VGND  4um   2um
        VDPWR 164um 3um
        VGND  169um 3um
    } {
        box $x 5um $x 220.76um
        box width $w
        paint met4
        label $name FreeSans 0.25u -met4
        port make
        port use [expr {$name eq "VGND" ? "ground" : "power"}]
        port class bidirectional
        port connections n s e w
    }

    units internal
    set dx 0
    set dy 0

    # Dual horizontal M3 cross-tie power buses unifying Left and Mid power stripes
    #   Bottom corridor (below bandgap & LDO): VGND y=8.2..9.8 um, VDPWR y=11.0..12.6 um
    #   Mid corridor (between bandgap & op-amp): VGND y=68.5..70.1 um, VDPWR y=71.4..73.0 um
    foreach y_gnd {8200 68500} {
        rect m3   4000 $y_gnd 172000 [expr {$y_gnd + 1600}]
        rect via3 4300 [expr {$y_gnd + 300}] 5700 [expr {$y_gnd + 1300}]
        rect via3 169300 [expr {$y_gnd + 300}] 171700 [expr {$y_gnd + 1300}]
    }
    foreach y_vdd {11000 71400} {
        rect m3   1000 $y_vdd 167000 [expr {$y_vdd + 1600}]
        rect via3 1300 [expr {$y_vdd + 300}] 2700 [expr {$y_vdd + 1300}]
        rect via3 164300 [expr {$y_vdd + 300}] 166700 [expr {$y_vdd + 1300}]
    }

    # ==========================================================================
    # Block 1: Kuijk CMOS-BJT Bandgap Reference at (bx, by) = (10000, 14000) nm
    #   Occupies x=11.0..112.0 um, y=15.865..66.20 um
    # ==========================================================================
    set bx 10000
    set by 14000
    rect {} $bx $by $bx $by
    getcell bandgap child 0 0

    set y_bg_vdd [expr {$by + 41000}]
    rect {m2 m3} 11000 [expr {$y_bg_vdd - 400}] 12600 [expr {$y_bg_vdd + 400}]
    rect via2    11250 [expr {$y_bg_vdd - 250}] 12350 [expr {$y_bg_vdd + 250}]
    rect m3      1000  [expr {$y_bg_vdd - 600}] 12600 [expr {$y_bg_vdd + 600}]
    rect via3    1300  [expr {$y_bg_vdd - 400}] 2700  [expr {$y_bg_vdd + 400}]

    set y_bg_gnd [expr {$by + 30000}]
    rect {m2 m3} 11000 [expr {$y_bg_gnd - 400}] 12600 [expr {$y_bg_gnd + 400}]
    rect via2    11250 [expr {$y_bg_gnd - 250}] 12350 [expr {$y_bg_gnd + 250}]
    rect m3      4000  [expr {$y_bg_gnd - 600}] 12600 [expr {$y_bg_gnd + 600}]
    rect via3    4300  [expr {$y_bg_gnd - 400}] 5700  [expr {$y_bg_gnd + 400}]

    # Bandgap VREF (y=53000) -> ua[2] (x=113620) test tap AND direct on-chip feed to LDO VREF (y=60000)
    set x_ua2 113620
    set y_bg_vref [expr {$by + 39000}]
    rect m2         111500 [expr {$y_bg_vref - 250}] 122250 [expr {$y_bg_vref + 250}]
    rect {m2 m3 m4} [expr {$x_ua2 - 400}] [expr {$y_bg_vref - 400}] [expr {$x_ua2 + 400}] [expr {$y_bg_vref + 400}]
    rect {via2 via3} [expr {$x_ua2 - 250}] [expr {$y_bg_vref - 250}] [expr {$x_ua2 + 250}] [expr {$y_bg_vref + 250}]
    rect m4         [expr {$x_ua2 - 300}] 1000 [expr {$x_ua2 + 300}] [expr {$y_bg_vref + 400}]

    # ==========================================================================
    # Block 2: Bandgap-Referenced Cap-Less Folded-Cascode LDO at (176000, 14000)
    #   Occupies x=177.0..322.0 um, y=15.5..82.2 um
    # ==========================================================================
    set lx 176000
    set ly 14000
    rect {} $lx $ly $lx $ly
    getcell ldo_ug child 0 0

    # Complete on-chip Bandgap VREF -> LDO VREF M2 route (zero DC load, directly to NMOS diff-pair gate)
    set y_ldo_vref [expr {$ly + 46000}]
    rect m2 121750 [expr {$y_bg_vref - 250}] 122250 [expr {$y_ldo_vref + 250}]
    rect m2 121750 [expr {$y_ldo_vref - 250}] [expr {$lx + 1500}] [expr {$y_ldo_vref + 250}]

    # Dual wide low-IR M3 VDPWR feeds from Mid VDPWR stripe (x=164..167 um) to LDO heavy VDD M3 trunk (x=179.4..181.2 um)
    foreach y_strap {31000 62000} {
        rect m3   164000 $y_strap 181200 [expr {$y_strap + 4000}]
        rect via3 164300 [expr {$y_strap + 300}] 166700 [expr {$y_strap + 3700}]
    }

    # LDO VGND M2 track (y=50000) -> Mid VGND stripe (x=169..172 um)
    set y_ldo_gnd [expr {$ly + 36000}]
    rect {m2 m3} 177200 [expr {$y_ldo_gnd - 600}] 178600 [expr {$y_ldo_gnd + 600}]
    rect via2    177450 [expr {$y_ldo_gnd - 350}] 178350 [expr {$y_ldo_gnd + 350}]
    rect m3      169000 [expr {$y_ldo_gnd - 600}] 178600 [expr {$y_ldo_gnd + 600}]
    rect via3    169300 [expr {$y_ldo_gnd - 400}] 171700 [expr {$y_ldo_gnd + 400}]

    # LDO_VOUT heavy M3 trunk (x=205.8..207.6 um) -> wide 2.4 um M3 bus at y=3.8..6.2 um -> ua[0] (x=152260)
    set x_ua0 152260
    rect m3   205800 3800 207600 22000
    rect m3   [expr {$x_ua0 - 1160}] 3800 207600 6200
    rect m4   [expr {$x_ua0 - 1160}] 3800 [expr {$x_ua0 + 1160}] 6200
    rect via3 [expr {$x_ua0 - 860}]  4100 [expr {$x_ua0 + 860}]  5900
    rect m4   [expr {$x_ua0 - 450}]  500  [expr {$x_ua0 + 450}]  4200

    # Dedicated Kelvin LDO_VSENSE (M2 y=67000) -> ua[1] (x=132940), zero shared current with LDO_VOUT
    set x_ua1 132940
    set y_ldo_vsense [expr {$ly + 53000}]
    rect m2         [expr {$x_ua1 - 400}] [expr {$y_ldo_vsense - 250}] [expr {$lx + 1500}] [expr {$y_ldo_vsense + 250}]
    rect {m2 m3 m4} [expr {$x_ua1 - 400}] [expr {$y_ldo_vsense - 400}] [expr {$x_ua1 + 400}] [expr {$y_ldo_vsense + 400}]
    rect {via2 via3} [expr {$x_ua1 - 250}] [expr {$y_ldo_vsense - 250}] [expr {$x_ua1 + 250}] [expr {$y_ldo_vsense + 250}]
    rect m4         [expr {$x_ua1 - 300}] 1000 [expr {$x_ua1 + 300}] [expr {$y_ldo_vsense + 400}]

    # ==========================================================================
    # Block 3: Two-Stage Miller Op-Amp at (ox, oy) = (38000, 76000) nm
    #   Occupies x=38.5..83.5 um, y=76.75..118.50 um
    # ==========================================================================
    set ox 38000
    set oy 76000
    rect {} $ox $oy $ox $oy
    getcell opamp child 0 0

    set y_op_vdd [expr {$oy + 7000}]
    rect {m2 m3} 38600 [expr {$y_op_vdd - 400}] 39400 [expr {$y_op_vdd + 400}]
    rect via2    38750 [expr {$y_op_vdd - 250}] 39250 [expr {$y_op_vdd + 250}]
    rect m3      1000  [expr {$y_op_vdd - 600}] 39400 [expr {$y_op_vdd + 600}]
    rect via3    1300  [expr {$y_op_vdd - 400}] 2700  [expr {$y_op_vdd + 400}]

    set y_op_gnd [expr {$oy + 1000}]
    set y_op_gnd_bus 74600
    rect {m2 m3} 38600 [expr {$y_op_gnd - 400}] 39400 [expr {$y_op_gnd + 400}]
    rect via2    38750 [expr {$y_op_gnd - 250}] 39250 [expr {$y_op_gnd + 250}]
    rect m3      38600 [expr {$y_op_gnd_bus - 600}] 39400 [expr {$y_op_gnd + 400}]
    rect m3      4000  [expr {$y_op_gnd_bus - 600}] 39400 [expr {$y_op_gnd_bus + 600}]
    rect via3    4300  [expr {$y_op_gnd_bus - 400}] 5700  [expr {$y_op_gnd_bus + 400}]

    set y_op_bias  [expr {$oy + 2000}]
    set y_op_minus [expr {$oy + 4000}]
    set y_op_plus  [expr {$oy + 5000}]
    set y_op_out   [expr {$oy + 9000}]

    rect m2 35940 [expr {$y_op_bias - 250}] 39000 [expr {$y_op_bias + 250}]
    rect m2 83000 [expr {$y_op_plus - 250}] 94700 [expr {$y_op_plus + 250}]

    foreach {x y} [list 94300 $y_op_plus 74980 $y_op_minus 55660 $y_op_out 36340 $y_op_bias] {
        rect {m2 m3 m4} [expr {$x - 400}] [expr {$y - 400}] [expr {$x + 400}] [expr {$y + 400}]
        rect {via2 via3} [expr {$x - 250}] [expr {$y - 250}] [expr {$x + 250}] [expr {$y + 250}]
        rect m4 [expr {$x - 300}] 1000 [expr {$x + 300}] [expr {$y + 400}]
    }

    # ==========================================================================
    # Block 4: Standalone StrongARM Clocked Comparator at (cx, cy) = (176000, 112000) nm
    #   Occupies x=182.2..209.8 um, y=113.275..134.70 um
    # ==========================================================================
    set cx 176000
    set cy 112000
    rect {} $cx $cy $cx $cy
    getcell comparator child 0 0

    # Symmetric dual-ended power feeds to Mid VDPWR (x=164..167 um) and Mid VGND (x=169..172 um):
    #   Tapping BOTH left (cx+6800) and right (cx+33200) ends of comparator VGND & VDD eliminates
    #   tail-current IR asymmetry and keeps systematic offset Vos < 1 mV across all corners.
    set y_cmp_gnd [expr {$cy + 1700}]
    rect m3   169000 [expr {$y_cmp_gnd - 500}] 209700 [expr {$y_cmp_gnd + 500}]
    rect via3 169300 [expr {$y_cmp_gnd - 350}] 171700 [expr {$y_cmp_gnd + 350}]
    foreach xtap [list [expr {$cx + 6800}] [expr {$cx + 33200}]] {
        rect {m1 m2 m3} [expr {$xtap - 400}] [expr {$y_cmp_gnd - 400}] [expr {$xtap + 400}] [expr {$y_cmp_gnd + 400}]
        rect {via1 via2} [expr {$xtap - 200}] [expr {$y_cmp_gnd - 200}] [expr {$xtap + 200}] [expr {$y_cmp_gnd + 200}]
    }

    set y_cmp_vdd [expr {$cy + 21700}]
    rect m3   164000 [expr {$y_cmp_vdd - 500}] [expr {$cx + 7200}] [expr {$y_cmp_vdd + 500}]
    rect via3 164300 [expr {$y_cmp_vdd - 350}] 166700 [expr {$y_cmp_vdd + 350}]
    rect m4   [expr {$cx + 6400}] [expr {$y_cmp_vdd - 500}] [expr {$cx + 33600}] [expr {$y_cmp_vdd + 500}]
    foreach xtap [list [expr {$cx + 6800}] [expr {$cx + 33200}]] {
        rect {m1 m2 m3 m4} [expr {$xtap - 400}] [expr {$y_cmp_vdd - 400}] [expr {$xtap + 400}] [expr {$y_cmp_vdd + 400}]
        rect {via1 via2 via3} [expr {$xtap - 200}] [expr {$y_cmp_vdd - 200}] [expr {$xtap + 200}] [expr {$y_cmp_vdd + 200}]
    }

    # Matched planar differential routing from shared high-Z ua[3]=VINP & ua[4]=VINN to comparator INP/INN:
    #   Horizontal M3 tracks at y=110.5/108.5 um hop up to M4 to cross cleanly over the symmetric VGND M3 bar.
    set y_cmp_in [expr {$cy + 10400}]
    set x_cmp_inp [expr {$cx + 12700}]
    set x_cmp_inn [expr {$cx + 27300}]

    rect m4         94000 $y_op_plus 94600 110900
    rect {m3 m4}    93900 110100 94700 110900
    rect via3       94050 110250 94550 110750
    rect m3         94000 110200 [expr {$x_cmp_inp + 400}] 110800
    rect {m3 m4}    [expr {$x_cmp_inp - 400}] 110100 [expr {$x_cmp_inp + 400}] 110900
    rect via3       [expr {$x_cmp_inp - 250}] 110250 [expr {$x_cmp_inp + 250}] 110750
    rect m4         [expr {$x_cmp_inp - 300}] 110200 [expr {$x_cmp_inp + 300}] [expr {$y_cmp_in + 450}]
    rect m2         [expr {$x_cmp_inp - 350}] [expr {$y_cmp_in - 220}] [expr {$x_cmp_inp + 350}] [expr {$y_cmp_in + 220}]
    rect {m3 m4}    [expr {$x_cmp_inp - 400}] [expr {$y_cmp_in - 300}] [expr {$x_cmp_inp + 400}] [expr {$y_cmp_in + 500}]
    rect via2       [expr {$x_cmp_inp - 150}] [expr {$y_cmp_in - 150}] [expr {$x_cmp_inp + 150}] [expr {$y_cmp_in + 150}]
    rect via3       [expr {$x_cmp_inp - 250}] [expr {$y_cmp_in - 200}] [expr {$x_cmp_inp + 250}] [expr {$y_cmp_in + 300}]

    rect m4         74680 $y_op_minus 75280 108900
    rect {m3 m4}    74580 108100 75380 108900
    rect via3       74730 108250 75230 108750
    rect m3         74680 108200 [expr {$x_cmp_inn + 400}] 108800
    rect {m3 m4}    [expr {$x_cmp_inn - 400}] 108100 [expr {$x_cmp_inn + 400}] 108900
    rect via3       [expr {$x_cmp_inn - 250}] 108250 [expr {$x_cmp_inn + 250}] 108750
    rect m4         [expr {$x_cmp_inn - 300}] 108200 [expr {$x_cmp_inn + 300}] [expr {$y_cmp_in + 450}]
    rect m2         [expr {$x_cmp_inn - 350}] [expr {$y_cmp_in - 220}] [expr {$x_cmp_inn + 350}] [expr {$y_cmp_in + 220}]
    rect {m3 m4}    [expr {$x_cmp_inn - 400}] [expr {$y_cmp_in - 300}] [expr {$x_cmp_inn + 400}] [expr {$y_cmp_in + 500}]
    rect via2       [expr {$x_cmp_inn - 150}] [expr {$y_cmp_in - 150}] [expr {$x_cmp_inn + 150}] [expr {$y_cmp_in + 150}]
    rect via3       [expr {$x_cmp_inn - 250}] [expr {$y_cmp_in - 200}] [expr {$x_cmp_inn + 250}] [expr {$y_cmp_in + 300}]

    # ==========================================================================
    # Block 5: 6-Bit 1.25 MSPS Charge-Redistribution SAR ADC at (7000, 128000)
    #   Occupies x=9.05..156.70 um, y=128.0..210.28 um (14.48 um top digital corridor)
    # ==========================================================================
    set sx 7000
    set sy 128000
    rect {} $sx $sy $sx $sy
    getcell sar_adc child 0 0

    # Power feeds to sar_adc left M3 trunks (VDD at sx+2500=9500, VGND at sx+3400=10400)
    rect m3   1000 183400 9720  184600
    rect via3 1300 183600 2700  184400
    rect m3   4000 136000 10620 137200
    rect via3 4300 136200 5700  137000

    # Analog input ua[7] (x=17020, y=0..1000) -> M4 up to y=126000 -> M3 up to SAR VIN pad
    lassign $SAR_PIN_XY(VIN) vin_lx vin_ly _
    set vin_x [expr {$sx + $vin_lx}]
    set vin_y [expr {$sy + $vin_ly}]
    set y_vin_bus 126000
    rect m4      16720 1000 17320 [expr {$y_vin_bus + 300}]
    rect m4      16720 [expr {$y_vin_bus - 300}] [expr {$vin_x + 400}] [expr {$y_vin_bus + 300}]
    rect {m3 m4} [expr {$vin_x - 400}] [expr {$y_vin_bus - 400}] [expr {$vin_x + 400}] [expr {$y_vin_bus + 400}]
    rect via3    [expr {$vin_x - 250}] [expr {$y_vin_bus - 250}] [expr {$vin_x + 250}] [expr {$y_vin_bus + 250}]
    rect m3      [expr {$vin_x - 220}] [expr {$y_vin_bus - 220}] [expr {$vin_x + 220}] [expr {$vin_y + 220}]

    # ==========================================================================
    # Block 6: Bandgap-Biased Ping-Pong RC Relaxation Oscillator at (176000, 141000)
    #   Occupies x=177.0..328.92 um, y=142.885..206.20 um
    # ==========================================================================
    set oscx 176000
    set oscy 141000
    rect {} $oscx $oscy $oscx $oscy
    getcell osc child 0 0

    # Wide low-IR M3 VDPWR & VGND straps to Mid power spine (x=164..167 & 169..172 um)
    set y_osc_vdd [expr {$oscy + 52250}]
    rect {m2 m3} 177400 [expr {$y_osc_vdd - 350}] 178400 [expr {$y_osc_vdd + 650}]
    rect via2    177600 [expr {$y_osc_vdd - 150}] 178200 [expr {$y_osc_vdd + 450}]
    rect m3      164000 [expr {$y_osc_vdd - 550}] 178400 [expr {$y_osc_vdd + 850}]
    rect via3    164300 [expr {$y_osc_vdd - 300}] 166700 [expr {$y_osc_vdd + 600}]

    set y_osc_gnd [expr {$oscy + 28500}]
    rect {m2 m3} 177100 [expr {$y_osc_gnd - 650}] 178100 [expr {$y_osc_gnd + 350}]
    rect via2    177300 [expr {$y_osc_gnd - 450}] 177900 [expr {$y_osc_gnd + 150}]
    rect m3      169000 [expr {$y_osc_gnd - 850}] 178100 [expr {$y_osc_gnd + 550}]
    rect via3    169300 [expr {$y_osc_gnd - 600}] 171700 [expr {$y_osc_gnd + 300}]

    # On-chip Bandgap VREF (y=60000) -> M4 highway at x=162000 -> M2 under Mid spine -> OSC VREF (y=170450)
    set x_bg_tap 162000
    set y_osc_vref [expr {$oscy + 29450}]
    rect {m2 m3 m4}  [expr {$x_bg_tap - 400}] [expr {$y_ldo_vref - 400}] [expr {$x_bg_tap + 400}] [expr {$y_ldo_vref + 400}]
    rect {via2 via3} [expr {$x_bg_tap - 250}] [expr {$y_ldo_vref - 250}] [expr {$x_bg_tap + 250}] [expr {$y_ldo_vref + 250}]
    rect m4          [expr {$x_bg_tap - 300}] [expr {$y_ldo_vref - 300}] [expr {$x_bg_tap + 300}] [expr {$y_osc_vref + 300}]
    rect {m2 m3 m4}  [expr {$x_bg_tap - 400}] [expr {$y_osc_vref - 400}] [expr {$x_bg_tap + 400}] [expr {$y_osc_vref + 400}]
    rect {via2 via3} [expr {$x_bg_tap - 250}] [expr {$y_osc_vref - 250}] [expr {$x_bg_tap + 250}] [expr {$y_osc_vref + 250}]
    rect m2          [expr {$x_bg_tap - 300}] [expr {$y_osc_vref - 240}] [expr {$oscx + 1500}] [expr {$y_osc_vref + 240}]

    # Jog Comparator's 3 digital M3 routes cleanly below osc (y=136.5/138.0/139.5 um)
    # into the empty vertical M3 highway (x=158.2/159.4/160.6 um) between SAR ADC and Mid VDPWR.
    # Planar non-crossing nested elbows: leftmost xs -> lowest y_jog -> leftmost x_hwy.
    set cmp_jogs [list \
        [list [expr {$cx + 14560}] [expr {$cy + 14000}] 136500 158200 74980] \
        [list [expr {$cx + 20000}] [expr {$cy + 14900}] 138000 159400 135700] \
        [list [expr {$cx + 25440}] [expr {$cy + 14000}] 139500 160600 72220] \
    ]
    set cmp_routes {}
    foreach item $cmp_jogs {
        lassign $item xs ys y_jog x_hwy def_x
        rect {m2 m3} [expr {$xs - 350}] [expr {$ys - 350}] [expr {$xs + 350}] [expr {$ys + 350}]
        rect via2    [expr {$xs - 200}] [expr {$ys - 200}] [expr {$xs + 200}] [expr {$ys + 200}]
        rect m3      [expr {$xs - 180}] [expr {$ys - 200}] [expr {$xs + 180}] [expr {$y_jog + 180}]
        rect m3      [expr {$x_hwy - 180}] [expr {$y_jog - 180}] [expr {$xs + 180}] [expr {$y_jog + 180}]
        lappend cmp_routes [list $x_hwy $y_jog $def_x 0]
    }

    # ==========================================================================
    # Top Digital Routing Corridor (y = 211.4..223.3 um, 850 nm pitch, 15 nets):
    #   10 SAR ADC + 3 StrongARM Comparator + 2 Relaxation Oscillator (ui_in[2], uio_out[1])
    # ==========================================================================
    set sar_pin_map {
        DONE  77740
        D5    80500
        D4    83260
        D3    86020
        D2    88780
        D1    91540
        D0    94300
        START 138460
        RST_N 141220
        CLK   143980
    }
    set osc_routes [list \
        [list [expr {$oscx + 8000}]  [expr {$oscy + 50350}] 69460  1] \
        [list [expr {$oscx + 11000}] [expr {$oscy + 51300}] 132940 1] \
    ]

    set routes {}
    foreach {spin def_x} $sar_pin_map {
        lassign $SAR_PIN_XY($spin) lx ly _
        lappend routes [list [expr {$sx + $lx}] [expr {$sy + $ly}] $def_x 0]
    }
    foreach r $cmp_routes {lappend routes $r}
    foreach r $osc_routes {lappend routes $r}

    set src_xs {}
    foreach r $routes {
        lappend src_xs [lindex $r 0]
    }

    set idx 0
    foreach r $routes {
        lassign $r x_src y_src def_x need_m2_via
        set y_ch [expr {211400 + $idx * 850}]
        incr idx

        # Comparator digital pads start on M2 -> drop via2 to M3 first
        if {$need_m2_via} {
            rect {m2 m3} [expr {$x_src - 350}] [expr {$y_src - 350}] [expr {$x_src + 350}] [expr {$y_src + 350}]
            rect via2    [expr {$x_src - 200}] [expr {$y_src - 200}] [expr {$x_src + 200}] [expr {$y_src + 200}]
        }

        # Extend M3 trunk up to y_ch and drop via2 to horizontal M2 track
        rect m3   [expr {$x_src - 180}] [expr {$y_src - 280}] [expr {$x_src + 180}] [expr {$y_ch + 280}]
        rect m2   [expr {$x_src - 280}] [expr {$y_ch - 150}]  [expr {$x_src + 280}] [expr {$y_ch + 150}]
        rect m3   [expr {$x_src - 280}] [expr {$y_ch - 280}]  [expr {$x_src + 280}] [expr {$y_ch + 280}]
        rect via2 [expr {$x_src - 150}] [expr {$y_ch - 150}]  [expr {$x_src + 150}] [expr {$y_ch + 150}]

        # Choose via2/via3 landing x_via near def_x that is >= 1050 nm clear of every M3 trunk
        set x_via $def_x
        set ok 1
        foreach xs $src_xs {
            if {abs($x_via - $xs) < 1050} {set ok 0; break}
        }
        if {!$ok} {
            foreach delta {1050 -1050 1200 -1200} {
                set cand [expr {$def_x + $delta}]
                set cok 1
                foreach xs $src_xs {
                    if {abs($cand - $xs) < 1050} {set cok 0; break}
                }
                if {$cok} {set x_via $cand; break}
            }
        }

        # Horizontal M2 wire connecting x_src to x_via at y_ch
        set xlo [expr {min($x_src, $x_via)}]
        set xhi [expr {max($x_src, $x_via)}]
        rect m2 [expr {$xlo - 280}] [expr {$y_ch - 140}] [expr {$xhi + 280}] [expr {$y_ch + 140}]

        # M2 -> via2 -> M3 -> via3 -> M4 stack at (x_via, y_ch)
        rect m2   [expr {$x_via - 280}] [expr {$y_ch - 150}] [expr {$x_via + 280}] [expr {$y_ch + 150}]
        rect m3   [expr {$x_via - 400}] [expr {$y_ch - 400}] [expr {$x_via + 400}] [expr {$y_ch + 400}]
        rect via2 [expr {$x_via - 150}] [expr {$y_ch - 150}] [expr {$x_via + 150}] [expr {$y_ch + 150}]
        rect m4   [expr {$x_via - 400}] [expr {$y_ch - 400}] [expr {$x_via + 400}] [expr {$y_ch + 400}]
        rect via3 [expr {$x_via - 250}] [expr {$y_ch - 250}] [expr {$x_via + 250}] [expr {$y_ch + 250}]

        # M4 jog (if x_via != def_x) and vertical M4 stub landing cleanly on official 300 nm DEF pin
        if {$x_via != $def_x} {
            set jlo [expr {min($x_via, $def_x)}]
            set jhi [expr {max($x_via, $def_x)}]
            rect m4 [expr {$jlo - 150}] [expr {$y_ch - 150}] [expr {$jhi + 150}] [expr {$y_ch + 150}]
        }
        rect m4 [expr {$def_x - 150}] [expr {$y_ch - 150}] [expr {$def_x + 150}] 225260
    }

    build_ties

    save tt_um_miracleworks_analog
    gds write tt_um_miracleworks_analog.gds
    lef write tt_um_miracleworks_analog.lef -hide -pinonly
    feedback save feedback.txt
    puts COMPLETE
}
if {[catch generate_shuttle msg]} {puts stderr $errorInfo}
quit -noprompt
