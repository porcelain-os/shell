//! What the reader gives up before it looks at the file. The room around it takes away the network
//! and the files; this takes away nearly everything a program can ask of the system.

use std::io;

/// Memory, and what is only mapped, on top of the file itself.
const MOST_MEMORY: u64 = 2 << 30;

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

/// `file` is how large it is. There is no way back.
pub fn lock(file: u64) -> io::Result<()> {
    limit(libc::RLIMIT_AS, MOST_MEMORY.saturating_add(file))?;
    limit(libc::RLIMIT_CORE, 0)?;
    let step = |code: u32, k: u32, yes: u8, no: u8| libc::sock_filter {
        code: code as u16,
        jt: yes,
        jf: no,
        k,
    };
    let load = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
    let equal = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
    let end = libc::BPF_RET | libc::BPF_K;
    // Which machine's numbers these are, then the number of what is asked.
    let mut steps = vec![
        step(load, 4, 0, 0),
        step(equal, MACHINE, 1, 0),
        step(end, libc::SECCOMP_RET_KILL_PROCESS, 0, 0),
        step(load, 0, 0, 0),
    ];
    for (i, number) in ALLOWED.iter().enumerate() {
        let far = (ALLOWED.len() - i) as u8;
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
