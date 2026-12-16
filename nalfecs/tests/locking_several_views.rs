//! `Container::lock_view` and `Container::write` with a tuple of
//! descriptors: several views at once.

use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, Ordering},
};

use nalfecs::{Container, ObjectContainer, ObjectIndex, WouldBlock, type_descriptors};

pub struct Pos(pub i32);
pub struct Health(pub i32);
pub struct Target(pub ObjectIndex);
pub struct Label(pub &'static str);

#[nalfecs::object(container_name = "EnemyContainer")]
pub struct Enemy {
    pos: Pos,
    health: Health,
}

#[nalfecs::object(container_name = "ArrowContainer")]
pub struct Arrow {
    pos: Pos,
    target: Target,
}

#[nalfecs::object(container_name = "SignContainer")]
pub struct Sign {
    label: Label,
}

fn container() -> Container {
    Container::new([
        Box::new(EnemyContainer::new()) as Box<dyn ObjectContainer>,
        Box::new(ArrowContainer::new()) as Box<dyn ObjectContainer>,
        Box::new(SignContainer::new()) as Box<dyn ObjectContainer>,
    ])
}

/// Two enemies, and three arrows: two at the first enemy, one at the
/// second.
fn battle(container: &Container) -> [ObjectIndex; 2] {
    let enemies = [
        container
            .add_later(Enemy {
                pos: Pos(1),
                health: Health(10),
            })
            .unwrap(),
        container
            .add_later(Enemy {
                pos: Pos(2),
                health: Health(10),
            })
            .unwrap(),
    ];
    for target in [enemies[0], enemies[0], enemies[1]] {
        let _ = container
            .add_later(Arrow {
                pos: Pos(0),
                target: Target(target),
            })
            .unwrap();
    }
    enemies
}

fn healths(container: &Container) -> Vec<i32> {
    let mut healths =
        container.component_iter::<Health, _>(|healths| healths.map(|h| h.0).collect::<Vec<_>>());
    healths.sort_unstable();
    healths
}

/// Iterating one object type while looking up objects of another, and
/// writing later.
#[test]
fn iterating_one_view_while_looking_up_in_another() {
    let container = container();
    let _ = battle(&container);
    let arrows = container.view_descriptor(type_descriptors!(<Pos, Target>));
    let enemies = container.view_descriptor(type_descriptors!(<Pos, Health>));

    let (mut arrows, mut enemies) = container.lock_view((&arrows, &enemies));
    for (_, arrow, target) in nalfecs::container_iter!(<Pos, Target>, &mut arrows) {
        let (enemy, health) =
            nalfecs::container_get!(<Pos, Health>, &mut enemies, target.0).unwrap();
        arrow.set_later(Pos(enemy.0));
        health.update_later(|health| health.0 -= 3);
    }
    drop((arrows, enemies));
    assert_eq!(healths(&container), [4, 7]);
}

/// The same, writing in place.
#[test]
fn iterating_one_view_while_writing_another_in_place() {
    let container = container();
    let _ = battle(&container);
    let arrows = container.view_descriptor(type_descriptors!(<mut Pos, Target>));
    let enemies = container.view_descriptor(type_descriptors!(<Pos, mut Health>));

    container.write((&arrows, &enemies), |(arrows, enemies)| {
        for (_, arrow, target) in nalfecs::container_iter!(<mut Pos, Target>, arrows) {
            let (enemy, health) =
                nalfecs::container_get!(<Pos, mut Health>, enemies, target.0).unwrap();
            arrow.0 = enemy.0;
            health.0 -= 3;
        }
    });
    assert_eq!(healths(&container), [4, 7]);
}

#[test]
fn three_views_at_once() {
    let container = container();
    let _ = battle(&container);
    let _ = container
        .add_later(Sign {
            label: Label("north"),
        })
        .unwrap();
    let arrows = container.view_descriptor(type_descriptors!(<Target>));
    let enemies = container.view_descriptor(type_descriptors!(<mut Health>));
    let signs = container.view_descriptor(type_descriptors!(<Label>));

    container.write((&arrows, &enemies, &signs), |(arrows, enemies, signs)| {
        assert_eq!(nalfecs::container_iter!(<Target>, arrows).count(), 3);
        nalfecs::container_iter!(<mut Health>, enemies).for_each(|(_, health)| health.0 = 1);
        let labels: Vec<&str> = nalfecs::container_iter!(<Label>, signs)
            .map(|(_, label)| label.0)
            .collect();
        assert_eq!(labels, ["north"]);
    });
    assert_eq!(healths(&container), [1, 1]);
}

/// Views of the same object type share its locks: here the enemies'
/// positions lock. One view writes `Health`, which the other does not use.
#[test]
fn views_of_the_same_object_type_share_its_locks() {
    let container = container();
    let _ = battle(&container);
    let positions = container.view_descriptor(type_descriptors!(<Pos>));
    let wounding = container.view_descriptor(type_descriptors!(<mut Health>));
    // `positions` covers the enemies and the arrows, `healths` the enemies.
    container.write((&positions, &wounding), |(positions, wounded)| {
        for (_, pos) in nalfecs::container_iter!(<Pos>, positions) {
            for (_, health) in nalfecs::container_iter!(<mut Health>, wounded) {
                health.0 -= pos.0;
            }
        }
    });
    // The arrows are at 0, the enemies at 1 and 2.
    assert_eq!(healths(&container), [7, 7]);
}

/// The same descriptor twice, for pairs of objects; three views share the
/// read locks just like two.
#[test]
fn the_same_view_twice() {
    let container = container();
    let _ = battle(&container);
    let positions = container.view_descriptor(type_descriptors!(<Pos>));
    let labels = container.view_descriptor(type_descriptors!(<Label>));
    let (mut first, mut second, labels_view) =
        container.lock_view((&positions, &positions, &labels));
    let mut pairs = 0;
    for (a, pos_a) in nalfecs::container_iter!(<Pos>, &mut first) {
        for (b, pos_b) in nalfecs::container_iter!(<Pos>, &mut second) {
            if a != b && pos_a.0 == pos_b.0 {
                pairs += 1;
            }
        }
    }
    // The three arrows are all at 0: six ordered pairs.
    assert_eq!(pairs, 6);
    drop((first, second, labels_view));

    // Every shared lock was released: the positions can be written again.
    let writing = container.view_descriptor(type_descriptors!(<mut Pos>));
    container.write(&writing, |_| {});
}

/// Writing a component another view uses would alias it.
#[test]
#[should_panic(expected = "two of the views use the same component of")]
fn writing_a_component_another_view_reads_panics() {
    let container = container();
    let reading = container.view_descriptor(type_descriptors!(<Pos, Health>));
    let writing = container.view_descriptor(type_descriptors!(<mut Health>));
    container.write((&reading, &writing), |_| {});
}

/// Two views writing the same component would alias it too.
#[test]
#[should_panic(expected = "two of the views use the same component of")]
fn two_views_writing_a_component_panic() {
    let container = container();
    let writing = container.view_descriptor(type_descriptors!(<mut Pos>));
    container.write((&writing, &writing), |_| {});
}

/// While two views share a read lock, other threads can read, but not
/// write.
#[test]
fn shared_read_locks_let_other_threads_read() {
    let container = Arc::new(container());
    let _ = battle(&container);
    let held = Arc::new(Barrier::new(2));
    let release = Arc::new(AtomicBool::new(false));

    let holder = {
        let (container, held, release) = (container.clone(), held.clone(), release.clone());
        std::thread::spawn(move || {
            let positions = container.view_descriptor(type_descriptors!(<Pos>));
            let _views = container.lock_view((&positions, &positions));
            held.wait();
            while !release.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
        })
    };
    held.wait();
    let reading = container.view_descriptor(type_descriptors!(<Pos>));
    assert!(container.try_lock_view(&reading).is_ok());
    // A write waits for them.
    let wrote = Arc::new(AtomicBool::new(false));
    let writer = {
        let (container, wrote) = (container.clone(), wrote.clone());
        std::thread::spawn(move || {
            let writing = container.view_descriptor(type_descriptors!(<mut Pos>));
            container.write(&writing, |_| wrote.store(true, Ordering::Release));
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert!(
        !wrote.load(Ordering::Acquire),
        "the write waits for the readers"
    );
    release.store(true, Ordering::Release);
    holder.join().unwrap();
    writer.join().unwrap();
    assert!(wrote.load(Ordering::Acquire));
}

#[test]
#[should_panic(expected = "while this thread holds a component view")]
fn locking_views_while_holding_one_panics() {
    let container = container();
    let labels = container.view_descriptor(type_descriptors!(<Label>));
    let targets = container.view_descriptor(type_descriptors!(<Target>));
    let healths = container.view_descriptor(type_descriptors!(<Health>));
    let _held = container.lock_view(&labels);
    let _views = container.lock_view((&targets, &healths));
}

/// Like `lock_view`, it takes view descriptors made by another container.
#[test]
fn view_descriptors_of_another_container() {
    let container = container();
    let _ = battle(&container);
    let other = self::container();
    let arrows = other.view_descriptor(type_descriptors!(<Target>));
    let enemies = other.view_descriptor(type_descriptors!(<Health>));
    let (mut arrows, mut enemies) = container.lock_view((&arrows, &enemies));
    assert_eq!(nalfecs::container_iter!(<Target>, &mut arrows).count(), 3);
    assert_eq!(nalfecs::container_iter!(<Health>, &mut enemies).count(), 2);
}

/// While the views are held, other threads wait for what they lock, and
/// only for that.
#[test]
fn other_threads_wait_for_what_the_views_lock() {
    let container = Arc::new(container());
    let _ = battle(&container);
    let held = Arc::new(Barrier::new(2));
    let release = Arc::new(AtomicBool::new(false));

    let holder = {
        let (container, held, release) = (container.clone(), held.clone(), release.clone());
        std::thread::spawn(move || {
            let arrows = container.view_descriptor(type_descriptors!(<mut Target>));
            let enemies = container.view_descriptor(type_descriptors!(<mut Health>));
            container.write((&arrows, &enemies), |_| {
                held.wait();
                while !release.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
            });
        })
    };
    held.wait();
    let healths = container.view_descriptor(type_descriptors!(<Health>));
    let labels = container.view_descriptor(type_descriptors!(<Label>));
    assert!(matches!(container.try_lock_view(&healths), Err(WouldBlock)));
    assert!(
        container.try_lock_view(&labels).is_ok(),
        "the signs are not locked"
    );
    release.store(true, Ordering::Release);
    holder.join().unwrap();
    assert!(container.try_lock_view(&healths).is_ok());
}

/// Up to twelve views at once.
#[test]
fn twelve_views() {
    let container = container();
    let _ = battle(&container);
    let p = container.view_descriptor(type_descriptors!(<Pos>));
    let h = container.view_descriptor(type_descriptors!(<Health>));
    let l = container.view_descriptor(type_descriptors!(<Label>));
    let (mut p1, p2, p3, p4, p5, p6, p7, p8, p9, p10, mut h, mut l) =
        container.lock_view((&p, &p, &p, &p, &p, &p, &p, &p, &p, &p, &h, &l));
    assert_eq!(nalfecs::container_iter!(<Pos>, &mut p1).count(), 5);
    nalfecs::container_iter!(<Health>, &mut h).for_each(|(_, health)| health.set_later(Health(3)));
    assert_eq!(nalfecs::container_iter!(<Label>, &mut l).count(), 0);
    drop((p1, p2, p3, p4, p5, p6, p7, p8, p9, p10, h, l));
    assert_eq!(healths(&container), [3, 3]);
}

/// `container_iter!` continues where `next` stopped, in `for_each` and
/// `fold`, across object types.
#[test]
fn container_iter_finishes_what_next_started() {
    let container = container();
    let _ = battle(&container);
    // Two enemies, then three arrows (or the other way around).
    let positions = container.view_descriptor(type_descriptors!(<Pos>));
    let all: Vec<i32> = nalfecs::container_iter!(<Pos>, positions, container)
        .map(|(_, pos)| pos.0)
        .collect();
    assert_eq!(all.len(), 5);

    for taken in 0..=5 {
        let mut view = container.lock_view(&positions);
        let mut iter = nalfecs::container_iter!(<Pos>, &mut view);
        let mut seen: Vec<i32> = iter.by_ref().take(taken).map(|(_, pos)| pos.0).collect();
        iter.for_each(|(_, pos)| seen.push(pos.0));
        assert_eq!(seen, all, "for_each after {taken}");
        drop(view);

        let mut view = container.lock_view(&positions);
        let mut iter = nalfecs::container_iter!(<Pos>, &mut view);
        let first: Vec<i32> = iter.by_ref().take(taken).map(|(_, pos)| pos.0).collect();
        let rest = iter.fold(first, |mut seen, (_, pos)| {
            seen.push(pos.0);
            seen
        });
        assert_eq!(rest, all, "fold after {taken}");
    }
}
