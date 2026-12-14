//! The seccomp filter the worker installs on itself before it runs any
//! converter. It is defence in depth: every backend (Flatpak, Bubblewrap,
//! Landlock) gets it, and it is inherited by every program the worker starts.
//!
//! Denied calls fail with `EPERM`, so well-behaved programs see an ordinary
//! error instead of being killed.

use std::collections::BTreeMap;

use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, TargetArch, sock_filter,
};

/// Calls no converter needs, which are useful to an attacker: debugging
/// other processes, the kernel keyring, BPF, `userfaultfd` (a common
/// exploit aid), performance counters, kexec, mounts, kernel modules,
/// namespaces and io_uring (which can open sockets without `socket()`).
const ALWAYS_DENIED: &[libc::c_long] = &[
    libc::SYS_ptrace,
    libc::SYS_process_vm_readv,
    libc::SYS_process_vm_writev,
    libc::SYS_keyctl,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_bpf,
    libc::SYS_userfaultfd,
    libc::SYS_perf_event_open,
    libc::SYS_kexec_load,
    libc::SYS_kexec_file_load,
    libc::SYS_mount,
    libc::SYS_umount2,
    libc::SYS_pivot_root,
    libc::SYS_open_tree,
    libc::SYS_move_mount,
    libc::SYS_fsopen,
    libc::SYS_fsconfig,
    libc::SYS_fsmount,
    libc::SYS_fspick,
    libc::SYS_mount_setattr,
    libc::SYS_init_module,
    libc::SYS_finit_module,
    libc::SYS_delete_module,
    libc::SYS_unshare,
    libc::SYS_setns,
    libc::SYS_open_by_handle_at,
    libc::SYS_io_uring_setup,
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
];

/// Extra calls denied when the worker runs on the host under Landlock,
/// where there is no network or mount namespace:
/// - `connect`: Landlock (before ABI 9) does not stop connecting to UNIX
///   sockets by path, such as the session bus or the X server. Programs that
///   only talk to themselves through `socketpair` keep working.
/// - `setsid` and `setpgid`: every process must stay in the worker's process
///   group, so the engine can always kill the whole job.
const HOST_DENIED: &[libc::c_long] = &[libc::SYS_connect, libc::SYS_setsid, libc::SYS_setpgid];

/// Which variant of the filter to build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// Inside a namespace sandbox (Flatpak or Bubblewrap).
    Namespaced,
    /// Directly on the host, confined by Landlock.
    Host,
}

fn arch() -> Option<TargetArch> {
    match std::env::consts::ARCH {
        "x86_64" => Some(TargetArch::x86_64),
        "aarch64" => Some(TargetArch::aarch64),
        "riscv64" => Some(TargetArch::riscv64),
        _ => None,
    }
}

fn cond(arg: u8, op: SeccompCmpOp, value: u64) -> Option<SeccompCondition> {
    SeccompCondition::new(arg, SeccompCmpArgLen::Dword, op, value).ok()
}

fn rule(conds: Vec<Option<SeccompCondition>>) -> Option<SeccompRule> {
    SeccompRule::new(conds.into_iter().collect::<Option<Vec<_>>>()?).ok()
}

/// Rules for `socket` and `socketpair`: only local (`AF_UNIX`) sockets. On
/// the host, also only stream sockets, because a datagram socket can send to
/// a path without `connect`.
fn socket_rules(profile: Profile) -> Option<Vec<SeccompRule>> {
    let unix = libc::AF_UNIX as u64;
    let mut rules = vec![rule(vec![cond(0, SeccompCmpOp::Ne, unix)])?];
    if profile == Profile::Host {
        for ty in 2..16u64 {
            rules.push(rule(vec![
                cond(0, SeccompCmpOp::Eq, unix),
                cond(1, SeccompCmpOp::MaskedEq(0xF), ty),
            ])?);
        }
    }
    Some(rules)
}

/// Builds the filter for this machine, or `None` on an architecture the
/// filter compiler does not know (the worker then refuses to run).
// `c_long` is `i32` on 32-bit targets, so the conversions are not useless there.
#[allow(clippy::useless_conversion)]
pub fn build(profile: Profile) -> Option<BpfProgram> {
    let arch = arch()?;
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
    let denied = ALWAYS_DENIED.iter().chain(if profile == Profile::Host {
        HOST_DENIED
    } else {
        &[]
    });
    for nr in denied {
        rules.insert(i64::from(*nr), Vec::new());
    }
    rules.insert(i64::from(libc::SYS_socket), socket_rules(profile)?);
    rules.insert(i64::from(libc::SYS_socketpair), {
        let unix = libc::AF_UNIX as u64;
        vec![rule(vec![cond(0, SeccompCmpOp::Ne, unix)])?]
    });
    let filter = SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EPERM as u32),
        arch,
    )
    .ok()?;
    let mut prog: BpfProgram = filter.try_into().ok()?;
    if arch == TargetArch::x86_64 {
        // x32 system calls share the x86-64 audit arch but have bit 30 set,
        // so they would slip past rules keyed on plain numbers. Deny them
        // all, right after the architecture check (3 instructions).
        let guard = x32_guard();
        let at = 3.min(prog.len());
        prog.splice(at..at, guard);
    }
    Some(prog)
}

/// BPF: load the call number; if it is an x32 call, fail with `EPERM`.
fn x32_guard() -> Vec<sock_filter> {
    const BPF_LD_W_ABS: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
    const BPF_JMP_JGE_K: u16 = 0x05 | 0x30;
    const BPF_RET_K: u16 = 0x06;
    const X32_SYSCALL_BIT: u32 = 0x4000_0000;
    vec![
        sock_filter {
            code: BPF_LD_W_ABS,
            jt: 0,
            jf: 0,
            k: 0, // offsetof(struct seccomp_data, nr)
        },
        sock_filter {
            code: BPF_JMP_JGE_K,
            jt: 0,
            jf: 1,
            k: X32_SYSCALL_BIT,
        },
        sock_filter {
            code: BPF_RET_K,
            jt: 0,
            jf: 0,
            k: libc::SECCOMP_RET_ERRNO | libc::EPERM as u32,
        },
    ]
}

/// Installs the filter on the calling thread (and so on every thread and
/// process it starts afterwards). Also sets `no_new_privs`. Returns whether
/// it worked.
#[must_use]
pub fn install(profile: Profile) -> bool {
    build(profile).is_some_and(|prog| seccompiler::apply_filter(&prog).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_for_both_profiles() {
        let ns = build(Profile::Namespaced).unwrap();
        let host = build(Profile::Host).unwrap();
        assert!(host.len() > ns.len(), "the host profile denies more");
        assert!(ns.len() < 4096);
    }

    #[test]
    fn denies_in_a_child_process() {
        // Run the check in a forked copy of the test binary? Not possible
        // without unsafe code, so apply the filter in a scratch thread
        // instead: seccomp filters without TSYNC only bind that thread.
        let handle = std::thread::spawn(|| {
            assert!(install(Profile::Host));
            let inet = std::net::TcpListener::bind("127.0.0.1:0");
            let dgram_denied = std::os::unix::net::UnixDatagram::unbound().is_err();
            let pair = std::os::unix::net::UnixStream::pair().is_ok();
            (
                inet.err().map(|e| e.raw_os_error()),
                dgram_denied,
                pair,
                rustix::process::setsid().err(),
            )
        });
        let (inet, dgram_denied, pair_ok, setsid) = handle.join().unwrap();
        assert_eq!(inet, Some(Some(libc::EPERM)));
        assert!(dgram_denied, "datagram sockets are denied on the host");
        assert!(pair_ok, "socketpair still works");
        assert_eq!(setsid, Some(rustix::io::Errno::PERM));
        // This thread is not filtered.
        assert!(std::net::TcpListener::bind("127.0.0.1:0").is_ok());
    }
}
