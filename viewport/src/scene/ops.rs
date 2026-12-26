/// Rewrite the `254` list of steps at `off` of `ops` in place as `253`: each step `[(kind << 6) | dst,
/// a, b]` (kind 0 a sign, 1 and, 2 or, 3 not) into one of 64 registers, a, b the registers read, so
/// shader.wgsl `inside()` (`OPS_REG64`) keeps every step in two `u32`s and nothing in memory. False,
/// `ops` part rewritten, where the steps need more than 64 live registers or run past `end`.
/// (web/src/ops_reg64.ts `rewriteOpsBlobReg64`.)
pub fn rewrite_ops_blob_reg64(ops: &mut [u8], off: usize, end: usize) -> bool {
    if off + 2 > end || ops[off] != 254 {
        return false;
    }
    let cnt = ops[off + 1] as usize;
    if off + 2 + cnt * 3 > end {
        return false;
    }
    let base = off + 2;
    let mut last_use = [-1i16; 256];
    let mut reg_of = [-1i8; 256];
    for k in 0..cnt {
        let (kind, a, b) = (ops[base + 3 * k], ops[base + 3 * k + 1] as usize, ops[base + 3 * k + 2] as usize);
        if kind == 3 || kind == 4 {
            if a >= k || b >= k {
                return false;
            }
            (last_use[a], last_use[b]) = (k as i16, k as i16);
        } else if kind != 2 {
            if a >= k {
                return false;
            }
            last_use[a] = k as i16;
        }
    }
    let mut free = u64::MAX;
    for k in 0..cnt {
        let o = base + 3 * k;
        let (kind, a, b) = (ops[o], ops[o + 1] as usize, ops[o + 2] as usize);
        let mut release = |reg_of: &mut [i8; 256], v: usize| {
            if last_use[v] == k as i16 && reg_of[v] >= 0 {
                free |= 1 << reg_of[v];
                reg_of[v] = -1;
            }
        };
        let (enc_kind, enc_a, enc_b) = if kind == 2 {
            (0, a as u8, 0)
        } else {
            let ra = reg_of[a];
            if ra < 0 {
                return false;
            }
            if kind == 3 || kind == 4 {
                let rb = reg_of[b];
                if rb < 0 {
                    return false;
                }
                release(&mut reg_of, a);
                release(&mut reg_of, b);
                (if kind == 3 { 1 } else { 2 }, ra as u8, rb as u8)
            } else {
                release(&mut reg_of, a);
                (3, ra as u8, 0)
            }
        };
        // (The last step's value is the answer: kept in no register.)
        let mut dst = 0u8;
        if k + 1 < cnt {
            if free == 0 {
                return false;
            }
            dst = free.trailing_zeros() as u8;
            if last_use[k] > k as i16 {
                free &= !(1 << dst);
                reg_of[k] = dst as i8;
            }
        }
        ops[o..o + 3].copy_from_slice(&[(enc_kind << 6) | dst, enc_a, enc_b]);
    }
    ops[off] = 253;
    true
}

/// The `254` lists of steps of bank 0's words `geo` (bytes) rewritten as `253`
/// (`rewrite_ops_blob_reg64`): those the ops table names (`[meta_ops, tree_at)`, words) and those a
/// patch appended (`patch_ops`, byte offsets from `meta_ops * 4`), as copies of the bytes to write
/// at each byte offset; `geo` itself as it was (an `.inkb` exports the scene's own words). None
/// where some list needs more than 64 live registers or lies past bank 0.
/// (web/src/ops_reg64.ts `buildOpsReg64`.)
pub fn build_ops_reg64(geo: &[u8], meta_ops: u32, tree_at: u32, patch_ops: &[u32]) -> Option<Vec<(usize, Vec<u8>)>> {
    let (ops_start, ops_end) = (meta_ops as usize * 4, tree_at as usize * 4);
    if ops_end > geo.len() {
        return None;
    }
    let word = |at: usize| u32::from_le_bytes(geo[at..at + 4].try_into().unwrap()) as usize;
    let mut writes = Vec::new();
    if ops_end > ops_start + 4 {
        let (table, len) = (word(ops_start), ops_end - ops_start);
        if table != 0 {
            if table < 4 || table & 3 != 0 || table >= len {
                return None;
            }
            let mut touched = Vec::new();
            for i in 0..table / 4 {
                let off = word(ops_start + 4 * i);
                if off + 2 > len {
                    return None;
                }
                match geo[ops_start + off] {
                    255 | 253 => {}
                    254 => touched.push(off),
                    _ => return None,
                }
            }
            if !touched.is_empty() {
                let mut copy = geo[ops_start..ops_end].to_vec();
                if !touched.iter().all(|&off| rewrite_ops_blob_reg64(&mut copy, off, len)) {
                    return None;
                }
                writes.push((ops_start, copy));
            }
        }
    }
    if let Some(&first) = patch_ops.iter().min() {
        let from = ops_start + first as usize;
        if from < ops_end || from >= geo.len() {
            return None;
        }
        let mut copy = geo[from..].to_vec();
        let end = copy.len();
        for &off in patch_ops {
            let at = ops_start + off as usize - from;
            if at >= end || (copy[at] != 253 && !rewrite_ops_blob_reg64(&mut copy, at, end)) {
                return None;
            }
        }
        writes.push((from, copy));
    }
    Some(writes)
}

impl super::Scene {
    /// Every DAG as a GPU reads it best, in place of `meta`'s bytes from the first of these: made as its bodies were
    /// packed. None of a patched scene, which has more DAGs, outside the offset table.
    pub(crate) fn ops_reg64(&self) -> Option<(usize, &[u8])> {
        let (at, bytes) = self.reg64.as_ref().filter(|_| self.patch_ops.is_empty())?;
        Some((*at, bytes))
    }

    /// Apply only to the upload copy, in full where they are not at hand.
    pub(crate) fn upload_reg64(&self, bank: &mut [u8]) -> bool {
        if let Some((at, bytes)) = self.ops_reg64()
            && self.meta.len() * 4 <= bank.len()
        {
            bank[at..at + bytes.len()].copy_from_slice(bytes);
            return true;
        }
        let Some(writes) = build_ops_reg64(bank, self.meta_ops, self.meta.len() as u32, &self.patch_ops) else { return false };
        for (at, bytes) in writes {
            bank[at..at + bytes.len()].copy_from_slice(&bytes);
        }
        true
    }
}
