`default_nettype none

(* blackbox *)
module tt_um_miracleworks_analog (
    input  wire       VGND,
    input  wire       VDPWR,    // 1.8 V power supply
    input  wire [7:0] ui_in,    // Dedicated inputs: ui_in[0]=SAR ADC START, ui_in[1]=StrongARM CMP CLK, ui_in[2]=OSC EN
    output wire [7:0] uo_out,   // Dedicated outputs: uo_out[5:0]=SAR D[5:0], uo_out[6]=DONE, uo_out[7]=CMP OUTP
    input  wire [7:0] uio_in,   // IOs: Input path
    output wire [7:0] uio_out,  // IOs: Output path: uio_out[0]=StrongARM CMP OUTN, uio_out[1]=OSC OUT
    output wire [7:0] uio_oe,   // IOs: Enable path (1=output): tied uio_oe[1:0]=1, uio_oe[7:2]=0; uio_out[7:2] tied 0
    inout  wire [7:0] ua,       // Analog pins: ua[0]=LDO_VOUT, ua[1]=LDO_VSENSE, ua[2]=BG_VREF, ua[3..6]=op-amp (+CMP INP/INN), ua[7]=SAR_VIN
    input  wire       ena,      // always 1 when the design is powered
    input  wire       clk,      // SAR ADC clock (10 MHz nominal)
    input  wire       rst_n     // SAR ADC active-low reset (0=standby <60 nA)
);
endmodule
