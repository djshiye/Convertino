//! Reading process trees from `/proc`.

/// Resident memory of a process and all its descendants, in bytes.
/// Address-space limits are not used because FFmpeg and LibreOffice
/// reserve far more virtual memory than they touch. Returns 0 when `/proc`
/// can't be read (such as under Landlock, which hides it).
pub fn tree_rss(root: u32) -> u64 {
    let page = rustix::param::page_size() as u64;
    descendants(root)
        .into_iter()
        .filter_map(|pid| std::fs::read_to_string(format!("/proc/{pid}/statm")).ok())
        .map(|statm| {
            statm
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
                * page
        })
        .sum()
}

/// `root` and every process below it, at most 4096.
pub fn descendants(root: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    let mut seen = std::collections::HashSet::new();
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) || seen.len() > 4096 {
            continue;
        }
        out.push(pid);
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
            continue;
        };
        for t in tasks.flatten() {
            if let Ok(children) = std::fs::read_to_string(t.path().join("children")) {
                stack.extend(
                    children
                        .split_whitespace()
                        .filter_map(|c| c.parse::<u32>().ok()),
                );
            }
        }
    }
    out
}

/// The process's file-creation mask, from `/proc/self/status`, or the
/// usual 022 when it can't be read.
pub fn umask() -> u32 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("Umask:"))
                .and_then(|v| u32::from_str_radix(v.trim(), 8).ok())
        })
        .unwrap_or(0o022)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_own_memory() {
        let rss = tree_rss(std::process::id());
        assert!(rss > 1 << 20 && rss < 4 << 30, "{rss}");
    }

    #[test]
    fn finds_children() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let tree = descendants(std::process::id());
        assert!(tree.contains(&child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(tree_rss(u32::MAX), 0);
    }

    #[test]
    fn umask_is_sane() {
        assert!(umask() <= 0o777);
    }
}
