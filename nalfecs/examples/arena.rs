//! A small arena: two teams of units chase and shoot each other with homing
//! projectiles. A prototype to see how nalfecs feels in game code, and what
//! a frame costs.
//!
//! Every frame:
//! 1. targeting: units without a living target pick a random enemy;
//! 2. steering and shooting: units move towards their target, and fire when
//!    their cooldown allows (adding projectiles while iterating);
//!
//! Systems that look up other objects while iterating lock their views
//! together (`Container::lock_view` with a tuple of descriptors). Views of
//! the same object type share its locks, as long as only one of them writes
//! each component: steering writes the units' velocities while looking up
//! their targets' positions.
//!
//! 3. moving and ticking: positions, cooldowns and projectile lifetimes, on
//!    three threads at once (they touch different components);
//! 4. projectiles: each looks up its target, steers towards it, and hurts it
//!    on contact; spent projectiles and dead units are removed;
//! 5. respawning: a removal subscription counts the kills, and respawns the
//!    dead.
//!
//! For comparison, the projectiles run three ways: with both views locked
//! together, through one view at a time, and through a fresh view per
//! lookup.
//!
//! Run it with `cargo run --release --example arena`.

use std::time::{Duration, Instant};

use nalfecs::{Container, ObjectContainer, ObjectIndex};

#[derive(Clone, Copy, Debug)]
pub struct Position {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Velocity {
    pub x: f32,
    pub y: f32,
}

pub struct Health(pub i32);
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Team(pub usize);
/// Frames until the unit can fire again.
pub struct Cooldown(pub u32);
/// The enemy a unit or a projectile is after.
pub struct Target(pub Option<ObjectIndex>);
pub struct Damage(pub i32);
/// Frames until the projectile fizzles out.
pub struct Lifetime(pub u32);

#[nalfecs::object(container_name = "UnitContainer")]
pub struct Unit {
    position: Position,
    velocity: Velocity,
    health: Health,
    team: Team,
    cooldown: Cooldown,
    target: Target,
}

#[nalfecs::object(container_name = "ProjectileContainer")]
pub struct Projectile {
    position: Position,
    velocity: Velocity,
    target: Target,
    damage: Damage,
    lifetime: Lifetime,
}

const UNITS_PER_TEAM: usize = 1000;
const ARENA: f32 = 1000.0;
const UNIT_SPEED: f32 = 1.5;
const PROJECTILE_SPEED: f32 = 6.0;
const FIRE_EVERY: u32 = 30;
const PROJECTILE_LIFETIME: u32 = 300;
const HIT_RADIUS: f32 = 4.0;
const FRAMES: usize = 600;

/// How the projectiles look up their targets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lookups {
    /// Both views locked together: one pass.
    LockedTogether,
    /// One view at a time: collect the projectiles, look up their targets
    /// through one view, then steer them through a third.
    OneView,
    /// Like `OneView`, but a fresh view per lookup.
    ViewPerLookup,
}

fn main() {
    for lookups in [
        Lookups::LockedTogether,
        Lookups::OneView,
        Lookups::ViewPerLookup,
    ] {
        run(lookups);
    }
}

/// A small, deterministic random number generator (xorshift).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn in_arena(&mut self) -> f32 {
        (self.next() % 10_000) as f32 / 10_000.0 * ARENA
    }
}

fn unit(team: usize, rng: &mut Rng) -> Unit {
    Unit {
        position: Position {
            x: rng.in_arena(),
            y: rng.in_arena(),
        },
        velocity: Velocity { x: 0.0, y: 0.0 },
        health: Health(30),
        team: Team(team),
        cooldown: Cooldown(rng.below(FIRE_EVERY as usize) as u32),
        target: Target(None),
    }
}

/// The direction from `from` to `to`, scaled to `speed`, and the distance.
fn towards(from: Position, to: Position, speed: f32) -> (Velocity, f32) {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let distance = (dx * dx + dy * dy).sqrt().max(f32::EPSILON);
    (
        Velocity {
            x: dx / distance * speed,
            y: dy / distance * speed,
        },
        distance,
    )
}

/// Time spent in each system, summed over the frames.
#[derive(Default)]
struct Timings {
    targeting: Duration,
    steering: Duration,
    moving: Duration,
    projectiles: Duration,
    respawning: Duration,
    frame: Duration,
}

fn run(lookups: Lookups) {
    let container = Container::new([
        Box::new(UnitContainer::new()) as Box<dyn ObjectContainer>,
        Box::new(ProjectileContainer::new()) as Box<dyn ObjectContainer>,
    ]);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    container.deferred(|deferred| {
        for team in 0..2 {
            for _ in 0..UNITS_PER_TEAM {
                let _ = deferred.add(unit(team, &mut rng));
            }
        }
    });

    // Made once, used every frame.
    let units = container.view_descriptor(nalfecs::type_descriptors!(<Position, Team, Health>));
    let positions = container.view_descriptor(nalfecs::type_descriptors!(<Position>));
    let targeting =
        container.view_descriptor(nalfecs::type_descriptors!(<Team, mut Target, Health>));
    let steering = container.view_descriptor(nalfecs::type_descriptors!(
        <Position, mut Velocity, mut Cooldown, Target, Team>
    ));
    let moving = container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
    let cooling = container.view_descriptor(nalfecs::type_descriptors!(<mut Cooldown>));
    let aging = container.view_descriptor(nalfecs::type_descriptors!(<mut Lifetime>));
    let flying =
        container.view_descriptor(nalfecs::type_descriptors!(<Position, Target, Damage, Lifetime>));
    let victims = container.view_descriptor(nalfecs::type_descriptors!(<Position, mut Health>));
    let homing = container.view_descriptor(nalfecs::type_descriptors!(<mut Velocity, Lifetime>));
    let projectiles_view = container.view_descriptor(nalfecs::type_descriptors!(
        <Position, mut Velocity, Target, Damage, Lifetime>
    ));
    let kills = container.subscribe_to_removals(&units);

    let mut timings = Timings::default();
    let mut killed = [0usize; 2];
    let mut projectiles_seen = 0usize;
    let mut lookups_done = 0usize;

    for _ in 0..FRAMES {
        let frame = Instant::now();

        // 1. Targeting. Both views cover the units: they share the locks of
        // `Team` and `Health`, which neither writes.
        let start = Instant::now();
        let (mut living, mut targeters) = container.lock_view((&units, &targeting));
        let mut alive: [Vec<ObjectIndex>; 2] = [Vec::new(), Vec::new()];
        nalfecs::container_iter!(<Position, Team, Health>, &mut living)
            .for_each(|(unit, _, team, _)| alive[team.0].push(unit));
        nalfecs::container_iter!(<Team, mut Target, Health>, &mut targeters).for_each(
            |(_, team, target, _)| {
                let living_target = target.0.is_some_and(|enemy| {
                    nalfecs::container_get!(<Position, Team, Health>, &mut living, enemy).is_some()
                });
                if !living_target {
                    let enemies = &alive[1 - team.0];
                    target.0 = (!enemies.is_empty()).then(|| enemies[rng.below(enemies.len())]);
                }
            },
        );
        // Unlocked before the next system locks its views.
        drop((living, targeters));
        timings.targeting += start.elapsed();

        // 2. Steering and shooting: projectiles are added while iterating.
        // The units are iterated while their targets, units too, are looked
        // up: both views read `Position`, and only `steering` writes.
        let start = Instant::now();
        container.deferred(|deferred| {
            let (mut steerers, mut targets) = container.lock_view((&steering, &positions));
            for (_, position, velocity, cooldown, target, _) in nalfecs::container_iter!(
                <Position, mut Velocity, mut Cooldown, Target, Team>,
                &mut steerers
            ) {
                let Some((enemy, enemy_position)) = target.0.and_then(|enemy| {
                    let (enemy_position,) =
                        nalfecs::container_get!(<Position>, &mut targets, enemy)?;
                    Some((enemy, *enemy_position))
                }) else {
                    *velocity = Velocity { x: 0.0, y: 0.0 };
                    continue;
                };
                let (direction, distance) = towards(*position, enemy_position, UNIT_SPEED);
                // Keep some distance.
                *velocity = if distance > 100.0 {
                    direction
                } else {
                    Velocity { x: 0.0, y: 0.0 }
                };
                if cooldown.0 == 0 {
                    cooldown.0 = FIRE_EVERY;
                    let _ = deferred.add(Projectile {
                        position: *position,
                        velocity: towards(*position, enemy_position, PROJECTILE_SPEED).0,
                        target: Target(Some(enemy)),
                        damage: Damage(10),
                        lifetime: Lifetime(PROJECTILE_LIFETIME),
                    });
                }
            }
        });
        timings.steering += start.elapsed();

        // 3. Moving and ticking, in parallel: different components.
        let start = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                nalfecs::container_iter!(<mut Position, Velocity>, moving, container).for_each(
                    |(_, position, velocity)| {
                        position.x += velocity.x;
                        position.y += velocity.y;
                    },
                );
            });
            scope.spawn(|| {
                nalfecs::container_iter!(<mut Cooldown>, cooling, container)
                    .for_each(|(_, cooldown)| cooldown.0 = cooldown.0.saturating_sub(1));
            });
            scope.spawn(|| {
                nalfecs::container_iter!(<mut Lifetime>, aging, container)
                    .for_each(|(_, lifetime)| lifetime.0 = lifetime.0.saturating_sub(1));
            });
        });
        timings.moving += start.elapsed();

        // 4. Projectiles: each looks up its target, steers towards it, and
        // hurts it on contact.
        let start = Instant::now();
        if lookups == Lookups::LockedTogether {
            // Both views at once: one pass, writing the projectiles while
            // looking up their targets.
            container.deferred(|deferred| {
                let (mut projectiles, mut targets) = container.lock_view((&projectiles_view, &victims));
                for (projectile, position, velocity, target, damage, lifetime) in nalfecs::container_iter!(
                    <Position, mut Velocity, Target, Damage, Lifetime>,
                    &mut projectiles
                ) {
                    projectiles_seen += 1;
                    lookups_done += 1;
                    let target_found = target.0.and_then(|target| {
                        nalfecs::container_get!(<Position, mut Health>, &mut targets, target)
                    });
                    let Some((target_position, health)) = target_found else {
                        // The target died: the projectile fizzles out.
                        deferred.remove::<Projectile>(projectile);
                        continue;
                    };
                    let (direction, distance) = towards(*position, *target_position, PROJECTILE_SPEED);
                    if distance < HIT_RADIUS {
                        deferred.remove::<Projectile>(projectile);
                        health.0 -= damage.0;
                        if health.0 <= 0 {
                            deferred.remove::<Unit>(target.0.expect("found above"));
                        }
                    } else if lifetime.0 == 0 {
                        deferred.remove::<Projectile>(projectile);
                    } else {
                        *velocity = direction;
                    }
                }
            });
        } else {
            // A thread holds one view at a time: first collect the
            // projectiles, then look up their targets, then steer them.
            let mut view = container.lock_view(&flying);
            let projectiles: Vec<(ObjectIndex, Position, Option<ObjectIndex>, i32, u32)> =
                nalfecs::container_iter!(<Position, Target, Damage, Lifetime>, &mut view)
                    .map(|(projectile, position, target, damage, lifetime)| {
                        (projectile, *position, target.0, damage.0, lifetime.0)
                    })
                    .collect();
            drop(view);
            projectiles_seen += projectiles.len();

            let mut steer: Vec<(ObjectIndex, Velocity)> = Vec::with_capacity(projectiles.len());
            container.deferred(|deferred| {
                let mut view = (lookups == Lookups::OneView).then(|| container.lock_view(&victims));
                for (projectile, position, target, damage, lifetime) in projectiles {
                    lookups_done += 1;
                    let mut fresh;
                    let view = match &mut view {
                        Some(view) => view,
                        None => {
                            fresh = container
                                .lock_view_for_object(&victims, target.unwrap_or(projectile));
                            &mut fresh
                        }
                    };
                    let target_found = target.and_then(
                        |target| nalfecs::container_get!(<Position, mut Health>, view, target),
                    );
                    let Some((target_position, health)) = target_found else {
                        // The target died: the projectile fizzles out.
                        deferred.remove::<Projectile>(projectile);
                        continue;
                    };
                    let (direction, distance) =
                        towards(position, *target_position, PROJECTILE_SPEED);
                    if distance < HIT_RADIUS {
                        deferred.remove::<Projectile>(projectile);
                        health.0 -= damage;
                        if health.0 <= 0 {
                            deferred.remove::<Unit>(target.expect("found above"));
                        }
                    } else if lifetime == 0 {
                        deferred.remove::<Projectile>(projectile);
                    } else {
                        steer.push((projectile, direction));
                    }
                }
            });
            let mut view = container.lock_view(&homing);
            for (projectile, direction) in steer {
                if let Some((velocity, _)) =
                    nalfecs::container_get!(<mut Velocity, Lifetime>, &mut view, projectile)
                {
                    *velocity = direction;
                }
            }
            drop(view);
        }
        timings.projectiles += start.elapsed();

        // 5. Respawning the dead, from the removal events.
        let start = Instant::now();
        let removed = kills.drain();
        container.deferred(|deferred| {
            for (_, team) in nalfecs::removed_iter!(<Team>, &removed) {
                killed[team.0] += 1;
                let _ = deferred.add(unit(team.0, &mut rng));
            }
        });
        timings.respawning += start.elapsed();

        timings.frame += frame.elapsed();
    }

    let per_frame = |total: Duration| total.as_secs_f64() * 1e3 / FRAMES as f64;
    println!("== projectile lookups: {lookups:?}");
    println!(
        "  {} units, {:.0} projectiles and {:.0} target lookups per frame on average; {} + {} units killed",
        2 * UNITS_PER_TEAM,
        projectiles_seen as f64 / FRAMES as f64,
        lookups_done as f64 / FRAMES as f64,
        killed[0],
        killed[1],
    );
    println!("  frame:       {:7.3} ms", per_frame(timings.frame));
    println!("  targeting:   {:7.3} ms", per_frame(timings.targeting));
    println!("  steering:    {:7.3} ms", per_frame(timings.steering));
    println!("  moving:      {:7.3} ms", per_frame(timings.moving));
    println!("  projectiles: {:7.3} ms", per_frame(timings.projectiles));
    println!("  respawning:  {:7.3} ms", per_frame(timings.respawning));
}
