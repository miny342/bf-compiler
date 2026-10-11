//! Destructive selection independent of ABI fields and leaf operations.
//!
//! Counter/bit offsets are relative to the emitter's current origin. A leaf
//! may migrate to another frame or portal, but must rebase bookkeeping so the
//! old loop guards are zero at those same offsets before the brackets close.
//! Profiling, PC writes, value transport and final alignment belong to callers.
//! These helpers share emitted control-flow patterns, not a selector ABI. A
//! caller choosing a different representation or algorithm can emit it locally.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum EmptyBitBranches {
    /// Let the leaf consume any remaining bits and establish its zero landing.
    Prune,
    /// Emit all remaining tests, matching selectors that only receive valid ranks.
    PreserveDepth,
}

/// A selector normally creates its else flag. Dispatch can consume the
/// already-live packet head instead, avoiding a clear/reinitialize pair.
#[derive(Clone, Copy)]
pub(super) struct BitTreeFlag {
    pub(super) offset: isize,
    pub(super) live: bool,
}

impl AbiEmitter<'_> {
    /// Select sorted codes using Boolean cells (0/1), with `first_bit` naming
    /// the least significant bit. The leaf owns clearing a pruned suffix and
    /// establishing the zero landing required by the enclosing bit brackets.
    pub(super) fn emit_consuming_bit_tree<T: Copy>(
        &mut self,
        entries: &[(u16, T)],
        remaining: u8,
        first_bit: isize,
        flag: BitTreeFlag,
        empty: EmptyBitBranches,
        leaf: &mut impl FnMut(&mut Self, Option<(u16, T)>, u8) -> Result<(), AbiCodegenError>,
    ) -> Result<(), AbiCodegenError> {
        if (matches!(empty, EmptyBitBranches::Prune) && entries.is_empty()) || remaining == 0 {
            return leaf(self, entries.first().copied(), remaining);
        }
        let BitTreeFlag {
            offset: flag,
            live: flag_live,
        } = flag;
        let bit = remaining - 1;
        let split = entries.partition_point(|&(code, _)| code & (1_u16 << bit) == 0);
        let (zero, one) = entries.split_at(split);
        let counter = first_bit + isize::from(bit);
        self.move_to(flag);
        if !flag_live {
            self.adjust(1);
        }
        self.move_to(counter);
        let yes = self.capture(|e| {
            e.adjust(255);
            e.move_to(flag);
            e.adjust(255);
            e.emit_consuming_bit_tree(
                one,
                bit,
                first_bit,
                BitTreeFlag {
                    offset: flag,
                    live: false,
                },
                empty,
                leaf,
            )?;
            e.move_to(counter);
            Ok(())
        })?;
        self.emit_loop(yes);
        self.move_to(flag);
        let no = self.capture(|e| {
            e.adjust(255);
            e.emit_consuming_bit_tree(
                zero,
                bit,
                first_bit,
                BitTreeFlag {
                    offset: flag,
                    live: false,
                },
                empty,
                leaf,
            )?;
            e.move_to(flag);
            Ok(())
        })?;
        self.emit_loop(no);
        Ok(())
    }

    /// Consume a counter by nested decrement loops, then emit cases while
    /// unwinding. The caller chooses the maximum's policy: reject a remainder,
    /// rely on a bounded digit, or walk an excess digit to another portal.
    pub(super) fn emit_consuming_countdown(
        &mut self,
        counter: isize,
        maximum: u8,
        level: u8,
        at_maximum: &mut impl FnMut(&mut Self) -> Result<(), AbiCodegenError>,
        case: &mut impl FnMut(&mut Self, u8) -> Result<(), AbiCodegenError>,
    ) -> Result<(), AbiCodegenError> {
        if level < maximum {
            self.move_to(counter);
            let body = self.capture(|e| {
                e.adjust(255);
                e.move_to(0);
                e.emit_consuming_countdown(counter, maximum, level + 1, at_maximum, case)?;
                e.move_to(counter);
                Ok(())
            })?;
            self.emit_loop(body);
        } else {
            at_maximum(self)?;
        }
        self.move_to(0);
        case(self, level)
    }

    pub(super) fn reject_countdown_remainder(&mut self, counter: isize, flag: isize) {
        self.move_to(counter);
        let body = self.capture_infallible(|e| {
            e.clear_current();
            e.clear(flag);
            e.move_to(counter);
        });
        self.emit_loop(body);
    }

    pub(super) fn emit_consuming_case(
        &mut self,
        flag: isize,
        body: impl FnOnce(&mut Self) -> Result<(), AbiCodegenError>,
    ) -> Result<(), AbiCodegenError> {
        let body = self.capture_consuming_case(flag, body)?;
        self.emit_loop(body);
        self.move_to(0);
        Ok(())
    }

    /// Return the one-shot body with the emitter positioned at its gate. The
    /// caller emits the brackets, including any gate-only profile attribution.
    pub(super) fn capture_consuming_case(
        &mut self,
        flag: isize,
        body: impl FnOnce(&mut Self) -> Result<(), AbiCodegenError>,
    ) -> Result<Vec<AnnotatedBfInstruction>, AbiCodegenError> {
        self.move_to(flag);
        self.capture(|e| {
            e.adjust(255);
            e.move_to(0);
            body(e)?;
            e.move_to(flag);
            Ok(())
        })
    }
}
