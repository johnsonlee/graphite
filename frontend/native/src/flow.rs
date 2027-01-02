//! Decode from each known entry. Stop at invalid instructions instead of searching
//! for call bytes inside immediates or jumping over unrecognized opcodes.
use crate::image::Image;
use crate::pcln::Function;
use capstone::prelude::*;

pub(crate) struct Decoder(Capstone);

pub(crate) enum Event<'a> {
    Call {
        pc: u64,
        target: Option<u64>,
        registers: &'a Registers,
    },
    Branch {
        pc: u64,
        target: u64,
        fallthrough: Option<u64>,
    },
}

/// Values materialized immediately before a call, in Go ABIInternal integer
/// register order. These observations do not establish the source signature.
pub(crate) type Registers = [Option<Value>; 16];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Value {
    Address(u64),
    Integer(i64),
}

impl Decoder {
    pub(crate) fn new(arch: &str) -> Result<Self, String> {
        let decoder = match arch {
            "arm64" => Capstone::new()
                .arm64()
                .mode(arch::arm64::ArchMode::Arm)
                .build(),
            "amd64" => Capstone::new()
                .x86()
                .mode(arch::x86::ArchMode::Mode64)
                .build(),
            _ => return Err(format!("unsupported architecture: {arch}")),
        };
        decoder.map(Self).map_err(|error| error.to_string())
    }

    pub(crate) fn scan(
        &self,
        image: &Image<'_>,
        function: &Function<'_>,
        emit: impl FnMut(Event) -> Result<(), String>,
    ) -> Result<u64, String> {
        // The PE linker can put the build ID in .text with a PCLN entry.
        // These bytes are a string, even when they decode as valid opcodes.
        if matches!(function.name, "go:buildid" | "go.buildid") {
            return Ok(function.entry);
        }
        let start = (function.entry - image.text_start) as usize;
        let end = (function.end - image.text_start) as usize;
        self.scan_code(image.arch, &image.text[start..end], function.entry, emit)
    }

    fn scan_code(
        &self,
        arch: &str,
        code: &[u8],
        entry: u64,
        mut emit: impl FnMut(Event) -> Result<(), String>,
    ) -> Result<u64, String> {
        let mut instructions = self.0.disasm_iter(code, entry).map_err(|e| e.to_string())?;
        let decode = |bytes: &[u8], pc: u64, regs: &mut Registers| {
            if arch == "amd64" {
                x86(bytes, pc + bytes.len() as u64, regs)
            } else {
                arm(u32::from_le_bytes(bytes.try_into().unwrap()), pc, regs)
            }
        };
        // Collect forward and backward targets before tracking register values.
        // Only instruction lengths are needed to replay the decoded boundaries.
        let mut widths = Vec::new();
        let mut targets = Vec::new();
        let mut unknown_targets = false;
        let mut registers = [None; 16];
        while let Some(insn) = instructions.next() {
            let bytes = insn.bytes();
            if arch == "arm64" && bytes.len() != 4 {
                return Err("invalid ARM64 width".into());
            }
            widths.push(bytes.len() as u8);
            match decode(bytes, insn.address(), &mut registers) {
                Transfer::Branch(target, _) => targets.push(target),
                // Jump tables can enter a block after an assignment, even
                // before the dispatch PC. Suppress only register observations
                // for this function. Keep calls, branches and decode coverage.
                Transfer::Other if unresolved_jump(arch, insn.id()) => unknown_targets = true,
                _ => {}
            }
        }
        targets.sort_unstable();
        let mut targets = targets.into_iter().peekable();
        registers.fill(None);
        let mut decoded_end = entry;
        for width in widths {
            let pc = decoded_end;
            while targets.next_if(|&target| target <= pc).is_some() {
                registers.fill(None);
            }
            let offset = (pc - entry) as usize;
            let bytes = &code[offset..offset + usize::from(width)];
            decoded_end += u64::from(width);
            let transfer = decode(bytes, pc, &mut registers);
            match transfer {
                Transfer::Call(target) => emit(Event::Call {
                    pc,
                    target,
                    registers: if unknown_targets {
                        &[None; 16]
                    } else {
                        &registers
                    },
                })?,
                Transfer::Branch(target, conditional) => emit(Event::Branch {
                    pc,
                    target,
                    fallthrough: conditional.then_some(decoded_end),
                })?,
                Transfer::Write | Transfer::Nop => continue,
                Transfer::Other => {}
            }
            registers.fill(None);
        }
        Ok(decoded_end)
    }
}

// Called after direct branches have been handled. Capstone recognizes
// register and memory jumps even with x86 instruction prefixes.
fn unresolved_jump(arch: &str, id: InsnId) -> bool {
    use arch::arm64::Arm64Insn::*;
    use arch::x86::X86Insn::*;
    if arch == "amd64" {
        id.0 == X86_INS_JMP as u32 || id.0 == X86_INS_LJMP as u32
    } else {
        [
            ARM64_INS_BR,
            ARM64_INS_BRAA,
            ARM64_INS_BRAAZ,
            ARM64_INS_BRAB,
            ARM64_INS_BRABZ,
        ]
        .iter()
        .any(|&op| id.0 == op as u32)
    }
}

enum Transfer {
    Call(Option<u64>),
    Branch(u64, bool),
    Write,
    Nop,
    Other,
}

// AX, BX, CX, DI, SI, R8, R9, R10, R11.
const AMD64: [u8; 9] = [0, 3, 1, 7, 6, 8, 9, 10, 11];

fn x86(bytes: &[u8], end: u64, regs: &mut Registers) -> Transfer {
    use Transfer::*;
    // Go inserts alignment NOPs just before a call to keep the instruction
    // within a cache line. Do not confuse REX.B + 90 (XCHG) with NOP.
    let mut unprefixed = bytes;
    while let [0x66 | 0x2e, tail @ ..] = unprefixed {
        unprefixed = tail;
    }
    if matches!(unprefixed, [0x90] | [0x0f, 0x1f, _, ..]) {
        return Nop;
    }
    let (rex, op) = match bytes {
        [rex @ 0x40..=0x4f, tail @ ..] => (*rex, tail),
        _ => (0, bytes),
    };
    let relative = |imm: &[u8]| {
        let offset = match imm {
            [b] => i64::from(*b as i8),
            _ => i64::from(i32::from_le_bytes(imm.try_into().unwrap())),
        };
        end.wrapping_add_signed(offset)
    };
    // A prefix on a PC-relative jump does not make it a register or memory
    // jump. Use the end of the entire instruction as the displacement base.
    // Strip prefixes only for branches, since they can change operand widths
    // and addressing modes for writes.
    let mut branch = bytes;
    while let [0x26 | 0x2e | 0x36 | 0x3e | 0x40..=0x4f | 0x64..=0x67 | 0xf2 | 0xf3, rest @ ..] =
        branch
    {
        branch = rest;
    }
    match branch {
        [0xe9, rel @ ..] if rel.len() == 4 => return Branch(relative(rel), false),
        [0xeb, rel] => return Branch(relative(&[*rel]), false),
        [0x70..=0x7f | 0xe0..=0xe3, rel] => return Branch(relative(&[*rel]), true),
        [0x0f, 0x80..=0x8f, rel @ ..] if rel.len() == 4 => return Branch(relative(rel), true),
        _ => {}
    }
    let write = |regs: &mut Registers, id, value: Option<Value>| {
        let Some(index) = AMD64.iter().position(|&r| r == id) else {
            return Other;
        };
        regs[index] = value;
        Write
    };
    match op {
        [0xe8, rel @ ..] if rel.len() == 4 => Call(Some(relative(rel))),
        [0xff, mode, ..] if mode & 0x38 == 0x10 => Call(None),
        [0x8d, m, rel @ ..] if rex & 8 != 0 && m & 0xc7 == 5 && rel.len() == 4 => {
            let id = ((m >> 3) & 7) | ((rex & 4) << 1);
            write(regs, id, Some(Value::Address(relative(rel))))
        }
        // LEA from a stack slot does not disturb other argument registers.
        [0x8d, m, ..] => write(regs, ((m >> 3) & 7) | ((rex & 4) << 1), None),
        [op @ (0x31 | 0x89), m] if m & 0xc0 == 0xc0 => {
            let src = ((m >> 3) & 7) | ((rex & 4) << 1);
            let dst = (m & 7) | ((rex & 1) << 3);
            let value = if *op == 0x31 && src == dst {
                Some(Value::Integer(0))
            } else if *op == 0x89 && rex & 8 != 0 {
                AMD64.iter().position(|&r| r == src).and_then(|i| regs[i])
            } else {
                None
            };
            write(regs, dst, value)
        }
        [0xc7, m, imm @ ..] if m & 0xf8 == 0xc0 && imm.len() == 4 => {
            let raw = u32::from_le_bytes(imm.try_into().unwrap());
            let value = if rex & 8 != 0 {
                i64::from(raw as i32)
            } else {
                i64::from(raw)
            };
            write(
                regs,
                (m & 7) | ((rex & 1) << 3),
                Some(Value::Integer(value)),
            )
        }
        [op @ 0xb8..=0xbf, imm @ ..] => {
            let value = match imm.len() {
                4 => i64::from(u32::from_le_bytes(imm.try_into().unwrap())),
                8 => i64::from_le_bytes(imm.try_into().unwrap()),
                _ => return Other,
            };
            write(
                regs,
                (op & 7) | ((rex & 1) << 3),
                Some(Value::Integer(value)),
            )
        }
        _ => Other,
    }
}

fn arm(word: u32, pc: u64, regs: &mut Registers) -> Transfer {
    use Transfer::*;
    let relative = |raw: u32, bits: u32| {
        let signed = ((raw << (32 - bits)) as i32) >> (32 - bits);
        pc.wrapping_add_signed(i64::from(signed) * 4)
    };
    if word == 0xd503_201f {
        return Nop;
    }
    if word & 0x7c00_0000 == 0x1400_0000 {
        let target = relative(word, 26);
        return if word >> 31 != 0 {
            Call(Some(target))
        } else {
            Branch(target, false)
        };
    }
    if word & 0xffff_fc1f == 0xd63f_0000 {
        return Call(None);
    }
    if word & 0xff00_0010 == 0x5400_0000 || word & 0x7e00_0000 == 0x3400_0000 {
        return Branch(relative(word >> 5, 19), true);
    }
    if word & 0x7e00_0000 == 0x3600_0000 {
        return Branch(relative(word >> 5, 14), true);
    }
    let dst = (word & 31) as usize;
    if dst >= regs.len() {
        return Other;
    }
    let imm = match word {
        // MOVZ and MOVN materialize a 16-bit immediate or its complement.
        _ if word & 0x3f80_0000 == 0x1280_0000 => {
            let bits = i64::from((word >> 5) & 0xffff) << (((word >> 21) & 3) * 16);
            let value = if word & 0x4000_0000 == 0 { !bits } else { bits };
            Value::Integer(if word >> 31 == 0 {
                i64::from(value as u32)
            } else {
                value
            })
        }
        // ORR Xd, XZR, Xm aliases MOV Xd, Xm.
        _ if word & 0xffe0_ffe0 == 0xaa00_03e0 => {
            let src = ((word >> 16) & 31) as usize;
            regs[dst] = if src == 31 {
                Some(Value::Integer(0))
            } else {
                regs.get(src).copied().flatten()
            };
            return Write;
        }
        // ORR Xd, XZR, #imm with a single 64-bit element (N = 1).
        _ if word & 0xffc0_03e0 == 0xb240_03e0 => {
            let len = ((word >> 10) & 63) + 1;
            let run = u64::MAX >> (64 - len);
            Value::Integer(run.rotate_right((word >> 16) & 63) as i64)
        }
        // ADRP plus ADD, or a linker-relaxed ADR.
        _ if word & 0x1f00_0000 == 0x1000_0000 => {
            let bits = (((word >> 5) & 0x7ffff) << 2) | ((word >> 29) & 3);
            let offset = i64::from(((bits << 11) as i32) >> 11);
            Value::Address(if word >> 31 != 0 {
                (pc & !4095).wrapping_add_signed(offset * 4096)
            } else {
                pc.wrapping_add_signed(offset)
            })
        }
        _ if word & 0xffc0_0000 == 0x9100_0000 => {
            let src = ((word >> 5) & 31) as usize;
            let Some(Some(Value::Address(base))) = regs.get(src) else {
                regs[dst] = None;
                return Write;
            };
            Value::Address(base.wrapping_add(u64::from((word >> 10) & 0xfff)))
        }
        _ => return Other,
    };
    regs[dst] = Some(imm);
    Write
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_sign_and_alignment_nops_preserve_the_actual_value() {
        let mut values = [None; 16];
        x86(&[0x48, 0xc7, 0xc1, 255, 255, 255, 255], 0, &mut values);
        assert_eq!(values[2], Some(Value::Integer(-1)));
        x86(&[0xc7, 0xc1, 255, 255, 255, 255], 0, &mut values);
        assert_eq!(values[2], Some(Value::Integer(0xffff_ffff)));
        assert!(matches!(x86(&[0x66, 0x90], 0, &mut values), Transfer::Nop));
        assert!(matches!(
            x86(&[0x41, 0x90], 0, &mut values),
            Transfer::Other
        ));
        arm(0x9280_0000, 0, &mut values);
        assert_eq!(values[0], Some(Value::Integer(-1)));
        arm(0x1280_0000, 0, &mut values);
        assert_eq!(values[0], Some(Value::Integer(0xffff_ffff)));
    }

    #[test]
    fn branch_targets_invalidate_values_from_only_one_path() {
        let decoder = Decoder::new("arm64").unwrap();
        // The B.LS can jump directly to BL, skipping MOVZ X3, #65533.
        for first in [0x5400_0049u32, 0xd503_201f] {
            let bytes = [first, 0xd29f_ffa3, 0x9400_0022].map(u32::to_le_bytes);
            let mut values = Vec::new();
            decoder
                .scan_code("arm64", bytes.as_flattened(), 0x100, |event| {
                    if let Event::Call { registers, .. } = event {
                        values.push(registers[3]);
                    }
                    Ok(())
                })
                .unwrap();
            let expected = (first == 0xd503_201f).then_some(Value::Integer(65533));
            assert_eq!(values, [expected]);
        }
        // A jump back to the call can also bypass the assignment.
        let bytes = [0xd29f_ffa3u32, 0x9400_0022, 0x17ff_ffff].map(u32::to_le_bytes);
        let mut values = Vec::new();
        decoder
            .scan_code("arm64", bytes.as_flattened(), 0x100, |event| {
                if let Event::Call { registers, .. } = event {
                    values.push(registers[3]);
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(values, [None]);
    }

    #[test]
    fn jump_tables_can_bypass_assignments_in_either_direction() {
        // Go 1.22 main.pick dispatches case 1 to MOV $777 and case 2 past
        // it to the shared record call. A jump table can enter at the
        // call itself, including from a dispatch later in the function.
        let arm_call = [0xd280_6122, 0x9400_0001].map(u32::to_le_bytes);
        let x86_call = [0xb9, 9, 3, 0, 0, 0xe8, 0, 0, 0, 0];
        for (arch, call, jump) in [
            (
                "arm64",
                arm_call.as_flattened(),
                &0xd61f_0360u32.to_le_bytes()[..],
            ), // BR X27
            ("amd64", &x86_call, &[0xff, 0x24, 0xc2]), // JMP [RDX+RAX*8]
            ("amd64", &x86_call, &[0x3e, 0x41, 0xff, 0xe3]), // NOTRACK JMP R11
        ] {
            let decoder = Decoder::new(arch).unwrap();
            for dispatch in [jump, &[][..]] {
                let code = [call, dispatch, call].concat();
                let mut calls = Vec::new();
                let end = decoder
                    .scan_code(arch, &code, 0x100, |event| {
                        if let Event::Call {
                            pc,
                            target,
                            registers,
                        } = event
                        {
                            calls.push((pc, target, registers[2]));
                        }
                        Ok(())
                    })
                    .unwrap();
                let value = dispatch.is_empty().then_some(Value::Integer(777));
                let first = 0x100 + call.len() as u64;
                let width = if arch == "amd64" { 5 } else { 4 };
                assert_eq!(end, 0x100 + code.len() as u64);
                assert_eq!(
                    calls,
                    [
                        (first - width, Some(first), value),
                        (end - width, Some(end), value)
                    ],
                    "{arch} dispatch {dispatch:x?}"
                );
            }
        }
    }

    #[test]
    fn direct_jumps_indirect_calls_and_returns_keep_register_evidence() {
        // Jump to MOV, call through a register, return. The x86 immediate
        // contains FF E0 (JMP RAX) inside the instruction.
        let arm = [0x1400_0001, 0xd280_6122, 0xd63f_0360, 0xd65f_03c0].map(u32::to_le_bytes);
        let x86 = [0xeb, 0, 0xb9, 0xff, 0xe0, 0, 0, 0xff, 0xd0, 0xc3];
        let prefixed = [0x2e, 0xeb, 0, 0xb9, 0xff, 0xe0, 0, 0, 0xff, 0xd0, 0xc3];
        for (arch, code, target, call, value) in [
            ("arm64", arm.as_flattened(), 4, 8, 777),
            ("amd64", &x86, 2, 7, 0xe0ff),
            ("amd64", &prefixed, 3, 8, 0xe0ff),
        ] {
            let mut branches = Vec::new();
            let mut calls = Vec::new();
            Decoder::new(arch)
                .unwrap()
                .scan_code(arch, code, 0, |event| {
                    match event {
                        Event::Branch {
                            pc,
                            target,
                            fallthrough,
                        } => branches.push((pc, target, fallthrough)),
                        Event::Call {
                            pc,
                            target,
                            registers,
                        } => calls.push((pc, target, registers[2])),
                    }
                    Ok(())
                })
                .unwrap();
            assert_eq!(branches, [(0, target, None)]);
            assert_eq!(calls, [(call, None, Some(Value::Integer(value)))]);
        }
    }

    #[test]
    fn distinguish_register_calls_and_signed_targets() {
        let mut r = [None; 16];
        assert!(matches!(
            x86(&[0xe8, 0xfb, 0xff, 0xff, 0xff], 0x105, &mut r),
            Transfer::Call(Some(0x100))
        ));
        assert!(matches!(
            x86(&[0x41, 0xff, 0xd3], 0x105, &mut r),
            Transfer::Call(None)
        ));
        assert!(matches!(
            arm(0x97ff_ffff, 0x100, &mut r),
            Transfer::Call(Some(0xfc))
        ));
        assert!(matches!(
            arm(0xd63f_00a0, 0x100, &mut r),
            Transfer::Call(None)
        ));
        assert!(matches!(
            x86(&[0x75, 0xf4], 0x102, &mut r),
            Transfer::Branch(0xf6, true)
        ));
        assert!(matches!(
            x86(&[0x3e, 0x0f, 0x85, 0xf9, 0xff, 0xff, 0xff], 0x107, &mut r),
            Transfer::Branch(0x100, true)
        ));
        assert!(matches!(
            x86(&[0xf2, 0xe9, 4, 0, 0, 0], 0x106, &mut r),
            Transfer::Branch(0x10a, false)
        ));
        assert!(matches!(
            arm(0x1400_0002, 0x100, &mut r),
            Transfer::Branch(0x108, false)
        ));
    }

    #[test]
    fn a_call_opcode_inside_a_literal_does_not_start_an_instruction() {
        let decoder = Decoder::new("amd64").unwrap();
        let bytes = [0x48, 0xb8, 0xe8, 1, 2, 3, 4, 5, 6, 7, 0xe8, 0];
        let mut instructions = decoder.0.disasm_iter(&bytes, 0x100).unwrap();
        let mut r = [None; 16];
        let i = instructions.next().unwrap();
        assert_eq!(i.bytes(), &bytes[..10]);
        assert!(matches!(x86(i.bytes(), 0x10a, &mut r), Transfer::Write));
        assert_eq!(r[0], Some(Value::Integer(0x0706_0504_0302_01e8)));
        assert!(instructions.next().is_none());
    }

    #[test]
    fn address_materialization_and_register_order_follow_each_abi() {
        let mut r = [None; 16];
        for word in [0xb000_0002, 0x910f_f442, 0xd280_0143, 0xd280_0924] {
            assert!(matches!(arm(word, 0x1000, &mut r), Transfer::Write));
        }
        assert_eq!(r[2], Some(Value::Address(0x23fd)));
        assert_eq!(r[3], Some(Value::Integer(10)));
        assert_eq!(r[4], Some(Value::Integer(73)));
        arm(0xb27e_07e1, 0x1000, &mut r);
        assert_eq!(r[1], Some(Value::Integer(12)));
        let mut r = [None; 16];
        x86(&[0x48, 0x8d, 0x0d, 8, 0, 0, 0], 0x1000, &mut r);
        x86(&[0xbf, 10, 0, 0, 0], 0x1005, &mut r);
        x86(&[0x48, 0x89, 0xfe], 0x1008, &mut r);
        assert_eq!(r[2], Some(Value::Address(0x1008)));
        assert_eq!(r[3], Some(Value::Integer(10)));
        assert_eq!(r[4], Some(Value::Integer(10)));
    }
}
