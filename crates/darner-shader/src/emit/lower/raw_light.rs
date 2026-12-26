use super::*;
use crate::emit::shader::USER_FRAMES;

const TURN: u32 = 8;
const STEPS: [u32; 2] = [0xc13f_a9a9, 0x91e1_0da5];
const SEED: u32 = 0x3c6e_f35f;
const PLACES: u32 = 64;
const ROUND: u32 = 16;

#[derive(Clone, Copy)]
pub(super) enum Edit {
    Moved,
    Begun(Reg),
    Walked(Reg, Count),
}

#[derive(Clone, Copy)]
pub(super) enum Count {
    Read(usize, Reg),
    Loaded { like: usize, byte: i32 },
}

struct Program {
    hash: u64,
    edits: &'static [(usize, Edit)],
}

const COUNT: Count = Count::Read(0xf0, Reg::S(2));
const EXTRA_COUNT: Count = Count::Loaded { like: 0x70, byte: 0x28 };

static PROGRAMS: [Program; 21] = [
    Program { hash: 0x1171_43a2_78e9_a631, edits: &[(0x230, Edit::Moved)] },
    Program { hash: 0x1990_de5f_0da4_0d2e, edits: &[(0x1078, Edit::Moved)] },
    Program { hash: 0x20b2_9129_b7ef_19a1, edits: &[(0x1070, Edit::Moved)] },
    Program { hash: 0x280c_a1bc_1c66_1b09, edits: &[(0x3b4, Edit::Moved)] },
    Program { hash: 0x2dc3_64df_5d32_78b8, edits: &[(0x3b0, Edit::Moved)] },
    Program {
        hash: 0x39f0_e9ae_b156_a61c,
        edits: &[
            (0x10a0, Edit::Begun(Reg::S(67))),
            (0x1100, Edit::Walked(Reg::S(12), EXTRA_COUNT)),
            (0x2a15c, Edit::Walked(Reg::S(7), EXTRA_COUNT)),
        ],
    },
    Program { hash: 0x4ffb_e3ba_14ce_55f2, edits: &[(0x3a4, Edit::Moved)] },
    Program { hash: 0x50d8_d611_c254_e5ed, edits: &[(0x3c0, Edit::Moved)] },
    Program { hash: 0x6a6b_a6d6_4dfa_b671, edits: &[(0x3c0, Edit::Moved)] },
    Program { hash: 0x6edb_bef1_8c70_bf09, edits: &[(0x448, Edit::Moved)] },
    Program { hash: 0x6f21_79fb_967a_d15a, edits: &[(0x3bc, Edit::Moved)] },
    Program { hash: 0x6f62_5801_5564_a908, edits: &[(0xd30, Edit::Moved)] },
    Program { hash: 0x743d_2704_6a43_14fb, edits: &[(0xd44, Edit::Moved)] },
    Program { hash: 0x940c_2635_dc13_12f4, edits: &[(0x1090, Edit::Moved)] },
    Program {
        hash: 0xb538_852f_58c9_9307,
        edits: &[
            (0x1d0, Edit::Begun(Reg::S(45))),
            (0x270, Edit::Walked(Reg::V(6), COUNT)),
            (0x788, Edit::Walked(Reg::V(16), COUNT)),
        ],
    },
    Program { hash: 0xc940_b98b_5601_d7a8, edits: &[(0x1078, Edit::Moved)] },
    Program { hash: 0xd0e2_a82c_01b3_fdf1, edits: &[(0x3a8, Edit::Moved)] },
    Program { hash: 0xd19c_3feb_e49c_9d35, edits: &[(0x3c4, Edit::Moved)] },
    Program { hash: 0xdcfe_cfae_48dc_eed5, edits: &[(0xd30, Edit::Moved)] },
    Program { hash: 0xfbfc_d5cf_080a_1ed0, edits: &[(0xd00, Edit::Moved)] },
    Program { hash: 0xfd6b_ee80_8eca_9976, edits: &[(0x210, Edit::Moved)] },
];

pub(super) fn edits(hash: u64) -> &'static [(usize, Edit)] {
    PROGRAMS.iter().find(|program| program.hash == hash).map_or(&[], |program| program.edits)
}

enum With<W> {
    Word(W),
    Number(u32),
}

fn moved<W: Copy>(place: W, frames: W, mut op: impl FnMut(Bin, W, With<W>) -> W) -> W {
    use With::{Number, Word};
    let turn = op(Bin::LShr, frames, Number(TURN.ilog2()));
    let [right, down] = STEPS.map(|step| {
        let far = op(Bin::Mul, turn, Number(step));
        op(Bin::LShr, far, Number(25))
    });
    let x = op(Bin::Add, place, Word(right));
    let x = op(Bin::And, x, Number(0x7f));
    let down = op(Bin::Shl, down, Number(7));
    let y = op(Bin::Add, place, Word(down));
    let y = op(Bin::And, y, Number(0x3f80));
    let texel = op(Bin::Or, x, Word(y));
    let layer = op(Bin::And, place, Number(!0x3fff));
    op(Bin::Or, texel, Word(layer))
}

fn walked<W: Copy>(place: W, count: W, mut op: impl FnMut(Bin, W, With<W>) -> W) -> W {
    use With::{Number, Word};
    let step = op(Bin::And, count, Number(ROUND - 1));
    let place = op(Bin::Add, place, Word(step));
    op(Bin::And, place, Number(PLACES - 1))
}

impl Lower<'_> {
    pub(super) fn light_before(&mut self, b: usize, i: usize) -> Result<(), Stop> {
        let at = self.x.p.blocks[b].insts[i].machine.offset;
        let Some((which, edit)) = self.raw.edit_at(at) else { return Ok(()) };
        self.close_span();
        let done = match edit {
            Edit::Moved => return Ok(()),
            Edit::Begun(seed) => self.light_begun(at, seed),
            Edit::Walked(place, count) => self.light_walked(at, place, count),
        };
        done.map_err(|why| unsupported(at, why))?;
        self.raw.met |= 1 << which;
        Ok(())
    }

    pub(super) fn light_after(&mut self, b: usize, i: usize) -> Result<(), Stop> {
        let at = self.x.p.blocks[b].insts[i].machine.offset;
        let Some((which, Edit::Moved)) = self.raw.edit_at(at) else { return Ok(()) };
        self.light_moved(b, i).map_err(|why| unsupported(at, why))?;
        self.raw.met |= 1 << which;
        Ok(())
    }

    fn light_begun(&mut self, at: usize, seed: Reg) -> Result<(), Why> {
        let seed = self.raw_value(at, seed)?;
        let same = self.s.m.i32(SEED);
        self.light_put(seed, same);
        Ok(())
    }

    fn light_walked(&mut self, at: usize, place: Reg, count: Count) -> Result<(), Why> {
        let place = self.raw_value(at, place)?;
        let own = self.i32_of(place)?;
        let count = match count {
            Count::Read(at, reg) => self.raw_read(at, reg)?,
            Count::Loaded { like, byte } => self.raw_constant(like, byte)?,
        };
        let walked = walked(own, count, |op, a, b| self.light_op(op, a, b));
        self.light_put(place, walked);
        if self.i32_of(place)? == walked { Ok(()) } else { Err("the place of a light's walk") }
    }

    fn light_moved(&mut self, b: usize, i: usize) -> Result<(), Why> {
        const MISSING: Why = "the place of a light's random numbers";
        let inst = &self.x.p.blocks[b].insts[i];
        let written = inst.writes.iter().find(|write| matches!(write.0, Reg::V(_))).filter(|_| inst.name() == "v_or3_b32");
        let place = written.ok_or(MISSING)?.1;
        let own = self.i32_of(place)?;
        let frames = self.host_word(RootType::Other(USER_FRAMES), 0, 0);
        let moved = moved(own, frames, |op, a, b| self.light_op(op, a, b));
        let live = self.guard(b, i)?;
        let kept = live.map_or(moved, |live| self.s.m.select(self.cur, live, moved, own));
        self.light_put(place, kept);
        Ok(())
    }

    fn light_op(&mut self, op: Bin, a: V, b: With<V>) -> V {
        let b = match b {
            With::Word(word) => word,
            With::Number(number) => self.s.m.i32(number),
        };
        self.s.m.bin(self.cur, op, a, b)
    }

    fn light_put(&mut self, value: Value, bits: V) {
        self.vals.insert(value, Val::I32(bits));
        self.floats.remove(&value);
        self.lane_bits.remove(&value);
        self.free.remove(&value);
        self.made.remove(&value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(op: Bin, a: u32, b: With<u32>) -> u32 {
        let (With::Word(b) | With::Number(b)) = b;
        match op {
            Bin::Add => a.wrapping_add(b),
            Bin::Mul => a.wrapping_mul(b),
            Bin::And => a & b,
            Bin::Or => a | b,
            Bin::Shl => a << b,
            Bin::LShr => a >> b,
            _ => unreachable!(),
        }
    }

    fn texel(place: u32) -> [u32; 2] {
        [place & 0x7f, place >> 7 & 0x7f]
    }

    #[test]
    fn a_moved_table_is_read_whole_and_in_the_layer_of_the_frame() {
        for frames in [0, 7, 8, 100, 4095, u32::MAX] {
            let [right, down] = texel(moved(0, frames, number));
            for place in 0..1 << 17 {
                let there = moved(place, frames, number);
                let [x, y] = texel(place);
                assert_eq!(texel(there), [(x + right) & 0x7f, (y + down) & 0x7f], "{place:#x} in frame {frames}");
                assert_eq!(there >> 14, place >> 14, "{place:#x} in frame {frames}");
            }
        }
    }

    #[test]
    fn the_table_stays_for_a_turn_of_its_layers_and_then_lands_far_from_its_latest_places() {
        let place = |turn: u32| texel(moved(0, turn * TURN, number));
        let apart = |a: u32, b: u32| a.abs_diff(b).min(128 - a.abs_diff(b));
        assert_eq!(place(0), [0, 0]);
        for turn in (0..4096).chain(u32::MAX / TURN - 64..=u32::MAX / TURN) {
            for frame in turn * TURN..=turn * TURN + (TURN - 1) {
                assert_eq!(texel(moved(0, frame, number)), place(turn), "frame {frame}");
            }
            for before in turn.saturating_sub(8)..turn {
                let ([x, y], [u, v]) = (place(turn), place(before));
                assert!(apart(x, u).max(apart(y, v)) >= 16, "turns {before} and {turn}");
            }
        }
    }

    #[test]
    fn a_round_of_the_walk_looks_from_every_part_of_the_tile() {
        let spot = |place: u32| {
            [0x3f41_3fa9, 0x3f11_e10d].map(|step| (0.5 + place as f32 * f32::from_bits(step)).fract())
        };
        for own in 0..PLACES {
            assert_eq!(walked(own, 0, number), own);
            for start in 0..2 * ROUND {
                let mut parts = [0; 4];
                for count in start..start + ROUND {
                    let [x, y] = spot(walked(own, count, number));
                    parts[usize::from(x >= 0.5) + 2 * usize::from(y >= 0.5)] += 1;
                }
                assert!(parts.iter().all(|looks| (2..=6).contains(looks)), "{own} from {start}: {parts:?}");
                assert_eq!(walked(own, start, number), walked(own, start + ROUND, number), "{own} from {start}");
            }
        }
    }

    #[test]
    fn each_program_is_named_once_and_each_place_in_it() {
        for (n, program) in PROGRAMS.iter().enumerate() {
            assert!(PROGRAMS[..n].iter().all(|before| before.hash < program.hash), "{:016x}", program.hash);
            assert!((1..=8).contains(&program.edits.len()), "{:016x}", program.hash);
            for (n, edit) in program.edits.iter().enumerate() {
                assert!(program.edits[..n].iter().all(|before| before.0 != edit.0), "{:016x} {:#x}", program.hash, edit.0);
            }
        }
        assert!(edits(1).is_empty());
    }
}
