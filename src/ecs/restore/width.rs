//! Saved width is intent, not the transient geometry reported during app startup.

use bevy::ecs::component::Component;
use bevy::ecs::entity::Entity;
use bevy::ecs::hierarchy::ChildOf;
use bevy::ecs::message::MessageReader;
use bevy::ecs::query::{Changed, With};
use bevy::ecs::resource::Resource;
use bevy::ecs::system::{Commands, NonSend, Query, Res, ResMut};
use bevy::math::IRect;
use tracing::debug;

use crate::config::Config;
use crate::ecs::layout::LayoutStrip;
use crate::ecs::{Bounds, Position, ResizeMarker, SpawnCommandsExt, Unmanaged, WindowDisposition};
use crate::events::Event;
use crate::manager::{Display, Origin, Size, Window, WindowManager, origin_from};
use crate::platform::AxMainThread;

#[derive(Component)]
pub(crate) struct RestoredWidth {
    ratio: f64,
    retries_remaining: u8,
}

impl RestoredWidth {
    pub(super) fn new(ratio: f64) -> Self {
        // The restore planner validates persisted ratios before constructing intent.
        debug_assert!(ratio.is_finite() && ratio > 0.0);
        Self {
            ratio,
            retries_remaining: 2,
        }
    }

    pub(crate) fn ratio(&self) -> f64 {
        self.ratio
    }
}

/// Only explicit horizontal-size commands supersede restored width intent.
pub(crate) fn resize_from_user(commands: &mut Commands, entity: Entity, size: Size) {
    if size.x <= 0 || size.y <= 0 {
        return;
    }
    commands.entity(entity).remove::<RestoredWidth>();
    commands.resize_entity(entity, size);
}

/// Correct a rejected/reset startup size without a polling timer or an unbounded
/// AX feedback loop. The persisted intent survives even after attempts run out.
#[allow(clippy::type_complexity)]
pub(crate) fn retry_widths(
    mut windows: Query<
        (
            Entity,
            &Window,
            &Bounds,
            &mut RestoredWidth,
            Option<&ResizeMarker>,
            &WindowDisposition,
            Option<&Unmanaged>,
        ),
        Changed<Bounds>,
    >,
    strips: Query<(&LayoutStrip, &ChildOf)>,
    displays: Query<&Display>,
    gesture: Res<NativeResizeState>,
    config: Res<Config>,
    mut commands: Commands,
) {
    if !config.into_inner().restore_enabled() {
        return;
    }
    let gesture = gesture.into_inner();
    for (entity, window, bounds, mut intent, resize, disposition, unmanaged) in &mut windows {
        if resize.is_some()
            || !disposition.owns_geometry(unmanaged)
            || intent.retries_remaining == 0
            || gesture.0.is_some_and(|gesture| gesture.entity == entity)
        {
            continue;
        }
        let Some(display_width) = strips
            .iter()
            .find_map(|(strip, parent)| {
                strip
                    .contains(entity)
                    .then(|| {
                        displays
                            .get(parent.parent())
                            .ok()
                            .map(|display| display.bounds().width())
                    })
                    .flatten()
            })
            .filter(|width| *width > 0)
        else {
            continue;
        };
        let target = (f64::from(display_width) * intent.ratio).round() as i32;
        if bounds.0.x.abs_diff(target) <= 1 {
            continue;
        }
        intent.retries_remaining -= 1;
        debug!(target: "paneru::restore_diagnostics", event = "restore_width_retry",
            window_id = window.id(), actual_width = bounds.0.x, requested_width = target,
            saved_ratio = intent.ratio, attempts_left = intent.retries_remaining);
        commands.resize_entity(entity, bounds.0.with_x(target));
    }
}

#[derive(Clone, Copy)]
pub(crate) struct NativeResizeGesture {
    entity: Entity,
    initial_width: i32,
    pointer: Origin,
}

#[derive(Default, Resource)]
pub(crate) struct NativeResizeState(Option<NativeResizeGesture>);

fn near_horizontal_resize_edge(frame: IRect, point: Origin) -> bool {
    const EDGE_SLOP: i32 = 8;
    point.y >= frame.min.y - EDGE_SLOP
        && point.y <= frame.max.y + EDGE_SLOP
        && (point.x.abs_diff(frame.min.x) <= EDGE_SLOP as u32
            || point.x.abs_diff(frame.max.x) <= EDGE_SLOP as u32)
}

/// A real edge drag may replace saved intent. A click in window content, a
/// resize notification by itself, and a no-op edge click may not. Down/up are
/// sufficient; no mouse-move/drag subscription or background sampling is needed.
#[allow(clippy::needless_pass_by_value, clippy::type_complexity)]
pub(crate) fn accept_native_user_resize(
    _main_thread: NonSend<AxMainThread>,
    mut events: MessageReader<Event>,
    mut windows: Query<
        (
            Entity,
            &mut Window,
            &Position,
            &Bounds,
            &WindowDisposition,
            Option<&Unmanaged>,
        ),
        With<RestoredWidth>,
    >,
    manager: Res<WindowManager>,
    mut gesture: ResMut<NativeResizeState>,
    mut commands: Commands,
) {
    if windows.is_empty() {
        events.clear();
        gesture.0 = None;
        return;
    }
    for event in events.read() {
        if let Event::MouseDown { point, .. } = event {
            gesture.0 = None;
            let pointer = origin_from(*point);
            // Most clicks are in content. Do not hit-test WindowServer unless
            // a restored window actually has a resize edge at this position.
            let mut candidates =
                windows
                    .iter()
                    .filter(|(_, window, position, bounds, disposition, unmanaged)| {
                        if !disposition.owns_geometry(*unmanaged) {
                            return false;
                        }
                        // Position and Bounds include both padding margins. Mouse events
                        // use native screen coordinates, so compare to the unpadded frame.
                        let padding =
                            Size::new(window.horizontal_padding(), window.vertical_padding());
                        let frame = IRect {
                            min: position.0 + padding,
                            max: position.0 + bounds.0 - padding,
                        };
                        !frame.is_empty() && near_horizontal_resize_edge(frame, pointer)
                    });
            let Some(first) = candidates.next() else {
                continue;
            };
            let target = match manager.find_window_at_point(point) {
                Ok(id) => std::iter::once(first)
                    .chain(candidates)
                    .find(|(_, w, ..)| w.id() == id),
                // On an outside edge the OS may hit nothing. Geometry alone
                // is sufficient only when a single restored edge qualifies.
                Err(_) => candidates.next().is_none().then_some(first),
            };
            let Some((entity, _, _, bounds, _, _)) = target else {
                continue;
            };
            gesture.0 = Some(NativeResizeGesture {
                entity,
                initial_width: bounds.0.x,
                pointer,
            });
            // An active user drag must not compete with a startup retry.
            commands.entity(entity).remove::<ResizeMarker>();
            continue;
        }

        let Event::MouseUp { point, .. } = event else {
            continue;
        };
        let Some(active) = gesture.0.take() else {
            continue;
        };
        if origin_from(*point) == active.pointer {
            continue;
        }
        let Ok((_, mut window, _, _, disposition, unmanaged)) = windows.get_mut(active.entity)
        else {
            continue;
        };
        if !disposition.owns_geometry(unmanaged) {
            continue;
        }
        // Read back on mouse-up: the final AX resize notification can
        // arrive after the input gesture, or the whole drag can share one batch.
        if let Ok(frame) = window.update_frame()
            && frame.width() != active.initial_width
        {
            debug!(target: "paneru::restore_diagnostics", event = "user_native_width_accepted",
                window_id = window.id(), previous_width = active.initial_width, width = frame.width());
            commands
                .entity(active.entity)
                .remove::<(RestoredWidth, ResizeMarker)>();
        }
    }
}
