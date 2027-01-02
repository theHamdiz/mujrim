//! Keeps the app small on Linux, whose C library holds on to memory that many threads have used.

/// Lets all threads share a few pools. Called once, before there is a second thread.
pub fn share_pools() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        const POOLS: i32 = 4;
        // SAFETY: the setting is known to every glibc, and nothing else runs yet.
        unsafe { libc::mallopt(libc::M_ARENA_MAX, POOLS) };
    }
}

/// Hands what is free back to the system. Takes some milliseconds, so it belongs after large work
/// and not on the thread of the window.
pub fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: may be called by any thread at any time.
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    use super::*;

    fn resident() -> usize {
        let pages = std::fs::read_to_string("/proc/self/statm").expect("the size of this program");
        let pages = pages.split(' ').nth(1).expect("the second number");
        pages.parse::<usize>().expect("a number") * 4096
    }

    #[test]
    fn freed_memory_goes_back() {
        const PART: usize = 1_000;
        const PARTS: usize = 200_000;
        let mut parts: Vec<Vec<u8>> = (0..PARTS).map(|at| vec![at as u8; PART]).collect();
        // One in a hundred stays, so that no pool ends up empty.
        let mut at = 0;
        parts.retain(|_| {
            at += 1;
            at % 100 == 0
        });
        let before = resident();
        give_back();
        // Other tests allocate beside this one, so only most of it is asked for.
        assert!(resident() + PART * PARTS / 2 < before);
        assert_eq!(parts.len(), PARTS / 100);
    }
}
