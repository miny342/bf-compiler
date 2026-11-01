use std::collections::BTreeMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bf_interpreter::{
    Error as InterpreterError, ProfileMap, ProfileMode, ProfileOptions, ProfileResult,
    ProgressOptions, ProgressSnapshot, RunOptions, RunResult, RunStats, SiteCounters, Timings,
    run_with_options,
};
use bf_profiling::embedded_profile_map;
use serde_json::{Value, json};

fn main() -> ExitCode {
    match main_result() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if matches!(error.downcast_ref(), Some(InterpreterError::Interrupted)) => {
            ExitCode::from(130)
        }
        Err(error) => {
            eprintln!("bf-interpreter: {error}");
            ExitCode::FAILURE
        }
    }
}

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
const SIGINT: i32 = 2;

#[cfg(unix)]
unsafe extern "C" {
    fn signal(signal: i32, handler: usize) -> usize;
    fn _exit(status: i32) -> !;
}

#[cfg(unix)]
extern "C" fn handle_sigint(_signal: i32) {
    if INTERRUPTED.swap(true, Ordering::Relaxed) {
        // SAFETY: `_exit` is async-signal-safe and provides an escape hatch if
        // the VM has not yet reached its next observation point.
        unsafe { _exit(130) }
    }
}

fn install_interrupt_handler() -> io::Result<()> {
    INTERRUPTED.store(false, Ordering::Relaxed);
    #[cfg(unix)]
    {
        // SAFETY: the handler only performs a lock-free atomic store, and its
        // function pointer remains valid for the lifetime of the process.
        let previous = unsafe { signal(SIGINT, handle_sigint as *const () as usize) };
        if previous == usize::MAX {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn was_interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProfileFormat {
    Text,
    Json,
}

struct CliOptions {
    disable_rle: bool,
    disable_clear: bool,
    disable_scan: bool,
    disable_transfer: bool,
    disable_countdown: bool,
    disable_remote_transfer: bool,
    disable_compare: bool,
    print_stats: bool,
    print_timings: bool,
    unlimited_tape: bool,
    program_path: PathBuf,
    profile_map_path: Option<PathBuf>,
    accept_embedded_profile: bool,
    profile_mode: Option<ProfileMode>,
    profile_output: Option<PathBuf>,
    profile_format: ProfileFormat,
    progress_interval: Option<Duration>,
    progress_enabled: bool,
}

#[derive(Debug, Clone, Copy)]
struct CliTimings {
    source_read: Duration,
    profile_map_read: Duration,
    output_write: Duration,
    process_total: Duration,
}

fn main_result() -> Result<(), Box<dyn std::error::Error>> {
    let process_started = Instant::now();
    let mut arguments = env::args_os();
    let executable = arguments.next().unwrap_or_default();
    let options = parse_arguments(&executable, arguments)?;
    validate_profile_output_paths(
        options.profile_output.as_deref(),
        &options.program_path,
        options.profile_map_path.as_deref(),
    )?;

    let source_read_started = Instant::now();
    let source = fs::read(&options.program_path)?;
    let source_read = source_read_started.elapsed();

    let mut profile_map_read = Duration::ZERO;
    let sidecar_map = if let Some(path) = &options.profile_map_path {
        let started = Instant::now();
        let json = fs::read_to_string(path)?;
        let map = ProfileMap::from_json(&json)?;
        profile_map_read = started.elapsed();
        Some(map)
    } else {
        None
    };
    let embedded_map = if options.accept_embedded_profile {
        let started = Instant::now();
        let map = embedded_profile_map(&source)?
            .ok_or("--accept-embedded-profile requires an embedded profile header")?;
        profile_map_read += started.elapsed();
        Some(map)
    } else {
        None
    };
    let profile_map = match (sidecar_map, embedded_map) {
        (Some(sidecar), Some(embedded)) => {
            if sidecar.bf != embedded.bf
                || sidecar.ranges != embedded.ranges
                || profile_site_identity(&sidecar) != profile_site_identity(&embedded)
            {
                return Err("sidecar and embedded profile maps disagree".into());
            }
            Some(sidecar)
        }
        (Some(map), None) | (None, Some(map)) => Some(map),
        (None, None) => None,
    };

    let mut input = Vec::new();
    io::stdin().read_to_end(&mut input)?;
    let profile = profile_map.map(|map| {
        let mode = options.profile_mode.unwrap_or_else(|| {
            if map.bf.hash_kind == bf_profiling::BfHashKind::EncodedSource {
                ProfileMode::Sample {
                    interval: Duration::from_millis(1),
                }
            } else {
                ProfileMode::Counters
            }
        });
        ProfileOptions { map, mode }
    });
    let report_map = profile.as_ref().map(|profile| profile.map.clone());
    let progress = if options.progress_enabled {
        install_interrupt_handler()?;
        let progress_map = report_map.clone();
        Some(ProgressOptions {
            interval: options.progress_interval,
            interrupted: was_interrupted,
            callback: Arc::new(move |snapshot| print_progress(snapshot, progress_map.as_ref())),
        })
    } else {
        None
    };
    let result = run_with_options(
        &source,
        &input,
        RunOptions {
            disable_rle: options.disable_rle,
            disable_clear: options.disable_clear,
            disable_scan: options.disable_scan,
            disable_transfer: options.disable_transfer,
            disable_countdown: options.disable_countdown,
            disable_remote_transfer: options.disable_remote_transfer,
            disable_compare: options.disable_compare,
            unbounded_tape: options.unlimited_tape,
            collect_stats: options.print_stats || profile.is_some(),
            collect_timings: options.print_timings || profile.is_some(),
            profile,
            progress,
        },
    )?;

    let output_write_started = Instant::now();
    io::stdout().write_all(&result.output)?;
    io::stdout().flush()?;
    let output_write = output_write_started.elapsed();
    let cli_timings = CliTimings {
        source_read,
        profile_map_read,
        output_write,
        process_total: process_started.elapsed(),
    };

    if options.print_stats && result.profile.is_none() {
        print_stats(&result.stats);
    }
    if options.print_timings && result.profile.is_none() {
        print_timings(result.timings.unwrap_or_default(), cli_timings);
    }
    if let Some(profile) = &result.profile {
        let map = report_map
            .as_ref()
            .expect("profile results always retain their input map");
        let report = match options.profile_format {
            ProfileFormat::Text => render_text_report(&result, profile, map, cli_timings),
            ProfileFormat::Json => render_json_report(&result, profile, map, cli_timings)?,
        };
        if let Some(path) = options.profile_output {
            fs::write(path, report)?;
        } else {
            eprint!("{report}");
        }
    }
    Ok(())
}

fn profile_site_identity(
    map: &ProfileMap,
) -> Vec<(
    bf_interpreter::ProfileSiteId,
    Option<bf_interpreter::ProfileSiteId>,
    &str,
    &str,
)> {
    let mut sites = map
        .sites
        .iter()
        .map(|site| {
            (
                site.id,
                site.parent,
                site.kind.as_str(),
                site.stable_key.as_str(),
            )
        })
        .collect::<Vec<_>>();
    sites.sort_by_key(|site| site.0);
    sites
}

fn parse_arguments(
    executable: &OsStr,
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<CliOptions, String> {
    let mut arguments = arguments.into_iter();
    let mut print_stats = false;
    let mut print_timings = false;
    let mut unlimited_tape = true;
    let mut disable_rle = false;
    let mut disable_clear = false;
    let mut disable_scan = false;
    let mut disable_transfer = false;
    let mut disable_countdown = false;
    let mut disable_remote_transfer = false;
    let mut disable_compare = false;
    let mut program_path = None;
    let mut profile_map_path = None;
    let mut accept_embedded_profile = false;
    let mut profile_mode = None;
    let mut sample_interval = Duration::from_millis(1);
    let mut sample_interval_set = false;
    let mut profile_output = None;
    let mut profile_format = ProfileFormat::Text;
    let mut progress_interval = None;
    let mut progress_enabled = true;

    while let Some(argument) = arguments.next() {
        if argument == "--stats" {
            print_stats = true;
        } else if argument == "--timings" {
            print_timings = true;
        } else if argument == "--unlimited-tape" {
            unlimited_tape = true;
        } else if argument == "--limited-tape" {
            unlimited_tape = false;
        } else if argument == "--disable-rle" {
            disable_rle = true;
        } else if argument == "--disable-clear" {
            disable_clear = true;
        } else if argument == "--disable-scan" {
            disable_scan = true;
        } else if argument == "--disable-transfer" {
            disable_transfer = true;
        } else if argument == "--disable-countdown" {
            disable_countdown = true;
        } else if argument == "--disable-remote-transfer" {
            disable_remote_transfer = true;
        } else if argument == "--disable-compare" {
            disable_compare = true;
        } else if argument == "--profile-map" {
            profile_map_path = Some(PathBuf::from(required_value(
                executable,
                "--profile-map",
                arguments.next(),
            )?));
        } else if argument == "--accept-embedded-profile" {
            accept_embedded_profile = true;
        } else if argument == "--profile-mode" {
            let value = required_value(executable, "--profile-mode", arguments.next())?;
            profile_mode = Some(match value.to_str() {
                Some("counters") => ProfileMode::Counters,
                Some("sample") => ProfileMode::Sample {
                    interval: sample_interval,
                },
                Some("exact") => ProfileMode::Exact,
                _ => {
                    return Err(format!(
                        "invalid --profile-mode: {}",
                        value.to_string_lossy()
                    ));
                }
            });
        } else if argument == "--profile-sample-interval" {
            let value = required_value(executable, "--profile-sample-interval", arguments.next())?;
            sample_interval = parse_duration(&value)?;
            sample_interval_set = true;
        } else if argument == "--profile-output" {
            let value = required_value(executable, "--profile-output", arguments.next())?;
            if value == "-" {
                return Err("--profile-output cannot be stdout".into());
            }
            profile_output = Some(PathBuf::from(value));
        } else if argument == "--profile-format" {
            let value = required_value(executable, "--profile-format", arguments.next())?;
            profile_format = match value.to_str() {
                Some("text") => ProfileFormat::Text,
                Some("json") => ProfileFormat::Json,
                _ => {
                    return Err(format!(
                        "invalid --profile-format: {}",
                        value.to_string_lossy()
                    ));
                }
            };
        } else if argument == "--progress-interval" {
            let value = required_value(executable, "--progress-interval", arguments.next())?;
            progress_interval = Some(parse_duration(&value)?);
        } else if argument == "--no-progress" {
            progress_enabled = false;
        } else if argument.to_string_lossy().starts_with('-')
            || program_path.replace(PathBuf::from(argument)).is_some()
        {
            return Err(usage(executable));
        }
    }

    let Some(program_path) = program_path else {
        return Err(usage(executable));
    };
    if profile_map_path.is_none()
        && !accept_embedded_profile
        && (profile_mode.is_some()
            || sample_interval_set
            || profile_output.is_some()
            || profile_format != ProfileFormat::Text)
    {
        return Err("profile options require --profile-map or --accept-embedded-profile".into());
    }
    if matches!(profile_mode, Some(ProfileMode::Sample { .. })) {
        profile_mode = Some(ProfileMode::Sample {
            interval: sample_interval,
        });
    }
    if sample_interval_set && !matches!(profile_mode, Some(ProfileMode::Sample { .. })) {
        return Err("--profile-sample-interval requires --profile-mode sample".into());
    }
    if !progress_enabled && progress_interval.is_some() {
        return Err("--no-progress cannot be combined with --progress-interval".into());
    }
    Ok(CliOptions {
        disable_rle,
        disable_clear,
        disable_scan,
        disable_transfer,
        disable_countdown,
        disable_remote_transfer,
        disable_compare,
        print_stats,
        print_timings,
        unlimited_tape,
        program_path,
        profile_map_path,
        accept_embedded_profile,
        profile_mode,
        profile_output,
        profile_format,
        progress_interval,
        progress_enabled,
    })
}

fn required_value(
    executable: &OsStr,
    option: &str,
    value: Option<OsString>,
) -> Result<OsString, String> {
    value.ok_or_else(|| format!("{option} requires a value\n{}", usage(executable)))
}

fn validate_profile_output_paths(
    profile_output: Option<&Path>,
    program_path: &Path,
    profile_map_path: Option<&Path>,
) -> Result<(), String> {
    let Some(profile_output) = profile_output else {
        return Ok(());
    };

    for (input_path, input_name) in std::iter::once((program_path, "program"))
        .chain(profile_map_path.map(|path| (path, "profile map")))
    {
        if profile_output == input_path {
            return Err(format!(
                "--profile-output must not overwrite the {input_name}: {}",
                input_path.display()
            ));
        }

        if let (Ok(output_canonical), Ok(input_canonical)) = (
            fs::canonicalize(profile_output),
            fs::canonicalize(input_path),
        ) && output_canonical == input_canonical
        {
            return Err(format!(
                "--profile-output must not overwrite the {input_name}: {}",
                input_path.display()
            ));
        }
    }

    Ok(())
}

fn parse_duration(value: &OsStr) -> Result<Duration, String> {
    let value = value
        .to_str()
        .ok_or_else(|| "sampling interval must be UTF-8".to_string())?;
    let (number, unit) = ["ms", "us", "ns", "s"]
        .into_iter()
        .find_map(|unit| value.strip_suffix(unit).map(|number| (number, unit)))
        .ok_or_else(|| format!("invalid sampling interval {value:?}"))?;
    let number: u64 = number
        .parse()
        .map_err(|_| format!("invalid sampling interval {value:?}"))?;
    let duration = match unit {
        "s" => Duration::from_secs(number),
        "ms" => Duration::from_millis(number),
        "us" => Duration::from_micros(number),
        "ns" => Duration::from_nanos(number),
        _ => unreachable!(),
    };
    if duration.is_zero() {
        return Err("sampling interval must be greater than zero".into());
    }
    Ok(duration)
}

fn print_stats(stats: &RunStats) {
    eprintln!(
        "remote_transfer_loops={}",
        stats.optimization.remote_transfer_loops
    );
    eprintln!(
        "remote_transfer_iterations={}",
        stats.optimization.remote_transfer_iterations
    );
    eprintln!(
        "remote_transfer_fallbacks={}",
        stats.optimization.remote_transfer_fallbacks
    );
    eprintln!("executed_instructions={}", stats.executed_instructions);
    eprintln!(
        "executed_rle_instructions={}",
        stats.executed_rle_instructions
    );
    eprintln!("max_pointer={}", stats.max_pointer);
    eprintln!(
        "native_operations={}",
        stats.optimization.executed_native_operations
    );
    eprintln!("rle_operations={}", stats.optimization.rle_operations);
    eprintln!("clear_loops={}", stats.optimization.clear_loops);
    eprintln!("scan_loops={}", stats.optimization.scan_loops);
    eprintln!("scan_steps={}", stats.optimization.scan_steps);
    eprintln!("transfer_loops={}", stats.optimization.transfer_loops);
    eprintln!(
        "transfer_iterations={}",
        stats.optimization.transfer_iterations
    );
}

fn print_progress(snapshot: &ProgressSnapshot, map: Option<&ProfileMap>) {
    let current = snapshot
        .current_site
        .and_then(|site| map.and_then(|map| map.sites.iter().find(|metadata| metadata.id == site)));
    let current_site = snapshot
        .current_site
        .map_or_else(|| "none".to_string(), |site| site.0.to_string());
    let current_key = current.map_or("none", |site| site.stable_key.as_str());
    let current_context = snapshot
        .current_site
        .and_then(|site| profile_context(map, site))
        .unwrap_or("none");
    eprintln!(
        "bf-progress reason={} elapsed_ms={} current_site={} current_key={} current_context={} input_bytes={} output_bytes={} native_operations={} raw_bf_instructions={} rle_instructions={} pointer={} max_pointer={} {}",
        if snapshot.interrupted {
            "interrupt"
        } else {
            "periodic"
        },
        snapshot.elapsed.as_millis(),
        current_site,
        current_key,
        current_context,
        snapshot.input_bytes,
        snapshot.output_bytes,
        snapshot.stats.optimization.executed_native_operations,
        snapshot.stats.executed_instructions,
        snapshot.stats.executed_rle_instructions,
        snapshot.pointer,
        snapshot.stats.max_pointer,
        memory_metrics(),
    );
    for (rank, hot) in snapshot.hot_sites.iter().enumerate() {
        let metadata = map.and_then(|map| map.sites.iter().find(|site| site.id == hot.site));
        let context = profile_context(map, hot.site).unwrap_or("none");
        eprintln!(
            "bf-progress-hot rank={} site={} key={} context={} samples={} fast_operations={} raw_bf_instructions={} pointer_distance={} function={:?}",
            rank + 1,
            hot.site.0,
            metadata.map_or("unknown", |site| site.stable_key.as_str()),
            context,
            hot.samples,
            hot.counters.fast_operations,
            hot.counters.raw_bf_instructions,
            hot.counters.pointer_distance,
            profile_function_name(map, hot.site).unwrap_or("none"),
        );
    }
}

fn profile_context(map: Option<&ProfileMap>, site: bf_interpreter::ProfileSiteId) -> Option<&str> {
    let map = map?;
    let mut current = Some(site);
    while let Some(id) = current {
        let metadata = map.sites.iter().find(|metadata| metadata.id == id)?;
        if metadata.kind == "continuation"
            || metadata.stable_key.starts_with("abi.dispatch.case.")
            || metadata.stable_key.starts_with("abi.portal.router.global.")
        {
            return Some(metadata.stable_key.as_str());
        }
        current = metadata.parent;
    }
    None
}

fn profile_function_name(
    map: Option<&ProfileMap>,
    site: bf_interpreter::ProfileSiteId,
) -> Option<&str> {
    let map = map?;
    let mut current = Some(site);
    while let Some(id) = current {
        let metadata = map.sites.iter().find(|metadata| metadata.id == id)?;
        if metadata.kind == "function" {
            return Some(&metadata.label);
        }
        current = metadata.parent;
    }
    None
}

fn memory_metrics() -> String {
    let Ok(status) = fs::read_to_string("/proc/self/status") else {
        return "rss_kib=unknown hwm_kib=unknown vm_kib=unknown".into();
    };
    let value = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|line| line.split_ascii_whitespace().next())
            .unwrap_or("unknown")
    };
    format!(
        "rss_kib={} hwm_kib={} vm_kib={}",
        value("VmRSS:"),
        value("VmHWM:"),
        value("VmSize:"),
    )
}

fn print_timings(timings: Timings, cli: CliTimings) {
    eprintln!("source_read_ns={}", cli.source_read.as_nanos());
    eprintln!("profile_map_read_ns={}", cli.profile_map_read.as_nanos());
    eprintln!("parse_ns={}", timings.parse.as_nanos());
    eprintln!("fast_ir_build_ns={}", timings.fast_ir_build.as_nanos());
    eprintln!("execute_ns={}", timings.execute.as_nanos());
    eprintln!("output_write_ns={}", cli.output_write.as_nanos());
    eprintln!("process_total_ns={}", cli.process_total.as_nanos());
}

fn render_text_report(
    result: &RunResult,
    profile: &ProfileResult,
    map: &ProfileMap,
    cli: CliTimings,
) -> String {
    let timings = result.timings.unwrap_or_default();
    let mode = if profile.sampling_interval.is_some() {
        "sample"
    } else if profile.clock_reads != 0 {
        "exact"
    } else {
        "counters"
    };
    let mut output = String::new();
    output.push_str("profile artifact\n");
    output.push_str(&format!("mode={mode}\n"));
    output.push_str(&format!("hash_kind={:?}\n", map.bf.hash_kind));
    output.push_str(&format!("source_read_ns={}\n", cli.source_read.as_nanos()));
    output.push_str(&format!(
        "profile_map_read_ns={}\n",
        cli.profile_map_read.as_nanos()
    ));
    output.push_str(&format!("parse_ns={}\n", timings.parse.as_nanos()));
    output.push_str(&format!(
        "fast_ir_build_ns={}\n",
        timings.fast_ir_build.as_nanos()
    ));
    output.push_str(&format!("execute_ns={}\n", timings.execute.as_nanos()));
    output.push_str(&format!(
        "output_write_ns={}\n",
        cli.output_write.as_nanos()
    ));
    output.push_str(&format!(
        "process_total_ns={}\n",
        cli.process_total.as_nanos()
    ));
    output.push_str(&format!("total_samples={}\n", profile.total_samples));
    output.push_str(&format!("clock_reads={}\n", profile.clock_reads));
    output.push_str(&format!(
        "executed_instructions={}\nexecuted_rle_instructions={}\nmax_pointer={}\n",
        result.stats.executed_instructions,
        result.stats.executed_rle_instructions,
        result.stats.max_pointer,
    ));
    output.push_str(&format!(
        "native_operations={} rle_operations={} clear_loops={} scan_loops={} scan_steps={} transfer_loops={} transfer_iterations={} remote_transfer_loops={} remote_transfer_iterations={} remote_transfer_fallbacks={}\n",
        result.stats.optimization.executed_native_operations,
        result.stats.optimization.rle_operations,
        result.stats.optimization.clear_loops,
        result.stats.optimization.scan_loops,
        result.stats.optimization.scan_steps,
        result.stats.optimization.transfer_loops,
        result.stats.optimization.transfer_iterations,
        result.stats.optimization.remote_transfer_loops,
        result.stats.optimization.remote_transfer_iterations,
        result.stats.optimization.remote_transfer_fallbacks,
    ));
    let duration_sum = profile
        .sites
        .iter()
        .map(|site| site.exclusive_time.as_nanos())
        .sum::<u128>();
    output.push_str(&format!(
        "exclusive_duration_sum_ns={duration_sum} execute_duration_difference_ns={}\n",
        timings.execute.as_nanos() as i128 - duration_sum as i128
    ));
    output.push_str("site tree\n");
    let inclusive = inclusive_durations(profile, map);
    render_site_children(None, 0, profile, map, &inclusive, duration_sum, &mut output);
    output
}

fn render_json_report(
    result: &RunResult,
    profile: &ProfileResult,
    map: &ProfileMap,
    cli: CliTimings,
) -> Result<String, serde_json::Error> {
    let timings = result.timings.unwrap_or_default();
    let inclusive = inclusive_durations(profile, map);
    let static_counts = static_instruction_counts(map);
    let attributed_duration_ns = profile
        .sites
        .iter()
        .map(|site| site.exclusive_time.as_nanos())
        .sum::<u128>();
    let sites = profile
        .sites
        .iter()
        .map(|site| {
            let metadata = map
                .sites
                .iter()
                .find(|metadata| metadata.id == site.site)
                .expect("validated map contains every profiled site");
            json!({
                "id": site.site.0,
                "parent": metadata.parent.map(|parent| parent.0),
                "kind": metadata.kind,
                "stable_key": metadata.stable_key,
                "label": metadata.label,
                "source": metadata.source,
                "attributes": metadata.attributes,
                "static_bf_instructions": static_counts[&site.site.0].0,
                "inclusive_static_bf_instructions": static_counts[&site.site.0].1,
                "exclusive_duration_ns": duration_json(site.exclusive_time),
                "inclusive_duration_ns": duration_json(inclusive[&site.site.0]),
                "wall_percent": duration_percent(
                    inclusive[&site.site.0].as_nanos(),
                    profile.measured_execute_time.as_nanos(),
                ),
                "attributed_percent": duration_percent(
                    inclusive[&site.site.0].as_nanos(),
                    attributed_duration_ns,
                ),
                "samples": site.samples,
                "low_confidence": profile.sampling_interval.is_some() && site.samples < 20,
                "profile_block_executions": site.profile_block_executions,
                "counters": counters_json(site.counters),
            })
        })
        .collect::<Vec<_>>();
    let report = json!({
        "format": "bfc-bf-profile-report",
        "version": if map.bf.hash_kind == bf_profiling::BfHashKind::EncodedSource { 2 } else { 1 },
        "interpreter": {
            "package_version": env!("CARGO_PKG_VERSION"),
        },
        "artifact": {
            "instruction_count": map.bf.instruction_count,
            "fnv1a64": format!("{:016x}", map.bf.fnv1a64.0),
            "hash_kind": map.bf.hash_kind,
            "files": map.files,
        },
        "phase_timings_ns": {
            "source_read": duration_json(cli.source_read),
            "profile_map_read": duration_json(cli.profile_map_read),
            "parse": duration_json(timings.parse),
            "fast_ir_build": duration_json(timings.fast_ir_build),
            "execute": duration_json(timings.execute),
            "output_write": duration_json(cli.output_write),
            "process_total": duration_json(cli.process_total),
        },
        "run_stats": {
            "executed_instructions": result.stats.executed_instructions,
            "executed_rle_instructions": result.stats.executed_rle_instructions,
            "max_pointer": result.stats.max_pointer,
            "optimization": {
                "remote_transfer_loops": result.stats.optimization.remote_transfer_loops,
                "remote_transfer_iterations": result.stats.optimization.remote_transfer_iterations,
                "remote_transfer_fallbacks": result.stats.optimization.remote_transfer_fallbacks,
                "executed_native_operations": result.stats.optimization.executed_native_operations,
                "rle_operations": result.stats.optimization.rle_operations,
                "clear_loops": result.stats.optimization.clear_loops,
                "scan_loops": result.stats.optimization.scan_loops,
                "scan_steps": result.stats.optimization.scan_steps,
                "transfer_loops": result.stats.optimization.transfer_loops,
                "transfer_iterations": result.stats.optimization.transfer_iterations,
            },
        },
        "profile": {
            "total_samples": profile.total_samples,
            "sampling_interval_ns": profile.sampling_interval.map(duration_json),
            "clock_reads": profile.clock_reads,
            "profile_block_executions": profile.profile_block_executions,
            "measured_execute_time_ns": duration_json(profile.measured_execute_time),
            "exclusive_duration_sum_ns": duration_u128_json(attributed_duration_ns),
            "execute_duration_difference_ns": timings.execute.as_nanos() as i128
                - attributed_duration_ns as i128,
            "mixed_provenance_native_operations": profile.mixed_provenance_native_operations,
            "sites": sites,
        }
    });
    serde_json::to_string_pretty(&report).map(|mut json| {
        json.push('\n');
        json
    })
}

fn static_instruction_counts(map: &ProfileMap) -> BTreeMap<u32, (u64, u64)> {
    let parents: BTreeMap<_, _> = map.sites.iter().map(|s| (s.id, s.parent)).collect();
    let mut result: BTreeMap<_, _> = map.sites.iter().map(|s| (s.id.0, (0, 0))).collect();
    for range in &map.ranges {
        let count = range.end - range.start;
        result.get_mut(&range.site.0).unwrap().0 += count;
        let mut current = Some(range.site);
        while let Some(id) = current {
            result.get_mut(&id.0).unwrap().1 += count;
            current = parents[&id];
        }
    }
    result
}

fn inclusive_durations(profile: &ProfileResult, map: &ProfileMap) -> BTreeMap<u32, Duration> {
    let mut result = map
        .sites
        .iter()
        .map(|site| (site.id.0, Duration::ZERO))
        .collect::<BTreeMap<_, _>>();
    for site_profile in &profile.sites {
        let mut current = Some(site_profile.site);
        while let Some(site) = current {
            *result.entry(site.0).or_default() += site_profile.exclusive_time;
            current = map
                .sites
                .iter()
                .find(|metadata| metadata.id == site)
                .and_then(|metadata| metadata.parent);
        }
    }
    result
}

fn render_site_children(
    parent: Option<bf_interpreter::ProfileSiteId>,
    depth: usize,
    profile: &ProfileResult,
    map: &ProfileMap,
    inclusive: &BTreeMap<u32, Duration>,
    attributed_duration_ns: u128,
    output: &mut String,
) {
    let mut children = map
        .sites
        .iter()
        .filter(|site| site.parent == parent)
        .collect::<Vec<_>>();
    children.sort_by_key(|site| std::cmp::Reverse(inclusive[&site.id.0]));
    for metadata in children {
        let site = profile
            .sites
            .iter()
            .find(|profile| profile.site == metadata.id)
            .expect("validated map contains every profiled site");
        let percent = duration_percent(
            inclusive[&site.site.0].as_nanos(),
            profile.measured_execute_time.as_nanos(),
        );
        let attributed_percent =
            duration_percent(inclusive[&site.site.0].as_nanos(), attributed_duration_ns);
        let confidence = if profile.sampling_interval.is_some() && site.samples < 20 {
            " low_confidence"
        } else {
            ""
        };
        output.push_str(&format!(
            "{}{} [{}] inclusive_ns={} exclusive_ns={} percent={percent:.2} attributed_percent={attributed_percent:.2} samples={} fast={} raw={} rle={} entries={}{} label={:?}\n",
            "  ".repeat(depth),
            metadata.stable_key,
            metadata.kind,
            inclusive[&site.site.0].as_nanos(),
            site.exclusive_time.as_nanos(),
            site.samples,
            site.counters.fast_operations,
            site.counters.raw_bf_instructions,
            site.counters.rle_instructions,
            site.profile_block_executions,
            confidence,
            metadata.label,
        ));
        render_site_children(
            Some(metadata.id),
            depth + 1,
            profile,
            map,
            inclusive,
            attributed_duration_ns,
            output,
        );
    }
}

fn counters_json(counters: SiteCounters) -> Value {
    json!({
        "remote_transfer_loops": counters.remote_transfer_loops,
        "remote_transfer_iterations": counters.remote_transfer_iterations,
        "remote_transfer_fallbacks": counters.remote_transfer_fallbacks,
        "fast_operations": counters.fast_operations,
        "raw_bf_instructions": counters.raw_bf_instructions,
        "rle_instructions": counters.rle_instructions,
        "loop_entries": counters.loop_entries,
        "loop_iterations": counters.loop_iterations,
        "rle_operations": counters.rle_operations,
        "clear_loops": counters.clear_loops,
        "scan_loops": counters.scan_loops,
        "scan_steps": counters.scan_steps,
        "transfer_loops": counters.transfer_loops,
        "transfer_iterations": counters.transfer_iterations,
        "input_operations": counters.input_operations,
        "output_operations": counters.output_operations,
        "pointer_distance": counters.pointer_distance,
        "maximum_pointer_observed": counters.maximum_pointer_observed,
    })
}

fn duration_json(duration: Duration) -> Value {
    json!(u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX))
}

fn duration_u128_json(duration: u128) -> Value {
    json!(u64::try_from(duration).unwrap_or(u64::MAX))
}

fn duration_percent(numerator: u128, denominator: u128) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64 * 100.0
    }
}

fn usage(executable: &OsStr) -> String {
    format!(
        "usage: {} [--stats] [--timings] [--unlimited-tape|--limited-tape] \
         [--disable-rle] [--disable-clear] [--disable-scan] [--disable-transfer] \
         [--disable-countdown] [--disable-remote-transfer] [--disable-compare] \
         [--progress-interval 10s] [--no-progress] [--profile-map PATH] [--accept-embedded-profile] \
         [--profile-mode counters|sample|exact] [--profile-sample-interval 1ms] \
         [--profile-output PATH] [--profile-format text|json] <program.bf>\n\
         Accepts ordinary BF and auto-detects @BFCRLE1;/@BFCRLE2; compressed BF.\n\
         --stats reports exact per-command BF counts as executed_instructions, even with optimizations enabled.\n\
         --disable-rle executes each BF command separately and disables all optimizations.\n\
         --disable-clear also bypasses the old comparison idiom; CompareSlide remains enabled.\n\
         --disable-scan and --disable-transfer each also bypass RemoteTransfer.\n\
         --disable-countdown bypasses nested countdown folding.\n\
         --disable-compare bypasses both comparison-loop idioms.\n\
         --disable-remote-transfer bypasses scan-bearing remote transfers.\n\
         These flags can be combined; optimizations with disabled prerequisites are bypassed.",
        executable.to_string_lossy()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_independent_optimization_bypasses() {
        let flags = [
            "--disable-rle",
            "--disable-clear",
            "--disable-scan",
            "--disable-transfer",
            "--disable-countdown",
            "--disable-compare",
            "--disable-remote-transfer",
        ];
        for mask in 0..128 {
            let mut arguments = vec![OsString::from("program.bf")];
            for (bit, flag) in flags.iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    arguments.push((*flag).into());
                }
            }
            let options = parse_arguments(OsStr::new("bf-interpreter"), arguments).unwrap();
            let disabled = [
                options.disable_rle,
                options.disable_clear,
                options.disable_scan,
                options.disable_transfer,
                options.disable_countdown,
                options.disable_compare,
                options.disable_remote_transfer,
            ];
            for (bit, actual) in disabled.iter().enumerate() {
                assert_eq!(
                    *actual,
                    mask & (1 << bit) != 0,
                    "mask={mask} flag={}",
                    flags[bit]
                );
            }
            assert_eq!(options.program_path, PathBuf::from("program.bf"));
        }
    }

    #[test]
    fn parses_sampling_intervals() {
        assert_eq!(
            parse_duration(OsStr::new("1ms")),
            Ok(Duration::from_millis(1))
        );
        assert_eq!(
            parse_duration(OsStr::new("250us")),
            Ok(Duration::from_micros(250))
        );
        assert!(parse_duration(OsStr::new("0ms")).is_err());
        assert!(parse_duration(OsStr::new("1")).is_err());
    }

    #[test]
    fn duration_percent_handles_attributed_and_empty_denominators() {
        assert_eq!(duration_percent(1, 4), 25.0);
        assert_eq!(duration_percent(1, 0), 0.0);
    }

    #[test]
    fn text_site_report_distinguishes_wall_and_attributed_percent() {
        let site = bf_interpreter::ProfileSiteId(0);
        let map = ProfileMap {
            format: bf_profiling::PROFILE_MAP_FORMAT.to_owned(),
            version: bf_profiling::PROFILE_MAP_VERSION,
            bf: bf_profiling::bf_identity(b""),
            files: vec![],
            sites: vec![bf_profiling::ProfileSite {
                id: site,
                parent: None,
                kind: "artifact".into(),
                stable_key: "artifact.root".into(),
                label: "artifact".into(),
                source: None,
                attributes: BTreeMap::new(),
            }],
            ranges: vec![],
        };
        let profile = ProfileResult {
            sites: vec![bf_interpreter::SiteProfile {
                site,
                counters: SiteCounters::default(),
                samples: 0,
                exclusive_time: Duration::from_nanos(25),
                profile_block_executions: 1,
            }],
            total_samples: 0,
            sampling_interval: None,
            clock_reads: 2,
            profile_block_executions: 1,
            measured_execute_time: Duration::from_nanos(100),
            mixed_provenance_native_operations: 0,
        };
        let inclusive = inclusive_durations(&profile, &map);
        let mut output = String::new();
        render_site_children(None, 0, &profile, &map, &inclusive, 25, &mut output);

        assert!(output.contains("percent=25.00 attributed_percent=100.00"));
    }
}
