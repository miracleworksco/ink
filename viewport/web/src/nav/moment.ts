import type { MotionMeta } from '../bundle';

// compiled/mod.rs value_of and ink-core graph/scalar.rs. Keep intermediates
// in f64: rounding even one step before a floor can change a tooth's owner.
function scalar(op: number, a: number, b: number, c: number): number {
  switch (op) {
    case 5: return -a;
    case 6: return Math.abs(a);
    case 7: return Math.sqrt(Math.max(0, a));
    case 8: return a * a;
    case 9: return Math.exp(a);
    case 10: return a < 0 ? 0 : Math.log(a);
    case 11: return Math.sin(a);
    case 12: return Math.cos(a);
    case 13: return Math.tan(a);
    case 14: return Math.floor(a);
    case 15: return a + b;
    case 16: return a - b;
    case 17: return a * b;
    case 18: return b === 0 ? 0 : a / b;
    case 19: return Math.min(a, b);
    case 20: return Math.max(a, b);
    case 21: return Math.atan2(a + 0, b + 0);
    case 22:
      if (a === 1) return 1; // libm pow(1, ±infinity)
      return a < 0 && !Number.isInteger(b) ? 0 : Math.pow(a + 0, b);
    case 23: return a > 0 && b > 0 ? Math.hypot(a, b) : Math.max(a, b);
    case 24: return a < 0 ? b : c;
    default: throw new Error(`Unknown moment opcode ${op}`);
  }
}

const big = Math.fround(1e18);
const past = 3.4028234663852886e38;

export function compileMoment({ steps, outputs }: NonNullable<MotionMeta['moment_program']>) {
  const v = new Float64Array(steps.length);
  return (t: number): Uint32Array<ArrayBuffer> => {
    for (let i = 0; i < steps.length; i++) {
      const [op, a, b, c] = steps[i];
      const x = op === 0 ? a : op === 4 ? t : scalar(op, v[a], v[b], v[c]);
      v[i] = Number.isNaN(x) ? 0 : x;
    }
    const words = new Float32Array(outputs.length);
    for (let i = 0; i < outputs.length; i++) {
      const x = v[outputs[i]];
      words[i] = x < -big ? -past : x > big ? past : x;
    }
    return new Uint32Array(words.buffer);
  };
}
