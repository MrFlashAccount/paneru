#![allow(clippy::cast_possible_truncation)]

use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};
use tracing::{error, warn};
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

mod accessibility_prompt;
mod commands;
mod config;
mod ecs;
mod errors;
mod events;
mod frame_metrics;
mod manager;
mod menubar;
mod overlay;
mod platform;
mod updater;
mod util;

#[cfg(test)]
mod tests;

use events::EventSender;

use errors::Result;

use crate::accessibility_prompt::{AccessReason, SettingsGuide};
use crate::ecs::runtime::access::{SessionEnd, run_session};
use crate::ecs::setup_bevy_app;
use crate::events::{Event, EventReceiver};
use crate::manager::check_ax_privilege;
use crate::menubar::MenuBarManager;
use crate::platform::PlatformCallbacks;
use bevy::ecs::system::RunSystemOnce;

/// Starts the packaged Paneru application using its fixed runtime path.
///
/// # Returns
///
/// `Ok(())` if the application runs successfully, otherwise `Err(Error)`.
fn main() -> Result<()> {
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(
            fmt::layer()
                .with_level(true)
                .with_line_number(true)
                .with_file(true)
                .with_target(true)
                .with_thread_ids(false)
                .with_writer(std::io::stderr)
                .compact(),
        )
        .init();

    run().inspect_err(|err| {
        error!("Error launching Paneru: {err}");
    })
}

fn run() -> Result<()> {
    let (sender, mut receiver) = EventSender::new();
    let mut platform_callbacks = PlatformCallbacks::new(sender.clone());
    let mtm = platform_callbacks.main_thread_marker;
    let mut menu = MenuBarManager::new(mtm, sender.clone());
    let mut paused = (!check_ax_privilege()).then_some(AccessReason::Required);
    loop {
        if let Some(reason) = paused
            && !wait_for_accessibility(&mut platform_callbacks, &mut menu, &receiver, reason)
        {
            return Ok(());
        }

        if let Err(err) = platform_callbacks.setup_handlers() {
            // Permission may have changed between the probe and tap creation.
            if check_ax_privilege() {
                return Err(err);
            }
            platform_callbacks.suspend_handlers();
            paused = Some(AccessReason::Revoked);
            continue;
        }

        let mut app = setup_bevy_app(sender.clone(), mtm)?;
        app.insert_non_send_resource(platform_callbacks)
            .insert_non_send_resource(menu)
            .insert_non_send_resource(receiver);

        if run_session(&mut app) == SessionEnd::Quit {
            return Ok(());
        }

        // Keep one AppKit status item, updater, and event source for the
        // process. Drop stale AX objects and rediscover windows on re-grant.
        let world = app.world_mut();
        if let Err(err) = world.run_system_once(ecs::clear_window_effects) {
            warn!(%err, "Failed to clear paused window effects");
        }
        commands::clear_last_focused_window_target();
        platform_callbacks = world
            .remove_non_send_resource()
            .expect("installed platform");
        menu = world.remove_non_send_resource().expect("installed menu");
        receiver = world
            .remove_non_send_resource()
            .expect("installed receiver");
        paused = Some(AccessReason::Revoked);
    }
}

fn wait_for_accessibility(
    platform: &mut PlatformCallbacks,
    menu: &mut MenuBarManager,
    receiver: &EventReceiver,
    reason: AccessReason,
) -> bool {
    warn!("Window management paused until Accessibility access is granted");
    menu.show_accessibility_required(reason);
    let mut guide = SettingsGuide::default();
    let mut next_check = Instant::now();
    loop {
        let action = drain_standby_events(receiver, || menu.refresh_updater());
        if action == StandbyAction::Quit {
            return false;
        }
        let now = Instant::now();
        if action == StandbyAction::OpenSettings || now >= next_check {
            if !guide.dragging() && check_ax_privilege() {
                return true;
            }
            next_check = now + Duration::from_secs(1);
        }
        let wake = objc2::rc::autoreleasepool(|_| {
            if action == StandbyAction::OpenSettings {
                guide.open(platform.main_thread_marker);
            }
            guide.next_wake(platform.main_thread_marker, next_check)
        });
        platform.pump_cocoa_event_loop(Some(wake.saturating_duration_since(Instant::now())), None);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum StandbyAction {
    Wait,
    OpenSettings,
    Quit,
}

/// Discard stale window events rather than replaying them after a grant.
/// A pending Quit must win even if permission was granted on the same wake.
/// Coalesce setup clicks and only open Settings after checking for Quit and trust.
fn drain_standby_events(receiver: &EventReceiver, mut refresh: impl FnMut()) -> StandbyAction {
    let mut action = StandbyAction::Wait;
    loop {
        match receiver.try_recv() {
            Ok(
                Event::Exit
                | Event::Command {
                    command: commands::Command::Quit,
                },
            )
            | Err(TryRecvError::Disconnected) => return StandbyAction::Quit,
            Ok(Event::OpenAccessibilitySettings) => action = StandbyAction::OpenSettings,
            Ok(Event::UpdaterStatusChanged | Event::StatusMenuOpened) => refresh(),
            Ok(_) => {}
            Err(TryRecvError::Empty) => return action,
        }
    }
}

#[cfg(test)]
mod permission_tests {
    use super::*;

    #[test]
    fn standby_refreshes_updates_but_drops_window_work_before_resuming() {
        let (sender, receiver) = EventSender::new();
        sender.send(Event::WindowMoved { window_id: 7 }).unwrap();
        sender.send(Event::UpdaterStatusChanged).unwrap();
        sender
            .send(Event::Command {
                command: commands::Command::Window(commands::Operation::SetWidth(2.0)),
            })
            .unwrap();
        let mut refreshed = false;
        assert_eq!(
            drain_standby_events(&receiver, || refreshed = true),
            StandbyAction::Wait
        );
        assert!(refreshed);
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn setup_only_opens_on_an_explicit_click_and_never_repeats_on_wake() {
        let (sender, receiver) = EventSender::new();
        sender.send(Event::StatusMenuOpened).unwrap();
        assert_eq!(drain_standby_events(&receiver, || {}), StandbyAction::Wait);
        sender.send(Event::OpenAccessibilitySettings).unwrap();
        sender.send(Event::OpenAccessibilitySettings).unwrap();
        assert_eq!(
            drain_standby_events(&receiver, || {}),
            StandbyAction::OpenSettings
        );
        assert_eq!(drain_standby_events(&receiver, || {}), StandbyAction::Wait);
    }

    #[test]
    fn standby_does_not_lose_quit_behind_a_menu_open_event() {
        let (sender, receiver) = EventSender::new();
        sender.send(Event::StatusMenuOpened).unwrap();
        sender.send(Event::OpenAccessibilitySettings).unwrap();
        sender
            .send(Event::Command {
                command: commands::Command::Quit,
            })
            .unwrap();
        assert_eq!(drain_standby_events(&receiver, || {}), StandbyAction::Quit);
    }
}
