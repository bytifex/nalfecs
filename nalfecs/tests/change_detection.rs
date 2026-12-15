//! Change detection: components marked `#[track_changes]` record when each
//! object's component changed; `changed A` in the macros iterates only the
//! objects whose `A` changed after the view's `since` tick.

use nalfecs::{ChangeTick, Container, ObjectContainer, ObjectIndex, type_descriptors};

#[derive(Debug, PartialEq)]
pub struct Pos(pub i32);
#[derive(Debug, PartialEq)]
pub struct Vel(pub i32);

#[nalfecs::object(container_name = "BallContainer")]
#[derive(Debug)]
pub struct Ball {
    #[track_changes]
    pos: Pos,
    vel: Vel,
}

/// Its `Pos` is not tracked.
#[nalfecs::object(container_name = "WallContainer")]
pub struct Wall {
    pos: Pos,
}

fn balls(count: i32) -> (Container, Vec<ObjectIndex>) {
    let container = Container::new([Box::new(BallContainer::new()) as Box<dyn ObjectContainer>]);
    let indices = container.deferred(|deferred| {
        (0..count)
            .map(|i| {
                deferred
                    .add(Ball {
                        pos: Pos(i),
                        vel: Vel(i),
                    })
                    .unwrap()
            })
            .collect()
    });
    (container, indices)
}

/// The `Pos` of the balls whose `Pos` changed after `since`, sorted, and the
/// tick to pass next time.
fn changed_positions(container: &Container, since: ChangeTick) -> (Vec<i32>, ChangeTick) {
    let desc = container.view_descriptor(type_descriptors!(<changed Pos>));
    let mut view = container.lock_view(&desc).with_since(since);
    let mut changed: Vec<i32> = nalfecs::container_iter!(<changed Pos>, &mut view)
        .map(|(_, pos)| pos.0)
        .collect();
    changed.sort();
    (changed, view.change_tick())
}

#[test]
fn added_objects_count_as_changed() {
    let (container, _) = balls(3);
    let (changed, last) = changed_positions(&container, ChangeTick::START);
    assert_eq!(changed, [0, 1, 2]);

    // Nothing changed since.
    assert_eq!(changed_positions(&container, last).0, []);

    container.deferred(|deferred| {
        let _ = deferred.add(Ball {
            pos: Pos(10),
            vel: Vel(0),
        });
    });
    assert_eq!(changed_positions(&container, last).0, [10]);
}

#[test]
fn only_writes_through_track_mut_count() {
    let (container, _) = balls(3);
    let (_, last) = changed_positions(&container, ChangeTick::START);

    let desc = container.view_descriptor(type_descriptors!(<track mut Pos, Vel>));
    let mut view = container.lock_view(&desc);
    for (_, mut pos, vel) in nalfecs::container_iter!(<track mut Pos, Vel>, &mut view) {
        // Reading through `Mut` does not count.
        if pos.0 == 1 {
            pos.change().0 += vel.0 * 100;
        }
    }
    drop(view);

    assert_eq!(changed_positions(&container, last).0, [101]);
}

/// Tracked components can only be written through `Mut`: a plain `&mut`
/// would let writes go unrecorded.
mod plain_mut_on_a_tracked_component_panics {
    use super::*;

    const MESSAGE: &str = "is change-tracked in this object type, so it can only be written";

    #[test]
    #[should_panic(expected = "is change-tracked in this object type, so it can only be written")]
    fn in_container_iter() {
        let (container, _) = balls(1);
        let desc = container.view_descriptor(type_descriptors!(<mut Pos>));
        for _ in nalfecs::container_iter!(<mut Pos>, desc, container) {}
    }

    #[test]
    #[should_panic(expected = "is change-tracked in this object type, so it can only be written")]
    fn in_container_get() {
        let (container, indices) = balls(1);
        let desc = container.view_descriptor(type_descriptors!(<mut Pos>));
        let mut view = container.lock_view(&desc);
        let _ = nalfecs::container_get!(<mut Pos>, &mut view, indices[0]);
    }

    #[test]
    fn in_component_container_mut() {
        let (container, _) = balls(1);
        let desc = container.view_descriptor(type_descriptors!(<mut Pos>));
        let mut view = container.lock_view(&desc);
        let object_container_view = view.object_container_views_mut().next().unwrap();
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            object_container_view.component_container_mut::<Pos>(0);
        }))
        .unwrap_err();
        let message = panic.downcast_ref::<String>().unwrap();
        assert!(message.contains(MESSAGE), "{message}");
    }
}

/// `component_iter_mut` hands out `&mut` components, which cannot tell a
/// write from a read: every tracked component it covers counts as changed.
#[test]
fn component_iter_mut_records_every_tracked_component_as_changed() {
    let (container, indices) = balls(2);
    let moved = container.view_descriptor(type_descriptors!(<changed Pos>));
    let last_look = container.lock_view(&moved).change_tick();

    // Writes one of the two positions.
    container.component_iter_mut::<Pos, _>(|positions| {
        positions
            .filter(|pos| pos.0 == 1)
            .for_each(|pos| pos.0 = 10)
    });
    // Not tracked: recorded nowhere.
    container.component_iter_mut::<Vel, _>(|velocities| velocities.count());

    let mut view = container.lock_view(&moved).with_since(last_look);
    let mut changed: Vec<ObjectIndex> = nalfecs::container_iter!(<changed Pos>, &mut view)
        .map(|(index, _)| index)
        .collect();
    changed.sort();
    let mut expected = indices.clone();
    expected.sort();
    assert_eq!(changed, expected);
    let next_look = view.change_tick();
    drop(view);

    // Nothing since.
    let mut view = container.lock_view(&moved).with_since(next_look);
    assert_eq!(
        nalfecs::container_iter!(<changed Pos>, &mut view).count(),
        0
    );
}

#[test]
fn changed_filters_while_other_components_are_written() {
    let (container, indices) = balls(3);
    let (_, last) = changed_positions(&container, ChangeTick::START);

    let desc = container.view_descriptor(type_descriptors!(<track mut Pos>));
    let mut view = container.lock_view_for_object(&desc, indices[2]);
    if let Some((mut pos,)) = nalfecs::container_get!(<track mut Pos>, &mut view, indices[2]) {
        pos.set(Pos(20));
    }
    drop(view);

    // React to the change, writing another component of the same objects.
    let desc = container.view_descriptor(type_descriptors!(<changed Pos, mut Vel>));
    let mut view = container.lock_view(&desc).with_since(last);
    let reacted: Vec<_> = nalfecs::container_iter!(<changed Pos, mut Vel>, &mut view)
        .map(|(index, pos, vel)| {
            vel.0 = -pos.0;
            index
        })
        .collect();
    assert_eq!(reacted, [indices[2]]);
}

#[test]
fn change_ticks_follow_objects_moved_by_removals() {
    let (container, indices) = balls(3);
    let (_, last) = changed_positions(&container, ChangeTick::START);

    // Change the last one, then remove the first: the last moves into its
    // place, and its change must move with it.
    let desc = container.view_descriptor(type_descriptors!(<track mut Pos>));
    let mut view = container.lock_view(&desc);
    if let Some((mut pos,)) = nalfecs::container_get!(<track mut Pos>, &mut view, indices[2]) {
        pos.set(Pos(22));
    }
    drop(view);
    container.deferred(|deferred| {
        assert!(deferred.remove(indices[0]));
    });

    assert_eq!(changed_positions(&container, last).0, [22]);
}

#[test]
fn view_ticks_increase() {
    let (container, _) = balls(1);
    let desc = container.view_descriptor(type_descriptors!(<Pos>));
    let first = container.lock_view(&desc).change_tick();
    let second = container.lock_view(&desc).change_tick();
    assert!(ChangeTick::START < first && first < second);
}

#[test]
fn track_mut_also_works_for_untracked_object_types() {
    let container = Container::new([
        Box::new(BallContainer::new()) as Box<dyn ObjectContainer>,
        Box::new(WallContainer::new()) as Box<dyn ObjectContainer>,
    ]);
    container.deferred(|deferred| {
        let _ = deferred.add(Ball {
            pos: Pos(0),
            vel: Vel(1),
        });
        let _ = deferred.add(Wall { pos: Pos(5) });
    });

    // Walls do not track `Pos`: their writes are not recorded, but work.
    let desc = container.view_descriptor(type_descriptors!(<track mut Pos, ?Vel>));
    let mut view = container.lock_view(&desc);
    for (_, mut pos, vel) in nalfecs::container_iter!(<track mut Pos, ?Vel>, &mut view) {
        pos.change().0 += vel.map_or(10, |vel| vel.0);
    }
    drop(view);

    let mut positions = container
        .component_iter::<Pos, _>(|positions| positions.map(|pos| pos.0).collect::<Vec<_>>());
    positions.sort();
    assert_eq!(positions, [1, 15]);
}

#[test]
#[should_panic(expected = "is not change-tracked in this object type")]
fn changed_on_an_untracked_component_panics() {
    let container = Container::new([Box::new(WallContainer::new()) as Box<dyn ObjectContainer>]);
    let desc = container.view_descriptor(type_descriptors!(<changed Pos>));
    for _ in nalfecs::container_iter!(<changed Pos>, desc, container) {}
}

#[test]
fn object_container_iter_and_optional_tracked_components() {
    let (container, _) = balls(2);
    let (_, last) = changed_positions(&container, ChangeTick::START);

    let desc = container.view_descriptor(type_descriptors!(<?track mut Pos, Vel>));
    let mut view = container.lock_view(&desc);
    for object_container_view in view.object_container_views_mut() {
        for (pos, vel) in
            nalfecs::object_container_iter!(<?track mut Pos, Vel>, object_container_view)
        {
            if let Some(mut pos) = pos
                && vel.0 == 0
            {
                pos.set(Pos(-1));
            }
        }
    }
    drop(view);

    assert_eq!(changed_positions(&container, last).0, [-1]);
}

/// A reader that keeps the tick of its last view never misses a change, even
/// while a writer keeps changing the component on another thread: whenever
/// the value differs from the one it saw last, it must be marked changed.
#[test]
fn concurrent_reader_never_misses_a_change() {
    let (container, _) = balls(1);
    const WRITES: i32 = 20_000;
    // The writer starts once the reader has looked once, so the reader
    // looks at least twice, however the threads are scheduled: a fast
    // writer could otherwise finish before the reader's first look.
    let reader_looked = std::sync::Arc::new(std::sync::Barrier::new(2));

    let writer = {
        let container = container.clone();
        let reader_looked = reader_looked.clone();
        std::thread::spawn(move || {
            let desc = container.view_descriptor(type_descriptors!(<track mut Pos>));
            reader_looked.wait();
            for value in 1..=WRITES {
                for (_, mut pos) in nalfecs::container_iter!(<track mut Pos>, desc, container) {
                    pos.set(Pos(value));
                }
            }
        })
    };

    let desc = container.view_descriptor(type_descriptors!(<Pos>));
    let mut last_tick = ChangeTick::START;
    let mut last_value = None;
    let mut rounds = 0;
    while last_value != Some(WRITES) {
        let mut view = container.lock_view(&desc);
        let object_container_view = view.object_container_views_mut().next().unwrap();
        let positions = object_container_view.component_container::<Pos>(0).unwrap();
        let value = positions.as_slice()[0].0;
        let changed = positions.changed_since(last_tick).unwrap().next().unwrap();

        assert!(changed || last_value == Some(value), "a change was missed");
        last_value = Some(value);
        last_tick = view.change_tick();
        rounds += 1;
        if rounds == 1 {
            drop(view);
            reader_looked.wait();
        }
    }
    writer.join().unwrap();
    assert!(rounds > 1);
}

/// `change` and `set` record the change; reading through `Mut` does not.
#[test]
fn change_and_set_record_the_change() {
    let (container, indices) = balls(3);
    let (_, last) = changed_positions(&container, ChangeTick::START);

    let desc = container.view_descriptor(type_descriptors!(<track mut Pos, ?mut Vel>));
    let mut view = container.lock_view(&desc);
    for (index, mut pos, vel) in nalfecs::container_iter!(<track mut Pos, ?mut Vel>, &mut view) {
        if index == indices[0] {
            pos.change().0 = 100;
        } else if index == indices[1] {
            pos.set(Pos(101));
        } else {
            // Only read.
            vel.unwrap().0 = pos.0;
        }
    }
    drop(view);

    assert_eq!(changed_positions(&container, last).0, [100, 101]);
}

/// The component lists of the views below.
type ReadPos = nalfecs::component_list!(<changed Pos>);
type WritePos = nalfecs::component_list!(<track mut Pos>);

/// Lists the `Pos` of the balls whose `Pos` changed after `since`, through
/// `read` (a `<changed Pos>` view descriptor), sorted, and returns the tick
/// to pass next time.
fn list_changed(
    container: &Container,
    read: &nalfecs::ComponentViewDescriptor<ReadPos>,
    since: ChangeTick,
) -> (Vec<i32>, ChangeTick) {
    let mut view = container.lock_view(read).with_since(since);
    let mut changed: Vec<i32> = nalfecs::container_iter!(<changed Pos>, &mut view)
        .map(|(_, pos)| pos.0)
        .collect();
    changed.sort();
    (changed, view.change_tick())
}

/// Sets the `Pos` of the ball at `index` through `write` (a
/// `<track mut Pos>` view descriptor).
fn set_position(
    container: &Container,
    write: &nalfecs::ComponentViewDescriptor<WritePos>,
    index: ObjectIndex,
    value: i32,
) {
    let mut view = container.lock_view_for_object(write, index);
    let (mut pos,) = nalfecs::container_get!(<track mut Pos>, &mut view, index).unwrap();
    pos.set(Pos(value));
}

/// The same read-only view descriptor, used again and again: a change is
/// listed exactly once, then not again, because every listing starts at the
/// previous one's tick.
#[test]
fn a_reused_view_descriptor_lists_a_change_only_once() {
    let (container, indices) = balls(3);
    let read = container.view_descriptor(type_descriptors!(<changed Pos>));
    let write = container.view_descriptor(type_descriptors!(<track mut Pos>));

    // A first look, so the adds are not new anymore.
    let (_, seen) = list_changed(&container, &read, ChangeTick::START);

    set_position(&container, &write, indices[1], 42);

    let (changed, seen) = list_changed(&container, &read, seen);
    assert_eq!(changed, [42]);

    let (changed, _) = list_changed(&container, &read, seen);
    assert_eq!(changed, []);
}

/// A read-only view descriptor made after the change: its first listing has
/// nothing earlier to compare against, so every object counts as changed;
/// the next listing has nothing new.
#[test]
fn a_first_listing_lists_every_object() {
    let (container, indices) = balls(3);
    let write = container.view_descriptor(type_descriptors!(<track mut Pos>));

    set_position(&container, &write, indices[1], 42);

    let read = container.view_descriptor(type_descriptors!(<changed Pos>));
    let (changed, seen) = list_changed(&container, &read, ChangeTick::START);
    assert_eq!(changed, [0, 2, 42]);

    let (changed, _) = list_changed(&container, &read, seen);
    assert_eq!(changed, []);
}

/// `added` selects the objects added after the view's `since` tick.
/// It needs no tracked component: walls have none.
mod added {
    use super::*;

    fn walls() -> Container {
        Container::new([Box::new(WallContainer::new()) as Box<dyn ObjectContainer>])
    }

    fn add_wall(container: &Container, pos: i32) -> ObjectIndex {
        container.deferred(|deferred| deferred.add(Wall { pos: Pos(pos) }).unwrap())
    }

    /// The `Pos` of the walls added after `since`, sorted, and the tick to
    /// pass next time.
    fn added_positions(container: &Container, since: ChangeTick) -> (Vec<i32>, ChangeTick) {
        let desc = container.view_descriptor(type_descriptors!(<added, Pos>));
        let mut view = container.lock_view(&desc).with_since(since);
        let mut added: Vec<i32> = nalfecs::container_iter!(<added, Pos>, &mut view)
            .map(|(_, pos)| pos.0)
            .collect();
        added.sort();
        (added, view.change_tick())
    }

    #[test]
    fn only_objects_added_since_are_yielded() {
        let container = walls();
        add_wall(&container, 1);
        add_wall(&container, 2);
        let (added, last) = added_positions(&container, ChangeTick::START);
        assert_eq!(added, [1, 2]);

        assert_eq!(added_positions(&container, last).0, []);
        add_wall(&container, 3);
        assert_eq!(added_positions(&container, last).0, [3]);
    }

    #[test]
    fn removals_do_not_make_old_objects_new() {
        let container = walls();
        let first = add_wall(&container, 1);
        add_wall(&container, 2);
        add_wall(&container, 3);
        let (_, last) = added_positions(&container, ChangeTick::START);

        // The last wall moves into the first one's place, keeping its tick.
        container.deferred(|deferred| assert!(deferred.remove(first)));
        add_wall(&container, 4);
        assert_eq!(added_positions(&container, last).0, [4]);
    }

    #[test]
    fn added_and_changed_must_both_hold() {
        let (container, indices) = balls(2);
        let (_, last) = changed_positions(&container, ChangeTick::START);

        // One new ball, and one old ball changed.
        container.deferred(|deferred| {
            let _ = deferred.add(Ball {
                pos: Pos(10),
                vel: Vel(0),
            });
        });
        let desc = container.view_descriptor(type_descriptors!(<track mut Pos>));
        let mut view = container.lock_view_for_object(&desc, indices[0]);
        if let Some((mut pos,)) = nalfecs::container_get!(<track mut Pos>, &mut view, indices[0]) {
            pos.set(Pos(20));
        }
        drop(view);

        let desc = container.view_descriptor(type_descriptors!(<added, changed Pos>));
        let mut view = container.lock_view(&desc).with_since(last);
        let found: Vec<i32> = nalfecs::container_iter!(<added, changed Pos>, &mut view)
            .map(|(_, pos)| pos.0)
            .collect();
        assert_eq!(found, [10]);
    }

    /// A reader that keeps the tick of its last view never misses an add,
    /// even while a writer keeps adding on another thread: every object it
    /// has not seen before must be marked added.
    #[test]
    fn concurrent_reader_never_misses_an_add() {
        let container = walls();
        const ADDS: usize = 5_000;
        // The writer starts once the reader has looked once, so the reader
        // looks at least twice, however the threads are scheduled: a fast
        // writer could otherwise finish before the reader's first look.
        let reader_looked = std::sync::Arc::new(std::sync::Barrier::new(2));

        let writer = {
            let container = container.clone();
            let reader_looked = reader_looked.clone();
            std::thread::spawn(move || {
                reader_looked.wait();
                for pos in 0..ADDS {
                    add_wall(&container, pos as i32);
                }
                // Apply what a view of the reader kept from being applied.
                container.apply_pending();
            })
        };

        let desc = container.view_descriptor(type_descriptors!(<Pos>));
        let mut known = std::collections::HashSet::new();
        let mut last_tick = ChangeTick::START;
        let mut rounds = 0;
        while known.len() < ADDS {
            let mut view = container.lock_view(&desc);
            if let Some(object_container_view) = view.object_container_views_mut().next() {
                let indices = object_container_view.object_indices();
                let added = object_container_view.added_since(last_tick);
                for (&index, added) in indices.iter().zip(added) {
                    if known.insert(index) {
                        assert!(added, "an add was missed");
                    }
                }
            }
            last_tick = view.change_tick();
            rounds += 1;
            if rounds == 1 {
                drop(view);
                reader_looked.wait();
                continue;
            }
            if writer.is_finished() && known.len() < ADDS {
                // Everything is applied once the writer is done.
                drop(view);
                container.apply_pending();
            }
        }
        writer.join().unwrap();
        assert!(rounds > 1);
    }

    #[test]
    fn in_object_container_iter() {
        let container = walls();
        add_wall(&container, 1);
        let (_, last) = added_positions(&container, ChangeTick::START);
        add_wall(&container, 2);

        let desc = container.view_descriptor(type_descriptors!(<Pos, added>));
        let mut view = container.lock_view(&desc).with_since(last);
        let found: Vec<i32> = view
            .object_container_views_mut()
            .flat_map(|object_container_view| {
                nalfecs::object_container_iter!(<Pos, added>, object_container_view)
                    .map(|(pos,)| pos.0)
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(found, [2]);
    }
}
