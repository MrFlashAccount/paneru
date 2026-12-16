//! The native event pump can wake after trust has been withdrawn. Stop at
//! that boundary, before window commands, AX reads, or persistence run.
use std::time::{Duration, Instant};

use bevy::app::{App, First, MainScheduleOrder};
use bevy::ecs::resource::Resource;
use bevy::ecs::schedule::ScheduleLabel;

use crate::commands::Command;
use crate::events::Event;

// macOS can remove access without sending a tap notification. Bound idle
// detection without querying TCC on every Cocoa wake or animation frame.
const TRUST_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Action {
    Continue,
    Suspend,
    Rearm,
}

#[derive(Resource)]
pub(super) struct AccessMonitor {
    next_check: Instant,
    stopped: Option<SessionEnd>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionEnd {
    Quit,
    Revoked,
}

impl AccessMonitor {
    fn new(now: Instant) -> Self {
        Self {
            next_check: now + TRUST_INTERVAL,
            stopped: None,
        }
    }

    pub(super) fn next_check(&self) -> Instant {
        self.next_check
    }

    pub(super) fn after_pump(
        &mut self,
        now: Instant,
        events: &[Event],
        exiting: bool,
        trusted: impl FnOnce() -> bool,
    ) -> Action {
        let mut rearm = false;
        let mut check = exiting || now >= self.next_check;
        let mut quit = exiting;
        for event in events {
            match event {
                Event::InputTapDisabled => rearm = true,
                Event::StatusMenuOpened | Event::SystemWoke { .. } => check = true,
                Event::Command {
                    command: Command::Quit,
                } => quit = true,
                _ => {}
            }
        }
        if !check && !rearm && !quit {
            return Action::Continue;
        }
        self.next_check = now + TRUST_INTERVAL;
        if !trusted() {
            self.stopped = Some(if quit {
                SessionEnd::Quit
            } else {
                SessionEnd::Revoked
            });
            return Action::Suspend;
        }
        if rearm {
            Action::Rearm
        } else {
            Action::Continue
        }
    }
}

/// Keep Bevy's startup and frame order. Run First (time, message rotation,
/// native pump) separately so a revoked session cannot reach `PreUpdate` or
/// publish an empty layout. `AppExit` is reserved for a real, trusted quit:
/// its cleanup deliberately resizes and centers windows.
pub(crate) fn run_session(app: &mut App) -> SessionEnd {
    app.finish();
    app.cleanup();
    app.insert_resource(AccessMonitor::new(Instant::now()));
    let world = app.world_mut();
    let mut order = world.resource_mut::<MainScheduleOrder>();
    assert_eq!(order.labels.remove(0), First.intern());
    for label in std::mem::take(&mut order.startup_labels) {
        let _ = world.try_run_schedule(label);
    }
    loop {
        app.world_mut().run_schedule(First);
        if let Some(end) = app.world().resource::<AccessMonitor>().stopped {
            return end;
        }
        app.update();
        if app.should_exit().is_some() {
            return SessionEnd::Quit;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::app::{AppExit, PostUpdate, PreUpdate, Startup, Update};
    use bevy::ecs::message::MessageWriter;
    use bevy::ecs::system::{Res, ResMut};

    #[test]
    fn a_disabled_tap_is_rearmed_only_while_trusted() {
        let now = Instant::now();
        let mut monitor = AccessMonitor::new(now);
        assert_eq!(
            monitor.after_pump(now, &[Event::InputTapDisabled], false, || true),
            Action::Rearm
        );
        assert_eq!(
            monitor.after_pump(now, &[Event::InputTapDisabled], false, || false),
            Action::Suspend
        );
        assert_eq!(monitor.stopped, Some(SessionEnd::Revoked));
    }

    #[test]
    fn frame_traffic_does_not_poll_trust_or_postpone_the_deadline() {
        let now = Instant::now();
        let mut monitor = AccessMonitor::new(now);
        for n in 0..240 {
            let frame = now + Duration::from_millis(n * 4);
            assert_eq!(
                monitor.after_pump(
                    frame,
                    &[Event::Swipe {
                        delta: 2.,
                        fingers: 3
                    }],
                    false,
                    || panic!("probe on animation frame")
                ),
                Action::Continue
            );
        }
        assert_eq!(
            monitor.after_pump(now + TRUST_INTERVAL, &[], false, || false),
            Action::Suspend
        );
    }

    #[test]
    fn quit_beats_simultaneous_loss_of_trust() {
        let now = Instant::now();
        let mut monitor = AccessMonitor::new(now);
        let events = [
            Event::StatusMenuOpened,
            Event::Command {
                command: Command::Quit,
            },
        ];
        assert_eq!(
            monitor.after_pump(now, &events, false, || false),
            Action::Suspend
        );
        assert_eq!(monitor.stopped, Some(SessionEnd::Quit));
    }

    #[derive(Resource, Default)]
    struct Frames {
        startups: usize,
        pumps: usize,
        commands: usize,
        saves: usize,
    }

    fn session() -> App {
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins)
            .init_resource::<Frames>()
            .add_systems(Startup, |mut count: ResMut<Frames>| count.startups += 1)
            .add_systems(PreUpdate, |mut count: ResMut<Frames>| count.commands += 1)
            .add_systems(PostUpdate, |mut count: ResMut<Frames>| count.saves += 1);
        app
    }

    #[test]
    fn revocation_skips_window_work_and_saves_then_a_fresh_session_can_quit() {
        let mut first = session();
        first.add_systems(
            First,
            |mut count: ResMut<Frames>, mut monitor: ResMut<AccessMonitor>| {
                count.pumps += 1;
                assert_eq!(count.startups, 1);
                assert!(count.pumps <= 2);
                if count.pumps == 2 {
                    monitor.after_pump(
                        Instant::now(),
                        &[
                            Event::Swipe {
                                delta: 5.,
                                fingers: 3,
                            },
                            Event::InputTapDisabled,
                        ],
                        false,
                        || false,
                    );
                }
            },
        );
        assert_eq!(run_session(&mut first), SessionEnd::Revoked);
        let count = first.world().resource::<Frames>();
        assert_eq!((count.pumps, count.commands, count.saves), (2, 1, 1));
        drop(first);

        let mut second = session();
        second.add_systems(
            Update,
            |count: Res<Frames>, mut exits: MessageWriter<AppExit>| {
                assert_eq!(count.startups, 1);
                assert_eq!(count.commands, 1);
                exits.write(AppExit::Success);
            },
        );
        assert_eq!(run_session(&mut second), SessionEnd::Quit);
        assert_eq!(second.world().resource::<Frames>().saves, 1);
    }
}
