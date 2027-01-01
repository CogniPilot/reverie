//! Bind async Office effects to the exact native sequence that admitted them.
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

pub(crate) struct Sequence<E> {
    effects: Arc<[E]>,
    index: usize,
    driver: Option<Arc<()>>,
}

pub struct Driver<E> {
    effects: Arc<[E]>,
    first: usize,
    proof: Arc<()>,
    started: AtomicBool,
}

#[derive(Clone)]
pub struct Turn<E>(Arc<TurnState<E>>);

struct TurnState<E> {
    proof: Arc<()>,
    index: usize,
    effect: E,
    admitted: AtomicBool,
    reply: OnceLock<bool>,
}

impl<E: Copy> Turn<E> {
    pub fn effect(&self) -> E {
        self.0.effect
    }

    pub fn admitted(&self) -> bool {
        self.0.admitted.load(Ordering::Acquire)
    }

    /// The callback must have been admitted on the Office thread. A lost
    /// reply leaves the observation absent and cannot authorize a retry.
    pub fn acknowledge(&self, completed: bool) -> bool {
        self.admitted() && self.0.reply.set(completed).is_ok()
    }

    pub(crate) fn reply(&self) -> Option<bool> {
        self.0.reply.get().copied()
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<E: Copy> Driver<E> {
    pub fn take_turns(&self) -> Option<impl Iterator<Item = Turn<E>> + use<E>> {
        if self.started.swap(true, Ordering::Relaxed) {
            return None;
        }
        let proof = Arc::clone(&self.proof);
        let effects = Arc::clone(&self.effects);
        Some((self.first..effects.len()).map(move |index| {
            Turn(Arc::new(TurnState {
                proof: Arc::clone(&proof),
                index,
                effect: effects[index],
                admitted: AtomicBool::new(false),
                reply: OnceLock::new(),
            }))
        }))
    }
}

impl<E: Copy> Sequence<E> {
    pub(crate) fn new(effects: Arc<[E]>) -> Self {
        Self {
            effects,
            index: 0,
            driver: None,
        }
    }

    pub(crate) fn next(&self) -> Option<E> {
        self.effects.get(self.index).copied()
    }

    pub(crate) fn reserve_driver(&mut self) -> Option<Driver<E>> {
        if self.driver.is_some() {
            return None;
        }
        self.next()?;
        let proof = Arc::new(());
        self.driver = Some(Arc::clone(&proof));
        Some(Driver {
            effects: Arc::clone(&self.effects),
            first: self.index,
            proof,
            started: AtomicBool::new(false),
        })
    }

    pub(crate) fn owns_next(&self, turn: &Turn<E>) -> bool {
        self.index == turn.0.index
            && self
                .driver
                .as_ref()
                .is_some_and(|driver| Arc::ptr_eq(driver, &turn.0.proof))
    }

    pub(crate) fn authorize(&mut self, turn: &Turn<E>, current: bool) -> bool {
        if !self.owns_next(turn) {
            return false;
        }
        if self.advance(current).is_none() {
            return false;
        }
        turn.0.admitted.store(true, Ordering::Release);
        true
    }

    pub(crate) fn advance(&mut self, current: bool) -> Option<E> {
        let effect = self.next()?;
        if !current {
            self.index = self.effects.len();
            return None;
        }
        self.index += 1;
        Some(effect)
    }
}
