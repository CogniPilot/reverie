//! Node bindings for employee wake selection and attempt admission.
pub mod dispatch;

use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::runtime_flights::employee::wake::{self, Employee, Settings};

#[napi(object, object_to_js = false)]
pub struct OfficeWakeEmployee {
    pub id: Utf16String,
    pub owner: Option<Utf16String>,
    pub reports_to: Option<Utf16String>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeWakeSettings {
    pub owner: Option<Utf16String>,
    pub coordinator_employee_id: Option<Utf16String>,
    pub crash_wake_employee_id: Option<Utf16String>,
    pub auto_wake_enabled: Option<bool>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeWakeSelection {
    pub roots: Vec<u32>,
    pub blocked: Vec<u32>,
    pub automatic: Vec<u32>,
}

#[napi]
pub fn office_employee_wake_plan(
    employees: Vec<OfficeWakeEmployee>,
    settings: Vec<OfficeWakeSettings>,
) -> OfficeWakeSelection {
    let employees: Vec<_> = employees
        .into_iter()
        .map(|row| Employee {
            id: row.id.to_vec(),
            owner: row.owner.map(|value| value.to_vec()),
            reports_to: row.reports_to.map(|value| value.to_vec()),
        })
        .collect();
    let settings: Vec<_> = settings
        .into_iter()
        .map(|row| Settings {
            owner: row.owner.map(|value| value.to_vec()),
            coordinator: row.coordinator_employee_id.map(|value| value.to_vec()),
            selected: row.crash_wake_employee_id.map(|value| value.to_vec()),
            automatic: row.auto_wake_enabled,
        })
        .collect();
    let plan = wake::selection(&employees, &settings);
    let indices = |rows: Vec<usize>| {
        rows.into_iter()
            .filter_map(|index| u32::try_from(index).ok())
            .collect()
    };
    OfficeWakeSelection {
        roots: indices(plan.roots),
        blocked: indices(plan.blocked),
        automatic: indices(plan.automatic),
    }
}

#[napi]
pub fn office_employee_wake_attempt(
    history: Vec<f64>,
    now: f64,
    automatic: bool,
    enabled: Option<bool>,
) -> Option<Vec<f64>> {
    wake::attempt(&history, now, automatic, enabled)
}
