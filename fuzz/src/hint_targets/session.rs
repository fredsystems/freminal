//! Running a decoded input and checking every step of it.

use std::fmt;

use freminal_terminal_emulator::hints::{HintTarget, find_hints, presences};
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use crate::hint_targets::input::{Action, Plan, decode};
use crate::hint_targets::limits::{Call, Over, check};
use crate::hint_targets::oracles::{
    Origin, Violation, check_complete, check_found, check_presences, presence_items,
};
use crate::hint_targets::screen::Screen;
use crate::work::Counting;

/// Cell size in pixels.
const CELL_PX: (usize, usize) = (8, 16);

/// What a step got wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// `find_hints`, or `presences` on the snapshot it came from.
    Found(Violation),
    /// `presences` of the targets found first, on a later snapshot.
    Followed(Violation),
    /// Work over its bound.
    Bound(Over),
}

/// A [`Fault`] and the step it was found in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    pub step: usize,
    pub fault: Fault,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "step {}: ", self.step)?;
        match self.fault {
            Fault::Found(violation) => write!(f, "found: {violation}"),
            Fault::Followed(violation) => write!(f, "followed: {violation}"),
            Fault::Bound(over) => over.fmt(f),
        }
    }
}

/// The targets of the first step that found any.
struct Held {
    targets: Vec<HintTarget>,
    origins: Vec<Origin>,
}

/// Apply a step's action.
fn apply(emulator: &mut TerminalEmulator, action: Action) {
    match action {
        Action::Draw => {}
        Action::Scroll {
            rows_back,
            extra_rows,
        } => emulator.set_requested_scroll_window(rows_back, extra_rows),
        Action::Resize { columns, rows } => {
            emulator.handle_resize_event(columns, rows, CELL_PX.0, CELL_PX.1);
        }
    }
}

/// Feed the terminal of `plan` step by step, handing each snapshot to `each`.
pub(super) fn snapshots<E>(
    plan: &Plan,
    mut each: impl FnMut(usize, &TerminalSnapshot) -> Result<(), E>,
) -> Result<(), E> {
    let (mut emulator, _replies) = TerminalEmulator::new_headless(Some(plan.scrollback));
    emulator.handle_resize_event(plan.columns, plan.rows, CELL_PX.0, CELL_PX.1);
    for (step, this) in plan.steps.iter().enumerate() {
        emulator.handle_incoming_data(&this.bytes);
        apply(&mut emulator, this.action);
        emulator.internal.window_commands.clear();
        each(step, &emulator.build_snapshot())?;
    }
    Ok(())
}

/// What lives as long as the fuzzing process.
pub struct Session {
    counting: Counting,
}

impl Session {
    #[must_use]
    pub const fn new(counting: Counting) -> Self {
        Self { counting }
    }

    /// Run `data` and check every step.
    ///
    /// # Errors
    ///
    /// The first [`Failure`].
    pub fn run(&mut self, data: &[u8]) -> Result<(), Failure> {
        let Some(plan) = decode(data) else {
            return Ok(());
        };
        let mut held: Option<Held> = None;
        snapshots(&plan, |step, snapshot| {
            self.check_step(snapshot, &mut held)
                .map_err(|fault| Failure { step, fault })
        })
    }

    fn check_step(
        &mut self,
        snapshot: &TerminalSnapshot,
        held: &mut Option<Held>,
    ) -> Result<(), Fault> {
        let screen = Screen::read(snapshot);
        let (found, work) = self.counting.measure(|| find_hints(snapshot));
        if let Some(work) = work {
            check(Call::Find, work, screen.items()).map_err(Fault::Bound)?;
        }
        let origins = check_found(&screen, &found.targets).map_err(Fault::Found)?;
        check_complete(&screen, &found).map_err(Fault::Found)?;
        self.follow(snapshot, &screen, &found.targets, &origins, Fault::Found)?;
        match held {
            Some(held) => self.follow(
                snapshot,
                &screen,
                &held.targets,
                &held.origins,
                Fault::Followed,
            )?,
            None if found.targets.is_empty() => {}
            None => {
                *held = Some(Held {
                    targets: found.targets,
                    origins,
                });
            }
        }
        Ok(())
    }

    fn follow(
        &mut self,
        snapshot: &TerminalSnapshot,
        screen: &Screen<'_>,
        targets: &[HintTarget],
        origins: &[Origin],
        fault: fn(Violation) -> Fault,
    ) -> Result<(), Fault> {
        let (answers, work) = self.counting.measure(|| presences(targets, snapshot));
        if let Some(work) = work {
            check(Call::Presences, work, presence_items(screen, targets)).map_err(Fault::Bound)?;
        }
        check_presences(screen, targets, origins, &answers).map_err(fault)
    }
}
