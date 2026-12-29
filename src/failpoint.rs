//! Stops an operation at its n-th step, so tests can interrupt it anywhere.
//! Without the `failpoints` feature, `hit` does nothing.

use crate::Result;

#[cfg(feature = "failpoints")]
mod imp {
    use std::cell::Cell;

    #[derive(Clone, Copy)]
    pub enum Action {
        /// Return an error that skips all cleanup, as a crash would.
        Stop,
        /// End the process at once.
        Abort,
        /// Go on after calling this.
        Call(fn()),
    }

    thread_local! {
        static PLAN: Cell<Option<(usize, Action)>> = const { Cell::new(None) };
        static HITS: Cell<usize> = const { Cell::new(0) };
    }

    /// Acts at the `step`-th hit (from 0) on this thread, once.
    pub fn arm(step: usize, action: Action) {
        HITS.set(0);
        PLAN.set(Some((step, action)));
    }

    /// Turns the failpoint off and returns how many steps ran since `arm`.
    pub fn disarm() -> usize {
        PLAN.set(None);
        HITS.replace(0)
    }

    pub(super) fn hit() -> crate::Result<()> {
        let count = HITS.get();
        HITS.set(count + 1);
        match PLAN.get() {
            Some((step, action)) if step == count => match action {
                Action::Stop => Err(crate::Error::Stopped),
                Action::Abort => std::process::abort(),
                Action::Call(act) => {
                    PLAN.set(None);
                    act();
                    Ok(())
                }
            },
            _ => Ok(()),
        }
    }
}

#[cfg(feature = "failpoints")]
pub use imp::{arm, disarm, Action};

#[inline]
pub(crate) fn hit() -> Result<()> {
    #[cfg(feature = "failpoints")]
    imp::hit()?;
    Ok(())
}
