use super::{
    REFUSED, Result, Scope,
    custody::{bounded_text, checked_socket},
    processes::{self, Process},
};
use nix::unistd::getuid;
use serde_json::json;
use std::{collections::BTreeMap, thread, time::Duration};

#[derive(Clone, Copy)]
struct Tree {
    uid: u32,
    server: Option<i32>,
    agent: Option<i32>,
}

pub(super) fn report(scope: &Scope) -> Result<String> {
    let server = if checked_socket(&scope.socket)?.is_some() {
        scope
            .display_process(&["#{pid}"])?
            .and_then(|text| text.strip_suffix('\n').and_then(pid))
    } else {
        None
    };
    if server.is_none() && processes::tmux_may_run()? {
        return Err(REFUSED);
    }
    let agent = if server.is_some() {
        scope
            .display_process(&[
                "-t",
                &format!("{}:", scope.target),
                "#{pane_pid} #{pane_dead}",
            ])?
            .and_then(|text| text.strip_suffix(" 0\n").and_then(pid))
    } else {
        None
    };
    let tree = Tree {
        uid: getuid().as_raw(),
        server,
        agent,
    };
    let first = processes::table()?;
    thread::sleep(Duration::from_millis(250));
    let second = processes::table()?;
    let (others, names) = persistent(&first, &second, tree);
    Ok(json!({
        "version": 1,
        "purpose": "reverie-laptop-other-work-v1",
        "agent": agent.is_some(),
        "others": others,
        "names": names,
        "cpuUsec": cpu_used(),
    })
    .to_string())
}

fn pid(text: &str) -> Option<i32> {
    let value = text.parse::<i32>().ok()?;
    (value > 0 && text == value.to_string()).then_some(value)
}

fn cpu_used() -> Option<String> {
    let raw = bounded_text("/sys/fs/cgroup/cpu.stat", 8192).ok()?;
    let value = raw
        .lines()
        .find_map(|line| line.strip_prefix("usage_usec "))?;
    ((1..=20).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| value.to_owned())
}

fn persistent(
    first: &BTreeMap<i32, Process>,
    second: &BTreeMap<i32, Process>,
    tree: Tree,
) -> (usize, Vec<String>) {
    let mut names = Vec::new();
    let mut count = 0;
    for (&id, process) in second {
        let Some(earlier) = first.get(&id) else {
            continue;
        };
        if earlier.birth != process.birth || !other(id, first, tree) || !other(id, second, tree) {
            continue;
        }
        count += 1;
        let name: String = process
            .name
            .chars()
            .take(16)
            .map(|c| {
                if c.is_ascii_alphanumeric() || "._+-".contains(c) {
                    c
                } else {
                    '?'
                }
            })
            .collect();
        if names.len() < 5 && !names.contains(&name) {
            names.push(name);
        }
    }
    (count, names)
}

fn other(id: i32, rows: &BTreeMap<i32, Process>, tree: Tree) -> bool {
    let Some(process) = rows.get(&id) else {
        return false;
    };
    if process.owner != tree.uid
        || !process.live
        || process.model_relay
        || id == 1
        || Some(id) == tree.server
    {
        return false;
    }
    let mut at = id;
    for _ in 0..256 {
        if Some(at) == tree.agent {
            return false;
        }
        let Some(row) = rows.get(&at) else {
            break;
        };
        if row.parent == 0 {
            return at == 1;
        }
        at = row.parent;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(parent: i32, birth: u64, name: &str) -> Process {
        Process {
            owner: 1000,
            parent,
            birth,
            name: name.into(),
            live: true,
            model_relay: false,
            terminal: Default::default(),
        }
    }

    fn sample(reused: u64) -> BTreeMap<i32, Process> {
        BTreeMap::from([
            (1, row(0, 1, "init")),
            (8, row(1, 2, "tmux")),
            (10, row(8, 3, "agent")),
            (11, row(10, 4, "child")),
            (12, row(0, 5, "engine-exec")),
            (13, row(12, 6, "observer")),
            (14, row(1, 7, "build (job)")),
            (15, row(1, reused, "different job")),
        ])
    }

    #[test]
    fn only_the_same_detached_jobs_in_both_reads_count_as_other_work() {
        let tree = Tree {
            uid: 1000,
            server: Some(8),
            agent: Some(10),
        };
        let (count, names) = persistent(&sample(8), &sample(9), tree);
        assert_eq!(count, 1);
        assert_eq!(names, ["build??job?"]);
        assert_eq!(persistent(&sample(8), &sample(8), tree).0, 2);
    }
}
