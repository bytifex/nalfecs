//! Fireballs fly towards their targets, and hurt them when they arrive.
//!
//! Moving the fireballs is one view over all of them. Hitting the targets
//! is the opposite: one short lookup per fireball, into another object type.
//! `Container::with_world` takes every lock once for those lookups, and the
//! views of its `World` take none, however many are made.
//!
//! Run it with `cargo run --example world`.

use nalfecs::{Container, ObjectContainer, ObjectIndex};

pub struct Position(pub f32);
pub struct Velocity(pub f32);
pub struct Health(pub i32);
/// The enemy a fireball flies towards.
pub struct Target(pub ObjectIndex);
pub struct Damage(pub i32);

#[nalfecs::object(container_name = "EnemyContainer")]
pub struct Enemy {
    position: Position,
    health: Health,
}

#[nalfecs::object(container_name = "FireballContainer")]
pub struct Fireball {
    position: Position,
    velocity: Velocity,
    target: Target,
    damage: Damage,
}

/// The type of a component list, to name a view type.
type Flying = nalfecs::component_list!(<mut Position, Velocity>);

fn main() {
    let container = Container::new([
        Box::new(EnemyContainer::new()) as Box<dyn ObjectContainer>,
        Box::new(FireballContainer::new()) as Box<dyn ObjectContainer>,
    ]);

    // Three enemies, and two fireballs aimed at each: from the left, and
    // from twice as far on the right.
    container.deferred(|deferred| {
        for (at, health) in [(10.0, 15), (20.0, 30), (30.0, 10)] {
            let enemy = deferred
                .add(Enemy {
                    position: Position(at),
                    health: Health(health),
                })
                .expect("the container stores enemies");
            for (from, speed) in [(at - 5.0, 1.0), (at + 10.0, -1.0)] {
                deferred
                    .add(Fireball {
                        position: Position(from),
                        velocity: Velocity(speed),
                        target: Target(enemy),
                        damage: Damage(10),
                    })
                    .expect("the container stores fireballs");
            }
        }
    });

    let flying = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
    let aiming = container.view_descriptor(nalfecs::type_descriptors!(<Position, Target, Damage>));
    let hurting = container.view_descriptor(nalfecs::type_descriptors!(<Position, mut Health>));

    for tick in 1..=10 {
        // Moving: an ordinary view, which locks only the fireballs'
        // positions and velocities, so other threads could work on other
        // components meanwhile.
        fly(&mut container.lock_view(&flying));

        // Hitting: a lookup per fireball, so one world for all of them.
        container.deferred(|deferred| {
            container.with_world(|world| {
                // The fireballs close to their targets. A `World` hands out
                // one view at a time, so they are collected first.
                let mut view = world.view(&aiming);
                let arriving: Vec<(ObjectIndex, f32, ObjectIndex, i32)> =
                    nalfecs::container_iter!(<Position, Target, Damage>, &mut view)
                        .map(|(fireball, position, target, damage)| {
                            (fireball, position.0, target.0, damage.0)
                        })
                        .collect();
                drop(view);

                for (fireball, at, target, damage) in arriving {
                    // A view per lookup: no lock to take.
                    let mut view = world.view(&hurting);
                    let Some((position, health)) =
                        nalfecs::container_get!(<Position, mut Health>, &mut view, target)
                    else {
                        // The target died, and was removed, earlier.
                        deferred.remove::<Fireball>(fireball);
                        continue;
                    };
                    if (position.0 - at).abs() < 0.5 {
                        health.0 -= damage;
                        println!(
                            "tick {tick}: a fireball hits the enemy at {}, health {}",
                            position.0, health.0
                        );
                        deferred.remove::<Fireball>(fireball);
                        if health.0 <= 0 {
                            println!("tick {tick}: the enemy at {} dies", position.0);
                            deferred.remove::<Enemy>(target);
                        }
                    }
                }
            });
            // The removals were queued while the world held every lock;
            // they are applied when this scope ends, now that it is released.
        });
    }

    let enemies = container
        .component_iter::<Health, _>(|healths| healths.map(|health| health.0).collect::<Vec<_>>());
    let fireballs = container.component_iter::<Damage, _>(|damages| damages.count());
    println!(
        "left: {} enemies with health {enemies:?}, {fireballs} fireballs",
        enemies.len()
    );
}

/// Moves every fireball by its velocity.
fn fly(view: &mut nalfecs::ComponentView<'_, Flying>) {
    nalfecs::container_iter!(<mut Position, Velocity>, view)
        .for_each(|(_fireball, position, velocity)| position.0 += velocity.0);
}
