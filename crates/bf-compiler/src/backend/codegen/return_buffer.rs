//! Ordinary bit-function return transport. Portal headers remain a separate ABI.
//! A two-cell liveness analysis permits Value/outbox[0] to share storage unless
//! public CIR can observe both logical results independently.
use super::*;
use crate::cir::effects::{self, Effect};

const SCALAR: u8 = 1;
const AGGREGATE: u8 = 2;

#[derive(Default)]
pub(super) struct ReturnBufferPlan {
    pub aggregate_prefix: usize,
    pub outbox_cells: HashMap<FunctionId, usize>,
    pub scalar_functions: HashSet<FunctionId>,
    pub zero_callees: HashSet<FunctionId>,
    pub portal_functions: HashSet<FunctionId>,
}

fn address(a: Address) -> u8 {
    match a {
        Address::AbiValue => SCALAR,
        Address::ArrayElement {
            array: AggregateRegion::Outbox,
            index: 0,
        } => AGGREGATE,
        _ => 0,
    }
}
fn operand(v: ValueOperand) -> u8 {
    match v {
        ValueOperand::Cell(a) => address(a),
        ValueOperand::Array(AggregateRegion::Outbox) => AGGREGATE,
        ValueOperand::Aggregate {
            region: AggregateRegion::Outbox,
            offset: 0,
            cells,
        } if cells > 0 => AGGREGATE,
        _ => 0,
    }
}
fn outbox_extent(v: ValueOperand, declared: usize) -> usize {
    match v {
        ValueOperand::Cell(Address::ArrayElement {
            array: AggregateRegion::Outbox,
            index,
        }) => index + 1,
        ValueOperand::Array(AggregateRegion::Outbox) => declared,
        ValueOperand::Aggregate {
            region: AggregateRegion::Outbox,
            offset,
            cells,
        } if cells > 0 => offset + cells,
        _ => 0,
    }
}
fn transfer(live: u8, visit: impl FnOnce(&mut dyn FnMut(Effect)), conflict: &mut bool) -> u8 {
    let (mut uses, mut defs) = (0, 0);
    visit(&mut |effect| match effect {
        Effect::Read(v) => uses |= operand(v),
        Effect::Write(v) => defs |= operand(v),
        Effect::Clobber(a) => defs |= address(a),
        Effect::MayWrite(_) | Effect::CallResult(_) => {}
    });
    if (defs & SCALAR != 0 && live & AGGREGATE != 0)
        || (defs & AGGREGATE != 0 && live & SCALAR != 0)
    {
        *conflict = true;
    }
    let before = (live & !defs) | uses;
    *conflict |= before == SCALAR | AGGREGATE;
    before
}
fn body(instructions: &[FrameInstruction], mut live: u8, conflict: &mut bool) -> u8 {
    for i in instructions.iter().rev() {
        match i {
            FrameInstruction::Branch {
                then_body,
                else_body,
                ..
            } => {
                live = body(then_body, live, conflict) | body(else_body, live, conflict);
            }
            FrameInstruction::Loop { body: inner, .. } => {
                let exit = live;
                loop {
                    let next = transfer(
                        exit | body(inner, live, conflict),
                        |v| effects::instruction(i, v),
                        conflict,
                    );
                    if next == live {
                        break;
                    }
                    live |= next;
                }
            }
            _ => {}
        }
        live = transfer(live, |v| effects::instruction(i, v), conflict);
    }
    live
}
impl ReturnBufferPlan {
    pub fn new(program: &ContinuationProgram) -> Self {
        Self::with_portal_requests(program, &HashMap::new())
    }

    pub(super) fn with_portal_requests(
        program: &ContinuationProgram,
        requests: &HashMap<ContinuationId, Terminator>,
    ) -> Self {
        let mut plan = Self::default();
        let mut live = HashMap::<ContinuationId, u8>::new();
        // Only two logical cells are tracked, so each node can grow twice.
        loop {
            let mut changed = false;
            for c in program.continuations().iter().rev() {
                let terminal = requests.get(&c.id()).unwrap_or(c.terminator());
                let after = c
                    .terminator()
                    .edges()
                    .fold(0, |v, (id, _)| v | live.get(&id).copied().unwrap_or(0));
                let mut before = after;
                let mut conflict = false;
                if let Terminator::Call { callee, .. } = terminal {
                    before &= !SCALAR;
                    match program.function(*callee).unwrap().return_type() {
                        ValueType::Array(n) | ValueType::Aggregate { cells: n } if n > 0 => {
                            before &= !AGGREGATE
                        }
                        _ => {}
                    }
                }
                before = transfer(before, |v| effects::terminator(terminal, v), &mut conflict);
                before = body(c.body(), before, &mut conflict);
                let entry = live.entry(c.id()).or_default();
                let next = *entry | before;
                changed |= next != *entry;
                *entry = next;
            }
            if !changed {
                break;
            }
        }
        let mut conflict = false;
        for c in program.continuations() {
            let terminal = requests.get(&c.id()).unwrap_or(c.terminator());
            let after = c.terminator().edges().fold(0, |v, (id, _)| v | live[&id]);
            let mut before = after;
            if let Terminator::Call { callee, .. } = terminal {
                before &= !SCALAR;
                match program.function(*callee).unwrap().return_type() {
                    ValueType::Cell => {
                        plan.scalar_functions.insert(c.function());
                        conflict |= after & AGGREGATE != 0;
                    }
                    ValueType::Void => {
                        if after & SCALAR != 0 {
                            plan.zero_callees.insert(*callee);
                            plan.scalar_functions.insert(c.function());
                            conflict |= after & AGGREGATE != 0;
                        }
                    }
                    ValueType::Array(n) | ValueType::Aggregate { cells: n } => {
                        if n > 0 {
                            before &= !AGGREGATE;
                            let width = plan.outbox_cells.entry(c.function()).or_default();
                            *width = (*width).max(n);
                        }
                        if after & SCALAR != 0 {
                            plan.zero_callees.insert(*callee);
                            plan.scalar_functions.insert(c.function());
                            conflict |= n > 0 || after & AGGREGATE != 0;
                        }
                    }
                }
            }
            before = transfer(before, |v| effects::terminator(terminal, v), &mut conflict);
            body(c.body(), before, &mut conflict);
            // Explicit reads and writes need a lane even without a scalar call.
            let declared = program.function(c.function()).unwrap().outbox_cells();
            let mut mark = |effect| {
                let extent = match effect {
                    Effect::Read(v) | Effect::Write(v) => outbox_extent(v, declared),
                    Effect::Clobber(a) => outbox_extent(ValueOperand::Cell(a), declared),
                    Effect::MayWrite(AggregateRegion::Outbox) => declared,
                    _ => 0,
                };
                let width = plan.outbox_cells.entry(c.function()).or_default();
                *width = (*width).max(extent);
                let mask = match effect {
                    Effect::Read(v) | Effect::Write(v) => operand(v),
                    Effect::Clobber(a) => address(a),
                    _ => 0,
                };
                if mask & SCALAR != 0 {
                    plan.scalar_functions.insert(c.function());
                }
            };
            fn scan(body: &[FrameInstruction], mark: &mut impl FnMut(Effect)) {
                for i in body {
                    effects::instruction(i, &mut *mark);
                    match i {
                        FrameInstruction::Loop { body, .. } => scan(body, mark),
                        FrameInstruction::Branch {
                            then_body,
                            else_body,
                            ..
                        } => {
                            scan(then_body, mark);
                            scan(else_body, mark);
                        }
                        _ => {}
                    }
                }
            }
            scan(c.body(), &mut mark);
            effects::terminator(terminal, mark);
            if matches!(
                terminal,
                Terminator::ArrayLoad { .. }
                    | Terminator::AggregateLoad { .. }
                    | Terminator::AggregateExchange { .. }
            ) {
                plan.portal_functions.insert(c.function());
            }
        }
        // A shared return body also establishes zero for callers that do not
        // read Value. Reserve its destination and protect their live outbox.
        for c in program.continuations() {
            if let Some(callee) = c.terminator().callee()
                && plan.zero_callees.contains(&callee)
            {
                plan.scalar_functions.insert(c.function());
                let after = c.terminator().edges().fold(0, |v, (id, _)| v | live[&id]);
                conflict |= after & AGGREGATE != 0;
            }
        }
        plan.aggregate_prefix = usize::from(conflict);
        plan
    }
}
