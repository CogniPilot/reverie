use super::Host;
use reverie_contracts::subscription_profiles_v1::{
    self as v1, JsString, PlanAccount, PlanIdentity, PlanSelection, Platform, Provider, Refusal,
    Response,
};

pub fn read_plan_bindings(json: &[u8]) -> Result<Response, Refusal> {
    let input = v1::decode_plan_bindings(json)?;
    if !cfg!(unix) || Platform::from_node(&input.platform) != Platform::Posix {
        return Err(Refusal::Platform);
    }
    let host = Host { cwd: &input.cwd };
    v1::plan_bindings_response(&bindings(&host, input.accounts.iter(), &input.sessions))
}

pub(super) fn bindings<'a>(
    host: &Host<'_>,
    accounts: impl Iterator<Item: Into<Identity<'a>>>,
    sessions: &[PlanSelection],
) -> Vec<Option<usize>> {
    let accounts: Vec<_> = accounts.map(Into::into).collect();
    sessions
        .iter()
        .map(|session| find(host, &accounts, session))
        .collect()
}

pub(super) struct Identity<'a> {
    profile_id: Option<&'a JsString>,
    provider: Provider,
    real_dir: &'a str,
    is_default: bool,
}

impl<'a> From<&'a PlanAccount> for Identity<'a> {
    fn from(account: &'a PlanAccount) -> Self {
        Self {
            profile_id: account.registered.then_some(&account.profile.id),
            provider: account.profile.provider,
            real_dir: &account.real_dir,
            is_default: account.is_default,
        }
    }
}

impl<'a> From<&'a PlanIdentity> for Identity<'a> {
    fn from(account: &'a PlanIdentity) -> Self {
        Self {
            profile_id: account.profile_id.as_ref(),
            provider: account.provider,
            real_dir: &account.real_dir,
            is_default: account.is_default,
        }
    }
}

fn find(host: &Host<'_>, accounts: &[Identity<'_>], selection: &PlanSelection) -> Option<usize> {
    if let Some(id) = present(&selection.profile_id) {
        return accounts
            .iter()
            .position(|account| account.profile_id == Some(id));
    }
    let relocation = present(&selection.claude_config_dir)
        .map(|directory| (Provider::Anthropic, directory))
        .or_else(|| present(&selection.codex_home).map(|directory| (Provider::Openai, directory)));
    if let Some((provider, directory)) = relocation {
        let real = host.real(&String::from_utf16_lossy(directory.units()));
        return accounts
            .iter()
            .position(|account| account.provider == provider && account.real_dir == real);
    }
    selection.native_provider.and_then(|provider| {
        accounts
            .iter()
            .position(|account| account.provider == provider && account.is_default)
    })
}

fn present(value: &Option<JsString>) -> Option<&JsString> {
    value.as_ref().filter(|text| !text.units().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, provider: Provider, directory: &str) -> PlanIdentity {
        PlanIdentity {
            profile_id: Some(id.into()),
            provider,
            real_dir: directory.to_owned(),
            is_default: true,
        }
    }

    #[test]
    fn explicit_and_relocated_accounts_do_not_fall_back_to_the_native_default() {
        let host = Host { cwd: "/fixture" };
        let accounts = [
            account("claude", Provider::Anthropic, "/fixture/claude"),
            account("codex", Provider::Openai, "/fixture/codex"),
        ];
        let mut hint = PlanSelection {
            native_provider: Some(Provider::Openai),
            ..Default::default()
        };
        let choose = |hint| bindings(&host, accounts.iter(), &[hint]);
        assert_eq!(choose(hint), [Some(1)]);
        hint = PlanSelection {
            profile_id: Some("missing".into()),
            native_provider: Some(Provider::Openai),
            ..Default::default()
        };
        assert_eq!(choose(hint), [None]);
        assert_eq!(
            choose(PlanSelection {
                claude_config_dir: Some("absent".into()),
                codex_home: Some("codex".into()),
                native_provider: Some(Provider::Openai),
                ..Default::default()
            }),
            [None]
        );
        assert_eq!(
            choose(PlanSelection {
                profile_id: Some("codex".into()),
                claude_config_dir: Some("claude".into()),
                ..Default::default()
            }),
            [Some(1)]
        );
    }
}
