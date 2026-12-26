//! What the program gives up before it looks at the file.

use std::io;

#[cfg(target_arch = "x86_64")]
const MACHINE: u32 = 0xC000_003E;
#[cfg(target_arch = "aarch64")]
const MACHINE: u32 = 0xC000_00B7;

/// Reading and answering, memory, time, and ending. Nothing that opens or starts anything.
const ALLOWED: [libc::c_long; 27] = [
    libc::SYS_read,
    libc::SYS_write,
    libc::SYS_writev,
    libc::SYS_mmap,
    libc::SYS_munmap,
    libc::SYS_mremap,
    libc::SYS_mprotect,
    libc::SYS_madvise,
    libc::SYS_brk,
    libc::SYS_futex,
    libc::SYS_close,
    libc::SYS_getrandom,
    libc::SYS_clock_gettime,
    libc::SYS_sched_yield,
    libc::SYS_sched_getaffinity,
    libc::SYS_rt_sigaction,
    libc::SYS_rt_sigprocmask,
    libc::SYS_rt_sigreturn,
    libc::SYS_sigaltstack,
    libc::SYS_restart_syscall,
    libc::SYS_getpid,
    libc::SYS_gettid,
    libc::SYS_tgkill,
    libc::SYS_exit,
    libc::SYS_exit_group,
    libc::SYS_fstat,
    libc::SYS_lseek,
];

/// For threads of its own: starting one is looked at closely instead, see below. The last ones wait
/// for the line, and give a thread its name.
const THREADS: [libc::c_long; 5] = [
    libc::SYS_set_robust_list,
    libc::SYS_rseq,
    libc::SYS_ppoll,
    libc::SYS_prctl,
    libc::SYS_clock_nanosleep,
];

/// Looking for files. A large library does that now and then, for a table or the time zone, and goes
/// on without: it is told that there is none, instead of being ended.
#[cfg(target_arch = "x86_64")]
const LOOKS: [libc::c_long; 10] = [
    libc::SYS_openat,
    libc::SYS_newfstatat,
    libc::SYS_faccessat,
    libc::SYS_readlinkat,
    libc::SYS_fcntl,
    libc::SYS_open,
    libc::SYS_stat,
    libc::SYS_lstat,
    libc::SYS_access,
    libc::SYS_readlink,
];
#[cfg(target_arch = "aarch64")]
const LOOKS: [libc::c_long; 5] = [
    libc::SYS_openat,
    libc::SYS_newfstatat,
    libc::SYS_faccessat,
    libc::SYS_readlinkat,
    libc::SYS_fcntl,
];

/// What a program needs beyond reading and answering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum May {
    Nothing,
    StartThreads,
}

fn limit(what: libc::__rlimit_resource_t, most: u64) -> io::Result<()> {
    let limit = libc::rlimit {
        rlim_cur: most,
        rlim_max: most,
    };
    // SAFETY: only reads the numbers.
    match unsafe { libc::setrlimit(what, &limit) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// `memory` is the most it can have, counting what is only mapped. There is no way back.
pub fn lock(memory: u64, may: May) -> io::Result<()> {
    limit(libc::RLIMIT_AS, memory)?;
    limit(libc::RLIMIT_CORE, 0)?;
    let step = |code: u32, k: u32, yes: u8, no: u8| libc::sock_filter {
        code: code as u16,
        jt: yes,
        jf: no,
        k,
    };
    let load = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
    let equal = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
    let has = libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K;
    let end = libc::BPF_RET | libc::BPF_K;
    // Which machine's numbers these are, then the number of what is asked.
    let mut steps = vec![
        step(load, 4, 0, 0),
        step(equal, MACHINE, 1, 0),
        step(end, libc::SECCOMP_RET_KILL_PROCESS, 0, 0),
        step(load, 0, 0, 0),
    ];
    let mut allowed = ALLOWED.to_vec();
    if may == May::StartThreads {
        allowed.extend(THREADS);
        // What `clone3` is asked for can't be seen from here. Without it, `clone` is used, and its
        // first number says whether it is a thread or another program.
        let missing = libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32;
        steps.extend([
            step(equal, libc::SYS_clone3 as u32, 0, 1),
            step(end, missing, 0, 0),
            step(equal, libc::SYS_clone as u32, 0, 4),
            step(load, 16, 0, 0),
            step(has, libc::CLONE_THREAD as u32, 0, 1),
            step(end, libc::SECCOMP_RET_ALLOW, 0, 0),
            step(end, libc::SECCOMP_RET_KILL_PROCESS, 0, 0),
        ]);
        let none = libc::SECCOMP_RET_ERRNO | libc::ENOENT as u32;
        for number in LOOKS {
            steps.extend([step(equal, number as u32, 0, 1), step(end, none, 0, 0)]);
        }
    }
    for (i, number) in allowed.iter().enumerate() {
        let far = (allowed.len() - i) as u8;
        steps.push(step(equal, *number as u32, far, 0));
    }
    steps.push(step(end, libc::SECCOMP_RET_KILL_PROCESS, 0, 0));
    steps.push(step(end, libc::SECCOMP_RET_ALLOW, 0, 0));
    let program = libc::sock_fprog {
        len: steps.len() as u16,
        filter: steps.as_mut_ptr(),
    };
    // SAFETY: the kernel copies the program, which lives until the end of this function.
    let locked = unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
            && libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER,
                &raw const program,
            ) == 0
    };
    match locked {
        true => Ok(()),
        false => Err(io::Error::last_os_error()),
    }
}
