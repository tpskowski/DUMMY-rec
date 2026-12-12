#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    pub created: u64,
}

pub fn matches(name: &str, session: u32, current: u32) -> bool {
    current == session && name.eq_ignore_ascii_case("Discord.exe")
}

pub fn root(processes: &[Process]) -> Option<Process> {
    processes
        .iter()
        .filter(|p| {
            !processes
                .iter()
                .any(|parent| parent.pid == p.parent && parent.created <= p.created)
        })
        .min_by_key(|p| (p.created, p.pid))
        .copied()
}
