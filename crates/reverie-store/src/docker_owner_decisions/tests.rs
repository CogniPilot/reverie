//! The console's cases for the owner's box-wide CPU decisions, over files in a private
//! directory. The pool controller is a fake: no Engine, cgroup or kernel file is touched.
use super::{Failure, PoolCpu, PoolCpuObservation, PoolCpuWrite, PoolPolicy, Standing};
use crate::faults;
use reverie_contracts::js_json::{self, Value};
use reverie_core::docker_owner_resources::{CpuCores, cpu_max};
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

mod ceiling;
mod journal;
mod reservation;

const BOX: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OTHER_BOX: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const FIRST: &str = "11111111-1111-4111-8111-111111111111";
const SECOND: &str = "22222222-2222-4222-8222-222222222222";
const THIRD: &str = "33333333-3333-4333-8333-333333333333";
const TWENTY_FOUR: &str = "2400000 100000";
const SIXTEEN: &str = "1600000 100000";
const UNLIMITED: &str = "max 100000";
const RUNTIME_CHANGED: &str = "DOCKER_CONTINUATION_RUNTIME_CHANGED";
static NEXT: AtomicU64 = AtomicU64::new(0);

fn held() -> Result<(), Failure> {
    Ok(())
}

fn revoked() -> Result<(), Failure> {
    Err(Failure::Forbidden)
}

fn refused(code: &str) -> Failure {
    Failure::Refused(code.to_owned())
}

fn text(value: &Value) -> String {
    let mut text = String::new();
    js_json::stringify(value, &mut text);
    text
}

fn read(value: &Value) -> serde_json::Value {
    serde_json::from_str(&text(value)).unwrap()
}

fn body(value: serde_json::Value) -> Value {
    js_json::parse(&value.to_string(), 16).unwrap()
}

fn all() -> Vec<u16> {
    (0..32).collect()
}

/// An employee resource policy of the console's fixtures, on these CPUs of this pool CPU set.
fn policy(allowed: &[u16], pool: &[u16]) -> serde_json::Value {
    json!({
        "memoryMaxBytes": 51_539_607_552u64,
        "memoryHighBytes": 17_179_869_184u64,
        "swapMaxBytes": 0,
        "pidsMax": 512,
        "cpuWeight": 100,
        "allowedCpus": allowed,
        "pool": {
            "memoryMaxBytes": 51_539_607_552u64,
            "swapMaxBytes": 0,
            "pidsMax": 8192,
            "cpuWeight": 100,
            "allowedCpus": pool
        }
    })
}

/// A laptop of two CPUs in a pool of thirty-two.
fn wide() -> serde_json::Value {
    policy(&[0, 1], &all())
}

struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        faults::reset();
        let root = std::env::temp_dir().join(format!(
            "reverie-owner-decisions-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        Self(root)
    }

    /// A company whose employees have these approved policies (`null` for none), in order.
    fn with(policies: &[serde_json::Value]) -> Self {
        let tree = Self::new();
        tree.company(policies, &[]);
        tree
    }

    /// `operations` are the CPU sets of the laptop operations on record, by employee index.
    fn company(&self, policies: &[serde_json::Value], operations: &[(usize, &[u16])]) {
        let employees: Vec<serde_json::Value> = policies
            .iter()
            .enumerate()
            .map(|(index, policy)| {
                let mut employee = json!({
                    "id": employee(index), "name": format!("Employee {index}"), "icon": "E"
                });
                if !policy.is_null() {
                    employee["dockerResourcePolicy"] = policy.clone();
                }
                employee
            })
            .collect();
        let continuations: Vec<serde_json::Value> = operations
            .iter()
            .map(|(index, cpus)| {
                json!({ "employeeId": employee(*index), "policy": policy(cpus, &all()) })
            })
            .collect();
        let company = json!({
            "employees": employees,
            "dockerEmployeeContinuations": continuations,
            "settings": []
        });
        self.write("company.json", &company.to_string(), 0o600);
    }

    fn path(&self, leaf: &str) -> PathBuf {
        self.0.join(leaf)
    }

    fn write(&self, leaf: &str, text: &str, mode: u32) {
        let path = self.path(leaf);
        fs::write(&path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn text(&self, leaf: &str) -> String {
        fs::read_to_string(self.path(leaf)).unwrap()
    }

    fn lines(&self, leaf: &str) -> usize {
        self.text(leaf).lines().count()
    }

    fn mode(&self, leaf: &str) -> u32 {
        fs::metadata(self.path(leaf)).unwrap().permissions().mode() & 0o7777
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        faults::reset();
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn employee(index: usize) -> String {
    format!("44444444-4444-4444-8444-44444444444{index}")
}

/// The pool controller under the test's control.
#[derive(Default)]
struct Pool {
    /// What the kernel shows, or `None` when the pool cannot be observed.
    kernel: RefCell<Option<String>>,
    /// The code an unobservable pool refuses under, if it codes its refusal.
    unobservable: RefCell<Option<&'static str>>,
    writer: bool,
    /// The code the writer refuses under, while it refuses.
    refusal: Cell<Option<&'static str>>,
    writes: RefCell<Vec<Option<u16>>>,
    observations: Cell<u32>,
}

impl Pool {
    fn showing(kernel: &str) -> Self {
        Self {
            kernel: RefCell::new(Some(kernel.to_owned())),
            ..Self::default()
        }
    }

    fn writer() -> Self {
        Self {
            writer: true,
            ..Self::showing(UNLIMITED)
        }
    }

    fn show(&self, kernel: Option<&str>) {
        *self.kernel.borrow_mut() = kernel.map(str::to_owned);
    }
}

impl PoolCpu for Pool {
    fn observe(&self, current: Standing<'_>) -> Result<PoolCpuObservation, Failure> {
        current()?;
        self.observations.set(self.observations.get() + 1);
        let unobservable = || match *self.unobservable.borrow() {
            Some(code) => refused(code),
            None => Failure::Unconfirmed,
        };
        let cpu_max = self.kernel.borrow().clone().ok_or_else(unobservable)?;
        Ok(PoolCpuObservation { cpu_max, cpus: 32 })
    }

    fn can_write(&self) -> bool {
        self.writer
    }

    fn write(
        &self,
        pool: &PoolPolicy,
        cores: Option<CpuCores>,
        current: Standing<'_>,
    ) -> Result<PoolCpuWrite, Failure> {
        current()?;
        assert_eq!(pool.allowed_cpus.len(), 32);
        assert_eq!((pool.pids_max, pool.cpu_weight), (8192, 100));
        if let Some(code) = self.refusal.get() {
            return Err(refused(code));
        }
        self.writes.borrow_mut().push(cores.map(CpuCores::get));
        let next = cpu_max(cores);
        let mut kernel = self.kernel.borrow_mut();
        let result = if kernel.as_deref() == Some(next.as_str()) {
            PoolCpuWrite::Unchanged
        } else {
            PoolCpuWrite::Written
        };
        *kernel = Some(next);
        Ok(result)
    }
}
