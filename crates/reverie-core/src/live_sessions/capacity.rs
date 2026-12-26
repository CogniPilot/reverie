//! Office session limits shared by launch previews and live registration.
const GLOBAL_LIMIT: u32 = 50;

pub struct OwnerCapacity {
    pub count: u32,
    pub configured_limit: f64,
}

#[derive(Debug)]
pub struct SessionCapacity {
    pub at_global_cap: bool,
    pub at_user_cap: bool,
    pub global_limit: u32,
    pub user_limit: Option<f64>,
}

impl SessionCapacity {
    pub fn evaluate(total: u32, owner: Option<OwnerCapacity>) -> Self {
        let (at_user_cap, user_limit) = owner.map_or((false, None), |owner| {
            let configured = owner.configured_limit;
            let limit = if configured.is_finite() && configured > 0.0 && configured.fract() == 0.0 {
                configured
            } else {
                f64::from(GLOBAL_LIMIT / 2)
            };
            (f64::from(owner.count) >= limit, Some(limit))
        });
        Self {
            at_global_cap: total >= GLOBAL_LIMIT,
            at_user_cap,
            global_limit: GLOBAL_LIMIT,
            user_limit,
        }
    }

    pub fn full(&self) -> bool {
        self.at_global_cap || self.at_user_cap
    }
}
