//! The runner's one unsafe surface, decision `port-signals` A′ (2026-10-27): `sigaction` gives
//! HUP, INT and TERM a handler that only `write`s the signal number to a pipe, a thread reads
//! it, and `kill` signals a pid or a process group — the watchdog's stop. The mask is never
//! touched: a caught disposition resets to default at exec, so a block gets default TERM. A
//! tick's routine is bash's `&` child: INT and QUIT ignored from its exec on. On macOS, `exec`
//! becomes a program charged for itself: `posix_spawnp`, its attributes and one undocumented
//! function, looked up with `dlsym` so that a macOS without it still loads `routine`.
#![expect(
    unsafe_code,
    reason = "std cannot catch a signal, nor disclaim a program it becomes; libc calls, as std itself links libc"
)]

use std::{
    convert::Infallible,
    ffi::c_int,
    io::{self, Read as _},
    os::{fd::IntoRawFd as _, unix::process::CommandExt as _},
    process::{self, Command},
    ptr,
    sync::atomic::{AtomicI32, AtomicU32, Ordering::Relaxed},
    thread,
};
#[cfg(target_os = "macos")]
use std::{
    ffi::{CStr, CString, c_char, c_short, c_void},
    iter, mem,
    os::unix::ffi::OsStrExt as _,
};

pub const HUP: c_int = 1;
pub const INT: c_int = 2;
const QUIT: c_int = 3;
pub const KILL: c_int = 9;
pub const TERM: c_int = 15;

const SIG_IGN: usize = 1;
const SA_RESTART: c_int = if cfg!(target_os = "macos") {
    2
} else {
    0x1000_0000
};

static FD: AtomicI32 = AtomicI32::new(-1);
static PID: AtomicU32 = AtomicU32::new(0);

/// `struct sigaction`: macOS's, else glibc's and musl's.
#[derive(Default)]
#[repr(C)]
struct Action {
    handler: usize,
    #[cfg(target_os = "macos")]
    mask: u32,
    #[cfg(not(target_os = "macos"))]
    mask: [u64; 16],
    flags: c_int,
    #[cfg(not(target_os = "macos"))]
    restorer: usize,
}

unsafe extern "C" {
    fn sigaction(sig: c_int, new: *const Action, old: *mut Action) -> c_int;
    fn write(fd: c_int, buf: *const u8, n: usize) -> isize;
    fn kill(pid: c_int, sig: c_int) -> c_int;
}

/// macOS's `posix_spawnattr_t`.
#[cfg(target_os = "macos")]
type Attr = *mut c_void;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    static environ: *const *const c_char;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn posix_spawnattr_init(attr: *mut Attr) -> c_int;
    fn posix_spawnattr_setflags(attr: *mut Attr, flags: c_short) -> c_int;
    fn posix_spawnattr_setsigdefault(attr: *mut Attr, set: *const u32) -> c_int;
    fn posix_spawnp(
        pid: *mut c_int,
        file: *const c_char,
        actions: *const c_void,
        attr: *const Attr,
        argv: *const *const c_char,
        envp: *const *const c_char,
    ) -> c_int;
}

/// Async-signal-safe: an atomic load, getpid and write. A child between fork and exec still
/// holds this handler, and its pid keeps a signal meant for it out of the runner's pipe.
#[expect(
    clippy::semicolon_inside_block,
    reason = "rustfmt splits the block the fix makes, and its line reads uncovered in the handler"
)]
#[expect(clippy::single_call_fn, reason = "sigaction takes a function")]
extern "C" fn handler(sig: c_int) {
    if process::id() == PID.load(Relaxed) {
        // SAFETY: a one-byte write from a live local to the pipe `catch` leaked open.
        unsafe { _ = write(FD.load(Relaxed), sig.to_le_bytes().as_ptr(), 1) };
    }
}

/// `sig`'s disposition, replaced by `new` unless null.
fn action(sig: c_int, new: *const Action) -> Action {
    let mut old = Action::default();
    // SAFETY: `new` is null or a live `Action`, `old` a live one to fill; both are C's layout.
    unsafe {
        _ = sigaction(sig, new, &raw mut old);
    }
    old
}

/// The first HUP, INT or TERM, handed to `on` on a thread of its own; later ones are dropped.
/// A signal ignored at entry stays ignored, as bash's traps leave it (`nohup`, a background
/// job's INT).
pub fn catch<F: FnOnce(c_int) + Send + 'static>(on: F) {
    let Ok((mut rx, tx)) = io::pipe() else { return };
    FD.store(tx.into_raw_fd(), Relaxed);
    PID.store(process::id(), Relaxed);
    #[expect(
        trivial_casts,
        clippy::as_conversions,
        clippy::fn_to_numeric_cast_any,
        reason = "sigaction takes the handler as an address: the fn item to its pointer, then to usize"
    )]
    let new = Action {
        handler: handler as extern "C" fn(c_int) as usize,
        flags: SA_RESTART,
        ..Action::default()
    };
    for sig in [HUP, INT, TERM] {
        if action(sig, ptr::null()).handler != SIG_IGN {
            _ = action(sig, &raw const new);
        }
    }
    drop(thread::spawn(move || {
        let mut byte = [0];
        drop(rx.read_exact(&mut byte));
        on(byte[0].into());
    }));
}

/// `cmd &` without job control: INT and QUIT ignored in the child, a disposition exec keeps.
#[expect(
    clippy::single_call_fn,
    reason = "the pre_exec hook, kept in sys with the unsafe it needs"
)]
pub fn background(cmd: &mut Command) -> &mut Command {
    // SAFETY: between fork and exec only sigaction runs, async-signal-safe.
    unsafe { cmd.pre_exec(ignore) }
}

#[expect(clippy::unnecessary_wraps, reason = "pre_exec's signature")]
#[cfg_attr(
    not(test),
    expect(
        clippy::single_call_fn,
        reason = "pre_exec takes a function, unit-tested on its own"
    )
)]
fn ignore() -> io::Result<()> {
    let ign = Action {
        handler: SIG_IGN,
        ..Action::default()
    };
    for sig in [INT, QUIT] {
        _ = action(sig, &raw const ign);
    }
    Ok(())
}

/// `kill(2)`: true when delivered — `sig` 0 probes; a negative `pid` names its process group.
pub fn signal(pid: c_int, sig: c_int) -> bool {
    // SAFETY: plain integers in, an integer out.
    unsafe { kill(pid, sig) == 0 }
}

/// Becomes `cmd`'s program with its arguments, in place: same pid and environment, SIGPIPE back
/// at its default, which Rust's runtime ignores. Returns only what stopped it.
#[cfg(not(target_os = "macos"))]
#[expect(
    clippy::single_call_fn,
    reason = "one name for both systems' ways to do it"
)]
pub fn exec(cmd: &mut Command) -> io::Result<Infallible> {
    Err(cmd.exec())
}

/// Becomes `cmd`'s program with its arguments, in place: same pid and environment, SIGPIPE back
/// at its default, which Rust's runtime ignores. macOS charges the program's privacy checks to
/// the program itself, no longer to whatever started this process. Returns only what stopped it.
#[cfg(target_os = "macos")]
#[cfg_attr(
    not(test),
    expect(
        clippy::needless_pass_by_ref_mut,
        clippy::single_call_fn,
        reason = "the other systems' signature; kept in sys with the unsafe it needs"
    )
)]
pub fn exec(cmd: &mut Command) -> io::Result<Infallible> {
    const SETSIGDEF_SETEXEC: c_short = 0x04 | 0x40;
    let program = CString::new(cmd.get_program().as_bytes())?;
    let args = cmd
        .get_args()
        .map(|arg| CString::new(arg.as_bytes()))
        .collect::<Result<Vec<_>, _>>()?;
    let words: Vec<_> = iter::once(&program)
        .chain(&args)
        .map(|word| word.as_ptr())
        .chain([ptr::null()])
        .collect();
    let sigpipe = 1 << 12;
    let mut attr = ptr::null_mut();
    // SAFETY: `attr` is a live local for init to fill.
    check(unsafe { posix_spawnattr_init(&raw mut attr) })?;
    // SAFETY: `attr` is initialized.
    check(unsafe { posix_spawnattr_setflags(&raw mut attr, SETSIGDEF_SETEXEC) })?;
    // SAFETY: `attr` is initialized, the set a live `sigset_t`.
    check(unsafe { posix_spawnattr_setsigdefault(&raw mut attr, &raw const sigpipe) })?;
    disclaim(c"responsibility_spawnattrs_setdisclaim", &raw mut attr)?;
    // SAFETY: libc's own pointer, and no other thread changes the environment.
    let env = unsafe { environ };
    // SAFETY: `words` and `env` are null-terminated arrays of C strings that outlive the call.
    Err(io::Error::from_raw_os_error(unsafe {
        posix_spawnp(
            ptr::null_mut(),
            program.as_ptr(),
            ptr::null(),
            &raw const attr,
            words.as_ptr(),
            env,
        )
    }))
}

/// Calls `name`, a `(attr, 1) -> errno` function this macOS may lack.
#[cfg(target_os = "macos")]
#[cfg_attr(
    not(test),
    expect(
        clippy::single_call_fn,
        reason = "takes the name so a test can give one that is missing"
    )
)]
fn disclaim(name: &CStr, attr: *mut Attr) -> io::Result<()> {
    const RTLD_DEFAULT: *mut c_void = ptr::without_provenance_mut(usize::MAX - 1);
    // SAFETY: `name` is a C string.
    let found = unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) };
    // SAFETY: null is None, and any other address is the function `name` names, of this type.
    let found: Option<unsafe extern "C" fn(*mut Attr, c_int) -> c_int> =
        unsafe { mem::transmute(found) };
    let shown = name.to_string_lossy();
    let call = found.ok_or_else(|| io::Error::other(format!("this macOS has no {shown}")))?;
    // SAFETY: the function takes the attributes and a flag, and refuses a null `attr`.
    check(unsafe { call(attr, 1) }).map_err(|error| io::Error::other(format!("{shown}: {error}")))
}

/// An errno a libc call returned, zero for success.
#[cfg(target_os = "macos")]
fn check(code: c_int) -> io::Result<()> {
    let failed = (code != 0).then(|| io::Error::from_raw_os_error(code));
    failed.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    // the pre_exec half runs past the profiler's reach; the dispositions it sets, here
    #[test]
    fn ignore_sets_sig_ign() {
        use super::{Action, INT, QUIT, SIG_IGN, action, ignore};
        assert_eq!(ignore().ok(), Some(()));
        let dfl = Action::default();
        for sig in [INT, QUIT] {
            assert_eq!(action(sig, &raw const dfl).handler, SIG_IGN);
        }
    }

    // a macOS without the function, and one whose function refuses: each an error naming it
    #[cfg(target_os = "macos")]
    #[test]
    fn disclaim_fails_loudly() {
        use super::disclaim;
        use std::ptr;
        for (name, want) in [
            (c"no_such_function", "this macOS has no no_such_function"),
            (
                c"responsibility_spawnattrs_setdisclaim",
                "responsibility_spawnattrs_setdisclaim: Invalid argument (os error 22)",
            ),
        ] {
            let error = disclaim(name, ptr::null_mut()).unwrap_err();
            assert_eq!(error.to_string(), want);
        }
    }

    // of one parent's two children, macOS charges the plain one to the parent and the one that went
    // through `exec` to itself. Each process is this test run again, its last argument the stage; the
    // parent goes through `exec` too, or whatever ran the suite would decide the plain child's answer.
    #[cfg(target_os = "macos")]
    #[test]
    fn exec_is_charged_for_itself() {
        use super::exec;
        use std::{
            env,
            ffi::c_int,
            os::unix::process::parent_id,
            process::{self, Command},
        };
        unsafe extern "C" {
            fn responsibility_get_pid_responsible_for_pid(pid: c_int) -> c_int;
        }
        let stage = |name: &str| {
            let mut again = Command::new(env::current_exe().unwrap());
            _ = again.args(["--exact", "sys::tests::exec_is_charged_for_itself", name]);
            again
        };
        let passes = |name| {
            let output = stage(name).output().unwrap();
            let shown = String::from_utf8_lossy(&output.stdout);
            assert!(shown.contains("1 passed"), "{name}: {shown}");
        };
        let last = env::args().next_back().unwrap();
        // no closure: `exec` loses the profile of the process it replaces, so its body reads uncovered
        let mut next = last.strip_prefix("exec-").map(stage);
        let failed = next.as_mut().map(exec);
        assert!(failed.is_none(), "{failed:?}");
        let charged = || {
            let pid = c_int::try_from(process::id()).unwrap();
            // SAFETY: a plain integer in, an integer out.
            u32::try_from(unsafe { responsibility_get_pid_responsible_for_pid(pid) }).unwrap()
        };
        match &*last {
            "as-parent" => {
                passes("as-plain");
                passes("exec-as-own");
            }
            "as-plain" => assert_eq!(charged(), parent_id()),
            "as-own" => assert_eq!(charged(), process::id()),
            _ => passes("exec-as-parent"),
        }
    }
}
