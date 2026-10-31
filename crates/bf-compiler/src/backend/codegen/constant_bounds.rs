//! Constant-bound subtraction after private pool lowering. Consume the operand
//! once into bits, then select borrow and rebuild the wrapping difference in
//! the same tree. The source CIR and its bounds/alias semantics stay intact.
use super::*;

impl AbiEmitter<'_> {
    pub(super) fn try_constant_borrow(
        &mut self,
        instructions: &[FrameInstruction],
        function: FunctionId,
    ) -> Result<bool, AbiCodegenError> {
        if !self.nibble_transfer || !self.config.frontier() || self.fixed_context.is_some() {
            return Ok(false);
        }
        let [
            FrameInstruction::Set { dst, value },
            instruction @ FrameInstruction::SubWithBorrow {
                left,
                right,
                difference,
                borrow,
                true_value,
                false_value,
            },
            ..,
        ] = instructions
        else {
            return Ok(false);
        };
        if dst != right
            || [left, right, difference, borrow].into_iter().any(|a| {
                !matches!(a, Address::Frame(_)) || self.borrowed_location(function, *a).is_some()
            })
        {
            return Ok(false);
        }
        let left = self.address_location(*left, function)?;
        let right = self.address_location(*right, function)?;
        let difference = self.address_location(*difference, function)?;
        let borrow = self.address_location(*borrow, function)?;
        let (
            Location::Relative(left),
            Location::Relative(right),
            Location::Relative(difference),
            Location::Relative(borrow),
        ) = (left, right, difference, borrow)
        else {
            return Ok(false);
        };
        let free = if self.config.uniform_frames() {
            self.config.stack_stride()
        } else {
            0
        };
        let bits = free + 1;
        let flag = free + 9;
        let data = free + 10;
        self.emit_instruction_site(instruction, function, |e| {
            e.with_profile_site(
                "abi",
                "abi.frame.sub_with_borrow",
                "constant subtraction and borrow",
                |e| {
                    e.with_profile_site(
                        "abi",
                        "abi.frame.sub_with_borrow.constant_bits",
                        "constant-bound bit tree",
                        |e| {
                            for offset in bits..=data {
                                e.clear(offset);
                            }
                            // Set(right, constant) is consumed immediately. Snapshot the
                            // overwritten value when left==right; otherwise only left
                            // needs transport. Neither input survives SubWithBorrow.
                            if left == right {
                                e.set(data, *value);
                                e.clear(left);
                            } else {
                                e.move_value(left, data);
                                e.clear(right);
                            }
                            if *value == 0 {
                                e.move_value(data, difference);
                                e.set(borrow, *false_value);
                                return Ok(());
                            }
                            e.decompose_unrolled_bits(data, bits, flag, 8, 6);
                            // VM writes difference before borrow. If they alias, only
                            // the final borrow is observable and no reconstruction is needed.
                            let difference = (difference != borrow).then_some(difference);
                            if let Some(difference) = difference {
                                e.set(difference, value.wrapping_neg());
                            }
                            e.constant_borrow_tree(
                                bits,
                                8,
                                u16::from(*value),
                                flag,
                                difference,
                                borrow,
                                *true_value,
                                *false_value,
                            );
                            e.move_to(0);
                            Ok(())
                        },
                    )
                },
            )
        })?;
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    fn constant_borrow_tree(
        &mut self,
        bits: isize,
        width: u8,
        bound: u16,
        flag: isize,
        difference: Option<isize>,
        borrow: isize,
        yes: u8,
        no: u8,
    ) {
        if bound == 0 || bound >= 1_u16 << width {
            for bit in 0..width {
                let source = bits + isize::from(bit);
                if let Some(dst) = difference {
                    self.move_static_value(source, dst, 1_u8 << bit);
                } else {
                    self.clear(source);
                }
            }
            self.set(borrow, if bound == 0 { no } else { yes });
            return;
        }
        let bit = width - 1;
        let split = 1_u16 << bit;
        let counter = bits + isize::from(bit);
        self.move_to(flag);
        self.adjust(1);
        self.move_to(counter);
        let one = self.capture_infallible(|e| {
            e.adjust(255);
            e.move_to(flag);
            e.adjust(255);
            if let Some(dst) = difference {
                e.move_to(dst);
                e.adjust(1_u8 << bit);
            }
            e.constant_borrow_tree(
                bits,
                bit,
                bound.saturating_sub(split),
                flag,
                difference,
                borrow,
                yes,
                no,
            );
            e.move_to(counter);
        });
        self.emit_loop(one);
        self.move_to(flag);
        let zero = self.capture_infallible(|e| {
            e.adjust(255);
            e.constant_borrow_tree(bits, bit, bound, flag, difference, borrow, yes, no);
            e.move_to(flag);
        });
        self.emit_loop(zero);
        self.move_to(0);
    }
}
