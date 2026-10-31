//! Hidden continuation IDs and routing plans for dynamic aggregate access.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum PortalAccessKind {
    Load,
    Store,
    Exchange,
    /// Shared bit-PC resolver; PcHigh carries 0=read, 1=write, 2=exchange.
    Runtime {
        exchange: bool,
    },
}

impl PortalAccessKind {
    pub(super) const fn returns_value(self) -> bool {
        matches!(self, Self::Load | Self::Exchange | Self::Runtime { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PortalOffset {
    Byte(Address),
    Word(LogicalOffset),
}

#[derive(Debug, Clone, Copy)]
pub(super) enum PortalOperation {
    Load {
        destination: ValueOperand,
    },
    Store {
        source: ValueOperand,
    },
    Exchange {
        source: Address,
        destination: Address,
    },
}

impl PortalOperation {
    pub(super) const fn kind(self) -> PortalAccessKind {
        match self {
            Self::Load { .. } => PortalAccessKind::Load,
            Self::Store { .. } => PortalAccessKind::Store,
            Self::Exchange { .. } => PortalAccessKind::Exchange,
        }
    }

    pub(super) const fn source(self) -> Option<ValueOperand> {
        match self {
            Self::Load { .. } => None,
            Self::Store { source } => Some(source),
            Self::Exchange { source, .. } => Some(ValueOperand::Cell(source)),
        }
    }

    pub(super) const fn destination(self) -> Option<ValueOperand> {
        match self {
            Self::Load { destination } => Some(destination),
            Self::Store { .. } => None,
            Self::Exchange { destination, .. } => Some(ValueOperand::Cell(destination)),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PortalAccessor {
    pub(super) id: ContinuationId,
    pub(super) kind: PortalAccessKind,
    /// Return to the caller using its retained site PC, after a local global selector.
    pub(super) frame_return: bool,
    /// Bit dispatch occurs at the caller frontier before visiting this known portal.
    pub(super) bit_context: Option<(AggregateRegion, FunctionId)>,
    /// Fixed caller whose reserved temporary context runs this accessor.
    pub(super) bit_origin: Option<FunctionId>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PortalSite {
    /// Original terminator whose resume liveness covers every hidden leaf.
    pub(super) origin: ContinuationId,
    pub(super) resume: ContinuationId,
    pub(super) accessor: ContinuationId,
    pub(super) function: FunctionId,
    pub(super) region: AggregateRegion,
    pub(super) offset: PortalOffset,
    pub(super) operation: PortalOperation,
    pub(super) leaf: usize,
    pub(super) cells: usize,
    pub(super) return_to: ContinuationId,
    pub(super) next_resume: Option<ContinuationId>,
    pub(super) router: Option<ContinuationId>,
    /// Dynamic global callers use the accessor's local selector return path.
    /// Fixed callers use a generic accessor followed by a shared fixed return.
    pub(super) frame_return: bool,
    /// Return transport is shared by this fixed function/global/kind pair.
    pub(super) shared_fixed: bool,
    /// Repeated leaf requests also share their outward transport.
    pub(super) shared_request: bool,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FixedPortalOrigin {
    pub(super) function: FunctionId,
    pub(super) return_id: ContinuationId,
    pub(super) shared_request: bool,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct GlobalPortalRouter {
    pub(super) id: ContinuationId,
    pub(super) global: GlobalId,
    pub(super) kind: PortalAccessKind,
    /// Dynamic callers use a compact global selector when capacity permits.
    /// None denotes a fixed origin or the generic seven-byte fallback.
    pub(super) return_selector: Option<u8>,
    pub(super) fixed: Option<FixedPortalOrigin>,
}

#[derive(Debug)]
pub(super) struct PortalPlan {
    pub(super) accessors: Vec<PortalAccessor>,
    pub(super) sites: HashMap<ContinuationId, PortalSite>,
    pub(super) ordered_sites: Vec<PortalSite>,
    pub(super) routers: Vec<GlobalPortalRouter>,
    pub(super) return_globals: Vec<GlobalId>,
    pub(super) frame_returns: bool,
}

impl PortalPlan {
    pub(super) fn empty() -> Self {
        Self {
            accessors: vec![],
            sites: HashMap::new(),
            ordered_sites: vec![],
            routers: vec![],
            return_globals: vec![],
            frame_returns: false,
        }
    }
    pub(super) fn specialize_bit_accessors(
        &mut self,
        program: &ContinuationProgram,
        fixed_functions: &HashSet<FunctionId>,
    ) -> Result<(), AbiCodegenError> {
        let mut used = program
            .continuations()
            .iter()
            .map(|c| c.id().get())
            .chain(self.ordered_sites.iter().map(|s| s.resume.get()))
            .collect::<HashSet<_>>();
        let mut entries = HashMap::new();
        let mut accessors = Vec::new();
        for site in &mut self.ordered_sites {
            let origin = fixed_functions
                .contains(&site.function)
                .then_some(site.function);
            let function = if origin.is_none() && matches!(site.region, AggregateRegion::Global(_))
            {
                program.main()
            } else {
                site.function
            };
            let key = (site.region, function, site.operation.kind(), origin);
            let id = if let Some(&id) = entries.get(&key) {
                id
            } else {
                let id = allocate_hidden_id(&mut used)?;
                entries.insert(key, id);
                accessors.push(PortalAccessor {
                    id,
                    kind: site.operation.kind(),
                    frame_return: false,
                    bit_context: Some((site.region, function)),
                    bit_origin: origin,
                });
                id
            };
            site.accessor = id;
            site.router = None;
            site.frame_return = false;
        }
        self.sites = self
            .ordered_sites
            .iter()
            .filter(|s| s.leaf == 0)
            .map(|s| (s.origin, *s))
            .collect();
        self.accessors = accessors;
        self.routers.clear();
        self.return_globals.clear();
        self.frame_returns = false;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn new(program: &ContinuationProgram) -> Result<Self, AbiCodegenError> {
        Self::with_frame_returns(program, false)
    }

    pub(super) fn with_frame_returns(
        program: &ContinuationProgram,
        frame_returns: bool,
    ) -> Result<Self, AbiCodegenError> {
        Self::with_fixed_contexts(program, frame_returns, &HashSet::new())
    }

    pub(super) fn with_fixed_contexts(
        program: &ContinuationProgram,
        frame_returns: bool,
        fixed_functions: &HashSet<FunctionId>,
    ) -> Result<Self, AbiCodegenError> {
        // One-byte private return selector; preserve the generic protocol for
        // unusually many globals rather than truncating the selector.
        let globals = program
            .continuations()
            .iter()
            .filter_map(|c| match c.terminator() {
                Terminator::ArrayLoad {
                    array: AggregateRegion::Global(g),
                    ..
                }
                | Terminator::ArrayStore {
                    array: AggregateRegion::Global(g),
                    ..
                }
                | Terminator::AggregateLoad {
                    source: AggregateRegion::Global(g),
                    ..
                }
                | Terminator::AggregateStore {
                    destination: AggregateRegion::Global(g),
                    ..
                }
                | Terminator::AggregateExchange {
                    region: AggregateRegion::Global(g),
                    ..
                } => Some(*g),
                _ => None,
            })
            .collect::<HashSet<_>>();
        let frame_returns = frame_returns && globals.len() <= 256;
        let mut fixed_counts = HashMap::<(FunctionId, GlobalId, PortalAccessKind), usize>::new();
        for c in program.continuations() {
            if !fixed_functions.contains(&c.function()) {
                continue;
            }
            let (global, kind, cells) = match *c.terminator() {
                Terminator::ArrayLoad {
                    array: AggregateRegion::Global(g),
                    ..
                } => (g, PortalAccessKind::Load, 1),
                Terminator::ArrayStore {
                    array: AggregateRegion::Global(g),
                    ..
                } => (g, PortalAccessKind::Store, 1),
                Terminator::AggregateLoad {
                    source: AggregateRegion::Global(g),
                    cells,
                    ..
                } => (g, PortalAccessKind::Load, cells),
                Terminator::AggregateStore {
                    destination: AggregateRegion::Global(g),
                    cells,
                    ..
                } => (g, PortalAccessKind::Store, cells),
                Terminator::AggregateExchange {
                    region: AggregateRegion::Global(g),
                    ..
                } => (g, PortalAccessKind::Exchange, 1),
                _ => continue,
            };
            let count = fixed_counts
                .entry((c.function(), global, kind))
                .or_default();
            *count = count.saturating_add(cells);
        }
        let mut used = program
            .continuations()
            .iter()
            .map(|continuation| continuation.id().get())
            .collect::<HashSet<_>>();
        let mut accessors = Vec::new();
        let mut accessor_ids = HashMap::new();
        let mut sites = HashMap::new();
        let mut ordered_sites = Vec::new();
        let mut routers = Vec::new();
        let mut router_ids = HashMap::new();
        let mut return_globals = Vec::new();
        for continuation in program.continuations() {
            let (region, offset, operation, cells, return_to) = match *continuation.terminator() {
                Terminator::ArrayLoad {
                    array,
                    index,
                    destination,
                    return_to,
                } => (
                    array,
                    PortalOffset::Byte(index),
                    PortalOperation::Load {
                        destination: ValueOperand::Cell(destination),
                    },
                    1,
                    return_to,
                ),
                Terminator::ArrayStore {
                    array,
                    index,
                    value,
                    return_to,
                } => (
                    array,
                    PortalOffset::Byte(index),
                    PortalOperation::Store {
                        source: ValueOperand::Cell(value),
                    },
                    1,
                    return_to,
                ),
                Terminator::AggregateLoad {
                    source,
                    offset,
                    destination,
                    cells,
                    return_to,
                } => (
                    source,
                    PortalOffset::Word(offset),
                    PortalOperation::Load { destination },
                    cells,
                    return_to,
                ),
                Terminator::AggregateStore {
                    destination,
                    offset,
                    source,
                    cells,
                    return_to,
                } => (
                    destination,
                    PortalOffset::Word(offset),
                    PortalOperation::Store { source },
                    cells,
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
                    PortalOffset::Word(offset),
                    PortalOperation::Exchange {
                        source,
                        destination,
                    },
                    1,
                    return_to,
                ),
                _ => continue,
            };
            let frame_return = frame_returns
                && matches!(region, AggregateRegion::Global(_))
                && !fixed_functions.contains(&continuation.function());
            let shared_fixed = matches!(region, AggregateRegion::Global(_))
                && fixed_functions.contains(&continuation.function());
            // An extra request dispatch is worthwhile only when its long
            // transport template can replace multiple emitted leaf requests.
            let shared_request = shared_fixed
                && matches!(region, AggregateRegion::Global(global)
                    if fixed_counts[&(continuation.function(), global, operation.kind())] >= 2);
            let router = match region {
                AggregateRegion::Global(global) => {
                    let fixed_function = shared_fixed.then_some(continuation.function());
                    let key = (
                        global,
                        (frame_return || shared_fixed).then_some(operation.kind()),
                        fixed_function,
                    );
                    Some(if let Some(id) = router_ids.get(&key).copied() {
                        id
                    } else {
                        let id = allocate_hidden_id(&mut used)?;
                        router_ids.insert(key, id);
                        let fixed = if let Some(function) = fixed_function {
                            Some(FixedPortalOrigin {
                                function,
                                return_id: if shared_request {
                                    allocate_hidden_id(&mut used)?
                                } else {
                                    id
                                },
                                shared_request,
                            })
                        } else {
                            None
                        };
                        let return_selector = if frame_return {
                            let index = return_globals
                                .iter()
                                .position(|g| *g == global)
                                .unwrap_or_else(|| {
                                    return_globals.push(global);
                                    return_globals.len() - 1
                                });
                            Some(index as u8)
                        } else {
                            None
                        };
                        routers.push(GlobalPortalRouter {
                            id,
                            global,
                            kind: operation.kind(),
                            return_selector,
                            fixed,
                        });
                        id
                    })
                }
                AggregateRegion::Frame(_) | AggregateRegion::Outbox => None,
            };
            let key = (operation.kind(), frame_return);
            let accessor = if let Some(accessor) = accessor_ids.get(&key).copied() {
                accessor
            } else {
                let id = allocate_hidden_id(&mut used)?;
                accessor_ids.insert(key, id);
                accessors.push(PortalAccessor {
                    id,
                    kind: key.0,
                    frame_return,
                    bit_context: None,
                    bit_origin: None,
                });
                id
            };
            let resumes = (0..cells)
                .map(|_| allocate_hidden_id(&mut used))
                .collect::<Result<Vec<_>, _>>()?;
            let first_site = ordered_sites.len();
            for (leaf, &resume) in resumes.iter().enumerate() {
                let site = PortalSite {
                    origin: continuation.id(),
                    resume,
                    accessor,
                    function: continuation.function(),
                    region,
                    offset,
                    operation,
                    leaf,
                    cells,
                    return_to,
                    next_resume: resumes.get(leaf + 1).copied(),
                    router,
                    frame_return,
                    shared_fixed,
                    shared_request,
                };
                ordered_sites.push(site);
            }
            sites.insert(
                continuation.id(),
                *ordered_sites
                    .get(first_site)
                    .expect("validated portal access contains at least one cell"),
            );
        }

        Ok(Self {
            accessors,
            sites,
            ordered_sites,
            routers,
            return_globals,
            frame_returns,
        })
    }
}

pub(super) fn allocate_hidden_id(
    used: &mut HashSet<u16>,
) -> Result<ContinuationId, AbiCodegenError> {
    for value in 1..=u16::MAX {
        if used.insert(value) {
            return Ok(ContinuationId::new(value).expect("nonzero continuation ID"));
        }
    }
    Err(AbiCodegenError::ContinuationIdsExhausted)
}
