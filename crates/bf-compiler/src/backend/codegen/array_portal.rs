//! Default scalar and bounded aggregate portals. The backend's private call descriptors keep
//! ordinary return packets and return lanes in the reference protocol; these
//! descriptors are never exported as CIR. The default protocol is local-combined.
//! BFC_EVAL_ARRAY_PORTAL_PROTOCOL=dedicated
//! selects a global-only protocol with no runtime helper activation.
//! dedicated-shared uses the static helper context as a mailbox for shared
//! request/response transport, still without ordinary Call/Return.
//! local-shared selects the return mailbox locally and dispatches its saved
//! site PC in place, without a global array-return gate or PC relocation.
//! local-fused bypasses the response relay for uniform fixed destinations;
//! local-bidirectional removes the nibble ingress copy with a local outward
//! selector. local-combined enables both, keeping the baseline selectable.
//! Eligible nibble/static mailboxes share one sliding wire packet by default;
//! BFC_EVAL_ARRAY_PACKET_SLIDE=0 retains the separate field transports.
//! BFC_EVAL_ARRAY_PORTAL_AGGREGATE=1 additionally batches global 2..=64-cell
//! requests under a local-return protocol with static mailboxes enabled. Its
//! per-page buffer and duplicated payload leaves remain an opt-in experiment.
//! The value "iterative" instead retains a root-only bit cursor and repeats
//! one shared scalar resolver, with nibble transfer enabled. Only that route
//! adds root workspace; page geometry and ordinary caller frames stay compact.
//! The default value "slide" uses a dense page buffer and a moving marker loop per
//! contiguous payload segment; a page crossing needs two loops, not N leaves.
//! Global array roots reserve PC | index workspace | request header.
//! In nibble mode a root-only ingress chunk precedes those three chunks.
//! The dedicated protocol additionally keeps a saved PC chunk before the root.
//! Local arrays instead borrow the helper's free packet window during the access.
//! Resolvers run after the main dispatch brackets close, preserving the PC.
use super::*;

#[path = "array_portal_local.rs"]
mod local;

#[path = "array_portal_shared.rs"]
mod shared;

#[path = "array_portal_bits.rs"]
mod bits;

#[path = "array_portal_bytes.rs"]
mod bytes;

#[path = "array_portal_caller.rs"]
mod caller;

#[path = "array_portal_shifted.rs"]
mod shifted;
use shifted::ShiftedIndex;

#[path = "array_portal_dedicated.rs"]
mod dedicated;

#[path = "array_portal_mailbox.rs"]
mod mailbox;

#[path = "array_portal_local_return.rs"]
mod local_return;

#[path = "array_portal_response.rs"]
mod response;

#[path = "array_portal_aggregate.rs"]
mod aggregate;

#[path = "array_portal_iterative.rs"]
mod iterative;

#[path = "array_portal_slide.rs"]
mod slide;

#[path = "array_portal_packet.rs"]
mod packet;

// Bound this first prototype's duplicated payload leaves and per-page buffer.
// Wider requests and local aggregates retain the existing snapshot portal.
const MAX_AGGREGATE_CELLS: usize = 64;
const PENDING: isize = 35;
const MODE: isize = 36;
const RESTORE: isize = 37;
const VALUE: isize = 38;
const LOW: isize = 39;
const HIGH: isize = 40;
const PAGE_LOW: isize = 41;
const PAGE_HIGH: isize = 42;
const RETURN_LOW: isize = 43;
const RETURN_HIGH: isize = 44;
const FLAG: isize = 45;
const TEMP: isize = 47;
// MODE is transported numerically; the selected page expands it once.
// The three one-hot flags reuse resolver scratch after routing. Local payload
// countdown uses BIT_FLAG so it does not overwrite EXCHANGE (the TEMP lane).
const READ: isize = FLAG;
const WRITE: isize = 46;
const EXCHANGE: isize = TEMP;
const BIT_FLAG: isize = 28;
// A local return closes the resolver's PENDING bracket at saved_pc+35.
// The mailbox is at least two chunks past that PC, so lane 2 cannot alias
// either this guard or the dispatcher's following zero landing chunk.
const MAILBOX_VALUE: isize = 2;

#[derive(Debug, Clone, Copy)]
pub(super) struct Accessor {
    pub function: FunctionId,
    pub entry: ContinuationId,
    pub resume: ContinuationId,
    pub region: AggregateRegion,
    pub owner: Option<FunctionId>,
    pub cells: usize,
    pub width: usize,
    pub exchange: bool,
}

#[derive(Clone, Copy)]
pub(super) struct DedicatedResume {
    id: ContinuationId,
    caller: FunctionId,
    region: AggregateRegion,
    accessor: FunctionId,
    request: ContinuationId,
    output: Option<Address>,
    aggregate_output: Option<ValueOperand>,
}

pub(super) struct Plan {
    pub dedicated: bool,
    pub shared_transport: bool,
    pub local_return: bool,
    pub fused_response: bool,
    pub bidirectional: bool,
    pub iterative_aggregate: bool,
    pub slide_aggregate: bool,
    pub slide_page_transport: bool,
    pub slide_request_packet: bool,
    pub dedicated_requests: HashMap<ContinuationId, Terminator>,
    pub dedicated_resumes: HashMap<ContinuationId, DedicatedResume>,
    pub program: ContinuationProgram,
    pub accessors: Vec<Accessor>,
    pub legacy_locals: HashMap<FunctionId, std::collections::BTreeSet<crate::FrameAggregateId>>,
    pub constants: HashMap<ContinuationId, [Option<u8>; 4]>,
    pub shifted_indices: HashMap<ContinuationId, ShiftedIndex>,
}

struct Request {
    region: AggregateRegion,
    low: Address,
    high: Option<Address>,
    input: Option<Address>,
    output: Option<Address>,
    width: usize,
    aggregate_output: Option<ValueOperand>,
    mode: u8,
    return_to: ContinuationId,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct SharedRequest {
    caller: FunctionId,
    mode: u8,
    sources: [Option<Address>; 4],
    consume: [bool; 4],
}

fn cell(operand: ValueOperand) -> Address {
    match operand {
        ValueOperand::Cell(a) => a,
        ValueOperand::Array(array) => Address::ArrayElement { array, index: 0 },
        ValueOperand::Aggregate {
            region: array,
            offset: index,
            ..
        } => Address::ArrayElement { array, index },
    }
}

fn request(t: &Terminator, aggregate: bool) -> Option<Request> {
    if aggregate {
        let bulk = match *t {
            Terminator::AggregateLoad {
                source: region @ AggregateRegion::Global(_),
                offset,
                destination,
                cells,
                return_to,
            } if (2..=MAX_AGGREGATE_CELLS).contains(&cells) => {
                Some((region, offset, Some(destination), cells, 0, return_to))
            }
            Terminator::AggregateStore {
                destination: region @ AggregateRegion::Global(_),
                offset,
                cells,
                return_to,
                ..
            } if (2..=MAX_AGGREGATE_CELLS).contains(&cells) => {
                Some((region, offset, None, cells, 1, return_to))
            }
            _ => None,
        };
        if let Some((region, offset, output, width, mode, return_to)) = bulk {
            return Some(Request {
                region,
                low: offset.low,
                high: Some(offset.high),
                input: None,
                output: None,
                width,
                aggregate_output: output,
                mode,
                return_to,
            });
        }
    }
    let (region, low, high, input, output, mode, return_to) = match *t {
        Terminator::ArrayLoad {
            array,
            index,
            destination,
            return_to,
        } => (array, index, None, None, Some(destination), 0, return_to),
        Terminator::ArrayStore {
            array,
            index,
            value,
            return_to,
        } => (array, index, None, Some(value), None, 1, return_to),
        Terminator::AggregateLoad {
            source,
            offset,
            destination,
            cells: 1,
            return_to,
        } => (
            source,
            offset.low,
            Some(offset.high),
            None,
            Some(cell(destination)),
            0,
            return_to,
        ),
        Terminator::AggregateStore {
            destination,
            offset,
            source,
            cells: 1,
            return_to,
        } => (
            destination,
            offset.low,
            Some(offset.high),
            Some(cell(source)),
            None,
            1,
            return_to,
        ),
        Terminator::AggregateExchange {
            region,
            offset,
            source,
            destination,
            return_to,
        } => (
            region,
            offset.low,
            Some(offset.high),
            Some(source),
            Some(destination),
            2,
            return_to,
        ),
        _ => return None,
    };
    Some(Request {
        region,
        low,
        high,
        input,
        output,
        width: 1,
        aggregate_output: None,
        mode,
        return_to,
    })
}

impl Plan {
    pub fn new(
        original: &ContinuationProgram,
        nibble_transfer: bool,
        static_frames: bool,
        left_stack: bool,
    ) -> Result<Self, AbiCodegenError> {
        let protocol = std::env::var("BFC_EVAL_ARRAY_PORTAL_PROTOCOL")
            .unwrap_or_else(|_| "local-combined".into());
        let fused_response = matches!(protocol.as_str(), "local-fused" | "local-combined");
        let bidirectional = matches!(protocol.as_str(), "local-bidirectional" | "local-combined");
        let local_return =
            fused_response || matches!(protocol.as_str(), "local-shared" | "local-bidirectional");
        let shared_transport = local_return || protocol == "dedicated-shared";
        let dedicated = shared_transport || protocol == "dedicated";
        let aggregate_style =
            std::env::var("BFC_EVAL_ARRAY_PORTAL_AGGREGATE").unwrap_or_else(|_| "slide".into());
        let iterative_aggregate =
            local_return && static_frames && nibble_transfer && aggregate_style == "iterative";
        let slide_aggregate = local_return && static_frames && aggregate_style == "slide";
        let aggregate = local_return
            && static_frames
            && (aggregate_style == "1" || iterative_aggregate || slide_aggregate);
        let slide_request_packet = bidirectional
            && nibble_transfer
            && static_frames
            && !iterative_aggregate
            && std::env::var("BFC_EVAL_ARRAY_PACKET_SLIDE").as_deref() != Ok("0");
        let mut dedicated_requests = HashMap::new();
        let mut dedicated_resumes = HashMap::new();
        let mut legacy_locals = HashMap::<_, std::collections::BTreeSet<_>>::new();
        for c in original.continuations() {
            if request(c.terminator(), aggregate).is_some() {
                continue;
            }
            let region = match *c.terminator() {
                Terminator::ArrayLoad { array, .. } | Terminator::ArrayStore { array, .. } => array,
                Terminator::AggregateLoad { source, .. } => source,
                Terminator::AggregateStore { destination, .. } => destination,
                Terminator::AggregateExchange { region, .. } => region,
                _ => continue,
            };
            if let AggregateRegion::Frame(a) = region {
                legacy_locals.entry(c.function()).or_default().insert(a);
            }
        }
        let mut functions = original.functions().to_vec();
        let mut continuations = Vec::new();
        let mut accessors = Vec::<Accessor>::new();
        let mut constants = HashMap::new();
        let mut shifted_indices = HashMap::new();
        let mut saved_values = HashMap::new();
        let lifetime = lifetime::Plan::new(original);
        let shifted_enabled =
            nibble_transfer && std::env::var("BFC_EVAL_SHIFTED_PORTAL_INDEX").as_deref() != Ok("0");
        let stable_zeros = if shifted_enabled {
            shifted::stable_zeros(original)
        } else {
            HashMap::new()
        };
        let mut slots = functions
            .iter()
            .map(|f| (f.id(), f.frame_slots()))
            .collect::<HashMap<_, _>>();
        let mut next_id = u32::from(
            original
                .continuations()
                .iter()
                .map(|c| c.id().get())
                .max()
                .unwrap_or(0),
        ) + 1;
        let mut used_ids = original
            .continuations()
            .iter()
            .map(|c| c.id().get())
            .collect::<HashSet<_>>();
        let mut allocate = || {
            if next_id > u32::from(u16::MAX) {
                return allocate_hidden_id(&mut used_ids);
            }
            let id = u16::try_from(next_id)
                .ok()
                .and_then(ContinuationId::new)
                .ok_or(AbiCodegenError::ContinuationIdsExhausted)?;
            next_id += 1;
            used_ids.insert(id.get());
            Ok::<_, AbiCodegenError>(id)
        };
        let mut next_function = functions.iter().map(|f| f.id().index()).max().unwrap_or(0) + 1;
        for c in original.continuations() {
            let Some(r) = request(c.terminator(), aggregate) else {
                continuations.push(c.clone());
                continue;
            };
            let cells = match r.region {
                AggregateRegion::Global(g) => match original.global(g).unwrap().value_type() {
                    ValueType::Array(n) | ValueType::Aggregate { cells: n } => n,
                    _ => unreachable!(),
                },
                AggregateRegion::Frame(a) => original
                    .function(c.function())
                    .unwrap()
                    .frame_aggregate(a)
                    .unwrap()
                    .cells(),
                AggregateRegion::Outbox => {
                    continuations.push(c.clone());
                    continue;
                }
            };
            if cells == 0 {
                continuations.push(c.clone());
                continue;
            }
            let owner = matches!(r.region, AggregateRegion::Frame(_)).then_some(c.function());
            let accessor = if let Some(a) = accessors
                .iter_mut()
                .find(|a| a.region == r.region && a.owner == owner && a.width == r.width)
            {
                a.exchange |= r.mode == 2;
                *a
            } else {
                let function = FunctionId::new(next_function);
                next_function += 1;
                let entry = allocate()?;
                let resume = allocate()?;
                let a = Accessor {
                    function,
                    entry,
                    resume,
                    region: r.region,
                    owner,
                    cells,
                    width: r.width,
                    exchange: r.mode == 2,
                };
                accessors.push(a);
                functions.push(
                    FunctionDescriptor::new_aggregates(
                        function,
                        (0..4)
                            .map(|i| ParameterLocation::Cell(FrameSlot::new(i)))
                            .collect(),
                        4,
                        if owner.is_none()
                            && (local_return || nibble_transfer && (!dedicated || shared_transport))
                        {
                            let mut buffers = vec![crate::FrameAggregateDescriptor::new(
                                crate::FrameAggregateId::new(0),
                                if slide_request_packet && (r.width == 1 || slide_aggregate) {
                                    // Dense wire packet, including header holes,
                                    // and one zero sentinel after its last byte.
                                    let wire = if r.width == 1 {
                                        20
                                    } else {
                                        34 + r.width + if left_stack { 34 } else { 0 }
                                    };
                                    // A second dense span holds one-shot source
                                    // markers. No ordinary activation grows.
                                    (2 * wire + 3).div_ceil(17) * 16
                                } else if r.width == 1 {
                                    16
                                } else {
                                    32
                                },
                            )];
                            if r.width > 1 {
                                buffers.push(crate::FrameAggregateDescriptor::new(
                                    crate::FrameAggregateId::new(1),
                                    r.width,
                                ));
                            }
                            buffers
                        } else {
                            vec![]
                        },
                        0,
                        if dedicated && owner.is_none() {
                            ValueType::Void
                        } else {
                            ValueType::Cell
                        },
                        entry,
                    )
                    .with_name(format!(
                        "array_portal_{:?}_{}",
                        r.region,
                        c.function().index()
                    )),
                );
                // A global read marks this helper's global-context eligibility
                // for the ordinary call graph planner. These private bodies
                // are replaced by the native portal emitter, never interpreted.
                let body = if let AggregateRegion::Global(array) = r.region {
                    vec![FrameInstruction::Copy {
                        src: Address::ArrayElement {
                            array: AggregateRegion::Global(array),
                            index: 0,
                        },
                        dst: Address::AbiValue,
                    }]
                } else {
                    vec![]
                };
                continuations.push(Continuation::new(
                    entry,
                    function,
                    body,
                    Terminator::Goto { target: resume },
                ));
                continuations.push(Continuation::new(
                    resume,
                    function,
                    vec![],
                    Terminator::Return {
                        value: if dedicated && owner.is_none() {
                            None
                        } else {
                            Some(ValueOperand::Cell(Address::AbiValue))
                        },
                    },
                ));
                a
            };
            let special = dedicated && owner.is_none();
            let preserve_value = !special
                && r.output != Some(Address::AbiValue)
                && !lifetime.terminal_dead(c.id(), Address::AbiValue);
            let saved = preserve_value.then(|| {
                *saved_values.entry(c.function()).or_insert_with(|| {
                    let count = slots.get_mut(&c.function()).unwrap();
                    let address = Address::Frame(FrameSlot::new(*count));
                    *count += 1;
                    address
                })
            });
            let mut body = c.body().to_vec();
            let mut body_sources = c.body_sources().to_vec();
            let shifted = shifted_enabled
                .then(|| {
                    shifted::match_shifted_index(
                        c,
                        &r,
                        original.function(c.function()).unwrap().frame_slots(),
                        &lifetime,
                        &stable_zeros[&c.function()],
                    )
                })
                .flatten();
            if let Some(index) = shifted {
                body.pop();
                body_sources.pop();
                shifted_indices.insert(c.id(), index);
            }
            if let Some(saved) = saved {
                body.push(FrameInstruction::Copy {
                    src: Address::AbiValue,
                    dst: saved,
                });
                body_sources.push(None);
            }
            constants.insert(
                c.id(),
                [
                    None,
                    (r.high.is_none() || shifted.is_some()).then_some(0),
                    Some(r.mode),
                    r.input.is_none().then_some(0),
                ],
            );
            let resume = allocate()?;
            // Private CIR needs typed operands, while native call emission
            // writes these constant parameters directly into the callee.
            let args = [
                shifted.map_or(r.low, |index| index.source),
                r.high.unwrap_or(r.low),
                r.low,
                r.input.unwrap_or(r.low),
            ]
            .map(ValueOperand::Cell)
            .to_vec();
            continuations.push(
                Continuation::new(
                    c.id(),
                    c.function(),
                    body,
                    Terminator::Call {
                        callee: accessor.function,
                        arguments: args,
                        return_to: resume,
                    },
                )
                .with_source_spans(body_sources, c.terminator_source()),
            );
            let mut resume_body = if special {
                vec![]
            } else {
                r.output
                    .map(|dst| FrameInstruction::Copy {
                        src: Address::AbiValue,
                        dst,
                    })
                    .into_iter()
                    .collect::<Vec<_>>()
            };
            if let Some(saved) = saved {
                resume_body.push(FrameInstruction::Copy {
                    src: saved,
                    dst: Address::AbiValue,
                });
            }
            if special {
                dedicated_requests.insert(c.id(), c.terminator().clone());
                dedicated_resumes.insert(
                    resume,
                    DedicatedResume {
                        id: resume,
                        caller: c.function(),
                        region: r.region,
                        accessor: accessor.function,
                        request: c.id(),
                        output: r.output,
                        aggregate_output: r.aggregate_output,
                    },
                );
            }
            continuations.push(
                Continuation::new(
                    resume,
                    c.function(),
                    resume_body,
                    Terminator::Goto {
                        target: r.return_to,
                    },
                )
                .with_source_spans(vec![], c.terminator_source()),
            );
        }
        for f in &mut functions {
            if let Some(&n) = slots.get(&f.id()) {
                *f = f.clone().with_frame_slots(n);
            }
        }
        let program = ContinuationProgram::new_with_globals(
            original.main(),
            original.globals().to_vec(),
            functions,
            continuations,
        )
        .expect("backend private portal calls must be valid")
        .with_source_files(original.source_files().to_vec());
        let iterative_aggregate = iterative_aggregate && accessors.iter().any(|a| a.width > 1);
        Ok(Self {
            dedicated,
            shared_transport,
            local_return,
            fused_response,
            bidirectional,
            iterative_aggregate,
            slide_aggregate,
            slide_page_transport: slide_aggregate
                && std::env::var("BFC_EVAL_ARRAY_PAGE_SLIDE").as_deref() != Ok("0"),
            slide_request_packet,
            dedicated_resumes,
            dedicated_requests,
            program,
            accessors,
            legacy_locals,
            constants,
            shifted_indices,
        })
    }
}

impl AbiEmitter<'_> {
    /// Ordinary dispatch polls only these data cells before entering resume.
    /// Retained callee leaves must not impersonate a pending portal request.
    pub(super) fn array_idle_guard_offsets(&self) -> [isize; 2] {
        let bias = self.array_workspace_bias();
        [bias + PENDING, bias + local::LOCAL_PENDING]
    }

    pub(super) fn array_ingress_offset(&self) -> isize {
        -(((if self.config.left_stack() { 3 } else { 1 }) * self.config.stride()) as isize)
    }

    pub(super) fn array_workspace_bias(&self) -> isize {
        if self.config.left_stack() {
            -4 * self.config.stride() as isize
        } else {
            0
        }
    }

    pub(super) fn leave_array_root(&mut self) {
        if self.config.left_stack() {
            self.migrate_context(-self.array_workspace_bias());
            self.set(0, 1);
        }
    }

    fn array_portal_base(&self, a: Accessor) -> Result<Location, AbiCodegenError> {
        Ok(match a.region {
            AggregateRegion::Global(g) => {
                Location::Global(self.static_layout.aggregate_base_head(g)?)
            }
            AggregateRegion::Frame(_) => {
                unreachable!("local portals use transient helper workspace")
            }
            AggregateRegion::Outbox => unreachable!(),
        })
    }

    pub(super) fn emit_array_portal_enter(&mut self, a: Accessor) -> Result<(), AbiCodegenError> {
        if self.array_portal.unwrap().dedicated
            && a.owner.is_none()
            && !self.shared_dedicated_array_transport(a)
        {
            return self.emit_dedicated_array_enter(a);
        }
        self.fixed_context = self
            .fixed
            .and_then(|p| p.contexts.get(&a.function))
            .copied();
        self.navigation_origin = NavigationOrigin::Frontier;
        if a.owner.is_some() {
            return self.array_local_enter(a);
        }
        let root = self.array_portal_base(a)?;
        let shared = self.shared_array_portal_requests(a.function)?;
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.enter",
            "array-local request",
            |e| {
                let params = std::array::from_fn::<_, 4, _>(|i| {
                    e.layout(a.function)
                        .unwrap()
                        .frame
                        .frame_offset(FrameSlot::new(i))
                });
                let digits = e.nibble_transfer;
                if !e.stage_array_slide_packet(a, root, shared.as_deref())? {
                    if let Some(requests) = &shared {
                        let Location::Global(root) = root else {
                            unreachable!()
                        };
                        e.emit_shared_array_portal_request(a, requests, root)?;
                    } else {
                        for (i, dst) in [(0, LOW), (1, HIGH)] {
                            if digits {
                                continue; // Caller supplied native bits in the helper argument.
                            }
                            let target = match root {
                                Location::Global(p) => Location::Global(p + dst as usize),
                                Location::Relative(p) => Location::Relative(p + dst),
                            };
                            e.move_location_to_zero(Location::Relative(params[i]), target);
                        }
                        for (i, dst) in [(2, MODE), (3, RESTORE)] {
                            let target = match root {
                                Location::Global(p) => Location::Global(p + dst as usize),
                                Location::Relative(p) => Location::Relative(p + dst),
                            };
                            if i == 3
                                && e.nibble_transfer
                                && e.fixed_context.is_none()
                                && let Location::Global(p) = target
                            {
                                e.relative_to_global_nibbles(
                                    params[i],
                                    p,
                                    false,
                                    "abi.portal.scalar.input",
                                )?;
                            } else {
                                e.move_location_to_zero(Location::Relative(params[i]), target);
                            }
                        }
                    }
                    if digits {
                        let Location::Global(root) = root else {
                            unreachable!()
                        };
                        e.emit_array_portal_helper_bits(a, root)?;
                    }
                    e.stage_array_aggregate_request(a)?;
                }
                if !e.array_bidirectional_transport() {
                    match root {
                        Location::Global(p) => e.emit_context_to_global(p, 0),
                        Location::Relative(p) => e.migrate_context(p),
                    }
                }
                e.fixed_context = None;
                e.move_to(0);
                e.adjust(1);
                if e.local_shared_array_transport(a) {
                    e.set_array_local_return(a);
                } else {
                    e.set_bit_code_to_zero(Location::Relative(0), a.resume);
                }
                e.set(PENDING, 1);
                e.move_to(0);
                e.leave_array_root();
                Ok(())
            },
        )
    }

    pub(super) fn emit_array_portal_resume(&mut self, a: Accessor) -> Result<(), AbiCodegenError> {
        if a.owner.is_some() {
            return self.array_local_resume(a);
        }
        if self.shared_dedicated_array_transport(a) {
            return self.emit_shared_dedicated_array_return(a);
        }
        let context = self
            .fixed
            .and_then(|p| p.contexts.get(&a.function))
            .copied();
        self.navigation_origin = NavigationOrigin::Frontier;
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.resume",
            "array-local return",
            |e| {
                let root = e.array_portal_base(a)?;
                // The global root PC and its head were consumed by dispatch.
                e.fixed_context = context;
                // Land directly in the ordinary outgoing lane. Staging through
                // a fifth helper local would only move this same byte again.
                let dst = e.layout(a.function)?.frame.scalar_result_offset();
                match root {
                    Location::Relative(p) => {
                        e.move_value(VALUE, dst - p);
                        e.migrate_context(-p);
                    }
                    Location::Global(p) => {
                        // Generic destructive transport uses ordinary navigation
                        // and its two-nibble option, with the normal callee origin.
                        e.emit_global_to_context(p, 0);
                        if e.nibble_transfer && context.is_none() {
                            e.move_global_to_relative_nibbles(p + VALUE as usize, dst, None);
                        } else {
                            e.move_location_to_zero(
                                Location::Global(p + VALUE as usize),
                                Location::Relative(dst),
                            );
                        }
                    }
                }
                e.move_to(0);
                e.emit_return(a.function, Some(ValueOperand::Cell(Address::AbiValue)))
            },
        )
    }

    fn array_portal_max_cells(&self, digits: bool) -> Option<usize> {
        self.array_portal?
            .accessors
            .iter()
            .filter(|a| a.owner.is_none())
            .filter(|a| {
                (self.nibble_transfer && matches!(a.region, AggregateRegion::Global(_))) == digits
            })
            .map(|a| a.cells)
            .max()
    }

    fn array_portal_width_cells(&self, width: usize) -> usize {
        self.array_portal
            .unwrap()
            .accessors
            .iter()
            .filter(|a| a.owner.is_none() && a.width == width)
            .map(|a| a.cells)
            .max()
            .unwrap()
    }

    fn array_portal_global_exchange(&self, width: usize) -> bool {
        // One resolver serves every global array. An exchange in any of its
        // accessors keeps the operation available for the whole shared kernel.
        self.array_portal
            .unwrap()
            .accessors
            .iter()
            .any(|a| a.owner.is_none() && a.width == width && a.exchange)
    }

    pub(super) fn emit_array_portal_kernel(&mut self) -> Result<(), AbiCodegenError> {
        if !self.config.left_stack() || self.array_portal.is_none_or(|p| p.accessors.is_empty()) {
            return self.emit_array_portal_kernel_inner();
        }
        self.migrate_context(self.array_workspace_bias());
        // A sliding join distinguishes a handled global request (whose
        // resolver may migrate to a saved PC) from an ordinary/local origin.
        let stride = self.config.stride() as isize;
        self.set(-stride, 1);
        self.emit_array_portal_kernel_inner()?;
        self.move_to(-stride);
        let no_global = self.capture_infallible(|e| {
            e.clear_current();
            e.move_to(3 * stride);
        });
        self.emit_loop(no_global);
        self.push_move(stride);
        self.position = 0;
        Ok(())
    }

    fn emit_array_portal_kernel_inner(&mut self) -> Result<(), AbiCodegenError> {
        let incoming_bits = self.nibble_transfer;
        if self.array_portal_max_cells(incoming_bits).is_none() {
            return self.emit_array_local_kernel();
        }
        // All global accessors use the same compile-time-selected input format;
        // locals have their own transient kernel below. No runtime format switch.
        self.fixed_context = None;
        self.navigation_origin = NavigationOrigin::Frontier;
        self.move_to(PENDING);
        let body = self.capture(|e| {
            e.adjust(255);
            if e.config.left_stack() {
                e.clear(-(e.config.stride() as isize));
                e.clear(-e.array_workspace_bias());
            }
            e.move_to(0);
            e.emit_array_local_outward()?;
            e.emit_array_aggregate_resolvers(incoming_bits)?;
            e.emit_array_local_returns()?;
            e.move_to(PENDING);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        self.emit_array_local_kernel()
    }

    fn emit_array_portal_resolver(
        &mut self,
        digits: bool,
        width: usize,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            if digits {
                "abi.portal.scalar.bits.nibbles"
            } else {
                "abi.portal.scalar.bits.bytes"
            },
            if digits {
                "caller bits to retained bit index"
            } else {
                "byte index countdown"
            },
            |e| {
                if digits {
                    e.array_portal_bits(width)
                } else {
                    e.array_portal_bytes(width)
                }
            },
        )
    }

    fn array_portal_operation_flags(
        &mut self,
        allow_exchange: bool,
    ) -> Result<(), AbiCodegenError> {
        // All operation flags are zero here. Carry MODE alone until after
        // page selection, then decode once outside the duplicated leaves.
        self.move_to(READ);
        self.adjust(1);
        self.move_to(MODE);
        let nonread = self.capture_infallible(|e| {
            e.adjust(255);
            e.move_to(READ);
            e.adjust(255);
            e.move_to(WRITE);
            e.adjust(1);
            if allow_exchange {
                e.move_to(MODE);
                let exchange = e.capture_infallible(|e| {
                    e.adjust(255);
                    e.move_to(WRITE);
                    e.adjust(255);
                    e.move_to(EXCHANGE);
                    e.adjust(1);
                    e.move_to(MODE);
                });
                e.emit_loop(exchange);
            }
            e.move_to(MODE);
        });
        self.emit_loop(nonread);
        self.move_to(0);
        Ok(())
    }

    fn array_portal_payload(
        &mut self,
        index: usize,
        allow_exchange: bool,
        width: usize,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            "abi.portal.detail.payload",
            "selected payload operation",
            |e| e.array_portal_payload_inner(index, allow_exchange, width),
        )
    }

    fn array_portal_payload_inner(
        &mut self,
        index: usize,
        allow_exchange: bool,
        width: usize,
    ) -> Result<(), AbiCodegenError> {
        if width > 1 {
            return self.array_aggregate_payload(index, width);
        }
        let target = aggregate_element_physical_offset(index, self.config)? as isize;
        // Exactly one flag is 1. Each destructive if consumes its flag; all
        // operation lanes are zero before page return and the next request.
        self.emit_consuming_case(READ, |e| {
            e.move_to(target);
            let read = e.capture_infallible(|e| {
                e.adjust(255);
                e.move_to(VALUE);
                e.adjust(1);
                e.move_to(RESTORE);
                e.adjust(1);
                e.move_to(target);
            });
            e.emit_loop(read);
            Ok(())
        })?;
        self.emit_consuming_case(WRITE, |e| {
            e.clear(target);
            Ok(())
        })?;
        if allow_exchange {
            self.emit_consuming_case(EXCHANGE, |e| {
                // VALUE was drained by the previous array-return entry.
                e.move_static_value(target, VALUE, 1);
                Ok(())
            })?;
        }
        // Every selected operation leaves target zero: read/exchange consume
        // it, write clears it. No second destination clear is necessary.
        self.move_static_value(RESTORE, target, 1);
        self.move_to(0);
        Ok(())
    }
}
