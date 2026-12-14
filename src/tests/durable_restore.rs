//! Regression coverage for durable restore reconciliation and configuration changes.

use crate::config::Config;
use crate::ecs::layout::LayoutStrip;
use crate::ecs::restore::SessionRestore;
use crate::ecs::state::{PaneruState, SavedWindow};
use crate::ecs::{SpawnWindowTrigger, WidthRatio, WindowDisposition};
use crate::tests::state::extract_state;
use crate::tests::{
    TEST_DISPLAY_HEIGHT, TEST_PROCESS_ID, TEST_WINDOW_WIDTH, TEST_WORKSPACE_ID, TestHarness,
    find_window_entity,
};
use bevy::math::IRect;

fn pump(harness: &mut TestHarness, frames: usize) {
    for _ in 0..frames {
        for event in harness.mock_state.drain_events() {
            harness.world().write_message(event);
        }
        harness.app.update();
    }
}

fn with_catalog(count: i32) -> TestHarness {
    let mut harness = TestHarness::new().with_windows(count);
    pump(&mut harness, 10);
    let saved = extract_state(&mut harness, None);
    assert_eq!(saved.windows().count(), usize::try_from(count).unwrap());
    harness
        .world()
        .insert_resource(SessionRestore::from_live_snapshot(saved));
    harness
}

fn close(harness: &mut TestHarness, window_id: i32) {
    harness.mock_state.os_close_window(window_id);
    pump(harness, 5);
    let world = harness.world();
    assert!(
        world
            .query::<&crate::manager::Window>()
            .iter(world)
            .all(|window| window.id() != window_id),
        "the closed native window must also leave ECS"
    );
}

fn add_window(harness: &mut TestHarness, window_id: i32, identity: Option<&SavedWindow>) {
    let window = harness.mock_state.spawn_window(
        TEST_PROCESS_ID,
        TEST_WORKSPACE_ID,
        window_id,
        IRect::new(0, 20, TEST_WINDOW_WIDTH, TEST_DISPLAY_HEIGHT),
    );
    if let Some(saved) = identity {
        harness.mock_state.update_window(window_id, |window| {
            window.title.clone_from(&saved.title);
            window.identifier.clone_from(&saved.identifier);
            window.role.clone_from(&saved.role);
            window.subrole.clone_from(&saved.subrole);
        });
    }
    harness.world().trigger(SpawnWindowTrigger(vec![window]));
    pump(harness, 15);
}

fn save(harness: &mut TestHarness) -> PaneruState {
    let previous = harness
        .world()
        .resource::<SessionRestore>()
        .catalog()
        .clone();
    let live = extract_state(harness, Some(&previous));
    harness
        .world()
        .resource_mut::<SessionRestore>()
        .reconcile_persisted_state(live)
}

fn rows(harness: &mut TestHarness) -> Vec<(u32, Vec<i32>)> {
    let world = harness.world();
    let mut query = world.query::<&LayoutStrip>();
    query
        .iter(world)
        .filter(|strip| strip.id() == TEST_WORKSPACE_ID && !strip.all_windows().is_empty())
        .map(|strip| {
            (
                strip.virtual_index,
                strip
                    .all_windows()
                    .iter()
                    .map(|entity| world.get::<crate::manager::Window>(*entity).unwrap().id())
                    .collect(),
            )
        })
        .collect()
}

fn replacement_harness(save_bootstrap: bool) -> (TestHarness, SavedWindow) {
    use crate::commands::{Command, Operation};
    use crate::ecs::DefaultWindowDisposition;
    use crate::events::Event;

    let mut harness = with_catalog(1);
    harness.world().write_message(Event::Command {
        command: Command::Window(Operation::SetWidth(1.5)),
    });
    pump(&mut harness, 30);
    let original = save(&mut harness).windows().next().unwrap().clone();
    assert_eq!(original.width_ratio, Some(1.5));
    harness
        .world()
        .insert_resource(DefaultWindowDisposition(WindowDisposition::Passthrough));
    close(&mut harness, 0);
    harness = harness.with_app(TEST_PROCESS_ID + 1, "test", "Relaunched app", |_| {});
    spawn_replacement(&mut harness, 99, &original, "Bootstrap");
    assert_restored(&mut harness, 99);
    if save_bootstrap {
        let saved = save(&mut harness);
        assert_eq!(saved.windows().next().unwrap().window_id, 99);
    }
    (harness, original)
}

fn spawn_replacement(harness: &mut TestHarness, id: i32, saved: &SavedWindow, title: &str) {
    let window = harness.mock_state.spawn_window(
        TEST_PROCESS_ID + 1,
        TEST_WORKSPACE_ID,
        id,
        IRect::new(0, 20, crate::tests::TEST_DISPLAY_WIDTH, TEST_DISPLAY_HEIGHT),
    );
    harness.mock_state.update_window(id, |window| {
        window.title = title.to_owned();
        window.identifier.clone_from(&saved.identifier);
        window.role.clone_from(&saved.role);
        window.subrole.clone_from(&saved.subrole);
    });
    harness.world().trigger(SpawnWindowTrigger(vec![window]));
    pump(harness, 30);
}

fn assert_restored(harness: &mut TestHarness, id: i32) {
    let world = harness.world();
    let entity = find_window_entity(id, world);
    assert_eq!(
        world.get::<WindowDisposition>(entity),
        Some(&WindowDisposition::Managed)
    );
    assert!(world.get::<crate::ecs::Unmanaged>(entity).is_none());
    assert_eq!(world.get::<WidthRatio>(entity).unwrap().0, 1.5);
    assert_eq!(
        world
            .get::<crate::manager::Window>(entity)
            .unwrap()
            .frame()
            .width(),
        crate::tests::TEST_DISPLAY_WIDTH * 3 / 2
    );
}

fn assert_passthrough(harness: &mut TestHarness, id: i32) {
    let world = harness.world();
    let entity = find_window_entity(id, world);
    assert_eq!(
        world.get::<WindowDisposition>(entity),
        Some(&WindowDisposition::Passthrough)
    );
}

#[test]
fn serial_window_replacement_restores_ownership_and_width() {
    let (mut harness, saved) = replacement_harness(true);
    close(&mut harness, 99);
    spawn_replacement(&mut harness, 100, &saved, "Loaded document");
    assert_restored(&mut harness, 100);
}

#[test]
fn overlapping_window_replacement_restores_ownership_and_width() {
    assert_overlapping_replacement(true);
}

#[test]
fn restoring_oversized_geometry_uses_the_native_restore_path_and_keeps_its_slot() {
    let mut harness = with_catalog(2);
    let mut catalog = save(&mut harness);
    let original = catalog
        .windows_mut()
        .find(|window| window.window_id == 0)
        .unwrap();
    original.width_ratio = Some(1.5);
    original.strip_position_x = Some(0);
    let original = original.clone();
    harness
        .world()
        .insert_resource(SessionRestore::from_live_snapshot(catalog));
    harness
        .world()
        .insert_resource(crate::ecs::DefaultWindowDisposition(
            WindowDisposition::Passthrough,
        ));
    let row = rows(&mut harness)[0].0;
    close(&mut harness, 0);
    let window = harness.mock_state.spawn_window(
        TEST_PROCESS_ID,
        TEST_WORKSPACE_ID,
        99,
        IRect::new(0, 20, crate::tests::TEST_DISPLAY_WIDTH, TEST_DISPLAY_HEIGHT),
    );
    harness.mock_state.update_window(99, |window| {
        window.title.clone_from(&original.title);
        window.identifier.clone_from(&original.identifier);
        window.role.clone_from(&original.role);
        window.subrole.clone_from(&original.subrole);
        // Ordinary native resizing cannot grow from the display's right edge.
        // The restore-specific adapter must stage the resize and preserve x/y.
        window.resize_right_edge = Some(crate::tests::TEST_DISPLAY_WIDTH);
    });
    harness.world().trigger(SpawnWindowTrigger(vec![window]));
    pump(&mut harness, 30);
    assert_restored(&mut harness, 99);
    assert_eq!(rows(&mut harness), vec![(row, vec![99, 1])]);
    let entity = find_window_entity(99, harness.world());
    let origin = harness
        .world()
        .get::<crate::manager::Window>(entity)
        .unwrap()
        .frame()
        .min;
    assert_eq!(
        origin,
        crate::manager::Origin::new(0, crate::tests::TEST_MENUBAR_HEIGHT)
    );
    let persisted = save(&mut harness);
    let restored = persisted
        .windows()
        .find(|window| window.window_id == 99)
        .unwrap();
    assert_eq!(restored.width_ratio, Some(1.5));
    assert_eq!(restored.strip_position_x, Some(0));
}

#[test]
fn startup_native_size_cannot_overwrite_saved_width_before_handoff() {
    let (mut harness, original) = replacement_harness(true);
    let before = rows(&mut harness);
    // Reproduce the captured Codex sequence: restore 150%, observe a native
    // 100% startup size, persist it, then replace the temporary native window.
    harness.mock_state.update_window(99, |window| {
        window.maximum_width = Some(crate::tests::TEST_DISPLAY_WIDTH);
    });
    harness.mock_state.os_resize_window(
        99,
        crate::manager::Size::new(crate::tests::TEST_DISPLAY_WIDTH, TEST_DISPLAY_HEIGHT),
    );
    pump(&mut harness, 30);
    let checkpoint = save(&mut harness);
    assert_eq!(
        checkpoint.windows().next().unwrap().width_ratio,
        Some(1.5),
        "a startup/native resize is not a new saved-width choice"
    );
    let requests = harness.mock_state.resize_requests(99);
    pump(&mut harness, 100);
    assert_eq!(
        harness.mock_state.resize_requests(99),
        requests,
        "a constrained window must not cause an endless restore loop"
    );
    spawn_replacement(&mut harness, 100, &original, "Loaded document");
    close(&mut harness, 99);
    pump(&mut harness, 30);
    assert_restored(&mut harness, 100);
    assert_eq!(rows(&mut harness), vec![(before[0].0, vec![100])]);
    let final_state = save(&mut harness);
    assert_eq!(final_state.windows().next().unwrap().width_ratio, Some(1.5));
}

#[test]
fn saved_width_survives_a_constrained_window_and_catalog_reload() {
    let (mut harness, original) = replacement_harness(true);
    harness.mock_state.update_window(99, |window| {
        window.maximum_width = Some(crate::tests::TEST_DISPLAY_WIDTH);
    });
    harness.mock_state.os_resize_window(
        99,
        crate::manager::Size::new(crate::tests::TEST_DISPLAY_WIDTH, TEST_DISPLAY_HEIGHT),
    );
    pump(&mut harness, 30);
    let checkpoint = save(&mut harness);
    close(&mut harness, 99);
    let reloaded = serde_json::from_str(&serde_json::to_string(&checkpoint).unwrap()).unwrap();
    harness
        .world()
        .insert_resource(SessionRestore::from_live_snapshot(reloaded));
    spawn_replacement(&mut harness, 100, &original, "Loaded document");
    assert_restored(&mut harness, 100);
}

#[test]
fn explicit_width_commands_replace_restored_intent() {
    use crate::commands::{Command, Operation};
    use crate::events::Event;

    for ratio in [1.0, 1.25, 1.75] {
        let (mut harness, _) = replacement_harness(true);
        harness.mock_state.focus_window(99);
        pump(&mut harness, 5);
        harness.world().write_message(Event::Command {
            command: Command::Window(Operation::SetWidth(ratio)),
        });
        pump(&mut harness, 30);
        assert_eq!(
            save(&mut harness).windows().next().unwrap().width_ratio,
            Some(ratio)
        );
    }
}

#[test]
fn explicit_choice_of_current_width_replaces_the_larger_saved_target() {
    use crate::commands::{Command, Operation};
    use crate::events::Event;

    for operation in [
        Operation::SetWidth(1.0),
        Operation::FullWidth,
        Operation::Balance,
    ] {
        let (mut harness, _) = replacement_harness(true);
        harness.mock_state.update_window(99, |window| {
            window.maximum_width = Some(crate::tests::TEST_DISPLAY_WIDTH);
        });
        harness.mock_state.os_resize_window(
            99,
            crate::manager::Size::new(crate::tests::TEST_DISPLAY_WIDTH, TEST_DISPLAY_HEIGHT),
        );
        pump(&mut harness, 30);
        assert_eq!(
            save(&mut harness).windows().next().unwrap().width_ratio,
            Some(1.5)
        );
        harness.mock_state.focus_window(99);
        pump(&mut harness, 5);
        harness.world().write_message(Event::Command {
            command: Command::Window(operation),
        });
        pump(&mut harness, 30);
        assert_eq!(
            save(&mut harness).windows().next().unwrap().width_ratio,
            Some(1.0)
        );
    }
}

#[test]
fn disabling_restore_stops_corrective_resizes_of_existing_windows() {
    let (mut harness, _) = replacement_harness(true);
    harness.world().insert_resource(
        Config::try_from("[options]\n[restore]\nenabled = false\n[bindings]\n").unwrap(),
    );
    harness.mock_state.os_resize_window(
        99,
        crate::manager::Size::new(crate::tests::TEST_DISPLAY_WIDTH, TEST_DISPLAY_HEIGHT),
    );
    pump(&mut harness, 30);
    let world = harness.world();
    let entity = find_window_entity(99, world);
    assert_eq!(
        world.get::<crate::ecs::Bounds>(entity).unwrap().0.x,
        crate::tests::TEST_DISPLAY_WIDTH
    );
}

#[test]
fn a_real_native_edge_drag_replaces_restored_intent() {
    assert_native_edge_drag(false, 0);
}

#[test]
fn a_native_edge_drag_in_one_event_batch_replaces_restored_intent() {
    assert_native_edge_drag(true, 0);
}

#[test]
fn native_edge_drag_uses_the_visible_edge_of_a_padded_window() {
    assert_native_edge_drag(false, 24);
}

fn assert_native_edge_drag(one_batch: bool, horizontal_padding: i32) {
    use crate::events::Event;
    use crate::platform::Modifiers;
    use objc2_core_foundation::CGPoint;

    let (mut harness, _) = replacement_harness(true);
    harness
        .mock_state
        .update_window(99, |w| w.horizontal_padding = horizontal_padding);
    let entity = find_window_entity(99, harness.world());
    let position = harness
        .world()
        .get::<crate::ecs::Position>(entity)
        .unwrap()
        .0;
    // The left edge stays inside the native window even when its width shrinks.
    let point = CGPoint::new(
        f64::from(position.x + horizontal_padding + 1),
        f64::from(position.y + 100),
    );
    harness.world().write_message(Event::MouseDown {
        point,
        modifiers: Modifiers::empty(),
    });
    if !one_batch {
        pump(&mut harness, 1);
    }
    harness.mock_state.os_resize_window(
        99,
        crate::manager::Size::new(
            crate::tests::TEST_DISPLAY_WIDTH * 5 / 4,
            TEST_DISPLAY_HEIGHT,
        ),
    );
    if !one_batch {
        pump(&mut harness, 5);
    }
    harness.world().write_message(Event::MouseUp {
        point: CGPoint::new(point.x + 256.0, point.y),
        modifiers: Modifiers::empty(),
    });
    pump(&mut harness, 30);
    assert_eq!(
        save(&mut harness).windows().next().unwrap().width_ratio,
        Some(1.25)
    );
}

#[test]
fn native_edge_drag_at_a_shared_boundary_resizes_only_the_hit_column() {
    assert_shared_edge_drag(100, 0.75);
}

#[test]
fn native_edge_drag_without_a_hit_does_not_guess_between_two_columns() {
    // Just above the shared corner: inside both edge tolerances but
    // outside both native windows.
    assert_shared_edge_drag(-1, 0.5);
}

fn assert_shared_edge_drag(pointer_y_offset: i32, expected_right_ratio: f64) {
    use crate::ecs::{Bounds, Position};
    use crate::events::Event;
    use crate::manager::{Origin, Size, origin_to};
    use crate::platform::Modifiers;
    let mut catalog = save(&mut with_catalog(2));
    for window in catalog.windows_mut() {
        window.width_ratio = Some(0.5);
        window.strip_position_x = Some(0);
    }
    let mut harness = TestHarness::new().with_windows(2);
    harness.world().insert_resource(catalog);
    pump(&mut harness, 20);
    let frame = |h: &mut TestHarness, id| {
        let entity = find_window_entity(id, h.world());
        let origin = h.world().get::<Position>(entity).unwrap().0;
        IRect::from_corners(origin, origin + h.world().get::<Bounds>(entity).unwrap().0)
    };
    let left = frame(&mut harness, 0);
    let right = frame(&mut harness, 1);
    assert_eq!(left.max.x, right.min.x);
    let down = right.min + Origin::new(1, pointer_y_offset);
    harness.world().write_message(Event::MouseDown {
        point: origin_to(down),
        modifiers: Modifiers::empty(),
    });
    pump(&mut harness, 1);
    harness.mock_state.os_resize_window(
        1,
        Size::new(crate::tests::TEST_DISPLAY_WIDTH * 3 / 4, right.height()),
    );
    harness.world().write_message(Event::MouseUp {
        point: origin_to(down - Origin::new(256, 0)),
        modifiers: Modifiers::empty(),
    });
    pump(&mut harness, 30);
    let saved = save(&mut harness);
    for (id, ratio) in [(0, 0.5), (1, expected_right_ratio)] {
        assert_eq!(
            saved
                .windows()
                .find(|w| w.window_id == id)
                .unwrap()
                .width_ratio,
            Some(ratio)
        );
    }
}

#[test]
fn content_click_or_stationary_edge_click_cannot_erase_saved_width() {
    for edge_click in [false, true] {
        let (mut harness, _) = replacement_harness(true);
        let entity = find_window_entity(99, harness.world());
        let position = harness
            .world()
            .get::<crate::ecs::Position>(entity)
            .unwrap()
            .0;
        let point = position + crate::manager::Origin::new(if edge_click { 1 } else { 100 }, 100);
        harness.mock_state.simulate_click(point);
        harness.mock_state.update_window(99, |window| {
            window.maximum_width = Some(crate::tests::TEST_DISPLAY_WIDTH);
        });
        harness.mock_state.os_resize_window(
            99,
            crate::manager::Size::new(crate::tests::TEST_DISPLAY_WIDTH, TEST_DISPLAY_HEIGHT),
        );
        pump(&mut harness, 30);
        assert_eq!(
            save(&mut harness).windows().next().unwrap().width_ratio,
            Some(1.5)
        );
    }
}

#[test]
fn native_resize_of_a_non_restored_window_keeps_existing_behavior() {
    let mut harness = with_catalog(1);
    harness.mock_state.os_resize_window(
        0,
        crate::manager::Size::new(
            crate::tests::TEST_DISPLAY_WIDTH * 5 / 4,
            TEST_DISPLAY_HEIGHT,
        ),
    );
    pump(&mut harness, 30);
    assert_eq!(
        save(&mut harness).windows().next().unwrap().width_ratio,
        Some(1.25)
    );
}

#[test]
fn overlapping_replacement_before_debounced_save_restores_ownership_and_width() {
    assert_overlapping_replacement(false);
}

fn assert_overlapping_replacement(save_bootstrap: bool) {
    let (mut harness, saved) = replacement_harness(save_bootstrap);
    let before = rows(&mut harness);
    spawn_replacement(&mut harness, 100, &saved, "Loaded document");
    assert_passthrough(&mut harness, 100);
    assert_eq!(rows(&mut harness), before, "live owner keeps its slot");
    close(&mut harness, 99);
    pump(&mut harness, 30);
    assert_restored(&mut harness, 100);
    assert_eq!(rows(&mut harness), vec![(before[0].0, vec![100])]);
    let final_state = save(&mut harness);
    assert_eq!(final_state.windows().count(), 1);
    let replacement = final_state.windows().next().unwrap();
    assert_eq!(replacement.window_id, 100);
    assert_eq!(replacement.width_ratio, Some(1.5));
}

#[test]
fn ambiguous_replacements_wait_until_only_one_survives() {
    let (mut harness, saved) = replacement_harness(true);
    spawn_replacement(&mut harness, 100, &saved, "First document");
    spawn_replacement(&mut harness, 101, &saved, "Second document");
    close(&mut harness, 99);
    assert_passthrough(&mut harness, 100);
    assert_passthrough(&mut harness, 101);
    close(&mut harness, 101);
    pump(&mut harness, 30);
    assert_restored(&mut harness, 100);
}

#[test]
fn explicit_opt_out_cancels_pending_replacement() {
    use crate::commands::{Command, Operation};
    use crate::events::Event;
    let (mut harness, saved) = replacement_harness(true);
    spawn_replacement(&mut harness, 100, &saved, "Loaded document");
    for _ in 0..2 {
        harness.world().write_message(Event::Command {
            command: Command::Window(Operation::Manage(Some(100))),
        });
        pump(&mut harness, 10);
    }
    assert_passthrough(&mut harness, 100);
    close(&mut harness, 99);
    assert_passthrough(&mut harness, 100);
}

#[test]
fn disabling_restore_before_owner_closes_does_not_claim_replacement() {
    let (mut harness, saved) = replacement_harness(true);
    spawn_replacement(&mut harness, 100, &saved, "Loaded document");
    harness.world().insert_resource(
        Config::try_from("[options]\n[restore]\nenabled = false\n[bindings]\n").unwrap(),
    );
    close(&mut harness, 99);
    assert_passthrough(&mut harness, 100);
}

#[test]
fn replacement_handoff_preserves_other_saved_windows_and_order() {
    let mut harness = with_catalog(3);
    let saved = harness
        .world()
        .resource::<SessionRestore>()
        .catalog()
        .windows()
        .find(|window| window.window_id == 1)
        .unwrap()
        .clone();
    harness
        .world()
        .insert_resource(crate::ecs::DefaultWindowDisposition(
            WindowDisposition::Passthrough,
        ));
    let before = rows(&mut harness);
    add_window(&mut harness, 101, Some(&saved));
    assert_passthrough(&mut harness, 101);
    close(&mut harness, 1);
    pump(&mut harness, 30);
    let world = harness.world();
    let replacement = find_window_entity(101, world);
    assert_eq!(
        world.get::<WindowDisposition>(replacement),
        Some(&WindowDisposition::Managed)
    );
    assert_eq!(
        world.get::<WidthRatio>(replacement).unwrap().0,
        saved.width_ratio.unwrap()
    );
    assert_eq!(rows(&mut harness), vec![(before[0].0, vec![0, 101, 2])]);
}

#[test]
fn explicit_passthrough_rule_blocks_pending_handoff() {
    let (mut harness, saved) = replacement_harness(true);
    spawn_replacement(&mut harness, 100, &saved, "Loaded document");
    let mut rule = crate::config::WindowParams::new(".*", Some("test".to_owned()));
    rule.manage = Some(false);
    let config: Config = (crate::config::MainOptions::default(), vec![rule]).into();
    harness.world().insert_resource(config);
    close(&mut harness, 99);
    assert_passthrough(&mut harness, 100);
}

#[test]
fn reopening_saved_window_keeps_new_live_neighbor_in_same_row() {
    assert_reopening_keeps_new_neighbor(true);
}

#[test]
fn old_catalog_restores_middle_slot_and_width_after_session_reload() {
    let mut harness = with_catalog(3);
    close(&mut harness, 1);
    let mut catalog = save(&mut harness);
    // An old on-disk timestamp must not expire an absent window's slot.
    catalog.timestamp = 1;
    let saved = catalog
        .windows_mut()
        .find(|window| window.window_id == 1)
        .unwrap();
    saved.width_ratio = Some(1.5);
    let saved = saved.clone();
    let reloaded = serde_json::from_str(&serde_json::to_string(&catalog).unwrap()).unwrap();
    harness
        .world()
        .insert_resource(SessionRestore::from_live_snapshot(reloaded));
    harness
        .world()
        .insert_resource(crate::ecs::DefaultWindowDisposition(
            WindowDisposition::Passthrough,
        ));
    let row = rows(&mut harness)[0].0;
    add_window(&mut harness, 101, Some(&saved));
    pump(&mut harness, 30);
    assert_restored(&mut harness, 101);
    assert_eq!(rows(&mut harness), vec![(row, vec![0, 101, 2])]);
}

#[test]
fn owner_removal_does_not_rescan_preexisting_passthrough_windows() {
    let mut harness = TestHarness::new().with_windows(1);
    pump(&mut harness, 10);
    let original = extract_state(&mut harness, None)
        .windows()
        .next()
        .unwrap()
        .clone();
    harness
        .world()
        .insert_resource(crate::ecs::DefaultWindowDisposition(
            WindowDisposition::Passthrough,
        ));
    // This sibling predates the restore catalog; it is not a pending replacement.
    add_window(&mut harness, 100, Some(&original));
    assert_passthrough(&mut harness, 100);
    let catalog = extract_state(&mut harness, None);
    harness
        .world()
        .insert_resource(SessionRestore::from_live_snapshot(catalog));
    close(&mut harness, 0);
    assert_passthrough(&mut harness, 100);
}

#[test]
fn reopening_before_debounced_save_keeps_new_live_neighbor_in_same_row() {
    assert_reopening_keeps_new_neighbor(false);
}

fn assert_reopening_keeps_new_neighbor(save_before_return: bool) {
    let mut harness = with_catalog(2);
    let returning = harness
        .world()
        .resource::<SessionRestore>()
        .catalog()
        .windows()
        .find(|window| window.window_id == 1)
        .unwrap()
        .clone();
    close(&mut harness, 1);
    add_window(&mut harness, 2, None);
    let before = rows(&mut harness);
    assert_eq!(before.len(), 1);
    assert!(before[0].1.contains(&0) && before[0].1.contains(&2));
    if save_before_return {
        save(&mut harness);
    }

    add_window(&mut harness, 101, Some(&returning));
    let after = rows(&mut harness);
    assert_eq!(
        after,
        vec![(before[0].0, vec![0, 101, 2])],
        "returning B must not split A and newly managed C into separate rows"
    );
}

#[test]
fn disabled_restore_cannot_reclaim_managed_ownership() {
    let mut harness = with_catalog(1);
    let enabled = harness.world().resource::<Config>().clone();
    let mut saved = harness
        .world()
        .resource::<SessionRestore>()
        .catalog()
        .clone();
    let window = saved.windows_mut().next().unwrap();
    window.width_ratio = Some(1.5);
    let returning = window.clone();
    harness
        .world()
        .insert_resource(SessionRestore::from_live_snapshot(saved));
    close(&mut harness, 0);

    // Model the Config resource after a successful supported configuration reload.
    let disabled = Config::try_from("[options]\n[restore]\nenabled = false\n[bindings]\n")
        .expect("disabled restore config");
    assert!(!disabled.restore_enabled());
    harness.world().insert_resource(disabled);
    harness
        .world()
        .insert_resource(crate::ecs::DefaultWindowDisposition(
            WindowDisposition::Passthrough,
        ));

    add_window(&mut harness, 100, Some(&returning));
    let world = harness.world();
    let entity = find_window_entity(100, world);
    let disposition = world.get::<WindowDisposition>(entity).copied();
    let width = world
        .get::<crate::manager::Window>(entity)
        .unwrap()
        .frame()
        .width();
    assert_eq!(
        disposition,
        Some(WindowDisposition::Passthrough),
        "a retained durable catalog must respect the current enabled=false setting"
    );
    assert_eq!(width, TEST_WINDOW_WIDTH);

    // Disabling is a gate, not an opt-out: the saved slot must survive and
    // work again when the user re-enables restoration and the window returns.
    close(&mut harness, 100);
    harness.world().insert_resource(enabled);
    add_window(&mut harness, 101, Some(&returning));
    let world = harness.world();
    let entity = find_window_entity(101, world);
    assert_eq!(
        world.get::<WindowDisposition>(entity),
        Some(&WindowDisposition::Managed)
    );
    assert_eq!(world.get::<WidthRatio>(entity).unwrap().0, 1.5);
}

#[test]
fn late_restore_keeps_unsaved_order_and_widths_of_live_windows() {
    let mut harness = with_catalog(3);
    let mut catalog = harness
        .world()
        .resource::<SessionRestore>()
        .catalog()
        .clone();
    let returning = catalog
        .windows_mut()
        .find(|window| window.window_id == 1)
        .unwrap();
    returning.width_ratio = Some(1.5);
    let returning = returning.clone();
    harness
        .world()
        .insert_resource(SessionRestore::from_live_snapshot(catalog));
    close(&mut harness, 1);

    let world = harness.world();
    let first = find_window_entity(0, world);
    let last = find_window_entity(2, world);
    world.get_mut::<WidthRatio>(first).unwrap().0 = 1.75;
    let mut query = world.query::<&mut LayoutStrip>();
    let mut strip = query
        .iter_mut(world)
        .find(|strip| strip.contains(last))
        .unwrap();
    strip.remove(last);
    strip.insert_at(0, last);

    // No persistence pass between these live edits and the returning window.
    add_window(&mut harness, 101, Some(&returning));
    assert_eq!(rows(&mut harness), vec![(0, vec![2, 0, 101])]);
    let world = harness.world();
    let returning = find_window_entity(101, world);
    assert_eq!(world.get::<WidthRatio>(first).unwrap().0, 1.75);
    assert_eq!(world.get::<WidthRatio>(returning).unwrap().0, 1.5);
}

#[test]
fn partial_catalog_saves_newly_managed_windows() {
    let mut harness = with_catalog(2);
    close(&mut harness, 1);
    add_window(&mut harness, 2, None);
    let live_rows = rows(&mut harness);
    assert!(live_rows.iter().any(|(_, members)| members.contains(&2)));
    let saved = save(&mut harness);
    let ids = saved
        .windows()
        .map(|window| window.window_id)
        .collect::<Vec<_>>();
    assert!(ids.contains(&1), "keep the absent window's slot");
    assert!(
        ids.contains(&2),
        "also persist the newly managed live window"
    );
}

#[test]
fn partial_catalog_saves_reordered_surviving_windows() {
    let mut harness = with_catalog(3);
    close(&mut harness, 1);
    let world = harness.world();
    let moved = find_window_entity(2, world);
    let mut query = world.query::<&mut LayoutStrip>();
    let mut strip = query
        .iter_mut(world)
        .find(|strip| strip.contains(moved))
        .unwrap();
    strip.remove(moved);
    strip.insert_at(0, moved);
    pump(&mut harness, 5);
    let live_rows = rows(&mut harness);
    assert_eq!(live_rows[0].1, vec![2, 0]);
    let saved = save(&mut harness);
    let surviving_order = saved
        .windows()
        .map(|window| window.window_id)
        .filter(|id| *id != 1)
        .collect::<Vec<_>>();
    assert_eq!(
        surviving_order,
        vec![2, 0],
        "an absent neighbor must not freeze live order"
    );
}

#[test]
fn unrelated_sibling_cannot_replace_a_missing_saved_slot() {
    let mut harness = with_catalog(2);
    let original = harness
        .world()
        .resource::<SessionRestore>()
        .catalog()
        .windows()
        .find(|window| window.window_id == 0)
        .unwrap()
        .clone();
    close(&mut harness, 0);
    add_window(&mut harness, 2, None);
    let saved = save(&mut harness);
    assert_eq!(
        saved.windows().find(|window| window.window_id == 0),
        Some(&original)
    );
    assert!(saved.windows().any(|window| window.window_id == 1));
}
