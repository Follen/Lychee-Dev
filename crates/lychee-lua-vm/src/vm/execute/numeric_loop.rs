//! Run a bounded batch of primitive operations in a numeric loop. No operation in
//! this block may call Lua, step GC, change frame taint, or raise an error.
//! The general dispatcher resumes at the first operation requiring those paths.
use super::*;

/// Double addition preserves integer loop counters exactly in this range.
/// Fractional operands already use the floating-point loop semantics.
#[inline]
pub(super) fn advance(
    state: &mut LuaState,
    reg: usize,
    instr: Instruction,
    pc: &mut usize,
) -> Option<bool> {
    let (Val::Num(idx), Val::Num(limit), Val::Num(step)) = (
        state.stack_get(reg),
        state.stack_get(reg + 1),
        state.stack_get(reg + 2),
    ) else {
        return None;
    };
    const EXACT: f64 = (1u64 << 52) as f64;
    if !(step > 0. && step < EXACT && idx.abs() < EXACT) {
        return None;
    }
    let next = idx + step;
    let advanced = next <= limit;
    if advanced {
        *pc = pc.wrapping_add_signed(instr.sbx() as isize);
        state.stack_set(reg, Val::Num(next));
        state.stack_set(reg + 3, Val::Num(next));
    }
    Some(advanced)
}

pub(super) fn run(state: &mut LuaState, proto: &Proto, base: usize, pc: &mut usize) {
    let count = state.instruction_count;
    let remaining = state
        .instruction_limit
        .unwrap_or(u64::MAX)
        .saturating_sub(count);
    let budget = (256 - (count & 255)).min(remaining);
    if count & 255 == 0 {
        // Let the normal dispatch perform its scheduled cancellation check.
        return;
    }
    let clean = !state.taint_mode
        || state.call_stack[..=state.ci]
            .iter()
            .all(|ci| ci.taint.is_none());
    let mut consumed = 0;
    let mut last_write = None;
    while consumed < budget {
        let Some(&word) = proto.code.get(*pc) else {
            break;
        };
        let instr = Instruction::from_raw(word);
        let op = instr.opcode();
        let dst = base + instr.a() as usize;
        let operand = |field| rk(&state.stack, base, &proto.constants, field);
        let mut next = *pc + 1;
        match op {
            OpCode::Move => state.stack_set(dst, state.stack_get(base + instr.b() as usize)),
            OpCode::LoadK => state.stack_set(dst, proto.constants[instr.bx() as usize]),
            OpCode::Add | OpCode::Sub | OpCode::Mul | OpCode::Mod => {
                let (Val::Num(x), Val::Num(y)) = (operand(instr.b()), operand(instr.c())) else {
                    break;
                };
                let result = match op {
                    OpCode::Add => x + y,
                    OpCode::Sub => x - y,
                    OpCode::Mul => x * y,
                    _ => lua_mod(x, y),
                };
                state.stack_set(dst, Val::Num(result));
            }
            OpCode::GetTable => {
                let Val::Table(table) = state.stack_get(base + instr.b() as usize) else {
                    break;
                };
                let key = operand(instr.c());
                if let Some((last_table, last_key, n)) = last_write
                    && table == last_table
                    && key == Val::Str(last_key)
                {
                    state.stack_set(dst, Val::Num(n));
                } else if state.gc.tables.get(table).is_none_or(Table::has_slot_taint)
                    || !try_plain_table_get_ref(state, table, key, dst)
                {
                    break;
                }
            }
            OpCode::SetTable if clean => {
                let (Val::Table(table), Val::Str(key), Val::Num(n)) =
                    (state.stack_get(dst), operand(instr.b()), operand(instr.c()))
                else {
                    break;
                };
                if state.gc.gc_state.total_bytes > state.gc.gc_state.alloc_limit
                    || state.gc.tables.is_frozen(table)
                    || !state
                        .gc
                        .tables
                        .get_mut(table)
                        .is_some_and(|t| t.update_clean_number(key, n, &state.gc.string_arena))
                {
                    break;
                }
                last_write = Some((table, key, n));
            }
            OpCode::Concat if instr.c() == instr.b() + 1 => {
                let left = base + instr.b() as usize;
                let (Val::Str(prefix), Val::Num(n)) =
                    (state.stack_get(left), state.stack_get(left + 1))
                else {
                    break;
                };
                let gc = &mut state.gc;
                if n.is_sign_negative()
                    || f64::from(n as u32) != n
                    || (!gc.gc_state.gc_running
                        && gc.gc_state.total_bytes >= gc.gc_state.gc_threshold)
                    || gc.gc_state.total_bytes > gc.gc_state.alloc_limit
                {
                    break;
                }
                let Some(key) = gc.strings.indexed_name(
                    prefix,
                    n as u32,
                    &mut gc.string_arena,
                    gc.current_white,
                ) else {
                    break;
                };
                state.stack_set(left, Val::Str(key));
                state.stack_set(dst, Val::Str(key));
            }
            OpCode::Test | OpCode::TestSet => {
                let value = state.stack_get(if op == OpCode::Test {
                    dst
                } else {
                    base + instr.b() as usize
                });
                if !matches!(value, Val::Nil | Val::Bool(_) | Val::Num(_) | Val::Str(_)) {
                    break;
                }
                let Some(&jump) = proto.code.get(next) else {
                    break;
                };
                next += 1;
                if value.is_truthy() == (instr.c() != 0) {
                    let offset = Instruction::from_raw(jump).sbx();
                    if offset < 0 {
                        break;
                    }
                    next += offset as usize;
                    if op == OpCode::TestSet {
                        state.stack_set(dst, value);
                    }
                }
            }
            OpCode::ForLoop => {
                if state.cancel.is_cancelled() || advance(state, dst, instr, &mut next).is_none() {
                    break;
                }
            }
            _ => break,
        }
        *pc = next;
        consumed += 1;
    }
    state.instruction_count += consumed;
}
