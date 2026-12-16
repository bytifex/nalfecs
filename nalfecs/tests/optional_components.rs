//! Optional components (`?A` in the macros, `OptionalRead` in the types):
//! the view also covers object types without them, and yields `None` for
//! their objects.

use nalfecs::{
    ComponentList, Container, ObjectContainer, ObjectIndex, OptionalRead, OptionalWrite, Read,
    type_descriptors,
};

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
    let (ball, wall) = {
        let ball = container
            .add_later(Ball {
                pos: Pos(0),
                vel: Vel(2),
            })
            .unwrap();
        let wall = container
            .add_later(Wall {
                pos: Pos(10),
                health: Health(5),
            })
            .unwrap();
        (ball, wall)
    };
    (container, ball, wall)
}

#[test]
fn optional_components_are_part_of_the_list_type() {
    type Spelled = (Read<Pos>, (OptionalRead<Vel>, (OptionalWrite<Health>, ())));
    let _: ComponentList<Spelled> = type_descriptors!(<Pos, ?Vel, ?mut Health>);
}

#[test]
fn view_covers_object_types_without_optional_components() {
    let (container, ball, wall) = container();

    let view_desc = container.view_descriptor(type_descriptors!(<mut Pos, ?Vel>));
    let mut seen = Vec::new();
    container.write(&view_desc, |view| {
        for (object, pos, vel) in nalfecs::container_iter!(<mut Pos, ?Vel>, view) {
            if let Some(vel) = vel {
                pos.0 += vel.0;
            }
            seen.push((object.index(), pos.0, vel.map(|vel| vel.0)));
        }
    });
    seen.sort_by_key(|(_, pos, _)| *pos);
    assert_eq!(seen, [(ball, 2, Some(2)), (wall, 10, None)]);
}

#[test]
fn required_components_still_select_object_types() {
    let (container, _ball, wall) = container();

    // Only walls have `Health`.
    let view_desc = container.view_descriptor(type_descriptors!(<Health, ?Vel>));
    let found: Vec<_> = nalfecs::container_iter!(<Health, ?Vel>, view_desc, container)
        .map(|(object, health, vel)| (object.index(), health.0, vel.is_some()))
        .collect();
    assert_eq!(found, [(wall, 5, false)]);
}

#[test]
fn only_optional_components_cover_every_object() {
    let (container, ball, wall) = container();

    let view_desc = container.view_descriptor(type_descriptors!(<?Vel, ?Health>));
    let mut view = container.lock_view(&view_desc);
    let mut found: Vec<_> = nalfecs::container_iter!(<?Vel, ?Health>, &mut view)
        .map(|(object, vel, health)| {
            if let Some(vel) = vel {
                vel.update_later(|vel| vel.0 *= 10);
            }
            (object.index(), health.map(|health| health.0))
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

    let view_desc = container.view_descriptor(type_descriptors!(<Pos, ?Vel>));
    let mut view = container.lock_view(&view_desc);
    let ball_components = nalfecs::container_get!(<Pos, ?Vel>, &mut view, ball)
        .map(|(pos, vel)| (pos.0, vel.map(|vel| vel.0)));
    assert_eq!(ball_components, Some((0, Some(2))));
    let wall_components = nalfecs::container_get!(<Pos, ?Vel>, &mut view, wall)
        .map(|(pos, vel)| (pos.0, vel.map(|vel| vel.0)));
    assert_eq!(wall_components, Some((10, None)));
    drop(view);

    let writing = container.view_descriptor(type_descriptors!(<Pos, ?mut Vel>));
    let ball_components = container.write(&writing, |view| {
        nalfecs::container_get!(<Pos, ?mut Vel>, view, ball).map(|(pos, vel)| {
            let vel = vel.expect("balls have a `Vel`");
            vel.0 += 1;
            (pos.0, vel.0)
        })
    });
    assert_eq!(ball_components, Some((0, 3)));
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

    // Writes `Health` (only walls have it) while another view reads the
    // balls' `Vel`: they do not overlap.
    let health_desc = container.view_descriptor(type_descriptors!(<?mut Health, Pos>));
    let vel_desc = container.view_descriptor(type_descriptors!(<Vel>));
    container.write(&health_desc, |_| {
        assert!(container.try_lock_view(&vel_desc).is_ok());
    });
}
