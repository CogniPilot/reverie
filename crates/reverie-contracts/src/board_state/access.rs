use super::{Author, validation::units};
use crate::{
    board_issues::BoardError,
    js_json::{self, Object, Value},
};

/// Effective account and assignment observations supplied by the paired or native service.
pub(super) struct IssueAccess {
    caller: Object,
}

impl IssueAccess {
    pub(super) fn parse(observations: &str) -> Result<Self, BoardError> {
        let Value::Object(caller) =
            js_json::parse(observations, 3).map_err(|_| BoardError::unavailable())?
        else {
            return Err(BoardError::unavailable());
        };
        Self::checked(caller)
    }

    /// The same observations for an author the native service resolved itself.
    pub(super) fn observed(author: &Author, assigned: Option<&Value>) -> Result<Self, BoardError> {
        let mut caller = Object::default();
        caller.set("bound", Value::Bool(author.current));
        caller.set("edit", Value::Bool(author.may_edit));
        caller.set("manage", Value::Bool(author.may_plan));
        if let Some(member) = author.member.as_deref().filter(|_| !author.owner) {
            caller.set("member", Value::String(member.encode_utf16().collect()));
        }
        if let Some(assigned) = assigned {
            caller.set("assigned", assigned.clone());
        }
        Self::checked(caller)
    }

    fn checked(caller: Object) -> Result<Self, BoardError> {
        if !flag(&caller, "bound") {
            return Err(BoardError::new(403, "Current employee session required"));
        }
        if !flag(&caller, "edit") {
            return Err(BoardError::new(
                403,
                "Board issue editing permission required",
            ));
        }
        Ok(Self { caller })
    }

    pub(super) fn can_manage(&self) -> bool {
        flag(&self.caller, "manage")
    }

    pub(super) fn is_assignee(&self) -> bool {
        let member = self.caller.get("member");
        member
            .and_then(|value| units(value).ok())
            .is_some_and(|id| !id.is_empty())
            && member == self.caller.get("assigned")
    }

    pub(super) fn keeps_assignment(&self, requested: Option<&Value>) -> bool {
        requested.is_none_or(|owner| Some(owner) == self.caller.get("assigned"))
    }
}

fn flag(caller: &Object, field: &str) -> bool {
    caller.get(field) == Some(&Value::Bool(true))
}
