//! Attribute a bounded observation to a unique installed subscription.
use reverie_contracts::{
    boxed_provider::GoalObservation,
    docker_worker_selection::GoalSubscription,
    provider_usage::ScreenUsage,
    subscription_profiles_v1::{PlanAccount, Provider, Request},
};
use reverie_core::assignment_goal::billing::{Billing, ExtraUsage, Screen};
use reverie_routes::subscription_profiles::{installed_plan_request, observe_plan_accounts};
use reverie_store::plan_fallback::PlanFallbackStore;
use std::path::Path;

pub(super) struct Account {
    request: Request,
    subscription: GoalSubscription,
    login: String,
}

impl Account {
    pub(super) fn observe(root: &Path, subscription: &GoalSubscription) -> Option<Self> {
        Self::from_request(installed_plan_request(root)?, subscription)
    }

    fn from_request(request: Request, subscription: &GoalSubscription) -> Option<Self> {
        if subscription.provider != Provider::Anthropic {
            return None;
        }
        let login = login(&request, subscription)?;
        Some(Self {
            request,
            subscription: subscription.clone(),
            login,
        })
    }

    pub(super) fn record(
        &self,
        store: &PlanFallbackStore,
        screen: &GoalObservation,
        at: f64,
        pane_current: impl FnOnce() -> bool,
    ) {
        if screen.usage() != Some(ScreenUsage::ExtraUsage) {
            return;
        }
        let _ = store.record_extra_usage(self.subscription.id.encode_utf16().collect(), at, || {
            login(&self.request, &self.subscription).as_ref() == Some(&self.login) && pane_current()
        });
    }

    pub(super) fn permits_goal(
        &self,
        store: &PlanFallbackStore,
        screen: &GoalObservation,
        now: f64,
        limit_at: Option<f64>,
        allow_extra: bool,
    ) -> bool {
        let Some(screen) = screen.usage() else {
            return false;
        };
        let Ok(snapshot) = store.load() else {
            return false;
        };
        let billing = Billing {
            subscription: true,
            readable: login(&self.request, &self.subscription).as_ref() == Some(&self.login),
            pay_per_use: false,
            extra_usage: snapshot
                .extra_usage_at(&self.units())
                .map_or(ExtraUsage::NeverObserved, ExtraUsage::ObservedAt),
            limit_at,
        };
        let screen = match screen {
            ScreenUsage::Clear => Screen::NoWarning,
            ScreenUsage::Limit => Screen::Limit,
            ScreenUsage::ExtraUsage => Screen::ExtraUsage,
        };
        billing.refusal(now, allow_extra, screen).is_none()
    }

    pub(super) fn units(&self) -> Vec<u16> {
        self.subscription.id.encode_utf16().collect()
    }
}

fn login(request: &Request, subscription: &GoalSubscription) -> Option<String> {
    let accounts = observe_plan_accounts(request, &request.home).ok()??;
    unique_login(&accounts, subscription).map(str::to_owned)
}

fn unique_login<'a>(
    accounts: &'a [PlanAccount],
    subscription: &GoalSubscription,
) -> Option<&'a str> {
    let id: Vec<_> = subscription.id.encode_utf16().collect();
    let mut matched = accounts
        .iter()
        .filter(|account| account.profile.id.units() == id);
    let first = matched.next()?;
    (matched.next().is_none() && first.profile.provider == subscription.provider)
        .then_some(first.real_dir.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use reverie_contracts::subscription_profiles_v1::{
        Environment, FILE_NAME, Profile, encode_file,
    };
    use reverie_store::worker_storage::instruction_temporary_name;
    use std::{env, fs, os::unix::fs::DirBuilderExt, path::PathBuf};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = env::temp_dir().join(instruction_temporary_name().unwrap());
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        fn request(&self) -> Request {
            let absolute = self.0.to_str().unwrap().to_owned();
            Request {
                env: Environment::default(),
                home: absolute.clone(),
                cwd: absolute.clone(),
                data_dir: absolute,
                platform: "linux".into(),
            }
        }

        fn catalogue(&self, directory: &str) {
            let mut profile = plan("seat", Provider::Anthropic).profile;
            profile.config_dir = self.0.join(directory).to_str().unwrap().into();
            fs::write(self.0.join(FILE_NAME), encode_file(&[profile]).unwrap()).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn plan(id: &str, provider: Provider) -> PlanAccount {
        PlanAccount {
            profile: Profile {
                id: id.into(),
                label: "Example".into(),
                provider,
                config_dir: "/example/config".into(),
                open_code_data_dir: "/example/data".into(),
            },
            real_dir: "/example/real".into(),
            label: "Example".into(),
            registered: true,
            acct_name: None,
            is_default: false,
        }
    }

    #[test]
    fn usage_can_only_be_attributed_to_a_unique_matching_provider_account() {
        let selection = GoalSubscription {
            id: "seat".into(),
            provider: Provider::Anthropic,
        };
        let valid = || plan("seat", Provider::Anthropic);
        let wrong = || plan("seat", Provider::Openai);
        assert_eq!(unique_login(&[valid()], &selection), Some("/example/real"));
        assert_eq!(unique_login(&[wrong()], &selection), None);
        assert_eq!(unique_login(&[valid(), wrong()], &selection), None);
        assert_eq!(unique_login(&[valid(), valid()], &selection), None);
    }

    #[test]
    fn charge_observation_requires_the_same_account_and_pane_through_publication() {
        let fixture = Fixture::new();
        fixture.catalogue("original");
        let selection = GoalSubscription {
            id: "seat".into(),
            provider: Provider::Anthropic,
        };
        let account = Account::from_request(fixture.request(), &selection).unwrap();
        let store = PlanFallbackStore::new(fixture.0.clone());
        let paid = GoalObservation::usage_only(ScreenUsage::ExtraUsage);
        let id: Vec<_> = "seat".encode_utf16().collect();

        account.record(&store, &paid, 100.0, || false);
        assert_eq!(store.load().unwrap().extra_usage_at(&id), None);
        fixture.catalogue("replacement");
        account.record(&store, &paid, 100.0, || true);
        assert_eq!(store.load().unwrap().extra_usage_at(&id), None);

        let new = Account::from_request(fixture.request(), &selection).unwrap();
        new.record(
            &store,
            &GoalObservation::usage_only(ScreenUsage::Limit),
            100.0,
            || panic!("no paid observation"),
        );
        assert_eq!(store.load().unwrap().extra_usage_at(&id), None);
        new.record(&store, &paid, 150.0, || true);
        assert_eq!(store.load().unwrap().extra_usage_at(&id), Some(150.0));
    }
}
