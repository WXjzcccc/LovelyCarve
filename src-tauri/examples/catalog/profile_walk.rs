//! Where the time of a directory walk goes: a sampling profile of one thread.
//!
//! Usage (Windows x64; build with line tables, see `docs/PERFORMANCE.md`):
//!
//! ```text
//! profile_walk <image> <volume key> [rounds]
//! ```
//!
//! Every round opens the image and lists every directory below the volume
//! with one `FsSession`, the way one thread of an index walk does, while a
//! second thread suspends the walking thread about every half millisecond,
//! unwinds its stack and resumes it. The report gives the functions by their
//! own and by their inclusive samples, the hottest source lines, and, for the
//! samples spent in the heap or in copying, the function of this program
//! that asked for it.

#[cfg(all(windows, target_arch = "x86_64"))]
fn main() -> anyhow::Result<()> {
    sampler::main()
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn main() {
    eprintln!("profile_walk samples threads with Windows x64 APIs only");
    std::process::exit(2);
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod sampler {
    use std::collections::{HashMap, HashSet};
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use anyhow::Context as _;
    use lovelycarve_lib::core::filesystem::evidence_session::EvidenceSession;
    use lovelycarve_lib::core::filesystem::tree::fs_tree::{FsSession, NodeKind};
    use winapi::um::winnt::{CONTEXT, CONTEXT_FULL};

    type Handle = *mut c_void;

    /// Frames kept of each sample.
    const DEPTH: usize = 64;
    /// Time between two samples.
    const INTERVAL: Duration = Duration::from_micros(500);
    /// `DUPLICATE_SAME_ACCESS`.
    const SAME_ACCESS: u32 = 2;
    /// `SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS | SYMOPT_LOAD_LINES`.
    const SYMBOL_OPTIONS: u32 = 0x2 | 0x4 | 0x10;
    /// Bytes of a symbol name read back.
    const NAME_BYTES: usize = 1024;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn GetCurrentThread() -> Handle;
        fn DuplicateHandle(
            source_process: Handle,
            source: Handle,
            target_process: Handle,
            target: *mut Handle,
            access: u32,
            inherit: i32,
            options: u32,
        ) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
        fn SuspendThread(thread: Handle) -> u32;
        fn ResumeThread(thread: Handle) -> u32;
        fn GetThreadContext(thread: Handle, context: *mut CONTEXT) -> i32;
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
    }

    /// `CONTEXT` must be 16-byte aligned for `GetThreadContext`.
    #[repr(C, align(16))]
    struct AlignedContext(CONTEXT);

    /// The walking thread, as seen from the sampling thread.
    struct Target(Handle);

    // SAFETY: a thread handle may be used from any thread.
    unsafe impl Send for Target {}

    /// Return addresses of the stack of `thread`, innermost first, taken every
    /// [`INTERVAL`] until `stop` is set.
    fn sample(thread: &Target, stop: &AtomicBool) -> Vec<Vec<u64>> {
        let mut samples = Vec::with_capacity(1 << 16);
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(INTERVAL);
            let mut frames = [0u64; DEPTH];
            let mut depth = 0;
            // SAFETY: the handle stays open while the walk runs. Nothing here
            // allocates or takes a lock while the thread is suspended, since it
            // may hold the heap lock; the stack it unwinds belongs to this
            // process.
            unsafe {
                if SuspendThread(thread.0) == u32::MAX {
                    continue;
                }
                let mut context: AlignedContext = std::mem::zeroed();
                context.0.ContextFlags = CONTEXT_FULL;
                if GetThreadContext(thread.0, &mut context.0) != 0 {
                    while depth < DEPTH && context.0.Rip != 0 {
                        let pc = context.0.Rip;
                        frames[depth] = pc;
                        depth += 1;
                        let mut image_base = 0u64;
                        let entry =
                            RtlLookupFunctionEntry(pc, &mut image_base, std::ptr::null_mut());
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
                ResumeThread(thread.0);
            }
            if depth > 0 {
                samples.push(frames[..depth].to_vec());
            }
        }
        samples
    }

    /// Names and source lines of addresses, from the program's PDB.
    struct Symbols {
        process: Handle,
        names: HashMap<u64, String>,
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
                names: HashMap::new(),
            }
        }

        fn name(&mut self, address: u64) -> String {
            if let Some(name) = self.names.get(&address) {
                return name.clone();
            }
            let words = (std::mem::size_of::<SymbolInfo>() + NAME_BYTES) / 8 + 1;
            let mut buffer = vec![0u64; words];
            let symbol = buffer.as_mut_ptr().cast::<SymbolInfo>();
            let mut displacement = 0u64;
            // SAFETY: the buffer holds the structure and `NAME_BYTES` more.
            let name = unsafe {
                (*symbol).size_of_struct = std::mem::size_of::<SymbolInfo>() as u32;
                (*symbol).max_name_len = NAME_BYTES as u32;
                if SymFromAddr(self.process, address, &mut displacement, symbol) != 0 {
                    let length = ((*symbol).name_len as usize).min(NAME_BYTES);
                    let bytes = std::slice::from_raw_parts((*symbol).name.as_ptr(), length);
                    String::from_utf8_lossy(bytes).into_owned()
                } else {
                    format!("{address:#x}")
                }
            };
            self.names.insert(address, name.clone());
            name
        }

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
                if SymGetLineFromAddr64(self.process, address, &mut displacement, &mut line) == 0
                    || line.file_name.is_null()
                {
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

    /// Whether `name` is code this program brought, as opposed to the system
    /// heap, the C runtime and the standard library's containers.
    fn is_program_code(name: &str) -> bool {
        name.contains("::")
            && !["alloc::", "core::", "std::", "hashbrown::"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
    }

    /// Lists every directory below `volume` once, depth first.
    fn walk(path: &str, volume: &str) -> anyhow::Result<(u64, u64)> {
        let image = Arc::new(EvidenceSession::open(path)?);
        let mut session = FsSession::new(&image);
        let mut stack = vec![volume.to_string()];
        let mut visited = HashSet::new();
        let (mut rows, mut unreadable) = (0u64, 0u64);
        while let Some(id) = stack.pop() {
            match session.children(&id) {
                Ok(children) => {
                    for child in children {
                        rows += 1;
                        if child.kind == NodeKind::Dir
                            && !child.deleted
                            && visited.insert(child.id.clone())
                        {
                            stack.push(child.id);
                        }
                    }
                }
                Err(_) => unreadable += 1,
            }
        }
        Ok((rows, unreadable))
    }

    pub(super) fn main() -> anyhow::Result<()> {
        const USAGE: &str = "usage: profile_walk <image> <volume key> [rounds]";
        let mut args = std::env::args().skip(1);
        let path = args.next().context(USAGE)?;
        let volume = args.next().context(USAGE)?;
        let rounds: usize = match args.next() {
            Some(value) => value.parse().context("rounds is a number")?,
            None => 1,
        };

        let mut thread: Handle = std::ptr::null_mut();
        // SAFETY: turns this thread's pseudo handle into a real one.
        let duplicated = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                GetCurrentThread(),
                GetCurrentProcess(),
                &mut thread,
                0,
                0,
                SAME_ACCESS,
            )
        };
        anyhow::ensure!(duplicated != 0, "cannot open the walking thread");
        let stop = Arc::new(AtomicBool::new(false));
        let sampler = {
            let stop = Arc::clone(&stop);
            let target = Target(thread);
            std::thread::spawn(move || sample(&target, &stop))
        };

        let started = Instant::now();
        let (mut rows, mut unreadable) = (0u64, 0u64);
        let walked = (0..rounds).try_for_each(|_| {
            let (listed, failed) = walk(&path, &volume)?;
            rows += listed;
            unreadable += failed;
            anyhow::Ok(())
        });
        let elapsed = started.elapsed();
        stop.store(true, Ordering::Relaxed);
        let samples = sampler
            .join()
            .map_err(|_| anyhow::anyhow!("the sampling thread panicked"))?;
        // SAFETY: the handle was duplicated above and the sampler is done.
        unsafe { CloseHandle(thread) };
        walked?;
        println!(
            "walked {rows} rows in {rounds} rounds ({unreadable} unreadable directories) \
             in {:.2} s, {} samples",
            elapsed.as_secs_f64(),
            samples.len()
        );

        let mut symbols = Symbols::new();
        let mut own: HashMap<String, usize> = HashMap::new();
        let mut inclusive: HashMap<String, usize> = HashMap::new();
        let mut lines: HashMap<String, usize> = HashMap::new();
        let mut asked_by: HashMap<String, usize> = HashMap::new();
        for frames in &samples {
            let mut names = Vec::with_capacity(frames.len());
            for (depth, &address) in frames.iter().enumerate() {
                // A return address points after its call.
                let lookup = if depth == 0 {
                    address
                } else {
                    address.saturating_sub(1)
                };
                names.push(symbols.name(lookup));
                if depth == 0 {
                    if let Some(line) = symbols.line(lookup) {
                        *lines.entry(line).or_default() += 1;
                    }
                }
            }
            let Some(leaf) = names.first() else {
                continue;
            };
            *own.entry(leaf.clone()).or_default() += 1;
            if !is_program_code(leaf) {
                let caller = names
                    .iter()
                    .find(|name| is_program_code(name))
                    .map_or("?", String::as_str);
                *asked_by.entry(format!("{caller}  <-  {leaf}")).or_default() += 1;
            }
            let distinct: HashSet<&String> = names.iter().collect();
            for name in distinct {
                *inclusive.entry(name.clone()).or_default() += 1;
            }
        }
        let total = samples.len().max(1) as f64;
        let print = |title: &str, table: &HashMap<String, usize>, count: usize| {
            println!("\n== {title} ==");
            let mut rows: Vec<_> = table.iter().collect();
            rows.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
            for (name, samples) in rows.into_iter().take(count) {
                let name: String = name.chars().take(170).collect();
                println!("{:6.2}%  {name}", *samples as f64 * 100.0 / total);
            }
        };
        print("own samples", &own, 40);
        print("inclusive samples", &inclusive, 60);
        print("source lines (own samples)", &lines, 30);
        print(
            "heap, copies and runtime by the function that asked",
            &asked_by,
            40,
        );
        Ok(())
    }
}
