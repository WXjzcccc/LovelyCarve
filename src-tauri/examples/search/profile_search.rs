//! Where the time of a global search goes: a sampling profile of every thread.
//!
//! Usage (Windows x64; build with line tables, see `docs/PERFORMANCE.md`):
//!
//! ```text
//! profile_search <image> <work_dir> [options]
//! --keys a,b           Comma-separated keywords (default: password)
//! --regex R            Regular expression (repeatable)
//! --hex H              Hex pattern (repeatable)
//! --codepages A,B      Encodings (default: UTF-8, GBK, UTF-16LE, UTF-16BE)
//! --partitions K,L     Restrict the scan to these volume keys
//! --no-deleted         Exclude deleted files
//! --workers N          Scan workers (default: one per logical core)
//! --readers N          Reads to keep in flight (default: the engine's target)
//! --repeat N           Searches to run and profile together (default: 1)
//! --interval-us N      Time between two sweeps over the threads (default: 2000)
//! --rows N             Rows printed per table (default: 45)
//! ```
//!
//! `<work_dir>` is a working directory that `bench_global_search` prepared for
//! the image: the case and its volume indexes are reused as they are.
//!
//! The search runs through `run_global_search`, the engine entry point, while
//! one more thread suspends every other thread of the process in turn, unwinds
//! its stack and resumes it. A thread is sampled wherever it is: computing,
//! inside a read, waiting for a lock or for work. The report separates the
//! samples that wait from the ones that run and names, for both, the functions
//! by their own and their inclusive samples, with inlined functions resolved
//! from the PDB, the hottest source lines, and for the samples spent in the
//! system (heap, copies, reads, waits) the function of this program that asked.

#[cfg(all(windows, target_arch = "x86_64"))]
fn main() -> anyhow::Result<()> {
    profiler::main()
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn main() {
    eprintln!("profile_search samples threads with Windows x64 APIs only");
    std::process::exit(2);
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod profiler {
    use std::collections::{HashMap, HashSet};
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use anyhow::Context as _;
    use lovelycarve_lib::core::filesystem::evidence_session::EvidenceSession;
    use lovelycarve_lib::core::search::global_search::{
        self, GlobalSearchOptions, GlobalSearchParams, GlobalSearchScope, ScanTuning,
    };
    use lovelycarve_lib::core::search::global_search_store;
    use lovelycarve_lib::core::search::keyword::keyword_pattern::{
        normalize_patterns, PatternKind, SearchPattern,
    };
    use lovelycarve_lib::core::search::keyword::keyword_search::{describe_issues, MatcherSet};
    use tokio_util::sync::CancellationToken;
    use winapi::um::winnt::{CONTEXT, CONTEXT_FULL};

    type Handle = *mut c_void;

    /// The evidence id `bench_global_search` indexes under.
    const BENCH_IMAGE_ID: &str = "bench";
    /// Frames kept of each sample.
    const DEPTH: usize = 72;
    /// How often the thread list is read again.
    const REFRESH: Duration = Duration::from_millis(100);
    /// `TH32CS_SNAPTHREAD`.
    const SNAPSHOT_THREADS: u32 = 0x4;
    /// `THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION`.
    const THREAD_ACCESS: u32 = 0x0002 | 0x0008 | 0x0040;
    /// `THREAD_PRIORITY_HIGHEST`.
    const PRIORITY_HIGHEST: i32 = 2;
    /// `SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS | SYMOPT_LOAD_LINES`.
    const SYMBOL_OPTIONS: u32 = 0x2 | 0x4 | 0x10;
    /// Bytes of a symbol name read back.
    const NAME_BYTES: usize = 1024;

    /// `THREADENTRY32`.
    #[repr(C)]
    struct ThreadEntry {
        size: u32,
        usage: u32,
        thread_id: u32,
        owner_process_id: u32,
        base_priority: i32,
        delta_priority: i32,
        flags: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn GetCurrentProcessId() -> u32;
        fn GetCurrentThread() -> Handle;
        fn GetCurrentThreadId() -> u32;
        fn SetThreadPriority(thread: Handle, priority: i32) -> i32;
        fn OpenThread(access: u32, inherit: i32, thread_id: u32) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn SuspendThread(thread: Handle) -> u32;
        fn ResumeThread(thread: Handle) -> u32;
        fn GetThreadContext(thread: Handle, context: *mut CONTEXT) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> Handle;
        fn Thread32First(snapshot: Handle, entry: *mut ThreadEntry) -> i32;
        fn Thread32Next(snapshot: Handle, entry: *mut ThreadEntry) -> i32;
        fn RtlLookupFunctionEntry(
            pc: u64,
            image_base: *mut u64,
            history: *mut c_void,
        ) -> *mut c_void;
        fn RtlVirtualUnwind(
            handler_type: u32,
            image_base: u64,
            pc: u64,
            function_entry: *mut c_void,
            context: *mut CONTEXT,
            handler_data: *mut *mut c_void,
            establisher_frame: *mut u64,
            context_pointers: *mut c_void,
        ) -> *mut c_void;
    }

    /// `SYMBOL_INFO`, followed in memory by the rest of the name.
    #[repr(C)]
    struct SymbolInfo {
        size_of_struct: u32,
        type_index: u32,
        reserved: [u64; 2],
        index: u32,
        size: u32,
        mod_base: u64,
        flags: u32,
        value: u64,
        address: u64,
        register: u32,
        scope: u32,
        tag: u32,
        name_len: u32,
        max_name_len: u32,
        name: [u8; 1],
    }

    /// `IMAGEHLP_LINE64`.
    #[repr(C)]
    struct ImagehlpLine64 {
        size_of_struct: u32,
        key: *mut c_void,
        line_number: u32,
        file_name: *const u8,
        address: u64,
    }

    #[link(name = "dbghelp")]
    unsafe extern "system" {
        fn SymSetOptions(options: u32) -> u32;
        fn SymInitializeW(process: Handle, search_path: *const u16, invade: i32) -> i32;
        fn SymFromAddr(
            process: Handle,
            address: u64,
            displacement: *mut u64,
            symbol: *mut SymbolInfo,
        ) -> i32;
        fn SymGetLineFromAddr64(
            process: Handle,
            address: u64,
            displacement: *mut u32,
            line: *mut ImagehlpLine64,
        ) -> i32;
        fn SymAddrIncludeInlineTrace(process: Handle, address: u64) -> u32;
        fn SymQueryInlineTrace(
            process: Handle,
            start_address: u64,
            start_context: u32,
            start_return_address: u64,
            current_address: u64,
            current_context: *mut u32,
            current_frame_index: *mut u32,
        ) -> i32;
        fn SymFromInlineContext(
            process: Handle,
            address: u64,
            inline_context: u32,
            displacement: *mut u64,
            symbol: *mut SymbolInfo,
        ) -> i32;
        fn SymGetLineFromInlineContext(
            process: Handle,
            address: u64,
            inline_context: u32,
            module_base: u64,
            displacement: *mut u32,
            line: *mut ImagehlpLine64,
        ) -> i32;
    }

    /// `CONTEXT` must be 16-byte aligned for `GetThreadContext`.
    #[repr(C, align(16))]
    struct AlignedContext(CONTEXT);

    /// What the sampling thread collected.
    struct Samples {
        /// One record per sample: the thread id, the number of frames, then
        /// the return addresses, innermost first.
        records: Vec<u64>,
        sweeps: u64,
        threads: HashSet<u32>,
    }

    /// The stack of `thread`, innermost first, into `frames`; the number of
    /// frames written.
    ///
    /// # Safety
    ///
    /// `thread` is an open handle to a thread of this process other than the
    /// calling one, with the rights in [`THREAD_ACCESS`].
    unsafe fn capture(thread: Handle, frames: &mut [u64; DEPTH]) -> usize {
        let mut depth = 0;
        // SAFETY: nothing between suspending and resuming allocates or takes a
        // lock, since the suspended thread may hold the heap lock; the stack
        // that is unwound belongs to this process.
        unsafe {
            if SuspendThread(thread) == u32::MAX {
                return 0;
            }
            let mut context: AlignedContext = std::mem::zeroed();
            context.0.ContextFlags = CONTEXT_FULL;
            if GetThreadContext(thread, &mut context.0) != 0 {
                while depth < DEPTH && context.0.Rip != 0 {
                    let pc = context.0.Rip;
                    frames[depth] = pc;
                    depth += 1;
                    let mut image_base = 0u64;
                    let entry = RtlLookupFunctionEntry(pc, &mut image_base, std::ptr::null_mut());
                    if entry.is_null() {
                        // A leaf function: the return address is on top.
                        let rsp = context.0.Rsp;
                        if rsp == 0 {
                            break;
                        }
                        context.0.Rip = *(rsp as *const u64);
                        context.0.Rsp = rsp + 8;
                    } else {
                        let mut handler_data = std::ptr::null_mut();
                        let mut establisher = 0u64;
                        RtlVirtualUnwind(
                            0,
                            image_base,
                            pc,
                            entry,
                            &mut context.0,
                            &mut handler_data,
                            &mut establisher,
                            std::ptr::null_mut(),
                        );
                    }
                }
            }
            ResumeThread(thread);
        }
        depth
    }

    /// Open the threads of this process that `threads` does not hold yet and
    /// close the ones that are gone. The calling thread is left out.
    fn refresh_threads(threads: &mut Vec<(u32, Handle)>, seen: &mut HashSet<u32>) {
        // SAFETY: plain Win32 calls on handles this function opens and closes;
        // the entry structure is sized as the API expects.
        unsafe {
            let process_id = GetCurrentProcessId();
            let own_thread = GetCurrentThreadId();
            let snapshot = CreateToolhelp32Snapshot(SNAPSHOT_THREADS, 0);
            if snapshot.is_null() || snapshot as isize == -1 {
                return;
            }
            let mut alive: HashSet<u32> = HashSet::new();
            let mut entry: ThreadEntry = std::mem::zeroed();
            entry.size = std::mem::size_of::<ThreadEntry>() as u32;
            let mut more = Thread32First(snapshot, &mut entry) != 0;
            while more {
                if entry.owner_process_id == process_id && entry.thread_id != own_thread {
                    alive.insert(entry.thread_id);
                }
                more = Thread32Next(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
            threads.retain(|&(thread_id, handle)| {
                let keep = alive.contains(&thread_id);
                if !keep {
                    CloseHandle(handle);
                }
                keep
            });
            for thread_id in alive {
                if threads.iter().any(|&(known, _)| known == thread_id) {
                    continue;
                }
                let handle = OpenThread(THREAD_ACCESS, 0, thread_id);
                if !handle.is_null() {
                    threads.push((thread_id, handle));
                    seen.insert(thread_id);
                }
            }
        }
    }

    /// Sample every other thread of the process every `interval` until `stop`
    /// is set.
    fn sample(stop: &AtomicBool, interval: Duration) -> Samples {
        // SAFETY: raises the priority of the calling thread only.
        unsafe { SetThreadPriority(GetCurrentThread(), PRIORITY_HIGHEST) };
        let mut threads: Vec<(u32, Handle)> = Vec::new();
        let mut seen = HashSet::new();
        let mut records: Vec<u64> = Vec::with_capacity(1 << 24);
        let mut sweeps = 0u64;
        let mut refreshed: Option<Instant> = None;
        while !stop.load(Ordering::Relaxed) {
            if refreshed.is_none_or(|at| at.elapsed() >= REFRESH) {
                refresh_threads(&mut threads, &mut seen);
                refreshed = Some(Instant::now());
            }
            for &(thread_id, handle) in &threads {
                let mut frames = [0u64; DEPTH];
                // SAFETY: the handle was opened by `refresh_threads` for a
                // thread other than this one and is still open.
                let depth = unsafe { capture(handle, &mut frames) };
                if depth > 0 {
                    records.push(u64::from(thread_id));
                    records.push(depth as u64);
                    records.extend_from_slice(&frames[..depth]);
                }
            }
            sweeps += 1;
            std::thread::sleep(interval);
        }
        for (_, handle) in threads {
            // SAFETY: the handle was opened by `refresh_threads`.
            unsafe { CloseHandle(handle) };
        }
        Samples {
            records,
            sweeps,
            threads: seen,
        }
    }

    /// Names and source lines of addresses, from the program's PDB.
    struct Symbols {
        process: Handle,
        /// The functions at an address, innermost first: the inlined ones,
        /// then the function the code belongs to.
        frames: HashMap<u64, Vec<String>>,
    }

    impl Symbols {
        /// Symbols of this process, searched for next to the program (where
        /// Cargo puts its PDB) and in `_NT_SYMBOL_PATH`.
        fn new() -> Self {
            use std::os::windows::ffi::OsStrExt;
            let mut search = std::env::current_exe()
                .ok()
                .and_then(|program| program.parent().map(|folder| folder.as_os_str().to_owned()))
                .unwrap_or_default();
            if let Some(path) = std::env::var_os("_NT_SYMBOL_PATH") {
                search.push(";");
                search.push(path);
            }
            let search: Vec<u16> = search.encode_wide().chain(std::iter::once(0)).collect();
            // SAFETY: initialises dbghelp for this process once, with a
            // NUL-terminated search path that outlives the call.
            let process = unsafe {
                SymSetOptions(SYMBOL_OPTIONS);
                let process = GetCurrentProcess();
                SymInitializeW(process, search.as_ptr(), 1);
                process
            };
            Self {
                process,
                frames: HashMap::new(),
            }
        }

        /// Reads one symbol name with `lookup`, which fills the structure it
        /// is given and returns whether it found a symbol.
        fn read_name(lookup: impl FnOnce(*mut SymbolInfo) -> bool) -> Option<String> {
            let words = (std::mem::size_of::<SymbolInfo>() + NAME_BYTES) / 8 + 1;
            let mut buffer = vec![0u64; words];
            let symbol = buffer.as_mut_ptr().cast::<SymbolInfo>();
            // SAFETY: the buffer holds the structure and `NAME_BYTES` more.
            unsafe {
                (*symbol).size_of_struct = std::mem::size_of::<SymbolInfo>() as u32;
                (*symbol).max_name_len = NAME_BYTES as u32;
                if !lookup(symbol) {
                    return None;
                }
                let length = ((*symbol).name_len as usize).min(NAME_BYTES);
                let bytes = std::slice::from_raw_parts((*symbol).name.as_ptr(), length);
                Some(String::from_utf8_lossy(bytes).into_owned())
            }
        }

        /// The inline context of the innermost function inlined at `address`
        /// and the number of functions inlined there.
        fn inline_trace(&self, address: u64) -> Option<(u32, u32)> {
            // SAFETY: dbghelp calls with out-parameters that live on this
            // frame.
            unsafe {
                let count = SymAddrIncludeInlineTrace(self.process, address);
                if count == 0 {
                    return None;
                }
                let (mut context, mut index) = (0u32, 0u32);
                let found = SymQueryInlineTrace(
                    self.process,
                    address,
                    0,
                    address,
                    address,
                    &mut context,
                    &mut index,
                );
                (found != 0).then_some((context, count))
            }
        }

        /// The functions at `address`, innermost first.
        fn functions(&mut self, address: u64) -> &[String] {
            if !self.frames.contains_key(&address) {
                let mut names = Vec::new();
                if let Some((context, count)) = self.inline_trace(address) {
                    for inlined in 0..count {
                        let name = Self::read_name(|symbol| {
                            let mut displacement = 0u64;
                            // SAFETY: `symbol` is the buffer `read_name` made.
                            unsafe {
                                SymFromInlineContext(
                                    self.process,
                                    address,
                                    context + inlined,
                                    &mut displacement,
                                    symbol,
                                ) != 0
                            }
                        });
                        names.extend(name);
                    }
                }
                let name = Self::read_name(|symbol| {
                    let mut displacement = 0u64;
                    // SAFETY: `symbol` is the buffer `read_name` made.
                    unsafe { SymFromAddr(self.process, address, &mut displacement, symbol) != 0 }
                });
                names.push(name.unwrap_or_else(|| format!("{address:#x}")));
                self.frames.insert(address, names);
            }
            &self.frames[&address]
        }

        /// The source line of the innermost function at `address`.
        fn line(&self, address: u64) -> Option<String> {
            let mut line = ImagehlpLine64 {
                size_of_struct: std::mem::size_of::<ImagehlpLine64>() as u32,
                key: std::ptr::null_mut(),
                line_number: 0,
                file_name: std::ptr::null(),
                address: 0,
            };
            let mut displacement = 0u32;
            // SAFETY: dbghelp fills `line`; its file name is copied before the
            // next dbghelp call.
            unsafe {
                let found = match self.inline_trace(address) {
                    Some((context, _)) => SymGetLineFromInlineContext(
                        self.process,
                        address,
                        context,
                        0,
                        &mut displacement,
                        &mut line,
                    ),
                    None => {
                        SymGetLineFromAddr64(self.process, address, &mut displacement, &mut line)
                    }
                };
                if found == 0 || line.file_name.is_null() {
                    return None;
                }
                let file = std::ffi::CStr::from_ptr(line.file_name.cast()).to_string_lossy();
                let mut parts = file.rsplit(['\\', '/']);
                let name = parts.next().unwrap_or_default();
                let directory = parts.next().unwrap_or_default();
                Some(format!("{directory}/{name}:{}", line.line_number))
            }
        }
    }

    /// Whether `name` is code of this program or of a crate it reads through,
    /// as opposed to the system, the C runtime, the standard library and the
    /// crates that only park threads.
    fn is_program_code(name: &str) -> bool {
        const RUNTIME: [&str; 10] = [
            "alloc::",
            "core::",
            "std::",
            "hashbrown::",
            "parking_lot::",
            "parking_lot_core::",
            "lock_api::",
            "crossbeam_",
            "rayon_core::",
            "rayon::",
        ];
        name.contains("::") && !RUNTIME.iter().any(|prefix| name.starts_with(prefix))
    }

    /// Whether a thread whose innermost function is `leaf` is blocked waiting
    /// (for a lock, a condition, a timer), as opposed to running or reading.
    fn is_wait(leaf: &str) -> bool {
        const WAITS: [&str; 9] = [
            "WaitForAlertByThreadId",
            "WaitForSingleObject",
            "WaitForMultipleObjects",
            "WaitForKeyedEvent",
            "DelayExecution",
            "RemoveIoCompletion",
            "WaitOnAddress",
            "WaitForWorkViaWorkerFactory",
            "SignalAndWait",
        ];
        WAITS.iter().any(|wait| leaf.contains(wait))
    }

    struct Args {
        image: String,
        work_dir: PathBuf,
        keys: Vec<String>,
        regexes: Vec<String>,
        hexes: Vec<String>,
        codepages: Vec<String>,
        partitions: Vec<String>,
        search_deleted: bool,
        workers: Option<usize>,
        readers: Option<usize>,
        repeat: usize,
        interval: Duration,
        rows: usize,
    }

    fn split_list(value: &str) -> Vec<String> {
        value
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn parse_args() -> anyhow::Result<Args> {
        const USAGE: &str = "usage: profile_search <image> <work_dir> [options]";
        let mut raw = std::env::args().skip(1);
        let image = raw.next().context(USAGE)?;
        let work_dir = PathBuf::from(raw.next().context(USAGE)?);
        let mut args = Args {
            image,
            work_dir,
            keys: Vec::new(),
            regexes: Vec::new(),
            hexes: Vec::new(),
            codepages: split_list("UTF-8,GBK,UTF-16LE,UTF-16BE"),
            partitions: Vec::new(),
            search_deleted: true,
            workers: None,
            readers: None,
            repeat: 1,
            interval: Duration::from_micros(2000),
            rows: 45,
        };
        while let Some(flag) = raw.next() {
            let mut value =
                |name: &str| raw.next().with_context(|| format!("{name} needs a value"));
            match flag.as_str() {
                "--keys" => args.keys = split_list(&value("--keys")?),
                "--regex" => args.regexes.push(value("--regex")?),
                "--hex" => args.hexes.push(value("--hex")?),
                "--codepages" => args.codepages = split_list(&value("--codepages")?),
                "--partitions" => args.partitions = split_list(&value("--partitions")?),
                "--no-deleted" => args.search_deleted = false,
                "--workers" => args.workers = Some(value("--workers")?.parse()?),
                "--readers" => args.readers = Some(value("--readers")?.parse()?),
                "--repeat" => args.repeat = value("--repeat")?.parse::<usize>()?.max(1),
                "--interval-us" => {
                    args.interval = Duration::from_micros(value("--interval-us")?.parse()?);
                }
                "--rows" => args.rows = value("--rows")?.parse()?,
                other => anyhow::bail!("unknown option {other}\n{USAGE}"),
            }
        }
        if args.keys.is_empty() && args.regexes.is_empty() && args.hexes.is_empty() {
            args.keys.push("password".to_string());
        }
        Ok(args)
    }

    /// One table of the report: the `rows` largest counts of `table`, as
    /// shares of `total`.
    fn print_table(title: &str, table: &HashMap<String, usize>, total: usize, rows: usize) {
        println!("\n== {title} ==");
        let mut sorted: Vec<_> = table.iter().collect();
        sorted.sort_by(|left, right| right.1.cmp(left.1).then_with(|| left.0.cmp(right.0)));
        for (name, samples) in sorted.into_iter().take(rows) {
            let name: String = name.chars().take(190).collect();
            println!(
                "{:6.2}%  {name}",
                *samples as f64 * 100.0 / total.max(1) as f64
            );
        }
    }

    fn report(samples: &Samples, elapsed: Duration, rows: usize) {
        let mut symbols = Symbols::new();
        let mut waiting_by: HashMap<String, usize> = HashMap::new();
        let mut own: HashMap<String, usize> = HashMap::new();
        let mut inclusive: HashMap<String, usize> = HashMap::new();
        let mut lines: HashMap<String, usize> = HashMap::new();
        let mut asked_by: HashMap<String, usize> = HashMap::new();
        let (mut total, mut waiting, mut running) = (0usize, 0usize, 0usize);
        let mut cursor = 0;
        let records = &samples.records;
        while cursor + 2 <= records.len() {
            let depth = records[cursor + 1] as usize;
            let frames = &records[cursor + 2..cursor + 2 + depth];
            cursor += 2 + depth;
            total += 1;
            let mut names: Vec<String> = Vec::with_capacity(depth + 8);
            for (level, &address) in frames.iter().enumerate() {
                // A return address points after its call.
                let lookup = if level == 0 {
                    address
                } else {
                    address.saturating_sub(1)
                };
                names.extend(symbols.functions(lookup).iter().cloned());
            }
            let Some(leaf) = names.first() else {
                continue;
            };
            let caller = names
                .iter()
                .find(|name| is_program_code(name))
                .map_or("?", String::as_str);
            if is_wait(leaf) {
                waiting += 1;
                *waiting_by.entry(caller.to_string()).or_default() += 1;
                continue;
            }
            running += 1;
            *own.entry(leaf.clone()).or_default() += 1;
            if let Some(line) = symbols.line(frames[0]) {
                *lines.entry(line).or_default() += 1;
            }
            if !is_program_code(leaf) {
                *asked_by.entry(format!("{caller}  <-  {leaf}")).or_default() += 1;
            }
            let distinct: HashSet<&String> = names.iter().collect();
            for name in distinct {
                *inclusive.entry(name.clone()).or_default() += 1;
            }
        }
        println!(
            "\n{total} samples of {} threads in {} sweeps over {:.2} s: {running} running or \
             reading ({:.1} threads on average), {waiting} waiting",
            samples.threads.len(),
            samples.sweeps,
            elapsed.as_secs_f64(),
            running as f64 / samples.sweeps.max(1) as f64,
        );
        print_table(
            "waiting samples by the function that waits (share of all samples)",
            &waiting_by,
            total,
            rows,
        );
        print_table(
            "own samples (share of running samples)",
            &own,
            running,
            rows,
        );
        print_table("inclusive samples", &inclusive, running, rows + rows / 2);
        print_table("source lines (own samples)", &lines, running, rows);
        print_table(
            "system, heap, copies and runtime by the function that asked",
            &asked_by,
            running,
            rows,
        );
    }

    pub(super) fn main() -> anyhow::Result<()> {
        tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
            )
            .init();
        let args = parse_args()?;
        let case_dir = args.work_dir.join("case");
        anyhow::ensure!(
            case_dir.is_dir(),
            "{} holds no case: prepare it with bench_global_search first",
            args.work_dir.display()
        );
        let image = Arc::new(EvidenceSession::open_with_id(
            BENCH_IMAGE_ID.to_string(),
            &args.image,
        )?);
        let options = GlobalSearchOptions {
            patterns: args
                .hexes
                .iter()
                .map(|text| SearchPattern::new(PatternKind::Hex, text.as_str()))
                .collect(),
            keys: args.keys.clone(),
            regexes: args.regexes.clone(),
            codepages: args.codepages.clone(),
            match_case: false,
            search_deleted: args.search_deleted,
            search_empty_space: false,
            calc_hash: false,
            scope: GlobalSearchScope {
                partitions: args.partitions.clone(),
                tags: Vec::new(),
                ..GlobalSearchScope::default()
            },
            per_file_cap: 100,
            stop_after_first: false,
            global_cap: 200_000,
        };
        let encodings = global_search::resolve_encodings(&options.codepages)?;
        let patterns = normalize_patterns(&options.patterns, &options.keys, &options.regexes);
        let matchers = MatcherSet::build_patterns(&patterns, false, &encodings)
            .map_err(|issues| anyhow::anyhow!(describe_issues(&patterns, &issues)))?;

        let stop = Arc::new(AtomicBool::new(false));
        let sampler = {
            let stop = Arc::clone(&stop);
            let interval = args.interval;
            std::thread::spawn(move || sample(&stop, interval))
        };
        let started = Instant::now();
        let searched = (0..args.repeat).try_for_each(|run| {
            let search_id = format!("profile-{}-{run}", std::process::id());
            let cancel = CancellationToken::new();
            let on_progress = |_: &global_search::ScanProgress| {};
            let params = GlobalSearchParams {
                image: &image,
                case_dir: &case_dir,
                image_id: BENCH_IMAGE_ID,
                search_id: &search_id,
                options: &options,
                patterns: &patterns,
                matchers: &matchers,
                cancel_flag: &cancel,
                on_progress: &on_progress,
                tuning: ScanTuning {
                    workers: args.workers,
                    readers: args.readers,
                },
            };
            let run_started = Instant::now();
            let summary = global_search::run_global_search(&params)?;
            println!(
                "run {run}: {:.2}s files={}/{} matched_files={} matches={} read_errors={} read={} MiB",
                run_started.elapsed().as_secs_f64(),
                summary.files_scanned,
                summary.files_total,
                summary.matched_file_count,
                summary.total_matches,
                summary.read_errors,
                summary.bytes_scanned >> 20
            );
            global_search_store::delete(&case_dir, BENCH_IMAGE_ID, &search_id)?;
            anyhow::Ok(())
        });
        let elapsed = started.elapsed();
        stop.store(true, Ordering::Relaxed);
        let samples = sampler
            .join()
            .map_err(|_| anyhow::anyhow!("the sampling thread panicked"))?;
        searched?;
        report(&samples, elapsed, args.rows);
        Ok(())
    }
}
