//! Optional components (`?A` in the macros, `ComponentAccess::optional`):
//! the view also covers object types without them, and yields `None` for
//! their objects.

use nalfecs::{ComponentAccess, Container, ObjectContainer, ObjectIndex, type_descriptors};

#[derive(Debug, PartialEq)]
pub struct Pos(pub i32);
#[derive(Debug, PartialEq)]
pub struct Vel(pub i32);
#[derive(Debug, PartialEq)]
pub struct Health(pub i32);

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    pos: Pos,
    vel: Vel,
}

/// Has no `Vel`.
#[nalfecs::object(container_name = "WallContainer")]
pub struct Wall {
    pos: Pos,
    health: Health,
}

fn container() -> (Container, ObjectIndex, ObjectIndex) {
    let container = Container::new([
        Box::new(BallContainer::new()) as Box<dyn ObjectContainer>,
        Box::new(WallContainer::new()) as Box<dyn ObjectContainer>,
    ]);
    let (ball, wall) = container.deferred(|deferred| {
        let ball = deferred
            .add(Ball {
                pos: Pos(0),
                vel: Vel(2),
            })
            .unwrap();
        let wall = deferred
            .add(Wall {
                pos: Pos(10),
                health: Health(5),
            })
            .unwrap();
        (ball, wall)
    });
    (container, ball, wall)
}

#[test]
fn macro_and_written_out_accesses_are_the_same() {
    assert_eq!(
        type_descriptors!(<Pos, ?Vel, ?mut Health>),
        &[
            ComponentAccess::immutable::<Pos>(),
            ComponentAccess::immutable::<Vel>().optional(),
            ComponentAccess::mutable::<Health>().optional(),
        ]
    );
    assert!(
        ComponentAccess::mutable::<Health>()
            .optional()
            .is_optional()
    );
    assert!(!ComponentAccess::mutable::<Health>().is_optional());
}

#[test]
fn view_covers_object_types_without_optional_components() {
    let (container, ball, wall) = container();

    let view_desc = container.view_descriptor(type_descriptors!(<mut Pos, ?Vel>));
    let mut view = container.lock_view(&view_desc);
    let mut seen = Vec::new();
    for (index, pos, vel) in nalfecs::container_iter!(<mut Pos, ?Vel>, &mut view) {
        if let Some(vel) = vel {
            pos.0 += vel.0;
        }
        seen.push((index, pos.0, vel.map(|vel| vel.0)));
    }
    seen.sort_by_key(|(_, pos, _)| *pos);
    assert_eq!(seen, [(ball, 2, Some(2)), (wall, 10, None)]);
}

#[test]
fn required_components_still_select_object_types() {
    let (container, _ball, wall) = container();

    // Only walls have `Health`.
    let view_desc = container.view_descriptor(type_descriptors!(<Health, ?Vel>));
    let mut view = container.lock_view(&view_desc);
    let found: Vec<_> = nalfecs::container_iter!(<Health, ?Vel>, &mut view)
        .map(|(index, health, vel)| (index, health.0, vel.is_some()))
        .collect();
    assert_eq!(found, [(wall, 5, false)]);
}

#[test]
fn only_optional_components_cover_every_object() {
    let (container, ball, wall) = container();

    let view_desc = container.view_descriptor(type_descriptors!(<?mut Vel, ?Health>));
    let mut view = container.lock_view(&view_desc);
    let mut found: Vec<_> = nalfecs::container_iter!(<?mut Vel, ?Health>, &mut view)
        .map(|(index, vel, health)| {
            if let Some(vel) = vel {
                vel.0 *= 10;
            }
            (index, health.map(|health| health.0))
        })
        .collect();
    found.sort();
    let mut expected = [(ball, None), (wall, Some(5))];
    expected.sort();
    assert_eq!(found, expected);
    drop(view);

    assert_eq!(
        container.component_iter::<Vel, _>(|vels| vels.map(|vel| vel.0).collect::<Vec<_>>()),
        [20]
    );
}

#[test]
fn get_yields_none_for_missing_optional_components() {
    let (container, ball, wall) = container();

    let view_desc = container.view_descriptor(type_descriptors!(<Pos, ?mut Vel>));
    let mut view = container.lock_view(&view_desc);
    let ball_components = nalfecs::container_get!(<Pos, ?mut Vel>, &mut view, ball)
        .map(|(pos, vel)| (pos.0, vel.map(|vel| vel.0)));
    assert_eq!(ball_components, Some((0, Some(2))));
    let wall_components = nalfecs::container_get!(<Pos, ?mut Vel>, &mut view, wall)
        .map(|(pos, vel)| (pos.0, vel.map(|vel| vel.0)));
    assert_eq!(wall_components, Some((10, None)));
}

#[test]
fn object_container_views_and_try_lock() {
    let (container, _ball, _wall) = container();

    let view_desc = container.view_descriptor(type_descriptors!(<Pos, ?Vel>));
    let mut view = container.try_lock_view(&view_desc).unwrap();
    let mut per_object_type: Vec<_> = view
        .object_container_views_mut()
        .map(|object_container_view| {
            nalfecs::object_container_iter!(<Pos, ?Vel>, object_container_view)
                .map(|(pos, vel)| (pos.0, vel.map(|vel| vel.0)))
                .collect::<Vec<_>>()
        })
        .collect();
    per_object_type.sort();
    assert_eq!(per_object_type, [vec![(0, Some(2))], vec![(10, None)]]);
}

#[test]
fn an_optional_component_does_not_lock_object_types_without_it() {
    let (container, _ball, _wall) = container();

    // Writes `Health` (only walls have it) while another view writes
    // the balls' `Vel`: they do not overlap.
    let health_desc = container.view_descriptor(type_descriptors!(<?mut Health, Pos>));
    let vel_desc = container.view_descriptor(type_descriptors!(<mut Vel>));
    let _health_view = container.lock_view(&health_desc);
    assert!(container.try_lock_view(&vel_desc).is_ok());
}

#[test]
#[should_panic(expected = "is optional in the view, and this object type does not have it")]
fn requesting_a_missing_optional_component_as_required_panics() {
    let (container, _ball, _wall) = container();

    let view_desc = container.view_descriptor(type_descriptors!(<Pos, ?Vel>));
    let mut view = container.lock_view(&view_desc);
    // `Vel` without `?`: walls do not have it.
    for _ in nalfecs::container_iter!(<Pos, Vel>, &mut view) {}
}
