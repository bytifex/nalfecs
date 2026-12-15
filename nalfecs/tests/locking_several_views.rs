//! `Container::lock_view` with a tuple of descriptors: several views at
//! once, for different object types.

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
    container.deferred(|deferred| {
        let enemies = [
            deferred
                .add(Enemy {
                    pos: Pos(1),
                    health: Health(10),
                })
                .unwrap(),
            deferred
                .add(Enemy {
                    pos: Pos(2),
                    health: Health(10),
                })
                .unwrap(),
        ];
        for target in [enemies[0], enemies[0], enemies[1]] {
            let _ = deferred
                .add(Arrow {
                    pos: Pos(0),
                    target: Target(target),
                })
                .unwrap();
        }
        enemies
    })
}

fn healths(container: &Container) -> Vec<i32> {
    let mut healths =
        container.component_iter::<Health, _>(|healths| healths.map(|h| h.0).collect::<Vec<_>>());
    healths.sort_unstable();
    healths
}

/// Iterating one object type while looking up objects of another.
#[test]
fn iterating_one_view_while_looking_up_in_another() {
    let container = container();
    let _ = battle(&container);
    let arrows = container.view_descriptor(type_descriptors!(<mut Pos, Target>));
    let enemies = container.view_descriptor(type_descriptors!(<Pos, mut Health>));

    let (mut arrows, mut enemies) = container.lock_view((&arrows, &enemies));
    for (_, arrow, target) in nalfecs::container_iter!(<mut Pos, Target>, &mut arrows) {
        let (enemy, health) =
            nalfecs::container_get!(<Pos, mut Health>, &mut enemies, target.0).unwrap();
        arrow.0 = enemy.0;
        health.0 -= 3;
    }
    drop((arrows, enemies));
    assert_eq!(healths(&container), [4, 7]);
}

#[test]
fn three_views_at_once() {
    let container = container();
    let _ = battle(&container);
    container.deferred(|deferred| {
        let _ = deferred
            .add(Sign {
                label: Label("north"),
            })
            .unwrap();
    });
    let arrows = container.view_descriptor(type_descriptors!(<Target>));
    let enemies = container.view_descriptor(type_descriptors!(<mut Health>));
    let signs = container.view_descriptor(type_descriptors!(<Label>));

    let (mut arrows, mut enemies, mut signs) = container.lock_view((&arrows, &enemies, &signs));
    assert_eq!(nalfecs::container_iter!(<Target>, &mut arrows).count(), 3);
    nalfecs::container_iter!(<mut Health>, &mut enemies).for_each(|(_, health)| health.0 = 1);
    let labels: Vec<&str> = nalfecs::container_iter!(<Label>, &mut signs)
        .map(|(_, label)| label.0)
        .collect();
    assert_eq!(labels, ["north"]);
    drop((arrows, enemies, signs));
    assert_eq!(healths(&container), [1, 1]);
}

/// Views of the same object type would both lock it.
#[test]
#[should_panic(expected = "two of the views cover")]
fn views_of_the_same_object_type_panic() {
    let container = container();
    let positions = container.view_descriptor(type_descriptors!(<Pos>));
    let healths = container.view_descriptor(type_descriptors!(<Health>));
    // Both cover the enemies.
    let _views = container.lock_view((&positions, &healths));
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
            let _views = container.lock_view((&arrows, &enemies));
            held.wait();
            while !release.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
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
