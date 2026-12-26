//! Node transport for the native assignment-goal document.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_store::assignment_goals::AssignmentGoals;

#[napi]
pub struct OfficeAssignmentGoals {
    goals: AssignmentGoals,
}

#[napi]
impl OfficeAssignmentGoals {
    #[napi(constructor)]
    pub fn new(root: Option<String>) -> Self {
        Self {
            goals: AssignmentGoals::new(root.map(Into::into)),
        }
    }

    #[napi]
    pub fn get(&self, employee: Utf16String) -> Option<String> {
        self.goals.get(&employee).ok().flatten()
    }

    #[napi]
    pub fn update(&self, employee: Utf16String, wire: Option<String>) -> napi::Result<()> {
        self.goals
            .update(employee.to_vec(), wire.as_deref())
            .map_err(|failure| napi::Error::from_reason(failure.to_string()))
    }
}
