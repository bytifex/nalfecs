//! Random sequences of operations, compared with a reference model after
//! every step: a map of the objects, and the queue of operations that wait,
//! applied by the rule the documentation states. A view of some components
//! sees every queued operation that adds or removes objects, or writes one
//! of them; and as the operations are applied together, it sees all of
//! them then (see `docs/design/deferred-writes.md`).

use std::collections::BTreeMap as HashMap;

use nalfecs::{Container, ObjectIndex};
use rand::{RngExt, SeedableRng, rngs::SmallRng};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(pub i64);
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Velocity(pub i64);
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(pub i64);

#[nalfecs::object]
pub struct Ball {
    position: Position,
    velocity: Velocity,
    health: Health,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Values {
    position: i64,
    velocity: i64,
    health: i64,
}

impl Values {
    fn get(&self, component: Component) -> i64 {
        match component {
            Component::Position => self.position,
            Component::Velocity => self.velocity,
            Component::Health => self.health,
        }
    }

    fn get_mut(&mut self, component: Component) -> &mut i64 {
        match component {
            Component::Position => &mut self.position,
            Component::Velocity => &mut self.velocity,
            Component::Health => &mut self.health,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Component {
    Position,
    Velocity,
    Health,
}

use Component::{Health as H, Position as P, Velocity as V};

/// The components a view reads.
#[derive(Debug, Clone, Copy)]
enum Mask {
    Position,
    Health,
    PositionVelocity,
    All,
}

impl Mask {
    fn components(self) -> &'static [Component] {
        match self {
            Mask::Position => &[P],
            Mask::Health => &[H],
            Mask::PositionVelocity => &[P, V],
            Mask::All => &[P, V, H],
        }
    }

    fn random(rng: &mut SmallRng) -> Self {
        [
            Mask::Position,
            Mask::Health,
            Mask::PositionVelocity,
            Mask::All,
        ][rng.random_range(0..4)]
    }
}

#[derive(Debug)]
enum Operation {
    Add(ObjectIndex, Values),
    Remove(ObjectIndex),
    Set(ObjectIndex, Component, i64),
    Add2(ObjectIndex, Component, i64),
    /// `position += velocity`, for every object.
    Move,
}

#[derive(Default)]
struct Reference {
    objects: HashMap<ObjectIndex, Values>,
    queue: Vec<Operation>,
}

impl Reference {
    /// Whether a view reading `components` waits for the queued operations.
    fn blocks(&self, components: &[Component]) -> bool {
        self.queue.iter().any(|operation| match operation {
            Operation::Add(..) | Operation::Remove(_) => true,
            Operation::Set(_, component, _) | Operation::Add2(_, component, _) => {
                components.contains(component)
            }
            Operation::Move => components.contains(&P),
        })
    }

    fn apply_all(&mut self) {
        for operation in std::mem::take(&mut self.queue) {
            match operation {
                Operation::Add(index, values) => {
                    self.objects.insert(index, values);
                }
                Operation::Remove(index) => {
                    self.objects.remove(&index);
                }
                Operation::Set(index, component, value) => {
                    if let Some(values) = self.objects.get_mut(&index) {
                        *values.get_mut(component) = value;
                    }
                }
                Operation::Add2(index, component, delta) => {
                    if let Some(values) = self.objects.get_mut(&index) {
                        *values.get_mut(component) += delta;
                    }
                }
                Operation::Move => {
                    for values in self.objects.values_mut() {
                        values.position += values.velocity;
                    }
                }
            }
        }
    }

    /// What a view reading `components` sees: everything applied, if it
    /// waits for the queue; the state as it is, otherwise.
    fn visible(&mut self, components: &[Component]) -> &HashMap<ObjectIndex, Values> {
        if self.blocks(components) {
            self.apply_all();
        }
        &self.objects
    }
}

/// The objects a view of `mask` sees, with the values of its components
/// (the others are 0), and its handles' writes: `writes` is called with each
/// object's index, and its components' handles, as `write` closures.
fn view(
    container: &Container,
    mask: Mask,
    mut writes: impl FnMut(ObjectIndex, &mut dyn FnMut(Component, Write)),
) -> HashMap<ObjectIndex, Values> {
    let mut seen = HashMap::new();
    macro_rules! read {
        (<$($ty:ident $component:ident $field:ident),+>) => {{
            let desc = container.view_descriptor(nalfecs::type_descriptors!(<$($ty),+>));
            let mut view = container.lock_view(&desc);
            for (object, $($field),+) in nalfecs::container_iter!(<$($ty),+>, &mut view) {
                let mut values = Values { position: 0, velocity: 0, health: 0 };
                $(values.$field = $field.0;)+
                seen.insert(object.index(), values);
                writes(object.index(), &mut |component, write| {
                    match component {
                        $(Component::$component => match write {
                            Write::Set(value) => $field.set_later($ty(value)),
                            Write::Add(delta) => $field.update_later(move |value| value.0 += delta),
                            Write::Remove => object.remove_later(),
                        },)+
                        #[allow(unreachable_patterns)]
                        _ => unreachable!("only the view's components are written"),
                    }
                });
            }
        }};
    }
    match mask {
        Mask::Position => read!(<Position Position position>),
        Mask::Health => read!(<Health Health health>),
        Mask::PositionVelocity => read!(<Position Position position, Velocity Velocity velocity>),
        Mask::All => {
            read!(<Position Position position, Velocity Velocity velocity, Health Health health>)
        }
    }
    seen
}

#[derive(Debug, Clone, Copy)]
enum Write {
    Set(i64),
    Add(i64),
    Remove,
}

/// Checks what a view of `mask` saw against the reference, for the objects
/// `owned` says are the caller's.
fn check(
    seen: &HashMap<ObjectIndex, Values>,
    expected: &HashMap<ObjectIndex, Values>,
    mask: Mask,
    owned: impl Fn(&ObjectIndex) -> bool,
    step: &str,
) {
    let seen_objects: Vec<_> = seen.keys().filter(|index| owned(index)).collect();
    assert_eq!(
        seen_objects.len(),
        expected.len(),
        "{step}: objects seen {:?}, expected {:?}",
        seen_objects,
        expected.keys().collect::<Vec<_>>()
    );
    for (index, values) in expected {
        let found = seen
            .get(index)
            .unwrap_or_else(|| panic!("{step}: {index:?} not seen"));
        for &component in mask.components() {
            assert_eq!(
                found.get(component),
                values.get(component),
                "{step}: {component:?} of {index:?}"
            );
        }
    }
}

/// One random step on `container`, mirrored on `reference`. `shared` says
/// other threads use the container too: then only the caller's objects are
/// written, and only per object.
fn step(
    container: &Container,
    reference: &mut Reference,
    rng: &mut SmallRng,
    owned: &dyn Fn(&ObjectIndex) -> bool,
    shared: bool,
    step: &str,
) {
    let random_values = |rng: &mut SmallRng| Values {
        position: rng.random_range(-5..5),
        velocity: rng.random_range(-3..3),
        health: rng.random_range(0..10),
    };
    match rng.random_range(0..9) {
        // Adds.
        0 | 1 => {
            let values = random_values(rng);
            let index = container
                .add_later(Ball {
                    position: Position(values.position),
                    velocity: Velocity(values.velocity),
                    health: Health(values.health),
                })
                .unwrap();
            reference.queue.push(Operation::Add(index, values));
        }
        // A removal by index, of an object that may be gone already.
        2 => {
            let known: Vec<ObjectIndex> = reference
                .objects
                .keys()
                .copied()
                .chain(
                    reference
                        .queue
                        .iter()
                        .filter_map(|operation| match operation {
                            Operation::Add(index, _) => Some(*index),
                            _ => None,
                        }),
                )
                .collect();
            if !known.is_empty() {
                let index = known[rng.random_range(0..known.len())];
                container.remove_later(index);
                reference.queue.push(Operation::Remove(index));
            }
        }
        // A view: checks what it sees, and writes and removes later.
        3..=5 => {
            let mask = Mask::random(rng);
            let mut queued = Vec::new();
            let mut removals = Vec::new();
            let seen = view(container, mask, |index, write| {
                if !owned(&index) {
                    return;
                }
                for &component in mask.components() {
                    match rng.random_range(0..6) {
                        0 => {
                            let value = rng.random_range(-9..9);
                            write(component, Write::Set(value));
                            queued.push(Operation::Set(index, component, value));
                        }
                        1 => {
                            let delta = rng.random_range(-3..3);
                            write(component, Write::Add(delta));
                            queued.push(Operation::Add2(index, component, delta));
                        }
                        _ => {}
                    }
                }
                if rng.random_range(0..10) == 0 {
                    write(mask.components()[0], Write::Remove);
                    removals.push(index);
                }
            });
            let expected: HashMap<_, _> = reference
                .visible(mask.components())
                .iter()
                .filter(|(index, _)| owned(index))
                .map(|(index, values)| (*index, *values))
                .collect();
            check(&seen, &expected, mask, owned, step);
            // Committed when the view was dropped: its writes, then its
            // removals.
            reference.queue.extend(queued);
            reference
                .queue
                .extend(removals.into_iter().map(Operation::Remove));
        }
        // A bulk update of every object: only when nobody else's objects
        // would be moved.
        6 if !shared => {
            let movement =
                container.view_descriptor(nalfecs::type_descriptors!(<mut Position, Velocity>));
            container.update_all_later(&movement, |(_, mut position, velocity)| {
                if velocity.0 != 0 {
                    position.change().0 += velocity.0;
                }
            });
            reference.queue.push(Operation::Move);
        }
        // Writing in place: every object's health, or one object's.
        7 => {
            if shared {
                let mine: Vec<ObjectIndex> = reference.visible(&[H]).keys().copied().collect();
                if let Some(&index) = mine.first() {
                    let written = container.component_mut::<Health, _>(index, |health| {
                        health.0 += 100;
                        health.0
                    });
                    let expected = reference.objects.get_mut(&index).unwrap();
                    expected.health += 100;
                    assert_eq!(written, Some(expected.health), "{step}: component_mut");
                }
            } else {
                reference.visible(&[H]);
                let healing = container.view_descriptor(nalfecs::type_descriptors!(<mut Health>));
                container.write(&healing, |view| {
                    for (_, health) in nalfecs::container_iter!(<mut Health>, view) {
                        health.0 += 1;
                    }
                });
                for values in reference.objects.values_mut() {
                    values.health += 1;
                }
            }
        }
        // Applying everything.
        _ => {
            if !shared {
                container.apply_pending();
                reference.apply_all();
            }
        }
    }
}

/// How many seeds to run: `NALFECS_MODEL_SEEDS`, for a longer hunt, or
/// `default`.
fn seeds(default: u64) -> u64 {
    std::env::var("NALFECS_MODEL_SEEDS")
        .ok()
        .and_then(|seeds| seeds.parse().ok())
        .unwrap_or(default)
}

#[test]
fn random_operations_match_the_reference() {
    for seed in 0..seeds(200) {
        let mut rng = SmallRng::seed_from_u64(seed);
        let container = Container::builder().with::<Ball>().build();
        let mut reference = Reference::default();
        for step_number in 0..150 {
            step(
                &container,
                &mut reference,
                &mut rng,
                &|_| true,
                false,
                &format!("seed {seed}, step {step_number}"),
            );
        }
        let seen = view(&container, Mask::All, |_, _| {});
        let expected = reference.visible(&[P, V, H]).clone();
        check(
            &seen,
            &expected,
            Mask::All,
            |_| true,
            &format!("seed {seed}, at the end"),
        );
    }
}

/// Threads share the container, each with objects of its own, checked
/// against a reference of its own: other threads' operations must not
/// change what a view sees of them, nor keep their writes from it.
#[test]
fn random_operations_on_several_threads_match_their_references() {
    const THREADS: usize = 3;
    for seed in 0..seeds(200) / 7 {
        let container = Container::builder().with::<Ball>().build();
        let mine = std::sync::Mutex::new(Vec::<std::collections::BTreeSet<ObjectIndex>>::new());
        let references: Vec<Reference> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..THREADS)
                .map(|thread| {
                    let (container, mine) = (&container, &mine);
                    scope.spawn(move || {
                        let mut rng = SmallRng::seed_from_u64(seed * 100 + thread as u64);
                        let mut reference = Reference::default();
                        for step_number in 0..150 {
                            // Its objects: those its reference knows.
                            let owned: std::collections::BTreeSet<ObjectIndex> = reference
                                .objects
                                .keys()
                                .copied()
                                .chain(reference.queue.iter().filter_map(
                                    |operation| match operation {
                                        Operation::Add(index, _) => Some(*index),
                                        _ => None,
                                    },
                                ))
                                .collect();
                            step(
                                container,
                                &mut reference,
                                &mut rng,
                                &|index| owned.contains(index),
                                true,
                                &format!("seed {seed}, thread {thread}, step {step_number}"),
                            );
                        }
                        let _ = mine;
                        reference
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().expect("a thread's check failed"))
                .collect()
        });
        let seen = view(&container, Mask::All, |_, _| {});
        let mut expected = HashMap::new();
        for mut reference in references {
            reference.apply_all();
            expected.extend(reference.objects);
        }
        check(
            &seen,
            &expected,
            Mask::All,
            |_| true,
            &format!("seed {seed}, at the end"),
        );
    }
}
