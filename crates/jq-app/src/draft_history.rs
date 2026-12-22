//! The undo history of a dialog's draft: the dialog edits a copy of the show's values and applies it as one undo step
//! at the end, so while it is open undo and redo step through the draft's own changes (see `DialogView::claims_undo`).

/// Undo and redo over the states of a draft; it holds copies, never the draft itself.
pub struct DraftHistory<T> {
    past: Vec<T>,
    future: Vec<T>,
    /// The run the last step was recorded in.
    run: Option<u64>,
    /// The most steps kept back.
    limit: usize,
}

impl<T> Default for DraftHistory<T> {
    fn default() -> Self {
        Self { past: Vec::new(), future: Vec::new(), run: None, limit: 200 }
    }
}

impl<T: Clone + PartialEq> DraftHistory<T> {
    /// The draft goes from `before` to `after`: one step back to `before` (none if nothing changed); redo is gone.
    /// Changes directly after each other in the same `run` ([`crate::widgets::step_run`]) are one step.
    pub fn record(&mut self, before: T, after: &T, run: Option<u64>) {
        if before == *after {
            return;
        }
        if run.is_some() && std::mem::replace(&mut self.run, run) == run {
            return;
        }
        self.run = run;
        self.past.push(before);
        if self.past.len() > self.limit {
            self.past.remove(0);
        }
        self.future.clear();
    }

    /// Whether there is a step to undo.
    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    /// Whether there is a step to redo.
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// The state before `current`, or `None` with nothing to undo; `current` can be redone.
    pub fn undo(&mut self, current: T) -> Option<T> {
        self.run = None;
        let back = self.past.pop()?;
        self.future.push(current);
        Some(back)
    }

    /// The state undone from `current`, or `None` with nothing to redo.
    pub fn redo(&mut self, current: T) -> Option<T> {
        self.run = None;
        let forward = self.future.pop()?;
        self.past.push(current);
        Some(forward)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_back_and_forth_and_forgets_redo_on_a_change() {
        let mut history = DraftHistory::default();
        history.record(1, &2, None);
        history.record(2, &3, None);
        history.record(3, &3, None);
        assert!(history.can_undo() && !history.can_redo());
        assert_eq!(history.undo(3), Some(2));
        assert!(history.can_undo() && history.can_redo());
        assert_eq!(history.undo(2), Some(1));
        assert_eq!(history.undo(1), None);
        assert_eq!(history.redo(1), Some(2));
        history.record(2, &5, None);
        assert_eq!(history.redo(5), None);
        assert_eq!(history.undo(5), Some(2));
    }

    #[test]
    fn a_run_is_one_step() {
        let mut history = DraftHistory::default();
        history.record(1, &2, Some(1));
        history.record(2, &3, Some(1));
        history.record(3, &4, Some(2));
        assert_eq!(history.undo(4), Some(3));
        // After an undo the run goes on as a new step.
        history.record(3, &5, Some(2));
        assert_eq!(history.undo(5), Some(3));
        assert_eq!(history.undo(3), Some(1));
    }

    #[test]
    fn keeps_at_most_its_limit() {
        let mut history = DraftHistory { limit: 2, ..DraftHistory::default() };
        for i in 0..5 {
            history.record(i, &(i + 1), None);
        }
        assert_eq!(history.undo(5), Some(4));
        assert_eq!(history.undo(4), Some(3));
        assert_eq!(history.undo(3), None);
    }
}
