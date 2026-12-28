use nalfecs::{Container, TaskGuard, component_types, components};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health(i32);

#[nalfecs::object]
#[derive(Debug, PartialEq)]
pub struct Enemy {
    position: Position,
    health: Health,
}

#[nalfecs::object]
#[derive(Debug, PartialEq)]
pub struct Rock {
    position: Position,
}

#[test]
fn a_built_container_stores_the_object_types_it_was_given() {
    let mut guard = TaskGuard::new();
    let container = Container::builder()
        .with_container_of::<Enemy>()
        .with_container_of::<Rock>()
        .build();

    let enemy = container
        .add_blocking(
            &mut guard,
            Enemy {
                position: Position(1),
                health: Health(10),
            },
        )
        .expect("the container stores enemies");
    let rock = container
        .add_blocking(
            &mut guard,
            Rock {
                position: Position(2),
            },
        )
        .expect("the container stores rocks");

    let descriptor = container.view_descriptor(component_types!(Position));
    let mut positions = Vec::new();
    container
        .enter_blocking(&mut guard, &descriptor)
        .views()
        .for_each(|index, components!(position)| positions.push((index, *position)));
    assert_eq!(
        positions,
        [(enemy.into(), Position(1)), (rock.into(), Position(2))]
    );
}

#[test]
fn a_built_container_stores_no_other_object_type() {
    let mut guard = TaskGuard::new();
    let container = Container::builder().with_container_of::<Rock>().build();

    let not_added = container
        .add_blocking(
            &mut guard,
            Enemy {
                position: Position(1),
                health: Health(10),
            },
        )
        .expect_err("the container stores no enemies");
    assert_eq!(not_added.object.health, Health(10));
}

#[test]
fn a_container_can_be_built_without_object_types() {
    let mut guard = TaskGuard::new();
    let container = Container::builder().build();

    assert!(
        container
            .add_blocking(
                &mut guard,
                Rock {
                    position: Position(1)
                }
            )
            .is_err()
    );
    let descriptor = container.view_descriptor(component_types!());
    assert!(
        container
            .enter_blocking(&mut guard, &descriptor)
            .views()
            .is_empty()
    );
}

#[test]
#[should_panic(expected = "Rock` was given to the container builder twice")]
fn the_builder_rejects_an_object_type_given_twice() {
    let _builder = Container::builder()
        .with_container_of::<Rock>()
        .with_container_of::<Enemy>()
        .with_container_of::<Rock>();
}
