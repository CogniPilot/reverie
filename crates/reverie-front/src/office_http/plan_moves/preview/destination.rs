use super::{Preview, Problem, UNAVAILABLE};
use reverie_contracts::plan_move_status::{AccountSelection, PreviewDestination};
use reverie_host::plan_destination::{Failure, Pending, Verified};
use reverie_routes::subscription_profiles::{installed_plan_request, observe_plan_destination};

const MISSING: Problem = Problem::new(422, "Choose an available destination plan");

impl Preview<'_> {
    pub(super) async fn destination(&self, id: &str) -> Result<PreviewDestination, Problem> {
        let verified = self.verify_destination(id).await?;
        self.require_candidate_image().await?;
        let mode = verified.mode();
        self.read_destination(id, move |current| {
            verified.require_current(current.as_ref()).map_err(problem)
        })
        .await?;
        self.current().await?;
        Ok(PreviewDestination {
            account: id.to_owned(),
            mode,
        })
    }

    async fn verify_destination(&self, id: &str) -> Result<Verified, Problem> {
        let selected = self.read_destination(id, Ok).await?;
        self.current().await?;
        let pending = {
            let _sessions = self.session()?;
            Pending::start(selected.ok_or(MISSING)?, None).map_err(problem)?
        };
        let checked = pending.finish().await;
        self.current().await?;
        let checked = checked.map_err(problem)?;
        let observed = self.read_destination(id, Ok).await?;
        let _sessions = self.session()?;
        checked.seal(observed).map_err(problem)
    }

    async fn read_destination<T: Send + 'static>(
        &self,
        id: &str,
        read: impl FnOnce(Option<AccountSelection>) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Problem> {
        let owner = self.office.input_owner.clone();
        let id = id.to_owned();
        self.office
            .reader
            .read_from(move |root| {
                owner.check(root).map_err(|_| ())?;
                let request = installed_plan_request(root).ok_or(())?;
                let selected = observe_plan_destination(&request, &id).map_err(|_| ())?;
                let result = read(selected);
                owner.check(root).map_err(|_| ())?;
                Ok(result)
            })
            .await
            .map_err(|_| UNAVAILABLE)?
    }
}

fn problem(error: Failure) -> Problem {
    match error {
        Failure::NotSignedIn => Problem::new(
            422,
            "Sign in to the destination plan before moving an expert",
        ),
        Failure::Changed => {
            Problem::new(422, "The destination plan changed while checking sign-in")
        }
        Failure::Unavailable => {
            Problem::new(422, "The destination plan sign-in could not be verified")
        }
    }
}
