//! Random sequences of operations, checked against a simple model of what a container holds.
//!
//! Everything runs on one thread, where queued operations are applied at known moments: when
//! a view starts or ends while the thread holds no other view, and in `apply_pending`.

use std::collections::{BTreeMap, BTreeSet};

use nalfecs::{
    Change, ComponentList, Container, ObjectIndex, OptionalComponent, ViewDescriptor,
    component_types, components,
};
use rand::{RngExt, SeedableRng, rngs::SmallRng};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Id(u64);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(i64);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color(u8);

#[nalfecs::object]
pub struct Enemy {
    id: Id,
    #[tracked]
    health: Health,
    color: Color,
}

/// A dog's health is not tracked, and it has no colour.
#[nalfecs::object]
pub struct Dog {
    health: Health,
    id: Id,
}

#[nalfecs::object]
pub struct Player {
    id: Id,
    color: Option<Color>,
    #[tracked]
    health: Health,
}

/// A rock has no health.
#[nalfecs::object]
pub struct Rock {
    id: Id,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Enemy,
    Dog,
    Player,
    Rock,
}

/// What the colour entry of a view says about an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelColor {
    Present(u8),
    Optional(Option<u8>),
    Absent,
}

#[derive(Debug, Clone, PartialEq)]
struct ModelObject {
    kind: Kind,
    health: Option<i64>,
    color: ModelColor,
    /// Known once the container returned it or a view showed it.
    index: Option<ObjectIndex>,
}

impl ModelObject {
    fn new(kind: Kind, health: i64, color: u8) -> Self {
        Self {
            kind,
            health: (kind != Kind::Rock).then_some(health),
            color: match kind {
                Kind::Enemy => ModelColor::Present(color),
                Kind::Player if color.is_multiple_of(2) => ModelColor::Optional(Some(color)),
                Kind::Player => ModelColor::Optional(None),
                Kind::Dog | Kind::Rock => ModelColor::Absent,
            },
            index: None,
        }
    }

    fn tracks_health(&self) -> bool {
        matches!(self.kind, Kind::Enemy | Kind::Player)
    }
}

/// A bulk update: objects whose health leaves `remainder` when divided by `divisor` get
/// `delta` more health and the colour `color`.
#[derive(Debug, Clone, Copy)]
struct BulkRule {
    divisor: i64,
    remainder: i64,
    delta: i64,
    color: u8,
}

impl BulkRule {
    fn applies_to(self, health: i64) -> bool {
        health.rem_euclid(self.divisor) == self.remainder
    }
}

#[derive(Debug, Clone)]
enum ModelOperation {
    Add(u64, ModelObject),
    /// `None` for an index that names no object.
    Remove(Option<u64>),
    UpdateHealth {
        id: u64,
        delta: i64,
    },
    Bulk(BulkRule),
}

#[derive(Default)]
struct Model {
    objects: BTreeMap<u64, ModelObject>,
    /// The operations the container has queued, in order.
    queued: Vec<ModelOperation>,
    /// The objects with a tracked health that changed since the tracking descriptor's last
    /// view.
    changed_health: BTreeSet<u64>,
    /// Indices of objects that were removed.
    stale_indices: Vec<ObjectIndex>,
}

impl Model {
    fn add(&mut self, id: u64, object: ModelObject) {
        if object.tracks_health() {
            self.changed_health.insert(id);
        }
        self.objects.insert(id, object);
    }

    /// Applies the queued operations, as the container does.
    fn apply_queued(&mut self) {
        for operation in std::mem::take(&mut self.queued) {
            match operation {
                ModelOperation::Add(id, object) => self.add(id, object),
                ModelOperation::Remove(id) => {
                    if let Some(object) = id.and_then(|id| self.objects.remove(&id)) {
                        self.stale_indices.extend(object.index);
                    }
                    if let Some(id) = id {
                        self.changed_health.remove(&id);
                    }
                }
                ModelOperation::UpdateHealth { id, delta } => {
                    if let Some(object) = self.objects.get_mut(&id)
                        && let Some(health) = &mut object.health
                    {
                        *health += delta;
                        if object.tracks_health() {
                            self.changed_health.insert(id);
                        }
                    }
                }
                ModelOperation::Bulk(rule) => {
                    for (id, object) in &mut self.objects {
                        let Some(health) = &mut object.health else {
                            continue;
                        };
                        if !rule.applies_to(*health) {
                            continue;
                        }

                        *health += rule.delta;
                        match &mut object.color {
                            ModelColor::Present(color) => *color = rule.color,
                            ModelColor::Optional(color) => *color = Some(rule.color),
                            ModelColor::Absent => {}
                        }
                        if object.tracks_health() {
                            self.changed_health.insert(*id);
                        }
                    }
                }
            }
        }
    }
}

type TrackedHealths = ComponentList![Id, Health];

struct World {
    container: Container,
    model: Model,
    rng: SmallRng,
    next_id: u64,
    /// Follows the changes of healths.
    tracked_healths: ViewDescriptor<TrackedHealths>,
}

impl World {
    fn new(seed: u64) -> Self {
        let container = Container::builder()
            .with_container_of::<Enemy>()
            .with_container_of::<Dog>()
            .with_container_of::<Player>()
            .with_container_of::<Rock>()
            .build();

        Self {
            tracked_healths: container.view_descriptor(component_types!(Id, Health)),
            container,
            model: Model::default(),
            rng: SmallRng::seed_from_u64(seed),
            next_id: 0,
        }
    }

    /// A new object of a random kind, for the model.
    fn new_object(&mut self) -> (u64, ModelObject) {
        let id = self.next_id;
        self.next_id += 1;

        let kind = match self.rng.random_range(0..4) {
            0 => Kind::Enemy,
            1 => Kind::Dog,
            2 => Kind::Player,
            _ => Kind::Rock,
        };
        let health = self.rng.random_range(0..100);
        let color = self.rng.random_range(0..=255);

        (id, ModelObject::new(kind, health, color))
    }

    /// Stores what `object` describes with `add`, which gets the object for the container.
    fn add_with<R>(&self, id: u64, object: &ModelObject, add: &impl AddToContainer<R>) -> R {
        let health = Health(object.health.unwrap_or(0));
        match (object.kind, object.color) {
            (Kind::Enemy, ModelColor::Present(color)) => add.add(
                &self.container,
                Enemy {
                    id: Id(id),
                    health,
                    color: Color(color),
                },
            ),
            (Kind::Dog, _) => add.add(&self.container, Dog { health, id: Id(id) }),
            (Kind::Player, ModelColor::Optional(color)) => add.add(
                &self.container,
                Player {
                    id: Id(id),
                    color: color.map(Color),
                    health,
                },
            ),
            (Kind::Rock, _) => add.add(&self.container, Rock { id: Id(id) }),
            (kind, color) => unreachable!("a {kind:?} has no colour like {color:?}"),
        }
    }

    fn try_add(&mut self) {
        let (id, mut object) = self.new_object();
        object.index = Some(self.add_with(id, &object, &AddNow));
        self.model.add(id, object);
    }

    fn try_add_later(&mut self) {
        let (id, object) = self.new_object();
        self.add_with(id, &object, &AddLater);
        self.model.queued.push(ModelOperation::Add(id, object));
    }

    /// The id and the index of a random object whose index is known.
    fn random_indexed_object(&mut self) -> Option<(u64, ObjectIndex)> {
        let indexed: Vec<_> = self
            .model
            .objects
            .iter()
            .filter_map(|(id, object)| Some((*id, object.index?)))
            .collect();

        (!indexed.is_empty()).then(|| indexed[self.rng.random_range(0..indexed.len())])
    }

    fn remove_later(&mut self) {
        // Sometimes an index whose object is gone.
        let stale = &self.model.stale_indices;
        if !stale.is_empty() && self.rng.random_bool(0.2) {
            let index = stale[self.rng.random_range(0..stale.len())];
            self.container.remove_later(index);
            self.model.queued.push(ModelOperation::Remove(None));
        } else if let Some((id, index)) = self.random_indexed_object() {
            self.container.remove_later(index);
            self.model.queued.push(ModelOperation::Remove(Some(id)));
        }
    }

    /// Queues updates, and sometimes a removal, while a view is held.
    fn update_later(&mut self) {
        self.model.apply_queued();
        let descriptor = self.container.view_descriptor(component_types!(Id, Health));

        self.container
            .view(&descriptor)
            .for_each(|index, components!(id, health)| {
                if self.rng.random_bool(0.3) {
                    let delta = self.rng.random_range(-5..=5);
                    health.update_later(move |health| health.0 += delta);
                    self.model
                        .queued
                        .push(ModelOperation::UpdateHealth { id: id.0, delta });
                }
                if self.rng.random_bool(0.05) {
                    self.container.remove_later(index);
                    self.model.queued.push(ModelOperation::Remove(Some(id.0)));
                }
            });

        // The view has ended.
        self.model.apply_queued();
    }

    fn bulk_update_later(&mut self) {
        let rule = BulkRule {
            divisor: self.rng.random_range(2..5),
            remainder: self.rng.random_range(0..2),
            delta: self.rng.random_range(1..4),
            color: self.rng.random_range(0..=255),
        };
        let descriptor = self
            .container
            .view_descriptor(component_types!(Health, Option<Color>));

        self.container.bulk_update_later(
            &descriptor,
            move |_index, components!(mut health, color)| {
                // Reading must not count as a change.
                if !rule.applies_to(health.0) {
                    return;
                }

                health.0 += rule.delta;
                match color {
                    OptionalComponent::Present(mut color) => color.set(Color(rule.color)),
                    OptionalComponent::Optional(mut color) => color.set(Some(Color(rule.color))),
                    OptionalComponent::Absent => {}
                }
            },
        );
        self.model.queued.push(ModelOperation::Bulk(rule));
    }

    fn apply_pending(&mut self) {
        self.container.apply_pending();
        self.model.apply_queued();
    }

    /// Compares everything the container shows with the model, and learns the indices of the
    /// objects that were added later.
    fn check_objects(&mut self) {
        self.model.apply_queued();
        let descriptor =
            self.container
                .view_descriptor(component_types!(Id, Option<Health>, Option<Color>));
        let view = self.container.view(&descriptor);

        let mut seen = BTreeSet::new();
        view.for_each(|index, components!(id, health, color)| {
            let object = self.model.objects.get_mut(&id.0).unwrap_or_else(|| {
                panic!("the container shows object {}, the model has none", id.0)
            });
            assert!(seen.insert(id.0), "object {} is shown twice", id.0);

            assert_eq!(health.get().map(|health| health.0), object.health);
            let shown_color = match color {
                OptionalComponent::Present(color) => ModelColor::Present(color.0),
                OptionalComponent::Optional(color) => {
                    ModelColor::Optional(color.map(|color| color.0))
                }
                OptionalComponent::Absent => ModelColor::Absent,
            };
            assert_eq!(shown_color, object.color);

            if let Some(known_index) = object.index {
                assert_eq!(index, known_index, "object {} changed its index", id.0);
            }
            object.index = Some(index);

            let components!(same_id, _health, _color) = view
                .get(index)
                .expect("an object that is shown can be looked up");
            assert_eq!(*same_id, *id);
        });
        assert_eq!(seen.len(), self.model.objects.len());
        assert_eq!(view.len(), self.model.objects.len());

        for stale_index in &self.model.stale_indices {
            assert!(view.get(*stale_index).is_none());
        }

        let count_of = |kind| {
            self.model
                .objects
                .values()
                .filter(|object| object.kind == kind)
                .count()
        };
        assert_eq!(
            self.container
                .view_on::<Enemy, _>(&descriptor)
                .expect("the container stores enemies")
                .len(),
            count_of(Kind::Enemy)
        );
        assert_eq!(
            self.container
                .view_on::<Rock, _>(&descriptor)
                .expect("the container stores rocks")
                .len(),
            count_of(Kind::Rock)
        );
    }

    /// Compares the changes of healths that the tracking descriptor reports with the model.
    fn check_changes(&mut self) {
        self.model.apply_queued();

        self.container
            .view(&self.tracked_healths)
            .for_each(|_index, components!(id, health)| {
                let object = &self.model.objects[&id.0];
                let expected = if !object.tracks_health() {
                    Change::Untracked
                } else if self.model.changed_health.contains(&id.0) {
                    Change::Changed
                } else {
                    Change::Unchanged
                };
                assert_eq!(health.change(), expected, "the health of object {}", id.0);
            });

        self.model.changed_health.clear();
    }

    fn step(&mut self) {
        match self.rng.random_range(0..100) {
            0..20 => self.try_add(),
            20..35 => self.try_add_later(),
            35..50 => self.remove_later(),
            50..62 => self.update_later(),
            62..72 => self.bulk_update_later(),
            72..80 => self.apply_pending(),
            80..92 => self.check_objects(),
            _ => self.check_changes(),
        }
    }
}

/// A way to give an object to a container.
trait AddToContainer<R> {
    fn add<T: nalfecs::Object + Send>(&self, container: &Container, object: T) -> R;
}

struct AddNow;

impl AddToContainer<ObjectIndex> for AddNow {
    fn add<T: nalfecs::Object + Send>(&self, container: &Container, object: T) -> ObjectIndex {
        container
            .try_add(object)
            .expect("the container stores this object type")
    }
}

struct AddLater;

impl AddToContainer<()> for AddLater {
    fn add<T: nalfecs::Object + Send>(&self, container: &Container, object: T) {
        container
            .try_add_later(object)
            .expect("the container stores this object type");
    }
}

#[test]
fn random_operations_match_the_model() {
    for seed in 0..40 {
        let mut world = World::new(seed);
        for _ in 0..400 {
            world.step();
        }

        world.apply_pending();
        world.check_objects();
        world.check_changes();
    }
}
