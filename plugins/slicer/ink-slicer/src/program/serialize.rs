use super::*;
use rayon::prelude::*;
use std::fmt::Write;

impl std::fmt::Display for ScarfPhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Up { length, open } => write!(
                f,
                "SCARF_UP L:{length:.4}{}",
                if *open { " OPEN" } else { "" }
            ),
            Self::Body => f.write_str("SCARF_BODY"),
            Self::Down => f.write_str("SCARF_DOWN"),
            Self::End => f.write_str("SCARF_END"),
        }
    }
}

/// Fast fixed-decimal float writer matching Rust's `{v:.N}` format identically for finite
/// quantized motion coordinates (falls back to `std::fmt` for huge or non-finite values).
#[inline]
fn push_fixed(out: &mut String, v: f64, decimals: usize) {
    let scale = match decimals {
        1 => 10.0,
        4 => 10_000.0,
        5 => 100_000.0,
        _ => {
            let _ = write!(out, "{v:.decimals$}");
            return;
        }
    };
    if !v.is_finite() || v.abs() >= 1e12 {
        let _ = write!(out, "{v:.decimals$}");
        return;
    }
    // Match `std::fmt`'s round-half-to-even (ties to even) and signed-zero sign bit.
    let scaled_f = (v.abs() * scale).round_ties_even();
    let scaled = scaled_f as u64;
    if v.is_sign_negative() {
        out.push('-');
    }
    let iscale = scale as u64;
    let whole = scaled / iscale;
    let frac = scaled % iscale;
    push_u64(out, whole);
    out.push('.');
    let mut buf = [b'0'; 5];
    let mut rem = frac;
    for i in (0..decimals).rev() {
        buf[i] = b'0' + (rem % 10) as u8;
        rem /= 10;
    }
    for &b in &buf[..decimals] {
        out.push(b as char);
    }
}

#[inline]
fn push_u64(out: &mut String, mut n: u64) {
    if n < 10 {
        out.push((b'0' + n as u8) as char);
        return;
    }
    let mut buf = [0u8; 20];
    let mut pos = 20;
    while n > 0 {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for &b in &buf[pos..] {
        out.push(b as char);
    }
}

fn serialize_slice(ops: &[Instruction], flavor: GcodeFlavor, out: &mut String) {
    for op in ops {
        use Instruction::*;
        match op {
            Motion(m) => {
                out.push_str(match m.arc {
                    Some((_, true)) => "G3",
                    Some((_, false)) => "G2",
                    None if m.kind == Kind::Rapid => "G0",
                    _ => "G1",
                });
                let [x, y, z] = m.to;
                if matches!(m.axes, Axes::Xy | Axes::Xyz) {
                    out.push_str(" X");
                    push_fixed(out, x, 4);
                    out.push_str(" Y");
                    push_fixed(out, y, 4);
                }
                if matches!(m.axes, Axes::Z | Axes::Xyz) {
                    out.push_str(" Z");
                    push_fixed(out, z, 4);
                }
                if let Some(((i, j), _)) = m.arc {
                    out.push_str(" I");
                    push_fixed(out, i, 4);
                    out.push_str(" J");
                    push_fixed(out, j, 4);
                }
                if m.kind == Kind::Deposit {
                    out.push_str(" E");
                    push_fixed(out, m.e, 5);
                } else if m.e != 0. {
                    out.push_str(" E");
                    push_fixed(out, m.e, 4);
                }
                out.push_str(" F");
                push_fixed(out, m.feed_mm_min, 1);
            }
            Feature(_, line)
            | LayerChange(_, line)
            | FinishPass(line)
            | Skin(line)
            | Firmware(line) => out.push_str(line),
            Scarf(phase) => write!(out, "; {phase}").unwrap(),
            End => out.push_str("; END GCODE"),
            SetAcceleration(a) => {
                if flavor == GcodeFlavor::Klipper {
                    write!(out, "SET_VELOCITY_LIMIT ACCEL={a:.0}").unwrap();
                } else {
                    write!(out, "M204 S{a:.0}").unwrap();
                }
            }
            SetJerk(j) => write!(out, "M205 X{j:.1} Y{j:.1}").unwrap(),
            SetFan(0) => out.push_str("M107"),
            SetFan(pwm) => write!(out, "M106 S{pwm}").unwrap(),
            SetTemperature {
                command,
                degrees,
                suffix,
            } => write!(out, "{command} S{degrees:.0}{suffix}").unwrap(),
            ToolChangeStart { slot, .. } => write!(out, "; TOOLCHANGE T{slot}").unwrap(),
            Park(i) => write!(out, "; PARK {i}").unwrap(),
            Pause(kind) => out.push_str(kind.command()),
            ConfirmInsertion(i) => write!(out, "; CONFIRM_INSERTION {i}").unwrap(),
            Resume(i) => write!(out, "; RESUME {i}").unwrap(),
            ChangeTool(slot) => write!(out, "T{slot}").unwrap(),
        }
        out.push('\n');
    }
}

impl MachineProgram {
    pub fn gcode(&self) -> String {
        const PAR_THRESHOLD: usize = 16_384;
        const CHUNK: usize = 16_384;
        let flavor = self.machine.flavor;
        if self.ops.len() < PAR_THRESHOLD {
            let mut out = String::with_capacity(self.ops.len() * 38);
            serialize_slice(&self.ops, flavor, &mut out);
            return out;
        }
        let parts: Vec<String> = self
            .ops
            .par_chunks(CHUNK)
            .map(|chunk| {
                let mut buf = String::with_capacity(chunk.len() * 40);
                serialize_slice(chunk, flavor, &mut buf);
                buf
            })
            .collect();
        let total_len: usize = parts.iter().map(String::len).sum();
        let mut out = String::with_capacity(total_len);
        for part in parts {
            out.push_str(&part);
        }
        out
    }
}
