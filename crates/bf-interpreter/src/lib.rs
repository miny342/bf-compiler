//! Interpreter for the Brainfuck dialect specified in the workspace's
//! `SPEC.md`.

use std::error::Error as StdError;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub use bf_profiling::{ProfileMap, ProfileSiteId};

mod compare_loop;
#[cfg(test)]
mod optimization_bypass_tests;
mod remote_transfer;
#[cfg(test)]
mod rle_execution_tests;

/// Number of cells in the standard tape.
pub const TAPE_LEN: usize = 30_000;

/// Execution measurements useful for comparing generated Brainfuck programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunStats {
    /// Exact dynamic count of individual BF commands, including jumps.
    /// Each `+`, `-`, `<`, and `>` counts separately, including decoded runs.
    /// Optimized execution retains the count of the unoptimized program.
    pub executed_instructions: u64,
    /// Exact instructions executed by a target that groups adjacent,
    /// identical `+`, `-`, `<`, and `>` instructions into one operation.
    /// This count is retained even when RLE execution is disabled.
    pub executed_rle_instructions: u64,
    /// Largest tape index reached by the data pointer.
    pub max_pointer: usize,
    /// Work handled by the optimized interpreter rather than the raw BF VM.
    pub optimization: OptimizationRunStats,
}

/// Dynamic counters for the native operations selected by the interpreter.
///
/// These counters are diagnostic only. `RunStats::executed_instructions` and
/// `RunStats::executed_rle_instructions` retain the exact counts of the
/// unoptimized bytecode execution.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OptimizationRunStats {
    /// Scan-bearing transfer loops executed as one native operation.
    pub remote_transfer_loops: u64,
    pub remote_transfer_iterations: u64,
    /// Candidates whose runtime safety checks required normal BF execution.
    pub remote_transfer_fallbacks: u64,
    /// Scalar or fused operations dispatched by Rust.
    pub executed_native_operations: u64,
    /// Coalesced `+`, `-`, `<`, or `>` runs executed.
    pub rle_operations: u64,
    /// Native clear loops executed, including loops skipped for an initial 0.
    pub clear_loops: u64,
    /// Native scanning loops executed.
    pub scan_loops: u64,
    /// Pointer advances performed by native scanning loops.
    pub scan_steps: u64,
    /// Native linear-transfer loops executed.
    pub transfer_loops: u64,
    /// Source-cell units transferred by native linear-transfer loops.
    pub transfer_iterations: u64,
}

/// Binary output and measurements from one interpreter run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunResult {
    pub output: Vec<u8>,
    pub stats: RunStats,
    /// Internal phase timings when requested through [`RunOptions`].
    pub timings: Option<Timings>,
    /// Site attribution collected when a profile map was supplied.
    pub profile: Option<ProfileResult>,
}

/// Options for the configurable interpreter entry point.
#[derive(Clone)]
pub struct RunOptions {
    /// Disable RLE execution and every optimization built on it.
    /// Compressed BF is still decoded, but each command executes separately.
    pub disable_rle: bool,
    /// Disable clear loops and the old comparison idiom that includes a clear.
    pub disable_clear: bool,
    /// Disable scan loops and RemoteTransfer recognition.
    pub disable_scan: bool,
    /// Disable linear transfers and RemoteTransfer recognition.
    pub disable_transfer: bool,
    /// Disable folding of nested countdown prefixes.
    pub disable_countdown: bool,
    /// Disable only RemoteTransfer recognition, for differential evaluation.
    pub disable_remote_transfer: bool,
    /// Disable both comparison-loop idioms, leaving generic optimizations enabled.
    pub disable_compare: bool,
    /// Grow the tape rightward when necessary (default). False selects 30,000 cells.
    pub unbounded_tape: bool,
    pub collect_stats: bool,
    pub collect_timings: bool,
    pub profile: Option<ProfileOptions>,
    pub progress: Option<ProgressOptions>,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            disable_rle: false,
            disable_clear: false,
            disable_scan: false,
            disable_transfer: false,
            disable_countdown: false,
            disable_remote_transfer: false,
            disable_compare: false,
            unbounded_tape: true,
            collect_stats: false,
            collect_timings: false,
            profile: None,
            progress: None,
        }
    }
}

impl fmt::Debug for RunOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RunOptions")
            .field("disable_rle", &self.disable_rle)
            .field("disable_clear", &self.disable_clear)
            .field("disable_scan", &self.disable_scan)
            .field("disable_transfer", &self.disable_transfer)
            .field("disable_countdown", &self.disable_countdown)
            .field("disable_remote_transfer", &self.disable_remote_transfer)
            .field("disable_compare", &self.disable_compare)
            .field("unbounded_tape", &self.unbounded_tape)
            .field("collect_stats", &self.collect_stats)
            .field("collect_timings", &self.collect_timings)
            .field("profile", &self.profile)
            .field("progress", &self.progress.as_ref().map(|_| "enabled"))
            .finish()
    }
}

/// Effective switches after applying the prerequisites of each optimization.
#[derive(Debug, Clone, Copy)]
struct Optimizations {
    rle: bool,
    clear: bool,
    scan: bool,
    transfer: bool,
    countdown: bool,
    remote_transfer: bool,
    compare: bool,
    compare_slide: bool,
}

impl From<&RunOptions> for Optimizations {
    fn from(options: &RunOptions) -> Self {
        let rle = !options.disable_rle;
        let clear = rle && !options.disable_clear;
        let scan = rle && !options.disable_scan;
        let transfer = rle && !options.disable_transfer;
        Self {
            rle,
            clear,
            scan,
            transfer,
            countdown: rle && !options.disable_countdown,
            remote_transfer: scan && transfer && !options.disable_remote_transfer,
            compare: clear && !options.disable_compare,
            compare_slide: rle && !options.disable_compare,
        }
    }
}

/// Low-frequency execution snapshots without enabling full profiling counters.
#[derive(Clone)]
pub struct ProgressOptions {
    /// Emit periodic snapshots when set. Interrupt snapshots are independent.
    pub interval: Option<Duration>,
    /// Polled in batches by the VM; should remain very cheap.
    pub interrupted: fn() -> bool,
    /// Called from the execution thread, never from the signal handler.
    pub callback: Arc<dyn Fn(&ProgressSnapshot) + Send + Sync>,
}

/// One point-in-time view of a running VM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressSnapshot {
    pub interrupted: bool,
    pub elapsed: Duration,
    pub current_site: Option<ProfileSiteId>,
    pub input_bytes: usize,
    pub output_bytes: usize,
    pub pointer: usize,
    pub stats: RunStats,
    pub hot_sites: Vec<ProgressSiteSnapshot>,
}

/// Per-site data retained in a progress snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgressSiteSnapshot {
    pub site: ProfileSiteId,
    pub counters: SiteCounters,
    pub samples: u64,
}

#[derive(Debug, Clone)]
pub struct ProfileOptions {
    pub map: ProfileMap,
    pub mode: ProfileMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileMode {
    Counters,
    Sample { interval: Duration },
    Exact,
}

/// Durations measured inside the interpreter library.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timings {
    pub parse: Duration,
    pub fast_ir_build: Duration,
    pub execute: Duration,
}

/// Dynamic counters attributed to one profile site.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SiteCounters {
    pub remote_transfer_loops: u64,
    pub remote_transfer_iterations: u64,
    pub remote_transfer_fallbacks: u64,
    pub fast_operations: u64,
    pub raw_bf_instructions: u64,
    pub rle_instructions: u64,
    pub loop_entries: u64,
    pub loop_iterations: u64,
    pub rle_operations: u64,
    pub clear_loops: u64,
    pub scan_loops: u64,
    pub scan_steps: u64,
    pub transfer_loops: u64,
    pub transfer_iterations: u64,
    pub input_operations: u64,
    pub output_operations: u64,
    pub pointer_distance: u64,
    pub maximum_pointer_observed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteProfile {
    pub site: ProfileSiteId,
    pub counters: SiteCounters,
    pub samples: u64,
    pub exclusive_time: Duration,
    pub profile_block_executions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileResult {
    pub sites: Vec<SiteProfile>,
    pub total_samples: u64,
    pub sampling_interval: Option<Duration>,
    pub clock_reads: u64,
    pub profile_block_executions: u64,
    pub measured_execute_time: Duration,
    pub mixed_provenance_native_operations: u64,
}

/// An error encountered while parsing or running a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    InvalidEncoding(String),
    UnmatchedOpeningBracket { offset: usize },
    UnmatchedClosingBracket { offset: usize },
    TapeUnderflow { instruction_offset: usize },
    TapeOverflow { instruction_offset: usize },
    ProfileArtifact(String),
    Interrupted,
    InvalidUtf8Output,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEncoding(message) => write!(f, "invalid BF encoding: {message}"),
            Self::UnmatchedOpeningBracket { offset } => {
                write!(f, "unmatched '[' at byte offset {offset}")
            }
            Self::UnmatchedClosingBracket { offset } => {
                write!(f, "unmatched ']' at byte offset {offset}")
            }
            Self::TapeUnderflow { instruction_offset } => write!(
                f,
                "data pointer moved left of the tape at byte offset {instruction_offset}"
            ),
            Self::TapeOverflow { instruction_offset } => write!(
                f,
                "data pointer moved right of the tape at byte offset {instruction_offset}"
            ),
            Self::ProfileArtifact(message) => write!(f, "profile artifact error: {message}"),
            Self::Interrupted => write!(f, "interrupted"),
            Self::InvalidUtf8Output => write!(f, "program output is not valid UTF-8"),
        }
    }
}

impl StdError for Error {}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Right,
    Left,
    Increment,
    Decrement,
    Output,
    Input,
    UnmatchedOpening,
    JumpIfZero(usize),
    JumpIfNonZero(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RleOp {
    Right,
    Left,
    Increment,
    Decrement,
}

#[cfg(test)]
impl Op {
    const fn rle_op(self) -> Option<RleOp> {
        match self {
            Self::Right => Some(RleOp::Right),
            Self::Left => Some(RleOp::Left),
            Self::Increment => Some(RleOp::Increment),
            Self::Decrement => Some(RleOp::Decrement),
            Self::UnmatchedOpening
            | Self::Output
            | Self::Input
            | Self::JumpIfZero(_)
            | Self::JumpIfNonZero(_) => None,
        }
    }
}

#[cfg(test)]
#[derive(Debug, Clone, Copy)]
struct Instruction {
    op: Op,
    source_offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ResolvedProfileSite {
    id: ProfileSiteId,
    slot: u32,
}

const MIXED_PROFILE_SLOT_BIT: u32 = 1 << 31;
const PROFILE_SLOT_MASK: u32 = !MIXED_PROFILE_SLOT_BIT;

impl ResolvedProfileSite {
    const ROOT: Self = Self {
        id: ProfileSiteId(0),
        slot: 0,
    };

    const fn mixed(self) -> bool {
        self.slot & MIXED_PROFILE_SLOT_BIT != 0
    }

    const fn clean(self) -> Self {
        Self {
            id: self.id,
            slot: self.slot & PROFILE_SLOT_MASK,
        }
    }

    const fn with_mixed(self, mixed: bool) -> Self {
        Self {
            id: self.id,
            slot: self.clean().slot | if mixed { MIXED_PROFILE_SLOT_BIT } else { 0 },
        }
    }
}

/// Runs a Brainfuck program with byte-oriented input and output.
///
/// Non-instruction bytes in `source` are ignored. See the workspace's
/// `SPEC.md` for the exact dialect.
pub fn run(source: &[u8], input: &[u8]) -> Result<Vec<u8>, Error> {
    Ok(run_with_stats(source, input)?.output)
}

/// Runs a program on a tape that grows to the right when necessary.
pub fn run_unbounded(source: &[u8], input: &[u8]) -> Result<Vec<u8>, Error> {
    Ok(run_unbounded_with_stats(source, input)?.output)
}

/// Runs a Brainfuck program and returns its output and execution measurements.
pub fn run_with_stats(source: &[u8], input: &[u8]) -> Result<RunResult, Error> {
    run_with_options(
        source,
        input,
        RunOptions {
            collect_stats: true,
            ..RunOptions::default()
        },
    )
}

/// Runs a program on a tape that grows to the right when necessary.
///
/// This is also the default mode used by [`run_with_stats`]. Moving left of
/// cell zero remains an error. Use [`run_with_options`] with
/// [`RunOptions::unbounded_tape`] set to `false` for a 30,000-cell tape.
pub fn run_unbounded_with_stats(source: &[u8], input: &[u8]) -> Result<RunResult, Error> {
    run_with_options(
        source,
        input,
        RunOptions {
            unbounded_tape: true,
            collect_stats: true,
            ..RunOptions::default()
        },
    )
}

/// Runs a program with optional timings and site attribution.
pub fn run_with_options(
    source: &[u8],
    input: &[u8],
    options: RunOptions,
) -> Result<RunResult, Error> {
    if matches!(options.progress.as_ref().and_then(|progress| progress.interval), Some(interval) if interval.is_zero())
    {
        return Err(Error::ProfileArtifact(
            "progress interval must be greater than zero".into(),
        ));
    }
    if let Some(profile) = &options.profile {
        if matches!(profile.mode, ProfileMode::Sample { interval } if interval.is_zero()) {
            return Err(Error::ProfileArtifact(
                "sampling interval must be greater than zero".into(),
            ));
        }
        profile
            .map
            .validate_for_source(source)
            .map_err(|error| Error::ProfileArtifact(error.to_string()))?;
    }

    let parse_started = options.collect_timings.then(Instant::now);
    // Generated self-host programs contain very long pointer runs. Building one
    // 40-byte `Instruction` per BF byte before immediately coalescing those runs
    // multiplies a large source into tens of gigabytes. Build the fast representation
    // directly in both profiled and unprofiled modes.
    let optimized = parse_optimized_with_options(
        source,
        options.profile.as_ref().map(|profile| &profile.map),
        Optimizations::from(&options),
    )?;
    let parse_elapsed = parse_started.map_or(Duration::ZERO, |started| started.elapsed());
    let build_elapsed = Duration::ZERO;
    let execute_started = (options.collect_timings || options.profile.is_some()).then(Instant::now);
    let mut result = execute(
        &optimized,
        input,
        options.unbounded_tape,
        options.profile.as_ref(),
        options.progress.as_ref(),
    )?;
    let execute_elapsed = execute_started.map_or(Duration::ZERO, |started| started.elapsed());
    if options.collect_timings {
        result.timings = Some(Timings {
            parse: parse_elapsed,
            fast_ir_build: build_elapsed,
            execute: execute_elapsed,
        });
    }
    if let Some(profile) = &mut result.profile {
        profile.measured_execute_time = execute_elapsed;
        if profile.total_samples != 0 {
            for site in &mut profile.sites {
                site.exclusive_time =
                    execute_elapsed.mul_f64(site.samples as f64 / profile.total_samples as f64);
            }
        }
    }
    Ok(result)
}

/// String convenience wrapper around [`run`].
///
/// This returns [`Error::InvalidUtf8Output`] if the program emits bytes that
/// are not valid UTF-8. Use [`run`] when arbitrary binary output is expected.
pub fn run_str(source: &str, input: &str) -> Result<String, Error> {
    let output = run(source.as_bytes(), input.as_bytes())?;
    String::from_utf8(output).map_err(|_| Error::InvalidUtf8Output)
}

#[cfg(test)]
fn parse(source: &[u8]) -> Result<Vec<Instruction>, Error> {
    let mut instructions: Vec<Instruction> = Vec::new();
    let mut openings = Vec::new();

    for (source_offset, byte) in source.iter().copied().enumerate() {
        let op = match byte {
            b'>' => Op::Right,
            b'<' => Op::Left,
            b'+' => Op::Increment,
            b'-' => Op::Decrement,
            b'.' => Op::Output,
            b',' => Op::Input,
            b'[' => {
                openings.push(instructions.len());
                Op::UnmatchedOpening
            }
            b']' => {
                let Some(opening_index) = openings.pop() else {
                    return Err(Error::UnmatchedClosingBracket {
                        offset: source_offset,
                    });
                };
                let closing_index = instructions.len();
                instructions[opening_index].op = Op::JumpIfZero(closing_index + 1);
                Op::JumpIfNonZero(opening_index + 1)
            }
            _ => continue,
        };
        instructions.push(Instruction { op, source_offset });
    }

    if let Some(opening_index) = openings.first().copied() {
        return Err(Error::UnmatchedOpeningBracket {
            offset: instructions[opening_index].source_offset,
        });
    }

    Ok(instructions)
}

#[derive(Debug, Clone, Copy)]
struct BodyRange {
    start: u32,
    len: u32,
}

impl BodyRange {
    fn new(start: usize, len: usize) -> Self {
        Self {
            start: start
                .try_into()
                .expect("fast IR instruction count fits in u32"),
            len: len.try_into().expect("fast IR block length fits in u32"),
        }
    }

    fn slice(self, instructions: &[FastInstruction]) -> &[FastInstruction] {
        let start = self.start as usize;
        &instructions[start..start + self.len as usize]
    }
}

#[derive(Debug, Clone)]
struct FastProgram {
    instructions: Vec<FastInstruction>,
    root: BodyRange,
    optimizations: Vec<LoopOptimization>,
    // Extra execution payloads for unprofiled RLE-only runs; the tree is kept
    // for profiled execution and physical source offsets on boundary errors.
    compact_rle: Option<Vec<CompactRleInstruction>>,
}

#[derive(Debug, Clone)]
// Keep frequently dispatched payloads together without a second instruction
// lookup. Pointer source ranges are needed only by the boundary/growth fallback.
enum CompactRleInstruction {
    Move {
        amount: isize,
        raw_count: u64,
        source_index: u32,
    },
    Add {
        amount: u8,
        raw_count: u64,
    },
    Input,
    Output,
    UnmatchedOpening,
    Open {
        target: u32,
    },
    Close {
        target: u32,
    },
}

// Re-entry targets the first body instruction, preserving the tree VM's
// opening/closing counts and its per-native-operation progress poll cadence.
fn compact_rle(instructions: &[FastInstruction], root: BodyRange) -> Vec<CompactRleInstruction> {
    let mut steps = Vec::new();
    struct BlockCursor {
        instructions: std::ops::Range<usize>,
        opening: Option<usize>,
    }

    impl BlockCursor {
        fn new(body: BodyRange, opening: Option<usize>) -> Self {
            let start = body.start as usize;
            Self {
                instructions: start..start + body.len as usize,
                opening,
            }
        }
    }

    let mut pending = vec![BlockCursor::new(root, None)];
    while let Some(block) = pending.last_mut() {
        let Some(index) = block.instructions.next() else {
            let opening = block.opening;
            pending.pop();
            if let Some(opening) = opening {
                steps.push(CompactRleInstruction::Close {
                    target: (opening + 1)
                        .try_into()
                        .expect("compact RLE instruction count fits in u32"),
                });
                steps[opening] = CompactRleInstruction::Open {
                    target: steps
                        .len()
                        .try_into()
                        .expect("compact RLE instruction count fits in u32"),
                };
            }
            continue;
        };
        let step = match &instructions[index] {
            FastInstruction::Move {
                amount,
                source_offsets,
                ..
            } => CompactRleInstruction::Move {
                amount: *amount,
                raw_count: source_offsets.len() as u64,
                source_index: index
                    .try_into()
                    .expect("fast IR instruction count fits in u32"),
            },
            FastInstruction::Add {
                amount, raw_count, ..
            } => CompactRleInstruction::Add {
                amount: *amount,
                raw_count: *raw_count,
            },
            FastInstruction::Input { .. } => CompactRleInstruction::Input,
            FastInstruction::Output { .. } => CompactRleInstruction::Output,
            FastInstruction::Loop {
                body,
                optimization: None,
                ..
            } => {
                pending.push(BlockCursor::new(*body, Some(steps.len())));
                CompactRleInstruction::UnmatchedOpening
            }
            _ => unreachable!("compact RLE cannot contain optimized operations"),
        };
        steps.push(step);
    }
    steps
}

impl FastProgram {
    fn as_slice(&self) -> &[FastInstruction] {
        self.root.slice(&self.instructions)
    }

    fn optimization(&self, index: Option<u32>) -> Option<&LoopOptimization> {
        index.and_then(|index| self.optimizations.get(index as usize))
    }

    #[cfg(test)]
    fn instruction_optimization(&self, instruction: &FastInstruction) -> Option<&LoopOptimization> {
        let FastInstruction::Loop { optimization, .. } = instruction else {
            return None;
        };
        self.optimization(*optimization)
    }
}

impl std::ops::Deref for FastProgram {
    type Target = [FastInstruction];

    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

#[derive(Debug, Clone)]
enum FastInstruction {
    Unused,
    /// Compact storage for decoded commands executed one at a time, without RLE.
    RawRun {
        site: ResolvedProfileSite,
        op: RleOp,
        count: usize,
        source_offset: usize,
        starts_rle: bool,
    },
    Countdown {
        site: ResolvedProfileSite,
        chain: Box<CountdownChain>,
    },
    Move {
        site: ResolvedProfileSite,
        amount: isize,
        source_offsets: SourceOffsets,
    },
    Add {
        site: ResolvedProfileSite,
        amount: u8,
        raw_count: u64,
    },
    Input {
        site: ResolvedProfileSite,
    },
    Output {
        site: ResolvedProfileSite,
    },
    Loop {
        site: ResolvedProfileSite,
        body: BodyRange,
        optimization: Option<u32>,
    },
}

impl FastInstruction {
    const fn site(&self) -> ResolvedProfileSite {
        match self {
            Self::RawRun { site, .. }
            | Self::Countdown { site, .. }
            | Self::Move { site, .. }
            | Self::Add { site, .. }
            | Self::Input { site, .. }
            | Self::Output { site, .. }
            | Self::Loop { site, .. } => site.clean(),
            Self::Unused => ResolvedProfileSite::ROOT,
        }
    }

    const fn mixed_provenance(&self) -> bool {
        match self {
            Self::RawRun { site, .. }
            | Self::Countdown { site, .. }
            | Self::Move { site, .. }
            | Self::Add { site, .. }
            | Self::Input { site, .. }
            | Self::Output { site, .. }
            | Self::Loop { site, .. } => site.mixed(),
            Self::Unused => false,
        }
    }
}

/// Nested `[- CHILD tail]` loops, stored innermost first. Only the initial
/// decrements are folded: tails and subsequent loop conditions remain dynamic.
#[derive(Debug, Clone)]
struct CountdownChain {
    levels: Vec<CountdownLevel>,
    leaf: u32,
}

#[derive(Debug, Clone)]
struct CountdownLevel {
    tail: BodyRange,
    /// Sum of raw decrement counts from the innermost level through this level.
    decrement_prefix: u64,
}

fn fold_countdown(instruction: FastInstruction, arena: &mut [FastInstruction]) -> FastInstruction {
    let FastInstruction::Loop {
        site,
        body,
        optimization: None,
    } = &instruction
    else {
        return instruction;
    };
    let body_instructions = body.slice(arena);
    let [
        FastInstruction::Add {
            site: add_site,
            amount: 255,
            raw_count,
        },
        child,
        ..,
    ] = body_instructions
    else {
        return instruction;
    };
    if add_site.id != site.id
        || !matches!(
            child,
            FastInstruction::Loop { .. } | FastInstruction::Countdown { .. }
        )
    {
        return instruction;
    }
    let site = *site;
    let raw_count = *raw_count;
    let child_index = body.start as usize + 1;
    let can_extend = matches!(
        &arena[child_index],
        FastInstruction::Countdown {
            site: child_site,
            ..
        } if !child_site.mixed() && child_site.id == site.id
    );
    let mut chain = if can_extend {
        let FastInstruction::Countdown { chain, .. } =
            std::mem::replace(&mut arena[child_index], FastInstruction::Unused)
        else {
            unreachable!()
        };
        chain
    } else {
        Box::new(CountdownChain {
            levels: Vec::new(),
            leaf: child_index
                .try_into()
                .expect("fast IR instruction count fits in u32"),
        })
    };
    let decrement_prefix = chain
        .levels
        .last()
        .map_or(0, |level| level.decrement_prefix)
        + raw_count;
    chain.levels.push(CountdownLevel {
        tail: BodyRange::new(body.start as usize + 2, body.len as usize - 2),
        decrement_prefix,
    });
    FastInstruction::Countdown { site, chain }
}

#[derive(Debug, Clone)]
enum LoopOptimization {
    Compare,
    CompareSlide,
    RemoteTransfer,
    Clear {
        iterations_factor: u8,
        body_raw_count: u64,
        body_rle_count: u64,
    },
    Scan {
        amount: isize,
        source_offsets: SourceOffsets,
    },
    Transfer {
        source_delta: u8,
        updates: Box<[(isize, u8)]>,
        min_offset: isize,
        max_offset: isize,
        body_raw_count: u64,
        body_rle_count: u64,
        body_pointer_distance: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SourceOffsetRange {
    start: usize,
    len: usize,
}

impl SourceOffsetRange {
    const REPEATED_BIT: usize = 1usize << (usize::BITS - 1);

    fn new(start: usize, len: usize, repeated: bool) -> Self {
        assert!(len < Self::REPEATED_BIT);
        Self {
            start,
            len: len | if repeated { Self::REPEATED_BIT } else { 0 },
        }
    }

    const fn count(self) -> usize {
        self.len & !Self::REPEATED_BIT
    }

    const fn repeated(self) -> bool {
        self.len & Self::REPEATED_BIT != 0
    }
}

#[derive(Debug, Clone)]
struct SourceOffsets {
    ranges: SourceOffsetRanges,
}

#[derive(Debug, Clone)]
enum SourceOffsetRanges {
    Empty,
    Single(SourceOffsetRange),
    Many(Box<[SourceOffsetRange]>),
}

impl Default for SourceOffsets {
    fn default() -> Self {
        Self {
            ranges: SourceOffsetRanges::Empty,
        }
    }
}

impl SourceOffsets {
    fn push_contiguous(&mut self, offset: usize, count: usize) {
        let range = SourceOffsetRange::new(offset, count, false);
        match &mut self.ranges {
            SourceOffsetRanges::Empty => self.ranges = SourceOffsetRanges::Single(range),
            SourceOffsetRanges::Single(last)
                if !last.repeated() && last.start.checked_add(last.count()) == Some(offset) =>
            {
                last.len += count;
            }
            SourceOffsetRanges::Single(last) => {
                let previous = *last;
                self.ranges = SourceOffsetRanges::Many(vec![previous, range].into_boxed_slice());
            }
            SourceOffsetRanges::Many(ranges) => {
                if let Some(last) = ranges.last_mut()
                    && !last.repeated()
                    && last.start.checked_add(last.count()) == Some(offset)
                {
                    last.len += count;
                } else {
                    let previous = std::mem::replace(&mut self.ranges, SourceOffsetRanges::Empty);
                    let SourceOffsetRanges::Many(ranges) = previous else {
                        unreachable!()
                    };
                    let mut ranges = ranges.into_vec();
                    ranges.push(range);
                    self.ranges = SourceOffsetRanges::Many(ranges.into_boxed_slice());
                }
            }
        }
    }

    fn push_repeated(&mut self, offset: usize, count: usize) {
        let range = SourceOffsetRange::new(offset, count, true);
        match &mut self.ranges {
            SourceOffsetRanges::Empty => self.ranges = SourceOffsetRanges::Single(range),
            SourceOffsetRanges::Single(previous) => {
                let previous = *previous;
                self.ranges = SourceOffsetRanges::Many(vec![previous, range].into_boxed_slice());
            }
            SourceOffsetRanges::Many(_) => {
                let previous = std::mem::replace(&mut self.ranges, SourceOffsetRanges::Empty);
                let SourceOffsetRanges::Many(ranges) = previous else {
                    unreachable!()
                };
                let mut ranges = ranges.into_vec();
                ranges.push(range);
                self.ranges = SourceOffsetRanges::Many(ranges.into_boxed_slice());
            }
        }
    }

    fn len(&self) -> usize {
        match &self.ranges {
            SourceOffsetRanges::Empty => 0,
            SourceOffsetRanges::Single(range) => range.count(),
            SourceOffsetRanges::Many(ranges) => ranges.iter().map(|range| range.count()).sum(),
        }
    }

    #[cfg(test)]
    fn range_count(&self) -> usize {
        match &self.ranges {
            SourceOffsetRanges::Empty => 0,
            SourceOffsetRanges::Single(_) => 1,
            SourceOffsetRanges::Many(ranges) => ranges.len(),
        }
    }

    fn get(&self, mut index: usize) -> usize {
        assert!(index < self.len());
        match &self.ranges {
            SourceOffsetRanges::Empty => unreachable!(),
            SourceOffsetRanges::Single(range) => {
                range.start + if range.repeated() { 0 } else { index }
            }
            SourceOffsetRanges::Many(ranges) => {
                for range in ranges {
                    if index < range.count() {
                        return range.start + if range.repeated() { 0 } else { index };
                    }
                    index -= range.count();
                }
                unreachable!("validated source offset index has a containing range")
            }
        }
    }
}

#[derive(Default)]
enum InstructionBuffer {
    #[default]
    Empty,
    One(FastInstruction),
    Many(Vec<FastInstruction>),
}

impl InstructionBuffer {
    fn len(&self) -> usize {
        self.as_slice().len()
    }

    fn as_slice(&self) -> &[FastInstruction] {
        match self {
            Self::Empty => &[],
            Self::One(first) => std::slice::from_ref(first),
            Self::Many(body) => body,
        }
    }

    fn last_mut(&mut self) -> Option<&mut FastInstruction> {
        match self {
            Self::Empty => None,
            Self::One(first) => Some(first),
            Self::Many(body) => body.last_mut(),
        }
    }

    fn push(&mut self, instruction: FastInstruction) {
        match self {
            Self::Empty => *self = Self::One(instruction),
            Self::One(_) => {
                let Self::One(first) = std::mem::take(self) else {
                    unreachable!()
                };
                *self = Self::Many(vec![first, instruction]);
            }
            Self::Many(body) => body.push(instruction),
        }
    }

    fn append_to(self, arena: &mut Vec<FastInstruction>) {
        match self {
            Self::Empty => {}
            Self::One(first) => arena.push(first),
            Self::Many(body) => arena.extend(body),
        }
    }
}

struct LoopOpening {
    offset: usize,
    site: ResolvedProfileSite,
    ordinal: u64,
}

#[derive(Default)]
struct FastBlock {
    instructions: InstructionBuffer,
    last_rle: Option<RleOp>,
}

impl FastBlock {
    fn push_raw_run(
        &mut self,
        op: RleOp,
        site: ResolvedProfileSite,
        count: usize,
        source_offset: usize,
    ) {
        self.instructions.push(FastInstruction::RawRun {
            site,
            op,
            count,
            source_offset,
            starts_rle: self.last_rle != Some(op),
        });
        self.last_rle = Some(op);
    }

    fn push_move(
        &mut self,
        op: RleOp,
        source_offset: usize,
        site: ResolvedProfileSite,
        profile_map: Option<&ProfileMap>,
        count: usize,
        compressed: bool,
    ) {
        let amount = if op == RleOp::Right {
            count as isize
        } else {
            -(count as isize)
        };
        if self.last_rle == Some(op)
            && let Some(FastInstruction::Move {
                site: current_site,
                amount: current,
                source_offsets,
            }) = self.instructions.last_mut()
        {
            let current_site_clean = current_site.clean();
            let mixed = current_site.mixed() || current_site_clean.id != site.id;
            *current_site =
                lowest_common_ancestor(profile_map, current_site_clean, site).with_mixed(mixed);
            *current += amount;
            if compressed {
                source_offsets.push_repeated(source_offset, count);
            } else {
                source_offsets.push_contiguous(source_offset, count);
            }
        } else {
            let mut source_offsets = SourceOffsets::default();
            if compressed {
                source_offsets.push_repeated(source_offset, count);
            } else {
                source_offsets.push_contiguous(source_offset, count);
            }
            self.instructions.push(FastInstruction::Move {
                site,
                amount,
                source_offsets,
            });
        }
        self.last_rle = Some(op);
    }

    fn push_add(
        &mut self,
        op: RleOp,
        site: ResolvedProfileSite,
        profile_map: Option<&ProfileMap>,
        count: usize,
    ) {
        let amount = if op == RleOp::Increment {
            count as u8
        } else {
            0u8.wrapping_sub(count as u8)
        };
        if self.last_rle == Some(op)
            && let Some(FastInstruction::Add {
                site: current_site,
                amount: current,
                raw_count,
            }) = self.instructions.last_mut()
        {
            let current_site_clean = current_site.clean();
            let mixed = current_site.mixed() || current_site_clean.id != site.id;
            *current_site =
                lowest_common_ancestor(profile_map, current_site_clean, site).with_mixed(mixed);
            *current = current.wrapping_add(amount);
            *raw_count += count as u64;
        } else {
            self.instructions.push(FastInstruction::Add {
                site,
                amount,
                raw_count: count as u64,
            });
        }
        self.last_rle = Some(op);
    }

    fn push_non_rle(&mut self, instruction: FastInstruction) {
        self.instructions.push(instruction);
        self.last_rle = None;
    }
}

fn append_fast_block(
    arena: &mut Vec<FastInstruction>,
    block: InstructionBuffer,
    source_len: usize,
) -> BodyRange {
    if block.len() > arena.capacity().saturating_sub(arena.len()) {
        // Long plain-BF moves can occupy gigabytes while becoming one RLE
        // instruction. Bound speculative allocation by instruction count.
        let growth = (source_len / 20).min(1 << 20).max(block.len()).max(1);
        arena.reserve_exact(growth);
    }
    let range = BodyRange::new(arena.len(), block.len());
    block.append_to(arena);
    range
}

#[cfg(test)]
fn parse_optimized(source: &[u8], profile_map: Option<&ProfileMap>) -> Result<FastProgram, Error> {
    parse_optimized_with_flags(source, profile_map, true, true)
}

#[cfg(test)]
fn parse_optimized_with_flags(
    source: &[u8],
    profile_map: Option<&ProfileMap>,
    remote_transfer: bool,
    compare: bool,
) -> Result<FastProgram, Error> {
    parse_optimized_with_options(
        source,
        profile_map,
        Optimizations::from(&RunOptions {
            disable_remote_transfer: !remote_transfer,
            disable_compare: !compare,
            ..RunOptions::default()
        }),
    )
}

fn parse_optimized_with_options(
    source: &[u8],
    profile_map: Option<&ProfileMap>,
    enabled: Optimizations,
) -> Result<FastProgram, Error> {
    let mut root = FastBlock::default();
    let mut loops = Vec::<(LoopOpening, FastBlock)>::new();
    let mut arena = Vec::with_capacity(source.len().saturating_div(3).min(1 << 20));
    let mut optimizations = Vec::new();
    let mut ordinal = 0_u64;
    let mut range_index = 0_usize;
    let range_slots = profile_map.map(profile_range_slots);
    let compressed = bf_profiling::rle::compressed(source);
    let runs = if enabled.rle {
        bf_profiling::rle::Runs::new_coalesced(source)
    } else {
        bf_profiling::rle::Runs::new(source)
    };
    for run in runs {
        let run = run.map_err(|e| Error::InvalidEncoding(e.to_string()))?;
        let byte = run.byte;
        let mut remaining = run.count;
        while remaining > 0 {
            let source_offset = run.offset + if compressed { 0 } else { run.count - remaining };
            let site = resolved_profile_site(
                profile_map,
                range_slots.as_deref(),
                &mut range_index,
                ordinal,
            );
            let count = if let Some(map) = profile_map {
                remaining.min((map.ranges[range_index].end - ordinal) as usize)
            } else {
                remaining
            };
            ordinal += count as u64;
            remaining -= count;
            let current = loops.last_mut().map_or(&mut root, |(_, body)| body);
            if !enabled.rle {
                let op = match byte {
                    b'>' => Some(RleOp::Right),
                    b'<' => Some(RleOp::Left),
                    b'+' => Some(RleOp::Increment),
                    b'-' => Some(RleOp::Decrement),
                    _ => None,
                };
                if let Some(op) = op {
                    current.push_raw_run(op, site, count, source_offset);
                    continue;
                }
            }
            match byte {
                b'>' => current.push_move(
                    RleOp::Right,
                    source_offset,
                    site,
                    profile_map,
                    count,
                    compressed,
                ),
                b'<' => current.push_move(
                    RleOp::Left,
                    source_offset,
                    site,
                    profile_map,
                    count,
                    compressed,
                ),
                b'+' => current.push_add(RleOp::Increment, site, profile_map, count),
                b'-' => current.push_add(RleOp::Decrement, site, profile_map, count),
                b'.' => current.push_non_rle(FastInstruction::Output { site }),
                b',' => current.push_non_rle(FastInstruction::Input { site }),
                b'[' => {
                    current.last_rle = None;
                    loops.push((
                        LoopOpening {
                            offset: source_offset,
                            site,
                            ordinal: ordinal - 1,
                        },
                        FastBlock::default(),
                    ));
                }
                b']' => {
                    let Some((opening, block)) = loops.pop() else {
                        return Err(Error::UnmatchedClosingBracket {
                            offset: source_offset,
                        });
                    };
                    let body = block.instructions;
                    // Keep the nested comparison's counters at their original
                    // sites when the idiom spans more than one profile range.
                    let single_range = profile_map
                        .is_none_or(|map| map.ranges[range_index].start <= opening.ordinal);
                    let body_instructions = body.as_slice();
                    let optimization = if enabled.compare
                        && single_range
                        && compare_loop::recognize(body_instructions, &arena)
                    {
                        Some(LoopOptimization::Compare)
                    } else if enabled.compare_slide
                        && single_range
                        && compare_loop::recognize_slide(body_instructions, &arena)
                    {
                        Some(LoopOptimization::CompareSlide)
                    } else {
                        recognize_fast_loop(body_instructions, enabled, &optimizations)
                    };
                    let mut loop_site = opening.site;
                    let mut mixed = false;
                    if optimization.is_some() {
                        merge_provenance(&mut loop_site, &mut mixed, site, false, profile_map);
                        for instruction in body_instructions {
                            merge_provenance(
                                &mut loop_site,
                                &mut mixed,
                                instruction.site(),
                                instruction.mixed_provenance(),
                                profile_map,
                            );
                        }
                    }
                    let body_range = append_fast_block(&mut arena, body, source.len());
                    let optimization = optimization.map(|optimization| {
                        let index = optimizations.len();
                        optimizations.push(optimization);
                        index
                            .try_into()
                            .expect("loop optimization count fits in u32")
                    });
                    let instruction = FastInstruction::Loop {
                        site: loop_site.with_mixed(mixed),
                        body: body_range,
                        optimization,
                    };
                    let instruction = if enabled.countdown {
                        fold_countdown(instruction, &mut arena)
                    } else {
                        instruction
                    };
                    loops
                        .last_mut()
                        .map_or(&mut root, |(_, body)| body)
                        .push_non_rle(instruction);
                }
                _ => {}
            }
        }
    }

    if let Some((opening, _)) = loops.first() {
        return Err(Error::UnmatchedOpeningBracket {
            offset: opening.offset,
        });
    }
    let root_range = append_fast_block(&mut arena, root.instructions, source.len());
    let compact_rle = (profile_map.is_none()
        && enabled.rle
        && !enabled.clear
        && !enabled.scan
        && !enabled.transfer
        && !enabled.countdown
        && !enabled.compare
        && !enabled.compare_slide
        && !enabled.remote_transfer)
        .then(|| compact_rle(&arena, root_range));
    Ok(FastProgram {
        compact_rle,
        instructions: arena,
        root: root_range,
        optimizations,
    })
}

fn profile_range_slots(map: &ProfileMap) -> Vec<u32> {
    let slots: std::collections::HashMap<_, _> = map
        .sites
        .iter()
        .enumerate()
        .map(|(slot, site)| {
            (
                site.id,
                u32::try_from(slot).expect("profile site count fits in u32"),
            )
        })
        .collect();
    map.ranges.iter().map(|range| slots[&range.site]).collect()
}

fn resolved_profile_site(
    profile_map: Option<&ProfileMap>,
    range_slots: Option<&[u32]>,
    range_index: &mut usize,
    ordinal: u64,
) -> ResolvedProfileSite {
    let Some(map) = profile_map else {
        return ResolvedProfileSite::ROOT;
    };
    while map.ranges[*range_index].end <= ordinal {
        *range_index += 1;
    }
    ResolvedProfileSite {
        id: map.ranges[*range_index].site,
        slot: range_slots.unwrap()[*range_index],
    }
}

fn merge_provenance(
    target: &mut ResolvedProfileSite,
    mixed: &mut bool,
    site: ResolvedProfileSite,
    site_is_mixed: bool,
    profile_map: Option<&ProfileMap>,
) {
    *mixed |= site_is_mixed || target.id != site.id;
    *target = lowest_common_ancestor(profile_map, *target, site);
}

fn lowest_common_ancestor(
    profile_map: Option<&ProfileMap>,
    left: ResolvedProfileSite,
    right: ResolvedProfileSite,
) -> ResolvedProfileSite {
    if left.id == right.id {
        return left;
    }
    let Some(profile_map) = profile_map else {
        return ResolvedProfileSite::ROOT;
    };
    let parent = |id: ProfileSiteId| {
        profile_map
            .sites
            .iter()
            .find(|site| site.id == id)
            .and_then(|site| site.parent)
    };
    let mut ancestors = std::collections::HashSet::new();
    let mut current = Some(left.id);
    while let Some(site) = current {
        ancestors.insert(site);
        current = parent(site);
    }
    let mut current = Some(right.id);
    while let Some(site) = current {
        if ancestors.contains(&site) {
            let slot = profile_map
                .sites
                .iter()
                .position(|metadata| metadata.id == site)
                .expect("validated parent references a known site")
                .try_into()
                .expect("profile site count fits in u32");
            return ResolvedProfileSite { id: site, slot };
        }
        current = parent(site);
    }
    ResolvedProfileSite::ROOT
}

fn recognize_fast_loop(
    body: &[FastInstruction],
    enabled: Optimizations,
    optimizations: &[LoopOptimization],
) -> Option<LoopOptimization> {
    if !enabled.rle || body.is_empty() {
        return None;
    }

    if let [
        FastInstruction::Add {
            amount, raw_count, ..
        },
    ] = body
        && amount % 2 == 1
    {
        return enabled.clear.then(|| LoopOptimization::Clear {
            iterations_factor: clear_iterations_factor(*amount),
            body_raw_count: *raw_count,
            body_rle_count: 1,
        });
    }

    if let [
        FastInstruction::Move {
            amount,
            source_offsets,
            ..
        },
    ] = body
    {
        return enabled.scan.then(|| LoopOptimization::Scan {
            amount: *amount,
            source_offsets: source_offsets.clone(),
        });
    }

    // Do not resurrect disabled clears as transfers with no destinations,
    // including add-only loops whose increment/decrement runs alternate.
    if !enabled.transfer
        || (!enabled.clear
            && body
                .iter()
                .all(|instruction| matches!(instruction, FastInstruction::Add { .. })))
    {
        return None;
    }

    let mut pointer = 0_isize;
    let mut min_offset = 0_isize;
    let mut max_offset = 0_isize;
    let mut updates = std::collections::BTreeMap::<isize, u8>::new();
    let mut body_raw_count = 0_u64;
    let mut body_pointer_distance = 0_u64;

    for instruction in body {
        match instruction {
            FastInstruction::Move {
                amount,
                source_offsets,
                ..
            } => {
                let raw_count = source_offsets.len() as u64;
                body_raw_count += raw_count;
                body_pointer_distance += raw_count;
                pointer = pointer.checked_add(*amount)?;
                min_offset = min_offset.min(pointer);
                max_offset = max_offset.max(pointer);
            }
            FastInstruction::Add {
                amount, raw_count, ..
            } => {
                body_raw_count += *raw_count;
                let value = updates.entry(pointer).or_default();
                *value = value.wrapping_add(*amount);
            }
            FastInstruction::RawRun { .. }
            | FastInstruction::Countdown { .. }
            | FastInstruction::Input { .. }
            | FastInstruction::Output { .. }
            | FastInstruction::Loop { .. }
            | FastInstruction::Unused => {
                return (enabled.remote_transfer
                    && remote_transfer::recognize(body, optimizations))
                .then_some(LoopOptimization::RemoteTransfer);
            }
        }
    }

    let source_delta = updates.remove(&0).unwrap_or(0);
    if pointer != 0 || !matches!(source_delta, 1 | 255) {
        return None;
    }
    updates.retain(|_, factor| *factor != 0);
    Some(LoopOptimization::Transfer {
        source_delta,
        updates: updates.into_iter().collect::<Vec<_>>().into_boxed_slice(),
        min_offset,
        max_offset,
        body_raw_count,
        body_rle_count: body.len() as u64,
        body_pointer_distance,
    })
}

const INACTIVE_PROFILE_SITE: u32 = u32::MAX;

struct ProfileCollector {
    sites: Vec<SiteProfile>,
    mode: ProfileMode,
}

impl ProfileCollector {
    fn new(options: &ProfileOptions) -> Self {
        let sites = options
            .map
            .sites
            .iter()
            .map(|site| SiteProfile {
                site: site.id,
                counters: SiteCounters::default(),
                samples: 0,
                exclusive_time: Duration::ZERO,
                profile_block_executions: 0,
            })
            .collect();
        Self {
            sites,
            mode: options.mode,
        }
    }

    fn site_mut(&mut self, site: ResolvedProfileSite) -> &mut SiteProfile {
        &mut self.sites[site.clean().slot as usize]
    }
}

struct SamplingSession {
    current_site: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    samples: Arc<Vec<AtomicU64>>,
    interval: Duration,
    handle: thread::JoinHandle<()>,
}

impl SamplingSession {
    fn start(options: Option<&ProfileOptions>, site_slots: usize) -> Option<Self> {
        let ProfileMode::Sample { interval } = options?.mode else {
            return None;
        };
        let current_site = Arc::new(AtomicU32::new(INACTIVE_PROFILE_SITE));
        let stop = Arc::new(AtomicBool::new(false));
        let samples = Arc::new(
            (0..site_slots)
                .map(|_| AtomicU64::new(0))
                .collect::<Vec<_>>(),
        );
        let thread_site = Arc::clone(&current_site);
        let thread_stop = Arc::clone(&stop);
        let thread_samples = Arc::clone(&samples);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                thread::park_timeout(interval);
                let site = thread_site.load(Ordering::Relaxed);
                if let Some(counter) = thread_samples.get(site as usize) {
                    counter.fetch_add(1, Ordering::Relaxed);
                }
            }
        });
        Some(Self {
            current_site,
            stop,
            samples,
            interval,
            handle,
        })
    }

    fn finish(self) -> (Vec<u64>, Duration) {
        self.current_site
            .store(INACTIVE_PROFILE_SITE, Ordering::Release);
        self.stop.store(true, Ordering::Release);
        self.handle.thread().unpark();
        let _ = self.handle.join();
        let samples = self
            .samples
            .iter()
            .map(|sample| sample.load(Ordering::Relaxed))
            .collect();
        (samples, self.interval)
    }
}

const PROGRESS_POLL_OPERATIONS: u32 = 16_384;

struct Machine<'a> {
    tape: Vec<u8>,
    pointer: usize,
    max_pointer: usize,
    input: &'a [u8],
    input_position: usize,
    output: Vec<u8>,
    // Keep these counters separated by optimization stats. In measured release
    // builds, adjacent counters caused LLVM to pack frequent updates into SIMD
    // operations; this ordering gave faster scalar updates in RLE-only runs.
    executed_instructions: u64,
    optimization: OptimizationRunStats,
    executed_rle_instructions: u64,
    grow_tape: bool,
    profile: Option<ProfileCollector>,
    sampling: Option<SamplingSession>,
    published_sample_site: u32,
    clock_reads: u64,
    profile_block_executions: u64,
    mixed_provenance_native_operations: u64,
    progress: Option<ProgressOptions>,
    progress_started: Instant,
    next_progress: Option<Instant>,
    progress_countdown: u32,
}

impl<'a> Machine<'a> {
    fn new(
        input: &'a [u8],
        grow_tape: bool,
        profile_options: Option<&ProfileOptions>,
        sampling: Option<SamplingSession>,
        progress: Option<&ProgressOptions>,
    ) -> Self {
        let progress_started = Instant::now();
        Self {
            tape: vec![0; TAPE_LEN],
            pointer: 0,
            max_pointer: 0,
            input,
            input_position: 0,
            output: Vec::new(),
            executed_instructions: 0,
            executed_rle_instructions: 0,
            optimization: OptimizationRunStats::default(),
            grow_tape,
            profile: profile_options.map(ProfileCollector::new),
            sampling,
            published_sample_site: INACTIVE_PROFILE_SITE,
            clock_reads: 0,
            profile_block_executions: 0,
            mixed_provenance_native_operations: 0,
            progress: progress.cloned(),
            progress_started,
            next_progress: progress
                .and_then(|progress| progress.interval)
                .and_then(|interval| progress_started.checked_add(interval)),
            progress_countdown: PROGRESS_POLL_OPERATIONS,
        }
    }

    fn add_counts(&mut self, site: ResolvedProfileSite, raw: u64, rle: u64) {
        self.executed_instructions += raw;
        self.executed_rle_instructions += rle;
        if let Some(profile) = &mut self.profile {
            let counters = &mut profile.site_mut(site).counters;
            counters.raw_bf_instructions += raw;
            counters.rle_instructions += rle;
        }
    }

    fn record_maximum_pointer(&mut self, site: ResolvedProfileSite) {
        self.record_maximum_pointer_at(site, self.pointer);
    }

    fn record_maximum_pointer_at(&mut self, site: ResolvedProfileSite, pointer: usize) {
        if let Some(profile) = &mut self.profile {
            let counters = &mut profile.site_mut(site).counters;
            counters.maximum_pointer_observed = counters.maximum_pointer_observed.max(pointer);
        }
    }

    fn publish_sample_site(&mut self, site: ResolvedProfileSite) {
        let slot = site.clean().slot;
        if self.published_sample_site != slot {
            if let Some(sampling) = &self.sampling {
                sampling.current_site.store(slot, Ordering::Release);
            }
            self.published_sample_site = slot;
        }
    }

    #[inline]
    fn progress_poll_due(&mut self) -> bool {
        if self.progress.is_none() {
            return false;
        }
        self.progress_countdown -= 1;
        if self.progress_countdown != 0 {
            return false;
        }
        self.progress_countdown = PROGRESS_POLL_OPERATIONS;
        true
    }

    #[inline]
    fn observe_progress(&mut self, site: ResolvedProfileSite) -> Result<(), Error> {
        if self.progress_poll_due() {
            self.poll_progress(site)
        } else {
            Ok(())
        }
    }

    #[cold]
    #[inline(never)]
    fn poll_progress(&mut self, site: ResolvedProfileSite) -> Result<(), Error> {
        let progress = self.progress.as_ref().unwrap();
        let interrupted = (progress.interrupted)();
        let now = Instant::now();
        let periodic = self.next_progress.is_some_and(|deadline| now >= deadline);
        if !interrupted && !periodic {
            return Ok(());
        }

        let snapshot = self.progress_snapshot(site, interrupted, now);
        let callback = Arc::clone(&progress.callback);
        callback(&snapshot);
        if periodic {
            self.next_progress = progress
                .interval
                .and_then(|interval| now.checked_add(interval));
        }
        if interrupted {
            return Err(Error::Interrupted);
        }
        Ok(())
    }

    fn progress_snapshot(
        &self,
        current_site: ResolvedProfileSite,
        interrupted: bool,
        now: Instant,
    ) -> ProgressSnapshot {
        let mut hot_sites = self
            .profile
            .as_ref()
            .map(|profile| {
                profile
                    .sites
                    .iter()
                    .enumerate()
                    .map(|(slot, site)| ProgressSiteSnapshot {
                        site: site.site,
                        counters: site.counters,
                        samples: self
                            .sampling
                            .as_ref()
                            .and_then(|sampling| sampling.samples.get(slot))
                            .map_or(0, |samples| samples.load(Ordering::Relaxed)),
                    })
                    .filter(|site| site.counters.fast_operations != 0 || site.samples != 0)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        hot_sites.sort_unstable_by_key(|site| {
            std::cmp::Reverse((site.samples, site.counters.fast_operations))
        });
        hot_sites.truncate(10);
        ProgressSnapshot {
            interrupted,
            elapsed: now.saturating_duration_since(self.progress_started),
            current_site: self.profile.as_ref().map(|_| current_site.id),
            input_bytes: self.input_position.min(self.input.len()),
            output_bytes: self.output.len(),
            pointer: self.pointer,
            stats: RunStats {
                executed_instructions: self.executed_instructions,
                executed_rle_instructions: self.executed_rle_instructions,
                max_pointer: self.max_pointer,
                optimization: self.optimization,
            },
            hot_sites,
        }
    }

    fn execute_block(&mut self, program: &FastProgram, body: BodyRange) -> Result<(), Error> {
        match self.profile.as_ref().map(|profile| profile.mode) {
            None => self.execute_block_light::<false>(program, body),
            Some(ProfileMode::Sample { .. }) => self.execute_block_light::<true>(program, body),
            Some(ProfileMode::Counters | ProfileMode::Exact) => {
                self.execute_block_profiled(program, body)
            }
        }
    }

    fn add_counts_unprofiled(&mut self, raw: u64, rle: u64) {
        self.executed_instructions += raw;
        self.executed_rle_instructions += rle;
    }

    fn execute_block_light<const SAMPLE: bool>(
        &mut self,
        program: &FastProgram,
        body: BodyRange,
    ) -> Result<(), Error> {
        let instructions = body.slice(&program.instructions);
        for instruction in instructions {
            if matches!(instruction, FastInstruction::RawRun { .. }) {
                self.execute_raw_run::<false, SAMPLE>(instruction)?;
                continue;
            }
            // Resolve the site only when polling to avoid a second dispatch per instruction.
            if self.progress_poll_due() {
                self.poll_progress(instruction.site())?;
            }
            if SAMPLE {
                self.publish_sample_site(instruction.site());
                if instruction.mixed_provenance() {
                    self.mixed_provenance_native_operations += 1;
                }
            }
            self.optimization.executed_native_operations += 1;
            match instruction {
                FastInstruction::Countdown { site, chain, .. } => {
                    self.execute_countdown::<false, SAMPLE>(program, *site, chain)?;
                }
                FastInstruction::Move {
                    amount,
                    source_offsets,
                    ..
                } => {
                    self.optimization.rle_operations += 1;
                    // Move runs merge only one direction, so distance is the exact raw count.
                    self.add_counts_unprofiled(amount.unsigned_abs() as u64, 1);
                    self.move_pointer(*amount, source_offsets)?;
                }
                FastInstruction::Add {
                    amount, raw_count, ..
                } => {
                    self.optimization.rle_operations += 1;
                    self.add_counts_unprofiled(*raw_count, 1);
                    self.tape[self.pointer] = self.tape[self.pointer].wrapping_add(*amount);
                }
                FastInstruction::Input { .. } => {
                    self.add_counts_unprofiled(1, 1);
                    self.tape[self.pointer] =
                        self.input.get(self.input_position).copied().unwrap_or(0);
                    self.input_position = self.input_position.saturating_add(1);
                }
                FastInstruction::Output { .. } => {
                    self.add_counts_unprofiled(1, 1);
                    self.output.push(self.tape[self.pointer]);
                }
                FastInstruction::Loop {
                    body, optimization, ..
                } => self.execute_loop_light::<SAMPLE>(
                    program,
                    instruction.site(),
                    *body,
                    program.optimization(*optimization),
                )?,
                FastInstruction::RawRun { .. } => unreachable!("raw run handled separately"),
                FastInstruction::Unused => unreachable!("folded countdown body was executed"),
            }
        }
        Ok(())
    }

    // Called once per RLE-only run. Keep the VM loop separate from the
    // surrounding parser/profile setup to avoid growing their shared code.
    #[inline(never)]
    fn execute_compact_rle(
        &mut self,
        program: &FastProgram,
        steps: &[CompactRleInstruction],
    ) -> Result<(), Error> {
        // This path has no profile collector. Keep counters local between
        // progress polls, publishing them before callbacks and on completion.
        let mut raw = self.executed_instructions;
        let mut rle = self.executed_rle_instructions;
        let mut native = self.optimization.executed_native_operations;
        let mut rle_operations = self.optimization.rle_operations;
        let mut pc = 0;
        while pc < steps.len() {
            let instruction = &steps[pc];
            // A close adds raw/RLE counts, with no native operation or poll.
            if let CompactRleInstruction::Close { target } = instruction {
                raw += 1;
                rle += 1;
                pc = if self.tape[self.pointer] != 0 {
                    *target as usize
                } else {
                    pc + 1
                };
                continue;
            }
            if self.progress_poll_due() {
                self.executed_instructions = raw;
                self.executed_rle_instructions = rle;
                self.optimization.executed_native_operations = native;
                self.optimization.rle_operations = rle_operations;
                self.poll_progress(ResolvedProfileSite::ROOT)?;
            }
            native += 1;
            match instruction {
                CompactRleInstruction::Move {
                    amount,
                    raw_count,
                    source_index,
                } => {
                    rle_operations += 1;
                    raw += *raw_count;
                    rle += 1;
                    if let Some(destination) = self.pointer.checked_add_signed(*amount)
                        && destination < self.tape.len()
                    {
                        self.pointer = destination;
                        self.max_pointer = self.max_pointer.max(destination);
                    } else {
                        let FastInstruction::Move { source_offsets, .. } =
                            &program.instructions[*source_index as usize]
                        else {
                            unreachable!()
                        };
                        self.move_pointer(*amount, source_offsets)?;
                    }
                }
                CompactRleInstruction::Add { amount, raw_count } => {
                    rle_operations += 1;
                    raw += *raw_count;
                    rle += 1;
                    self.tape[self.pointer] = self.tape[self.pointer].wrapping_add(*amount);
                }
                CompactRleInstruction::Input => {
                    raw += 1;
                    rle += 1;
                    self.tape[self.pointer] =
                        self.input.get(self.input_position).copied().unwrap_or(0);
                    self.input_position = self.input_position.saturating_add(1);
                }
                CompactRleInstruction::Output => {
                    raw += 1;
                    rle += 1;
                    self.output.push(self.tape[self.pointer]);
                }
                CompactRleInstruction::UnmatchedOpening => {
                    unreachable!("every loop body was closed")
                }
                CompactRleInstruction::Open { target } => {
                    raw += 1;
                    rle += 1;
                    if self.tape[self.pointer] == 0 {
                        pc = *target as usize;
                        continue;
                    }
                }
                CompactRleInstruction::Close { .. } => unreachable!(),
            }
            pc += 1;
        }
        self.executed_instructions = raw;
        self.executed_rle_instructions = rle;
        self.optimization.executed_native_operations = native;
        self.optimization.rle_operations = rle_operations;
        Ok(())
    }

    fn execute_raw_run<const PROFILE: bool, const SAMPLE: bool>(
        &mut self,
        instruction: &FastInstruction,
    ) -> Result<(), Error> {
        let FastInstruction::RawRun {
            site,
            op,
            count,
            source_offset,
            starts_rle,
        } = instruction
        else {
            unreachable!("expected a raw run")
        };
        let site = *site;
        let mut source_offsets = SourceOffsets::default();
        source_offsets.push_repeated(*source_offset, 1);
        let exact = PROFILE
            && self
                .profile
                .as_ref()
                .is_some_and(|profile| profile.mode == ProfileMode::Exact);
        for index in 0..*count {
            self.observe_progress(site)?;
            if SAMPLE || (PROFILE && self.sampling.is_some()) {
                self.publish_sample_site(site);
            }
            self.optimization.executed_native_operations += 1;
            let started = exact.then(Instant::now);
            if exact {
                self.clock_reads += 1;
            }
            if PROFILE {
                self.profile_block_executions += 1;
                let profile = self.profile.as_mut().unwrap().site_mut(site);
                profile.counters.fast_operations += 1;
                profile.counters.maximum_pointer_observed =
                    profile.counters.maximum_pointer_observed.max(self.pointer);
                profile.profile_block_executions += 1;
            }
            // Keep the hypothetical RLE count even though execution is scalar.
            self.countdown_counts::<PROFILE>(site, 1, u64::from(*starts_rle && index == 0));
            match op {
                RleOp::Right => self.move_pointer(1, &source_offsets)?,
                RleOp::Left => self.move_pointer(-1, &source_offsets)?,
                RleOp::Increment => {
                    self.tape[self.pointer] = self.tape[self.pointer].wrapping_add(1);
                }
                RleOp::Decrement => {
                    self.tape[self.pointer] = self.tape[self.pointer].wrapping_sub(1);
                }
            }
            if PROFILE {
                self.record_maximum_pointer(site);
                if matches!(op, RleOp::Right | RleOp::Left) {
                    self.profile
                        .as_mut()
                        .unwrap()
                        .site_mut(site)
                        .counters
                        .pointer_distance += 1;
                }
            }
            if let Some(started) = started {
                let elapsed = started.elapsed();
                self.clock_reads += 1;
                self.profile.as_mut().unwrap().site_mut(site).exclusive_time += elapsed;
            }
        }
        Ok(())
    }

    /// Descend directly to the first zero condition, then unwind the original
    /// tails. A tail may change the guard or pointer, so re-entry is evaluated
    /// at its actual runtime location, without assuming any compiler ABI.
    fn execute_countdown<const PROFILE: bool, const SAMPLE: bool>(
        &mut self,
        program: &FastProgram,
        site: ResolvedProfileSite,
        chain: &CountdownChain,
    ) -> Result<Duration, Error> {
        enum CountdownEntry {
            First,
            Resume { remaining: usize },
        }
        let mut entry = CountdownEntry::First;
        let mut nested_time = Duration::ZERO;
        loop {
            self.observe_progress(site)?;
            if SAMPLE {
                self.publish_sample_site(site);
            }
            let (remaining, already_open) = match entry {
                CountdownEntry::First => (chain.levels.len(), 0),
                CountdownEntry::Resume { remaining } => (remaining, 1),
            };
            let entered = usize::from(self.tape[self.pointer]).min(remaining);
            let skipped = remaining - entered;
            let decrement_raw = chain.levels[remaining - 1].decrement_prefix
                - if skipped == 0 {
                    0
                } else {
                    chain.levels[skipped - 1].decrement_prefix
                };
            let opens = entered as u64 + u64::from(skipped != 0) - already_open;
            self.countdown_counts::<PROFILE>(site, decrement_raw + opens, entered as u64 + opens);
            self.optimization.rle_operations += entered as u64;
            if PROFILE && let Some(profile) = &mut self.profile {
                let counters = &mut profile.site_mut(site).counters;
                counters.loop_entries += opens;
                counters.loop_iterations += entered as u64;
                counters.rle_operations += entered as u64;
            }
            self.tape[self.pointer] -= entered as u8;
            if skipped == 0 {
                nested_time += self.execute_countdown_block::<PROFILE, SAMPLE>(
                    program,
                    BodyRange::new(chain.leaf as usize, 1),
                )?;
            }
            let mut level = skipped;
            // A skipped level has no tail to execute. Its parent does.
            loop {
                if level == chain.levels.len() {
                    return Ok(nested_time);
                }
                nested_time += self.execute_countdown_block::<PROFILE, SAMPLE>(
                    program,
                    chain.levels[level].tail,
                )?;
                if SAMPLE {
                    self.publish_sample_site(site);
                }
                self.countdown_counts::<PROFILE>(site, 1, 1);
                if self.tape[self.pointer] != 0 {
                    entry = CountdownEntry::Resume {
                        remaining: level + 1,
                    };
                    break;
                }
                level += 1;
            }
        }
    }

    fn countdown_counts<const PROFILE: bool>(
        &mut self,
        site: ResolvedProfileSite,
        raw: u64,
        rle: u64,
    ) {
        if PROFILE {
            self.add_counts(site, raw, rle);
        } else {
            self.add_counts_unprofiled(raw, rle);
        }
    }

    fn execute_countdown_block<const PROFILE: bool, const SAMPLE: bool>(
        &mut self,
        program: &FastProgram,
        body: BodyRange,
    ) -> Result<Duration, Error> {
        let exact = PROFILE
            && self
                .profile
                .as_ref()
                .is_some_and(|profile| profile.mode == ProfileMode::Exact);
        let started = exact.then(|| {
            self.clock_reads += 1;
            Instant::now()
        });
        if PROFILE {
            self.execute_block_profiled(program, body)?;
        } else {
            self.execute_block_light::<SAMPLE>(program, body)?;
        }
        Ok(if let Some(started) = started {
            self.clock_reads += 1;
            started.elapsed()
        } else {
            Duration::ZERO
        })
    }

    fn execute_loop_light<const SAMPLE: bool>(
        &mut self,
        program: &FastProgram,
        site: ResolvedProfileSite,
        body: BodyRange,
        optimization: Option<&LoopOptimization>,
    ) -> Result<(), Error> {
        let body_instructions = body.slice(&program.instructions);
        match optimization {
            Some(LoopOptimization::CompareSlide) => {
                if self.execute_compare_slide::<false>(site) {
                    Ok(())
                } else {
                    self.execute_generic_loop_light::<SAMPLE>(program, body)
                }
            }
            Some(LoopOptimization::Compare) => {
                if self.execute_compare_loop::<false>(site) {
                    Ok(())
                } else {
                    self.execute_generic_loop_light::<SAMPLE>(program, body)
                }
            }
            Some(LoopOptimization::RemoteTransfer) => {
                if self.execute_remote_transfer::<false>(
                    site,
                    body_instructions,
                    &program.optimizations,
                )? {
                    Ok(())
                } else {
                    self.execute_generic_loop_light::<SAMPLE>(program, body)
                }
            }
            Some(LoopOptimization::Clear {
                iterations_factor,
                body_raw_count,
                body_rle_count,
            }) => {
                self.optimization.clear_loops += 1;
                let iterations =
                    u64::from(self.tape[self.pointer].wrapping_mul(*iterations_factor));
                self.add_counts_unprofiled(
                    1 + iterations * (body_raw_count + 1),
                    1 + iterations * (body_rle_count + 1),
                );
                self.tape[self.pointer] = 0;
                Ok(())
            }
            Some(LoopOptimization::Scan {
                amount,
                source_offsets,
            }) => {
                self.optimization.scan_loops += 1;
                self.add_counts_unprofiled(1, 1);
                while self.tape[self.pointer] != 0 {
                    self.observe_progress(site)?;
                    let steps = self.scan_batch(*amount);
                    if steps == 0 {
                        // Preserve growth and the exact source offset on boundary errors.
                        self.move_pointer(*amount, source_offsets)?;
                    }
                    let steps = steps.max(1);
                    self.optimization.scan_steps += steps;
                    self.optimization.rle_operations += steps;
                    self.add_counts_unprofiled(
                        steps * (source_offsets.len() as u64 + 1),
                        2 * steps,
                    );
                }
                Ok(())
            }
            Some(LoopOptimization::Transfer {
                source_delta,
                updates,
                min_offset,
                max_offset,
                body_raw_count,
                body_rle_count,
                body_pointer_distance: _,
            }) => {
                let initial = self.tape[self.pointer];
                let iterations = if initial == 0 {
                    0
                } else if *source_delta == 255 {
                    u64::from(initial)
                } else {
                    u64::from(0_u8.wrapping_sub(initial))
                };
                if iterations != 0
                    && (!self.offset_is_valid(*min_offset) || !self.offset_is_valid(*max_offset))
                {
                    return self.execute_generic_loop_light::<SAMPLE>(program, body);
                }

                self.optimization.transfer_loops += 1;
                self.optimization.transfer_iterations += iterations;
                self.add_counts_unprofiled(
                    1 + iterations * (body_raw_count + 1),
                    1 + iterations * (body_rle_count + 1),
                );
                if iterations != 0 {
                    if self.grow_tape && *max_offset > 0 {
                        let reached = self.pointer.checked_add_signed(*max_offset).unwrap();
                        if reached >= self.tape.len() {
                            self.tape.resize(reached + 1, 0);
                        }
                    }
                    let factor = iterations as u8;
                    for &(offset, update) in updates.iter() {
                        let target = self.pointer.checked_add_signed(offset).unwrap();
                        self.tape[target] =
                            self.tape[target].wrapping_add(update.wrapping_mul(factor));
                    }
                    if *max_offset > 0 {
                        let reached = self.pointer.checked_add_signed(*max_offset).unwrap();
                        self.max_pointer = self.max_pointer.max(reached);
                    }
                    self.tape[self.pointer] = 0;
                }
                Ok(())
            }
            None => self.execute_generic_loop_light::<SAMPLE>(program, body),
        }
    }

    fn execute_generic_loop_light<const SAMPLE: bool>(
        &mut self,
        program: &FastProgram,
        body: BodyRange,
    ) -> Result<(), Error> {
        self.add_counts_unprofiled(1, 1);
        while self.tape[self.pointer] != 0 {
            self.execute_block_light::<SAMPLE>(program, body)?;
            self.add_counts_unprofiled(1, 1);
        }
        Ok(())
    }

    fn execute_block_profiled(
        &mut self,
        program: &FastProgram,
        body: BodyRange,
    ) -> Result<(), Error> {
        let instructions = body.slice(&program.instructions);
        for instruction in instructions {
            if matches!(instruction, FastInstruction::RawRun { .. }) {
                self.execute_raw_run::<true, false>(instruction)?;
                continue;
            }
            let site = instruction.site();
            self.observe_progress(site)?;
            if self.sampling.is_some() {
                self.publish_sample_site(site);
            }
            if instruction.mixed_provenance() {
                self.mixed_provenance_native_operations += 1;
            }
            self.optimization.executed_native_operations += 1;
            let exact = self
                .profile
                .as_ref()
                .is_some_and(|profile| profile.mode == ProfileMode::Exact);
            let started = exact.then(Instant::now);
            if exact {
                self.clock_reads += 1;
            }
            self.profile_block_executions += 1;
            if let Some(profile) = &mut self.profile {
                let site_profile = profile.site_mut(site);
                site_profile.counters.fast_operations += 1;
                site_profile.counters.maximum_pointer_observed = site_profile
                    .counters
                    .maximum_pointer_observed
                    .max(self.pointer);
                site_profile.profile_block_executions += 1;
            }
            let nested_time = match instruction {
                FastInstruction::Countdown { chain, .. } => {
                    self.execute_countdown::<true, false>(program, site, chain)?
                }
                FastInstruction::Move {
                    amount,
                    source_offsets,
                    ..
                } => {
                    self.optimization.rle_operations += 1;
                    self.add_counts(site, amount.unsigned_abs() as u64, 1);
                    if let Some(profile) = &mut self.profile {
                        let counters = &mut profile.site_mut(site).counters;
                        counters.rle_operations += 1;
                        counters.pointer_distance += amount.unsigned_abs() as u64;
                    }
                    self.move_pointer(*amount, source_offsets)?;
                    self.record_maximum_pointer(site);
                    Duration::ZERO
                }
                FastInstruction::Add {
                    amount, raw_count, ..
                } => {
                    self.optimization.rle_operations += 1;
                    self.add_counts(site, *raw_count, 1);
                    if let Some(profile) = &mut self.profile {
                        profile.site_mut(site).counters.rle_operations += 1;
                    }
                    self.tape[self.pointer] = self.tape[self.pointer].wrapping_add(*amount);
                    Duration::ZERO
                }
                FastInstruction::Input { .. } => {
                    self.add_counts(site, 1, 1);
                    if let Some(profile) = &mut self.profile {
                        profile.site_mut(site).counters.input_operations += 1;
                    }
                    self.tape[self.pointer] =
                        self.input.get(self.input_position).copied().unwrap_or(0);
                    self.input_position = self.input_position.saturating_add(1);
                    Duration::ZERO
                }
                FastInstruction::Output { .. } => {
                    self.add_counts(site, 1, 1);
                    if let Some(profile) = &mut self.profile {
                        profile.site_mut(site).counters.output_operations += 1;
                    }
                    self.output.push(self.tape[self.pointer]);
                    Duration::ZERO
                }
                FastInstruction::Loop {
                    body, optimization, ..
                } => {
                    if let Some(profile) = &mut self.profile {
                        profile.site_mut(site).counters.loop_entries += 1;
                    }
                    self.execute_loop(program, site, *body, program.optimization(*optimization))?
                }
                FastInstruction::RawRun { .. } => unreachable!("raw run handled separately"),
                FastInstruction::Unused => unreachable!("folded countdown body was executed"),
            };
            if let Some(started) = started {
                let elapsed = started.elapsed();
                self.clock_reads += 1;
                if let Some(profile) = &mut self.profile {
                    profile.site_mut(site).exclusive_time += elapsed.saturating_sub(nested_time);
                }
            }
        }
        Ok(())
    }

    fn execute_loop(
        &mut self,
        program: &FastProgram,
        site: ResolvedProfileSite,
        body: BodyRange,
        optimization: Option<&LoopOptimization>,
    ) -> Result<Duration, Error> {
        let body_instructions = body.slice(&program.instructions);
        match optimization {
            Some(LoopOptimization::CompareSlide) => {
                if self.execute_compare_slide::<true>(site) {
                    Ok(Duration::ZERO)
                } else {
                    self.execute_generic_loop(program, site, body)
                }
            }
            Some(LoopOptimization::Compare) => {
                if self.execute_compare_loop::<true>(site) {
                    Ok(Duration::ZERO)
                } else {
                    self.execute_generic_loop(program, site, body)
                }
            }
            Some(LoopOptimization::RemoteTransfer) => {
                if self.execute_remote_transfer::<true>(
                    site,
                    body_instructions,
                    &program.optimizations,
                )? {
                    Ok(Duration::ZERO)
                } else {
                    self.execute_generic_loop(program, site, body)
                }
            }
            Some(LoopOptimization::Clear {
                iterations_factor,
                body_raw_count,
                body_rle_count,
            }) => {
                self.optimization.clear_loops += 1;
                let iterations =
                    u64::from(self.tape[self.pointer].wrapping_mul(*iterations_factor));
                self.add_counts(
                    site,
                    1 + iterations * (body_raw_count + 1),
                    1 + iterations * (body_rle_count + 1),
                );
                if let Some(profile) = &mut self.profile {
                    let counters = &mut profile.site_mut(site).counters;
                    counters.clear_loops += 1;
                    counters.loop_iterations += iterations;
                }
                self.tape[self.pointer] = 0;
                Ok(Duration::ZERO)
            }
            Some(LoopOptimization::Scan {
                amount,
                source_offsets,
            }) => {
                self.optimization.scan_loops += 1;
                self.add_counts(site, 1, 1);
                if let Some(profile) = &mut self.profile {
                    profile.site_mut(site).counters.scan_loops += 1;
                }
                let mut iterations = 0_u64;
                while self.tape[self.pointer] != 0 {
                    self.observe_progress(site)?;
                    let steps = self.scan_batch(*amount);
                    if steps == 0 {
                        self.move_pointer(*amount, source_offsets)?;
                    }
                    let steps = steps.max(1);
                    iterations += steps;
                    self.optimization.scan_steps += steps;
                    self.optimization.rle_operations += steps;
                    self.record_maximum_pointer(site);
                    self.add_counts(site, steps * (source_offsets.len() as u64 + 1), 2 * steps);
                }
                if let Some(profile) = &mut self.profile {
                    let counters = &mut profile.site_mut(site).counters;
                    counters.loop_iterations += iterations;
                    counters.scan_steps += iterations;
                    counters.rle_operations += iterations;
                    counters.pointer_distance += iterations * source_offsets.len() as u64;
                }
                Ok(Duration::ZERO)
            }
            Some(LoopOptimization::Transfer {
                source_delta,
                updates,
                min_offset,
                max_offset,
                body_raw_count,
                body_rle_count,
                body_pointer_distance,
            }) => {
                let initial = self.tape[self.pointer];
                let iterations = if initial == 0 {
                    0
                } else if *source_delta == 255 {
                    u64::from(initial)
                } else {
                    u64::from(0_u8.wrapping_sub(initial))
                };
                if iterations != 0
                    && (!self.offset_is_valid(*min_offset) || !self.offset_is_valid(*max_offset))
                {
                    return self.execute_generic_loop(program, site, body);
                }

                self.optimization.transfer_loops += 1;
                self.optimization.transfer_iterations += iterations;
                self.add_counts(
                    site,
                    1 + iterations * (body_raw_count + 1),
                    1 + iterations * (body_rle_count + 1),
                );
                if let Some(profile) = &mut self.profile {
                    let counters = &mut profile.site_mut(site).counters;
                    counters.transfer_loops += 1;
                    counters.transfer_iterations += iterations;
                    counters.loop_iterations += iterations;
                    counters.pointer_distance += iterations * body_pointer_distance;
                }
                if iterations != 0 {
                    if self.grow_tape && *max_offset > 0 {
                        let reached = self.pointer.checked_add_signed(*max_offset).unwrap();
                        if reached >= self.tape.len() {
                            self.tape.resize(reached + 1, 0);
                        }
                    }
                    let factor = iterations as u8;
                    for &(offset, update) in updates.iter() {
                        let target = self.pointer.checked_add_signed(offset).unwrap();
                        self.tape[target] =
                            self.tape[target].wrapping_add(update.wrapping_mul(factor));
                    }
                    if *max_offset > 0 {
                        let reached = self.pointer.checked_add_signed(*max_offset).unwrap();
                        self.max_pointer = self.max_pointer.max(reached);
                    }
                    self.tape[self.pointer] = 0;
                    let reached = self
                        .pointer
                        .checked_add_signed((*max_offset).max(0))
                        .unwrap();
                    self.record_maximum_pointer_at(site, reached);
                }
                Ok(Duration::ZERO)
            }
            None => self.execute_generic_loop(program, site, body),
        }
    }

    fn execute_generic_loop(
        &mut self,
        program: &FastProgram,
        site: ResolvedProfileSite,
        body: BodyRange,
    ) -> Result<Duration, Error> {
        self.add_counts(site, 1, 1);
        let mut nested_time = Duration::ZERO;
        let mut iterations = 0_u64;
        let exact = self
            .profile
            .as_ref()
            .is_some_and(|profile| profile.mode == ProfileMode::Exact);
        while self.tape[self.pointer] != 0 {
            iterations += 1;
            let body_started = exact.then(|| {
                self.clock_reads += 1;
                Instant::now()
            });
            self.execute_block(program, body)?;
            if let Some(body_started) = body_started {
                nested_time += body_started.elapsed();
                self.clock_reads += 1;
            }
            self.publish_sample_site(site);
            self.add_counts(site, 1, 1);
        }
        if let Some(profile) = &mut self.profile {
            profile.site_mut(site).counters.loop_iterations += iterations;
        }
        Ok(nested_time)
    }

    /// Scan only within allocated tape, amortizing bookkeeping over bounded batches.
    /// The caller handles the next move at a boundary with normal BF error/growth semantics.
    fn scan_batch(&mut self, amount: isize) -> u64 {
        let stride = amount.unsigned_abs();
        if stride == 0 {
            return 0;
        }
        let available = if amount > 0 {
            (self.tape.len() - 1 - self.pointer) / stride
        } else {
            self.pointer / stride
        };
        // Return regularly to the progress hook even for very long scans.
        let limit = available.min(1024);
        let mut pointer = self.pointer;
        let mut steps = 0;
        while steps < limit && self.tape[pointer] != 0 {
            pointer = pointer.wrapping_add_signed(amount);
            steps += 1;
        }
        self.pointer = pointer;
        self.max_pointer = self.max_pointer.max(pointer);
        steps as u64
    }

    fn offset_is_valid(&self, offset: isize) -> bool {
        self.pointer
            .checked_add_signed(offset)
            .is_some_and(|position| self.grow_tape || position < self.tape.len())
    }

    fn move_pointer(&mut self, amount: isize, source_offsets: &SourceOffsets) -> Result<(), Error> {
        if amount > 0 {
            let count = amount as usize;
            let Some(destination) = self.pointer.checked_add(count) else {
                let valid_steps = self.tape.len() - 1 - self.pointer;
                return Err(Error::TapeOverflow {
                    instruction_offset: source_offsets.get(valid_steps),
                });
            };
            if destination >= self.tape.len() {
                if self.grow_tape {
                    self.tape.resize(destination + 1, 0);
                } else {
                    let valid_steps = self.tape.len() - 1 - self.pointer;
                    return Err(Error::TapeOverflow {
                        instruction_offset: source_offsets.get(valid_steps),
                    });
                }
            }
            self.pointer = destination;
            self.max_pointer = self.max_pointer.max(self.pointer);
        } else {
            let count = amount.unsigned_abs();
            if count > self.pointer {
                return Err(Error::TapeUnderflow {
                    instruction_offset: source_offsets.get(self.pointer),
                });
            }
            self.pointer -= count;
        }
        Ok(())
    }
}

/// For odd delta, n = initial * (-delta^-1) (mod 256) is the exact
/// iteration count. Compute its multiplier once when parsing the clear loop.
fn clear_iterations_factor(delta: u8) -> u8 {
    debug_assert!(delta % 2 == 1);
    // Every odd value is its own inverse modulo 8. Two Newton steps double
    // the correct low bits from 3 to 6 to 12, covering the full byte.
    let mut inverse = delta;
    for _ in 0..2 {
        inverse = inverse.wrapping_mul(2_u8.wrapping_sub(delta.wrapping_mul(inverse)));
    }
    inverse.wrapping_neg()
}

fn execute(
    program: &FastProgram,
    input: &[u8],
    grow_tape: bool,
    profile_options: Option<&ProfileOptions>,
    progress: Option<&ProgressOptions>,
) -> Result<RunResult, Error> {
    let site_slots = profile_options.map_or(0, |options| options.map.sites.len());
    let sampling = SamplingSession::start(profile_options, site_slots);
    let mut machine = Machine::new(input, grow_tape, profile_options, sampling, progress);
    let execution = if let Some(steps) = &program.compact_rle
        && machine.profile.is_none()
    {
        machine.execute_compact_rle(program, steps)
    } else {
        machine.execute_block(program, program.root)
    };
    let sample_result = machine.sampling.take().map(SamplingSession::finish);
    execution?;

    let profile = machine.profile.take().map(|mut collector| {
        let (sample_counts, sampling_interval) = match sample_result {
            Some((samples, interval)) => (Some(samples), Some(interval)),
            None => (None, None),
        };
        let mut total_samples = 0_u64;
        if let Some(sample_counts) = sample_counts {
            for (slot, site) in collector.sites.iter_mut().enumerate() {
                site.samples = sample_counts[slot];
                total_samples += site.samples;
            }
        }
        ProfileResult {
            sites: collector.sites,
            total_samples,
            sampling_interval,
            clock_reads: machine.clock_reads,
            profile_block_executions: machine.profile_block_executions,
            measured_execute_time: Duration::ZERO,
            mixed_provenance_native_operations: machine.mixed_provenance_native_operations,
        }
    });
    Ok(RunResult {
        output: machine.output,
        stats: RunStats {
            executed_instructions: machine.executed_instructions,
            executed_rle_instructions: machine.executed_rle_instructions,
            max_pointer: machine.max_pointer,
            optimization: machine.optimization,
        },
        timings: None,
        profile,
    })
}

#[cfg(test)]
fn execute_reference(instructions: &[Instruction], input: &[u8]) -> Result<RunResult, Error> {
    let mut tape = vec![0_u8; TAPE_LEN];
    let mut pointer = 0_usize;
    let mut max_pointer = 0_usize;
    let mut program_counter = 0_usize;
    let mut input_position = 0_usize;
    let mut output = Vec::new();
    let mut executed_instructions = 0_u64;
    let mut executed_rle_instructions = 0_u64;
    let mut previous_rle_op: Option<(usize, RleOp)> = None;

    while let Some(instruction) = instructions.get(program_counter) {
        executed_instructions += 1;
        let rle_op = instruction.op.rle_op();
        let continues_previous_run = matches!(
            (previous_rle_op, rle_op),
            (Some((previous_counter, previous_op)), Some(current_op))
                if previous_counter.checked_add(1) == Some(program_counter)
                    && previous_op == current_op
        );
        if !continues_previous_run {
            executed_rle_instructions += 1;
        }
        previous_rle_op = rle_op.map(|op| (program_counter, op));

        match instruction.op {
            Op::Right => {
                if pointer + 1 == TAPE_LEN {
                    return Err(Error::TapeOverflow {
                        instruction_offset: instruction.source_offset,
                    });
                }
                pointer += 1;
                max_pointer = max_pointer.max(pointer);
                program_counter += 1;
            }
            Op::Left => {
                if pointer == 0 {
                    return Err(Error::TapeUnderflow {
                        instruction_offset: instruction.source_offset,
                    });
                }
                pointer -= 1;
                program_counter += 1;
            }
            Op::Increment => {
                tape[pointer] = tape[pointer].wrapping_add(1);
                program_counter += 1;
            }
            Op::Decrement => {
                tape[pointer] = tape[pointer].wrapping_sub(1);
                program_counter += 1;
            }
            Op::Output => {
                output.push(tape[pointer]);
                program_counter += 1;
            }
            Op::Input => {
                tape[pointer] = input.get(input_position).copied().unwrap_or(0);
                input_position = input_position.saturating_add(1);
                program_counter += 1;
            }
            Op::UnmatchedOpening => unreachable!("parser rejects unmatched openings"),
            Op::JumpIfZero(target) => {
                program_counter = if tape[pointer] == 0 {
                    target
                } else {
                    program_counter + 1
                };
            }
            Op::JumpIfNonZero(target) => {
                program_counter = if tape[pointer] != 0 {
                    target
                } else {
                    program_counter + 1
                };
            }
        }
    }

    Ok(RunResult {
        output,
        stats: RunStats {
            executed_instructions,
            executed_rle_instructions,
            max_pointer,
            optimization: OptimizationRunStats::default(),
        },
        timings: None,
        profile: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bf_profiling::{
        PROFILE_MAP_FORMAT, PROFILE_MAP_VERSION, ProfileRange, ProfileSite, bf_identity,
    };
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    static TEST_INTERRUPTED: AtomicBool = AtomicBool::new(false);

    fn test_interrupted() -> bool {
        TEST_INTERRUPTED.load(Ordering::Relaxed)
    }

    // Reference-VM and boundary regressions deliberately use the limited tape.
    pub(super) fn limited_options() -> RunOptions {
        RunOptions {
            unbounded_tape: false,
            ..RunOptions::default()
        }
    }

    pub(super) fn run_limited_with_stats(source: &[u8], input: &[u8]) -> Result<RunResult, Error> {
        run_with_options(
            source,
            input,
            RunOptions {
                collect_stats: true,
                ..limited_options()
            },
        )
    }

    fn run_limited(source: &[u8], input: &[u8]) -> Result<Vec<u8>, Error> {
        Ok(run_limited_with_stats(source, input)?.output)
    }

    #[test]
    fn default_tape_grows_and_limited_mode_keeps_both_boundaries() {
        let source = b"@BFCRLE1;>30007+.<30007.";
        assert!(RunOptions::default().unbounded_tape);
        assert_eq!(super::run(source, b"").unwrap(), [1, 0]);
        assert_eq!(run_unbounded(source, b"").unwrap(), [1, 0]);
        for raw in [false, true] {
            let options = RunOptions {
                disable_rle: raw,
                ..Default::default()
            };
            assert_eq!(
                run_with_options(source, b"", options.clone())
                    .unwrap()
                    .output,
                [1, 0]
            );
            assert!(matches!(
                run_with_options(
                    source,
                    b"",
                    RunOptions {
                        unbounded_tape: false,
                        ..options
                    }
                ),
                Err(Error::TapeOverflow { .. })
            ));
        }
        assert!(matches!(
            super::run(b"<", b""),
            Err(Error::TapeUnderflow { .. })
        ));
    }

    pub(super) fn run_reference(source: &[u8], input: &[u8]) -> Result<RunResult, Error> {
        let instructions = parse(source)?;
        execute_reference(&instructions, input)
    }

    pub(super) fn assert_matches_reference(source: &[u8], input: &[u8]) -> RunResult {
        let optimized = run_limited_with_stats(source, input).unwrap();
        let reference = run_reference(source, input).unwrap();
        assert_eq!(optimized.output, reference.output);
        assert_eq!(
            optimized.stats.executed_instructions,
            reference.stats.executed_instructions,
        );
        assert_eq!(
            optimized.stats.executed_rle_instructions,
            reference.stats.executed_rle_instructions,
        );
        assert_eq!(optimized.stats.max_pointer, reference.stats.max_pointer);
        optimized
    }

    #[test]
    fn progress_callback_snapshots_before_interrupting() {
        let source = b"+.".repeat(PROGRESS_POLL_OPERATIONS as usize);
        let snapshot = Arc::new(Mutex::new(None));
        let callback_snapshot = Arc::clone(&snapshot);
        TEST_INTERRUPTED.store(true, Ordering::Relaxed);
        let result = run_with_options(
            &source,
            b"",
            RunOptions {
                progress: Some(ProgressOptions {
                    interval: None,
                    interrupted: test_interrupted,
                    callback: Arc::new(move |progress| {
                        *callback_snapshot.lock().unwrap() = Some(progress.clone());
                    }),
                }),
                ..limited_options()
            },
        );
        TEST_INTERRUPTED.store(false, Ordering::Relaxed);

        assert_eq!(result, Err(Error::Interrupted));
        let snapshot = snapshot.lock().unwrap().clone().unwrap();
        assert!(snapshot.interrupted);
        assert_eq!(
            snapshot.stats.optimization.executed_native_operations,
            u64::from(PROGRESS_POLL_OPERATIONS - 1),
        );
        assert_eq!(
            snapshot.output_bytes,
            ((PROGRESS_POLL_OPERATIONS - 1) / 2) as usize,
        );
    }

    pub(super) fn test_profile_map(source: &[u8], ranges: Vec<ProfileRange>) -> ProfileMap {
        ProfileMap {
            format: PROFILE_MAP_FORMAT.into(),
            version: PROFILE_MAP_VERSION,
            bf: bf_identity(source),
            files: Vec::new(),
            sites: vec![
                ProfileSite {
                    id: ProfileSiteId(0),
                    parent: None,
                    kind: "artifact".into(),
                    stable_key: "artifact.root".into(),
                    label: "test".into(),
                    source: None,
                    attributes: BTreeMap::new(),
                },
                ProfileSite {
                    id: ProfileSiteId(1),
                    parent: Some(ProfileSiteId(0)),
                    kind: "test".into(),
                    stable_key: "test.one".into(),
                    label: "one".into(),
                    source: None,
                    attributes: BTreeMap::new(),
                },
                ProfileSite {
                    id: ProfileSiteId(2),
                    parent: Some(ProfileSiteId(0)),
                    kind: "test".into(),
                    stable_key: "test.two".into(),
                    label: "two".into(),
                    source: None,
                    attributes: BTreeMap::new(),
                },
            ],
            ranges,
        }
    }

    #[test]
    fn ignores_comments_and_runs_a_loop() {
        assert_eq!(run_str("+++ add three [>++<-] >.", ""), Ok("\u{6}".into()));
    }

    #[test]
    fn remote_transfer_profiles_preserve_logical_counts_for_plain_rle_and_embedded_bf() {
        let plain = b">>+>>+>>+<<<<<,[->[>>]>+<<<[<<]>]>>>>>>>>.<<<<<<<<.";
        let compressed = "@BFCRLE1;>2+>2+>2+<5,[->[>2]>+<3[<2]>]>8.<8.";
        let map = test_profile_map(
            plain,
            (0..plain.len())
                .map(|i| ProfileRange {
                    start: i as u64,
                    end: i as u64 + 1,
                    site: ProfileSiteId((i % 2 + 1) as u32),
                })
                .collect(),
        );
        let embedded = bf_profiling::embed_profile_markers(compressed, &map).unwrap();
        for initial in [0, 1, 17, 128, 255] {
            let reference = run_reference(plain, &[initial]).unwrap();
            for source in [plain.as_slice(), compressed.as_bytes(), embedded.as_bytes()] {
                for mode in [
                    ProfileMode::Counters,
                    ProfileMode::Exact,
                    ProfileMode::Sample {
                        interval: Duration::from_millis(1),
                    },
                ] {
                    let options = RunOptions {
                        // Comparison bypass must not disable RemoteTransfer.
                        disable_compare: true,
                        collect_stats: true,
                        profile: Some(ProfileOptions {
                            map: map.clone(),
                            mode,
                        }),
                        ..limited_options()
                    };
                    let baseline = run_with_options(
                        source,
                        &[initial],
                        RunOptions {
                            disable_remote_transfer: true,
                            ..options.clone()
                        },
                    )
                    .unwrap();
                    let result = run_with_options(source, &[initial], options).unwrap();
                    assert_eq!(result.output, reference.output);
                    assert_eq!(
                        result.stats.executed_instructions,
                        reference.stats.executed_instructions
                    );
                    assert_eq!(
                        result.stats.executed_rle_instructions,
                        reference.stats.executed_rle_instructions
                    );
                    assert_eq!(result.stats.max_pointer, reference.stats.max_pointer);
                    assert_eq!(result.stats.optimization.remote_transfer_loops, 1);
                    assert_eq!(
                        result.stats.optimization.remote_transfer_iterations,
                        initial as u64
                    );
                    let profile = result.profile.unwrap();
                    let baseline = baseline.profile.unwrap();
                    if mode
                        != (ProfileMode::Sample {
                            interval: Duration::from_millis(1),
                        })
                    {
                        for field in [
                            (|c: SiteCounters| c.raw_bf_instructions) as fn(SiteCounters) -> u64,
                            |c| c.rle_instructions,
                            |c| c.pointer_distance,
                            |c| c.loop_entries,
                            |c| c.loop_iterations,
                        ] {
                            assert_eq!(
                                profile.sites.iter().map(|s| field(s.counters)).sum::<u64>(),
                                baseline
                                    .sites
                                    .iter()
                                    .map(|s| field(s.counters))
                                    .sum::<u64>()
                            );
                        }
                        assert_eq!(
                            profile
                                .sites
                                .iter()
                                .map(|s| s.counters.remote_transfer_iterations)
                                .sum::<u64>(),
                            initial as u64
                        );
                        assert!(profile.mixed_provenance_native_operations > 0);
                    }
                }
            }
        }
    }

    #[test]
    fn compact_profiles_preserve_optimizations_and_skip_unselected_bodies() {
        let source = b"@BFCRLE2;@BFCDBG2;@F0001:686f74;@F0002:636f6c64;@ENDDBG;\
            @P1;+@C0001;+3@P2;[->+<]@P0;>.@P1;>[@C0002;+.@P1;]";
        let map = bf_profiling::embedded_profile_map(source).unwrap().unwrap();
        let baseline = run_limited_with_stats(source, b"").unwrap();
        assert_eq!(baseline.output, [4]);
        for mode in [
            ProfileMode::Counters,
            ProfileMode::Exact,
            ProfileMode::Sample {
                interval: Duration::from_millis(1),
            },
        ] {
            let result = run_with_options(
                source,
                b"",
                RunOptions {
                    profile: Some(ProfileOptions {
                        map: map.clone(),
                        mode,
                    }),
                    ..limited_options()
                },
            )
            .unwrap();
            assert_eq!(result.output, baseline.output);
            assert_eq!(result.stats, baseline.stats);
            let profile = result.profile.unwrap();
            let cold = map
                .sites
                .iter()
                .find(|s| s.stable_key == "function.1.continuation.2")
                .unwrap();
            assert_eq!(
                profile
                    .sites
                    .iter()
                    .find(|s| s.site == cold.id)
                    .unwrap()
                    .counters
                    .fast_operations,
                0
            );
            if mode == ProfileMode::Counters {
                let compare = map
                    .sites
                    .iter()
                    .find(|s| s.stable_key == "abi.frame.compare")
                    .unwrap();
                assert_eq!(
                    profile
                        .sites
                        .iter()
                        .find(|s| s.site == compare.id)
                        .unwrap()
                        .counters
                        .transfer_loops,
                    1
                );
            }
        }
        let source = b"@BFCRLE2;@BFCDBG2;@ENDDBG;@C0001;+10000000000";
        let map = bf_profiling::embedded_profile_map(source).unwrap().unwrap();
        let result = run_with_options(
            source,
            b"",
            RunOptions {
                profile: Some(ProfileOptions {
                    map,
                    mode: ProfileMode::Counters,
                }),
                ..limited_options()
            },
        )
        .unwrap();
        assert_eq!(result.stats.executed_instructions, 1 << 40);
        assert_eq!(result.stats.optimization.executed_native_operations, 1);
    }

    #[test]
    fn compressed_runs_match_plain_execution_and_profiles() {
        let compressed = b"@BFCRLE1;,+257[->3+2<3]>3.[-]+>+>+<[>]+[<]>.[-]";
        let mut plain = Vec::new();
        for run in bf_profiling::rle::Runs::new(compressed) {
            let run = run.unwrap();
            plain.extend(std::iter::repeat_n(run.byte, run.count));
        }
        // Deliberately place profile boundaries *inside* compressed runs.
        let map = test_profile_map(
            &plain,
            (0..plain.len())
                .map(|i| ProfileRange {
                    start: i as u64,
                    end: i as u64 + 1,
                    site: ProfileSiteId((i % 2 + 1) as u32),
                })
                .collect(),
        );
        let embedded =
            bf_profiling::embed_profile_markers(std::str::from_utf8(compressed).unwrap(), &map)
                .unwrap();
        let embedded_map = bf_profiling::embedded_profile_map(embedded.as_bytes())
            .unwrap()
            .unwrap();
        assert_eq!(embedded_map.bf, map.bf);
        assert_eq!(embedded_map.ranges, map.ranges);
        for input in [0, 1, 127, 254, 255] {
            let baseline = run_limited_with_stats(&plain, &[input]).unwrap();
            for source in [compressed.as_slice(), embedded.as_bytes()] {
                assert_eq!(run_limited_with_stats(source, &[input]).unwrap(), baseline);
                for mode in [
                    ProfileMode::Counters,
                    ProfileMode::Exact,
                    ProfileMode::Sample {
                        interval: Duration::from_millis(1),
                    },
                ] {
                    let options = RunOptions {
                        collect_stats: true,
                        profile: Some(ProfileOptions {
                            map: map.clone(),
                            mode,
                        }),
                        ..limited_options()
                    };
                    let expected = run_with_options(&plain, &[input], options.clone()).unwrap();
                    let actual = run_with_options(source, &[input], options).unwrap();
                    assert_eq!(actual.output, expected.output);
                    assert_eq!(actual.stats, expected.stats);
                    let actual = actual.profile.unwrap();
                    let expected = expected.profile.unwrap();
                    assert_eq!(
                        actual.mixed_provenance_native_operations,
                        expected.mixed_provenance_native_operations
                    );
                    for (a, b) in actual.sites.iter().zip(&expected.sites) {
                        assert_eq!(a.counters, b.counters);
                    }
                }
            }
        }
    }

    #[test]
    fn compressed_counts_are_opt_in_and_errors_use_physical_offsets() {
        assert_eq!(run_limited(b"+163.", b"").unwrap(), [1]);
        assert_eq!(run_limited(b"@P163;+163.", b"").unwrap(), [1]);
        assert_eq!(run_limited(b"@BFCRLE1;+163.", b"").unwrap(), [163]);
        assert_eq!(run_limited(b"@BFCRLE1;+513.", b"").unwrap(), [1]);
        assert_eq!(run_limited(b"@BFCRLE2;+a.", b"").unwrap(), [10]);
        assert_eq!(run_limited(b"@BFCRLE2;+A.", b"").unwrap(), [10]);
        assert_eq!(run_limited(b"@BFCRLE2;+ff.", b"").unwrap(), [255]);
        for source in [
            "@BFCRLE1;+0",
            "@BFCRLE1;>999999999999999999999999999",
            "@BFCRLE2;+0",
            "@BFCRLE2;+000000",
        ] {
            assert!(matches!(
                run_limited(source.as_bytes(), b""),
                Err(Error::InvalidEncoding(_))
            ));
        }
        let offset = bf_profiling::rle::HEADER.len();
        assert_eq!(
            run_limited(b"@BFCRLE1;<16", b""),
            Err(Error::TapeUnderflow {
                instruction_offset: offset
            })
        );
        assert_eq!(
            run_limited(b"@BFCRLE1;>30000", b""),
            Err(Error::TapeOverflow {
                instruction_offset: offset
            })
        );
        assert_eq!(run_limited(b"@BFCRLE1;[<16]", b"").unwrap(), b"");
        assert_eq!(
            run_limited(b"@BFCRLE1;>16[", b""),
            Err(Error::UnmatchedOpeningBracket { offset: offset + 3 })
        );
        let grown = run_unbounded_with_stats(b"@BFCRLE1;>30000+.<30000.", b"").unwrap();
        assert_eq!(grown.output, [1, 0]);
        assert_eq!(grown.stats.max_pointer, 30000);
        // Parsing a billion moves must allocate one run, not a billion instructions/offsets.
        let parsed = parse_optimized(b"@BFCRLE1;>1000000000", None).unwrap();
        let [
            FastInstruction::Move {
                source_offsets,
                amount,
                ..
            },
        ] = parsed.as_slice()
        else {
            panic!()
        };
        assert_eq!(*amount, 1_000_000_000);
        assert_eq!(source_offsets.range_count(), 1);
        assert_eq!(source_offsets.get(999_999_999), offset);
    }

    #[test]
    fn increment_and_decrement_wrap() {
        assert_eq!(run_limited(b"-.", b""), Ok(vec![255]));
        assert_eq!(run_limited(b"-.+.", b""), Ok(vec![255, 0]));
    }

    #[test]
    fn input_and_output_are_binary() {
        assert_eq!(
            run_limited(b",.,.,.", &[0, 128, 255]),
            Ok(vec![0, 128, 255])
        );
    }

    #[test]
    fn reports_execution_measurements() {
        let result = run_limited_with_stats(b"++[>++<-]>.", b"").unwrap();
        assert_eq!(result.output, vec![4]);
        assert_eq!(result.stats.executed_instructions, 17);
        assert_eq!(result.stats.executed_rle_instructions, 14);
        assert_eq!(result.stats.max_pointer, 1);
    }

    #[test]
    fn eof_sets_the_current_cell_to_zero() {
        assert_eq!(run_limited(b"+,.", b""), Ok(vec![0]));
    }

    #[test]
    fn zero_skips_nested_loop() {
        assert_eq!(run_limited(b"[+[.-]].", b""), Ok(vec![0]));
    }

    #[test]
    fn reports_unmatched_brackets_using_source_offsets() {
        assert_eq!(
            run_limited(b"comment [ +", b""),
            Err(Error::UnmatchedOpeningBracket { offset: 8 })
        );
        assert_eq!(
            run_limited(b"abc]", b""),
            Err(Error::UnmatchedClosingBracket { offset: 3 })
        );
    }

    #[test]
    fn checks_both_tape_boundaries() {
        assert_eq!(
            run_limited(b"comment <", b""),
            Err(Error::TapeUnderflow {
                instruction_offset: 8
            })
        );

        let source = vec![b'>'; TAPE_LEN];
        assert_eq!(
            run_limited(&source, b""),
            Err(Error::TapeOverflow {
                instruction_offset: TAPE_LEN - 1
            })
        );
    }

    #[test]
    fn unbounded_mode_grows_right_without_changing_limited_mode() {
        let mut source = vec![b'>'; TAPE_LEN + 7];
        source.extend_from_slice(b"+.");
        assert!(matches!(
            run_limited(&source, b""),
            Err(Error::TapeOverflow { .. })
        ));

        let result = run_unbounded_with_stats(&source, b"").unwrap();
        assert_eq!(result.output, vec![1]);
        assert_eq!(result.stats.max_pointer, TAPE_LEN + 7);
        assert_eq!(result.stats.executed_instructions, (TAPE_LEN + 9) as u64);
    }

    #[test]
    fn string_wrapper_rejects_non_utf8_output() {
        assert_eq!(run_str("-.", ""), Err(Error::InvalidUtf8Output));
    }

    #[test]
    fn optimized_rle_clear_scan_and_transfer_match_the_raw_vm_stats() {
        let clear = assert_matches_reference(b"+++++[-].", b"");
        assert_eq!(clear.stats.optimization.clear_loops, 1);

        // Scan over three nonzero cells and stop at the first zero cell.
        let scan = assert_matches_reference(b"+>+>+<<[>].", b"");
        assert_eq!(scan.stats.optimization.scan_loops, 1);
        assert_eq!(scan.stats.optimization.scan_steps, 3);

        let transfer = assert_matches_reference(b"++++[->>>++>+<<<<]>>>.>.", b"");
        assert_eq!(transfer.output, vec![8, 4]);
        assert_eq!(transfer.stats.optimization.transfer_loops, 1);
        assert_eq!(transfer.stats.optimization.transfer_iterations, 4);

        let wrapping_rle = assert_matches_reference(
            b"++++++++++++++++++++++++++++++++++++++++++++++++++++++++++++++++\
              ---------------------------------------------------------------->><<.",
            b"",
        );
        assert!(wrapping_rle.stats.optimization.rle_operations >= 4);
    }

    #[test]
    fn batched_scans_preserve_stride_stops_counts_and_boundaries() {
        for stride in [1, 3, 17] {
            for cells in [0, 1, 1023, 1024, 1025, 1500] {
                let right = ">".repeat(stride);
                let left = "<".repeat(stride);
                // Scan both directions across multiple batch boundaries.
                let mut source = right.clone();
                source.push_str(&format!("+{right}").repeat(cells));
                source.push_str(&left.repeat(cells));
                source.push_str(&format!("[{right}].{left}[{left}]."));
                let baseline = assert_matches_reference(source.as_bytes(), b"");
                let map = test_profile_map(
                    source.as_bytes(),
                    vec![ProfileRange {
                        start: 0,
                        end: bf_identity(source.as_bytes()).instruction_count,
                        site: ProfileSiteId(1),
                    }],
                );
                let profiled = run_with_options(
                    source.as_bytes(),
                    b"",
                    RunOptions {
                        collect_stats: true,
                        profile: Some(ProfileOptions {
                            map,
                            mode: ProfileMode::Counters,
                        }),
                        ..limited_options()
                    },
                )
                .unwrap();
                assert_eq!(profiled.output, baseline.output);
                assert_eq!(profiled.stats, baseline.stats);
            }
        }
        for source in [b"+ [< ignored <<]".to_vec(), {
            let mut source = vec![b'>'; TAPE_LEN - 2];
            source.extend_from_slice(b"+[> ignored >>]");
            source
        }] {
            assert_eq!(
                run_limited_with_stats(&source, b""),
                run_reference(&source, b"")
            );
        }
        let mut source = vec![b'>'; TAPE_LEN - 2];
        source.extend_from_slice(b"+[>>>].");
        let result = run_unbounded_with_stats(&source, b"").unwrap();
        assert_eq!(result.output, vec![0]);
        assert_eq!(result.stats.max_pointer, TAPE_LEN + 1);
        assert_eq!(result.stats.optimization.scan_steps, 1);
    }

    fn countdown_test_program(depth: usize) -> String {
        let mut dispatch = "[[-]>[-]<]".to_owned();
        for level in (0..depth).rev() {
            dispatch = format!("[-{dispatch}>[->{}.<]<]", "+".repeat(level + 1));
        }
        format!(">+<,{dispatch}>.>.")
    }

    #[test]
    fn countdown_chains_match_reference_for_every_guard_value() {
        for depth in [1, 2, 7, 79, 255, 256] {
            let source = countdown_test_program(depth);
            for initial in 0..=255_u8 {
                assert_matches_reference(source.as_bytes(), &[initial]);
            }
            let parsed = parse_optimized(source.as_bytes(), None).unwrap();
            assert!(parsed.iter().any(|instruction| matches!(instruction,
                FastInstruction::Countdown { chain, .. } if chain.levels.len() == depth)));
        }
    }

    #[test]
    fn countdown_reentry_uses_current_guard_and_pointer() {
        for (source, input) in [
            (b"++[-[-],].".as_slice(), &[3, 1, 0][..]),
            (b"++>+++<[-[-]>].".as_slice(), &[][..]),
            (b"+++[-[-[-],],].".as_slice(), &[4, 2, 0, 3, 0, 0][..]),
            (b"++[--[-]].".as_slice(), &[][..]),
            (b"++[- >[-]<].".as_slice(), &[][..]),
        ] {
            assert_matches_reference(source, input);
        }
        // RLE's modulo-256 delta, rather than the spelling or run length,
        // determines whether the prefix is a decrement.
        for decrement in ["-".repeat(257), "+".repeat(255)] {
            let source = format!("+++[{decrement}[-]].");
            assert_matches_reference(source.as_bytes(), b"");
        }
        let source = b"++[-[-]<]";
        assert_eq!(
            run_limited_with_stats(source, b""),
            run_reference(source, b"")
        );
        let mut source = vec![b'>'; TAPE_LEN - 1];
        source.extend_from_slice(b"++[-[-]>].");
        assert_eq!(
            run_limited_with_stats(&source, b""),
            run_reference(&source, b"")
        );
        let grown = run_unbounded_with_stats(&source, b"").unwrap();
        assert_eq!(grown.output, vec![0]);
        assert_eq!(grown.stats.max_pointer, TAPE_LEN);
    }

    #[test]
    fn countdown_profiles_preserve_counts_and_case_attribution() {
        let source = countdown_test_program(7);
        // Give each output its own site, leaving the chain on site one.
        let ranges = source
            .bytes()
            .enumerate()
            .map(|(index, byte)| ProfileRange {
                start: index as u64,
                end: index as u64 + 1,
                site: ProfileSiteId(if byte == b'.' { 2 } else { 1 }),
            })
            .collect();
        let map = test_profile_map(source.as_bytes(), ranges);
        for initial in [0, 1, 3, 7, 8, 255] {
            let baseline = run_limited_with_stats(source.as_bytes(), &[initial]).unwrap();
            for mode in [
                ProfileMode::Counters,
                ProfileMode::Exact,
                ProfileMode::Sample {
                    interval: Duration::from_millis(1),
                },
            ] {
                let result = run_with_options(
                    source.as_bytes(),
                    &[initial],
                    RunOptions {
                        collect_stats: true,
                        profile: Some(ProfileOptions {
                            map: map.clone(),
                            mode,
                        }),
                        ..limited_options()
                    },
                )
                .unwrap();
                assert_eq!(result.output, baseline.output);
                assert_eq!(result.stats, baseline.stats);
                let profile = result.profile.unwrap();
                if !matches!(mode, ProfileMode::Sample { .. }) {
                    assert_eq!(
                        profile
                            .sites
                            .iter()
                            .map(|s| s.counters.raw_bf_instructions)
                            .sum::<u64>(),
                        baseline.stats.executed_instructions
                    );
                    assert_eq!(
                        profile
                            .sites
                            .iter()
                            .map(|s| s.counters.rle_instructions)
                            .sum::<u64>(),
                        baseline.stats.executed_rle_instructions
                    );
                    assert_eq!(
                        profile
                            .sites
                            .iter()
                            .map(|s| s.counters.rle_operations)
                            .sum::<u64>(),
                        baseline.stats.optimization.rle_operations
                    );
                    assert_eq!(
                        profile
                            .sites
                            .iter()
                            .map(|s| s.counters.fast_operations)
                            .sum::<u64>(),
                        baseline.stats.optimization.executed_native_operations
                    );
                    assert_eq!(profile.sites[1].counters.output_operations, 0);
                    assert_eq!(
                        profile.sites[2].counters.output_operations,
                        baseline.output.len() as u64
                    );
                }
            }
        }
    }

    #[test]
    fn generic_nested_loops_and_io_match_the_raw_vm_stats() {
        assert_matches_reference(b",[>+.<-]", &[3]);
        assert_matches_reference(b"++[>++[>+<-]<-]>>.", b"");
        assert_matches_reference(b"[+[.-]].", b"");
    }

    #[test]
    fn optimized_boundary_errors_keep_raw_source_offsets() {
        let underflow = b"comments <  <<";
        assert_eq!(
            run_limited_with_stats(underflow, b""),
            run_reference(underflow, b"")
        );

        let mut overflow = vec![b'>'; TAPE_LEN + 8];
        overflow.splice(10..10, b" ignored ".iter().copied());
        assert_eq!(
            run_limited_with_stats(&overflow, b""),
            run_reference(&overflow, b""),
        );
    }

    #[test]
    fn unprofiled_parser_compacts_pointer_source_offsets_into_ranges() {
        let optimized = parse_optimized(b">>> comment >>>", None).unwrap();
        let [
            FastInstruction::Move {
                amount,
                source_offsets,
                ..
            },
        ] = optimized.as_slice()
        else {
            panic!("expected one coalesced pointer run");
        };
        assert_eq!(*amount, 6);
        assert_eq!(source_offsets.len(), 6);
        assert_eq!(source_offsets.range_count(), 2);
        assert_eq!(source_offsets.get(0), 0);
        assert_eq!(source_offsets.get(2), 2);
        assert_eq!(source_offsets.get(3), 12);
        assert_eq!(source_offsets.get(5), 14);
    }

    #[test]
    fn clear_iteration_factors_cover_every_odd_delta_and_initial_value() {
        for delta in (1_u8..=255).step_by(2) {
            let factor = clear_iterations_factor(delta);
            for initial in 0_u8..=255 {
                let mut value = initial;
                let mut expected = 0_u64;
                while value != 0 {
                    value = value.wrapping_add(delta);
                    expected += 1;
                }
                assert_eq!(u64::from(initial.wrapping_mul(factor)), expected);
            }
            for initial in [0, 1, 127, 255] {
                let source = format!("{}[{}].", "+".repeat(initial), "+".repeat(delta as usize));
                assert_matches_reference(source.as_bytes(), b"");
            }
        }
    }

    #[test]
    fn optimized_loop_counts_match_the_raw_vm_for_every_cell_value() {
        for initial in 0_u16..=255 {
            let mut clear = "+".repeat(usize::from(initial));
            clear.push_str("[-].");
            assert_matches_reference(clear.as_bytes(), b"");

            let mut incrementing_clear = "+".repeat(usize::from(initial));
            incrementing_clear.push_str("[+].");
            assert_matches_reference(incrementing_clear.as_bytes(), b"");

            let mut transfer = "+".repeat(usize::from(initial));
            transfer.push_str("[->>++>+<<<]>>.>.");
            assert_matches_reference(transfer.as_bytes(), b"");

            let mut incrementing_transfer = "+".repeat(usize::from(initial));
            incrementing_transfer.push_str("[+>+<]>.");
            assert_matches_reference(incrementing_transfer.as_bytes(), b"");
        }

        for distance in 1..=32 {
            let mut scan = String::new();
            for _ in 0..distance {
                scan.push_str("+>");
            }
            scan.push_str(&"<".repeat(distance));
            scan.push_str("[>].");
            assert_matches_reference(scan.as_bytes(), b"");
        }
    }

    #[test]
    fn profile_counters_preserve_semantics_and_global_counts() {
        let source = b"+++.>";
        let map = test_profile_map(
            source,
            vec![
                ProfileRange {
                    start: 0,
                    end: 2,
                    site: ProfileSiteId(1),
                },
                ProfileRange {
                    start: 2,
                    end: 5,
                    site: ProfileSiteId(2),
                },
            ],
        );
        let baseline = run_limited_with_stats(source, b"").unwrap();
        let result = run_with_options(
            source,
            b"",
            RunOptions {
                collect_stats: true,
                collect_timings: true,
                profile: Some(ProfileOptions {
                    map,
                    mode: ProfileMode::Counters,
                }),
                ..limited_options()
            },
        )
        .unwrap();

        assert_eq!(result.output, baseline.output);
        assert_eq!(result.stats, baseline.stats);
        assert!(result.timings.is_some());
        let profile = result.profile.unwrap();
        assert_eq!(profile.mixed_provenance_native_operations, 1);
        assert_eq!(
            profile
                .sites
                .iter()
                .map(|site| site.counters.raw_bf_instructions)
                .sum::<u64>(),
            result.stats.executed_instructions
        );
        assert_eq!(
            profile
                .sites
                .iter()
                .map(|site| site.counters.rle_instructions)
                .sum::<u64>(),
            result.stats.executed_rle_instructions
        );
        assert_eq!(profile.sites[0].counters.raw_bf_instructions, 3);
    }

    #[test]
    fn native_loops_are_attributed_to_the_lca_of_their_provenance() {
        for (source, expected_counter) in [
            (b"+[-]".as_slice(), "clear"),
            (b"+>+>+<<[>]".as_slice(), "scan"),
            (b"+[->+<]".as_slice(), "transfer"),
        ] {
            let instruction_count = bf_identity(source).instruction_count;
            let map = test_profile_map(
                source,
                vec![
                    ProfileRange {
                        start: 0,
                        end: instruction_count - 2,
                        site: ProfileSiteId(1),
                    },
                    ProfileRange {
                        start: instruction_count - 2,
                        end: instruction_count,
                        site: ProfileSiteId(2),
                    },
                ],
            );
            let profile = run_with_options(
                source,
                b"",
                RunOptions {
                    profile: Some(ProfileOptions {
                        map,
                        mode: ProfileMode::Counters,
                    }),
                    ..limited_options()
                },
            )
            .unwrap()
            .profile
            .unwrap();

            let counters = &profile.sites[0].counters;
            match expected_counter {
                "clear" => assert_eq!(counters.clear_loops, 1),
                "scan" => assert_eq!(counters.scan_loops, 1),
                "transfer" => assert_eq!(counters.transfer_loops, 1),
                _ => unreachable!(),
            }
            assert_eq!(profile.mixed_provenance_native_operations, 1);
        }
    }

    #[test]
    fn profile_maximum_pointer_includes_native_operation_destinations() {
        for (source, expected_maximum) in [
            (b">>".as_slice(), 2),
            (b"+>+>+<<[>]".as_slice(), 3),
            (b"+[->>+<<]".as_slice(), 2),
        ] {
            let map = test_profile_map(
                source,
                vec![ProfileRange {
                    start: 0,
                    end: bf_identity(source).instruction_count,
                    site: ProfileSiteId(1),
                }],
            );
            let result = run_with_options(
                source,
                b"",
                RunOptions {
                    profile: Some(ProfileOptions {
                        map,
                        mode: ProfileMode::Counters,
                    }),
                    ..limited_options()
                },
            )
            .unwrap();
            assert_eq!(result.stats.max_pointer, expected_maximum);
            assert_eq!(
                result.profile.unwrap().sites[1]
                    .counters
                    .maximum_pointer_observed,
                expected_maximum,
            );
        }
    }

    #[test]
    fn exact_and_sample_modes_return_overhead_metadata() {
        let source = b"++++[->+<]>.";
        let map = test_profile_map(
            source,
            vec![ProfileRange {
                start: 0,
                end: bf_identity(source).instruction_count,
                site: ProfileSiteId(1),
            }],
        );
        let exact = run_with_options(
            source,
            b"",
            RunOptions {
                profile: Some(ProfileOptions {
                    map: map.clone(),
                    mode: ProfileMode::Exact,
                }),
                ..limited_options()
            },
        )
        .unwrap();
        let exact_profile = exact.profile.unwrap();
        assert_eq!(
            exact_profile.clock_reads,
            exact_profile.profile_block_executions * 2
        );

        let sampled = run_with_options(
            source,
            b"",
            RunOptions {
                profile: Some(ProfileOptions {
                    map,
                    mode: ProfileMode::Sample {
                        interval: Duration::from_millis(1),
                    },
                }),
                ..limited_options()
            },
        )
        .unwrap();
        let sampled_profile = sampled.profile.unwrap();
        assert_eq!(
            sampled_profile.sampling_interval,
            Some(Duration::from_millis(1))
        );
        assert_eq!(sampled_profile.profile_block_executions, 0);
        assert!(
            sampled_profile
                .sites
                .iter()
                .all(|site| site.counters == SiteCounters::default())
        );

        let generic_source = b"++[.-]";
        let generic_map = test_profile_map(
            generic_source,
            vec![ProfileRange {
                start: 0,
                end: bf_identity(generic_source).instruction_count,
                site: ProfileSiteId(1),
            }],
        );
        let generic = run_with_options(
            generic_source,
            b"",
            RunOptions {
                profile: Some(ProfileOptions {
                    map: generic_map,
                    mode: ProfileMode::Exact,
                }),
                ..limited_options()
            },
        )
        .unwrap()
        .profile
        .unwrap();
        assert!(generic.clock_reads > generic.profile_block_executions * 2);
    }

    #[test]
    fn sparse_site_ids_use_dense_runtime_storage() {
        let source = b"+.";
        let sparse = ProfileSiteId(u32::MAX - 1);
        let mut map = test_profile_map(
            source,
            vec![ProfileRange {
                start: 0,
                end: 2,
                site: ProfileSiteId(1),
            }],
        );
        map.sites.truncate(1);
        map.sites.push(ProfileSite {
            id: sparse,
            parent: Some(ProfileSiteId(0)),
            kind: "test".into(),
            stable_key: "test.sparse".into(),
            label: "sparse".into(),
            source: None,
            attributes: BTreeMap::new(),
        });
        map.ranges[0].site = sparse;
        let result = run_with_options(
            source,
            b"",
            RunOptions {
                profile: Some(ProfileOptions {
                    map,
                    mode: ProfileMode::Counters,
                }),
                ..limited_options()
            },
        )
        .unwrap();
        assert_eq!(result.output, vec![1]);
        assert_eq!(result.profile.unwrap().sites[1].site, sparse);
    }

    #[test]
    fn optimized_profile_counter_totals_match_run_stats() {
        for source in [
            b"+++++[-].".as_slice(),
            b"+>+>+<<[>].".as_slice(),
            b"++++[->>>++>+<<<<]>>>.>.".as_slice(),
            b"++[>++[>+<-]<-]>>.".as_slice(),
        ] {
            let map = test_profile_map(
                source,
                vec![ProfileRange {
                    start: 0,
                    end: bf_identity(source).instruction_count,
                    site: ProfileSiteId(1),
                }],
            );
            let result = run_with_options(
                source,
                b"",
                RunOptions {
                    profile: Some(ProfileOptions {
                        map,
                        mode: ProfileMode::Counters,
                    }),
                    ..limited_options()
                },
            )
            .unwrap();
            let sites = &result.profile.as_ref().unwrap().sites;
            assert_eq!(
                sites
                    .iter()
                    .map(|site| site.counters.raw_bf_instructions)
                    .sum::<u64>(),
                result.stats.executed_instructions
            );
            assert_eq!(
                sites
                    .iter()
                    .map(|site| site.counters.rle_instructions)
                    .sum::<u64>(),
                result.stats.executed_rle_instructions
            );
            assert_eq!(
                sites
                    .iter()
                    .map(|site| site.counters.fast_operations)
                    .sum::<u64>(),
                result.stats.optimization.executed_native_operations
            );
            assert_eq!(
                sites
                    .iter()
                    .map(|site| site.counters.rle_operations)
                    .sum::<u64>(),
                result.stats.optimization.rle_operations
            );
            assert_eq!(
                sites
                    .iter()
                    .map(|site| site.counters.clear_loops)
                    .sum::<u64>(),
                result.stats.optimization.clear_loops
            );
            assert_eq!(
                sites
                    .iter()
                    .map(|site| site.counters.scan_loops)
                    .sum::<u64>(),
                result.stats.optimization.scan_loops
            );
            assert_eq!(
                sites
                    .iter()
                    .map(|site| site.counters.scan_steps)
                    .sum::<u64>(),
                result.stats.optimization.scan_steps
            );
            assert_eq!(
                sites
                    .iter()
                    .map(|site| site.counters.transfer_loops)
                    .sum::<u64>(),
                result.stats.optimization.transfer_loops
            );
            assert_eq!(
                sites
                    .iter()
                    .map(|site| site.counters.transfer_iterations)
                    .sum::<u64>(),
                result.stats.optimization.transfer_iterations
            );
        }
    }

    #[test]
    fn rejects_profile_map_for_another_artifact() {
        let source = b"+.";
        let map = test_profile_map(
            source,
            vec![ProfileRange {
                start: 0,
                end: 2,
                site: ProfileSiteId(1),
            }],
        );
        assert!(matches!(
            run_with_options(
                b"++.",
                b"",
                RunOptions {
                    profile: Some(ProfileOptions {
                        map,
                        mode: ProfileMode::Counters,
                    }),
                    ..limited_options()
                }
            ),
            Err(Error::ProfileArtifact(_))
        ));
    }
}
