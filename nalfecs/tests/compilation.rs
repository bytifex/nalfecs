use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use nalfecs::{Container, ObjectIndex, TaskGuard, component_types, components};
use rand::{RngExt, SeedableRng};

#[test]
fn field_names_used_by_generated_code() {
    let mut guard = TaskGuard::new();
    // Each field has a name that the generated code also uses for a local or a parameter.
    #[nalfecs::object]
    struct Named {
        position: usize,
        index: u8,
        object: u16,
        object_indices: u32,
        component_container: u64,
        object_index_in_object_container: i8,
        component_type: i16,
        id: i32,
    }

    fn named(seed: u8) -> Named {
        Named {
            // Far out of range as a position in the component containers.
            position: 1000 + usize::from(seed),
            index: seed,
            object: u16::from(seed),
            object_indices: u32::from(seed),
            component_container: u64::from(seed),
            object_index_in_object_container: seed as i8,
            component_type: i16::from(seed),
            id: i32::from(seed),
        }
    }

    type Components = (usize, u8, u16, u32, u64, i8, i16, i32);

    fn components_of(seed: u8) -> Components {
        let named = named(seed);
        (
            named.position,
            named.index,
            named.object,
            named.object_indices,
            named.component_container,
            named.object_index_in_object_container,
            named.component_type,
            named.id,
        )
    }

    let container = Container::builder().with_container_of::<Named>().build();
    let indices = [1, 2, 3].map(|seed| {
        container
            .add_blocking(&mut guard, named(seed))
            .expect("the container stores this object type")
    });
    let descriptor =
        container.view_descriptor(component_types!(usize, u8, u16, u32, u64, i8, i16, i32));
    let stored = |guard: &mut TaskGuard, index: ObjectIndex<Named>| -> Option<Components> {
        container
            .enter_blocking(guard, &descriptor)
            .views()
            .get(index)
            .map(|components!(a, b, c, d, e, f, g, h)| (*a, *b, *c, *d, *e, *f, *g, *h))
    };

    assert_eq!(
        indices.map(|index| stored(&mut guard, index)),
        [1, 2, 3].map(|seed| Some(components_of(seed)))
    );

    // Removing the first object moves the last one into its place.
    container.remove_later(&guard, indices[0]);
    assert_eq!(
        indices.map(|index| stored(&mut guard, index)),
        [None, Some(components_of(2)), Some(components_of(3))]
    );
}

#[test]
fn unknown_arguments_of_the_object_attribute_are_rejected() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/container_name_argument.rs");
}

#[test]
fn a_generic_object_type_is_rejected() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/generic_object_type.rs");
}

#[test]
fn misused_tracked_attributes_are_rejected() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/tracked_attribute_misuse.rs");
}

#[test]
fn misused_names_are_rejected() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/name_misuse.rs");
}

#[test]
fn duplicate_component_type_is_rejected() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/duplicate_component_type.rs");
    tests.compile_fail("tests/ui/duplicate_component_type_alias.rs");
}

mod component {
    pub struct RigidBody(pub String);
    pub struct Appearance(pub String);
}

#[nalfecs::object]
pub struct RigidBox {
    label: String,
    rigid_body: component::RigidBody,
    appearance: component::Appearance,
}

#[nalfecs::object]
pub struct RigidSphere {
    appearance: component::Appearance,
    rigid_body: component::RigidBody,
    label: String,
}

/// Tasks on several threads add objects of two types, change two of their components at the
/// same time, and remove them again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_add_update_remove() {
    const TASK_COUNT: usize = 8;
    const ITEMS_PER_TASK: usize = 100;
    const TOTAL_ITEMS: usize = TASK_COUNT * ITEMS_PER_TASK * 2;
    const MARKER_ONE: &str = "|m1|";
    const MARKER_TWO: &str = "|m2|";

    let container = Container::builder()
        .with_container_of::<RigidBox>()
        .with_container_of::<RigidSphere>()
        .build();
    let indices = Arc::new(Mutex::new(Vec::with_capacity(TOTAL_ITEMS)));

    let add_tasks: Vec<_> = (0..TASK_COUNT)
        .map(|task_id| {
            let container = container.clone();
            let indices = Arc::clone(&indices);

            tokio::spawn(async move {
                // Seeded per task, so that the test does not depend on the system's entropy.
                let mut rng = rand::rngs::SmallRng::seed_from_u64(task_id as u64 + 1);
                let mut guard = TaskGuard::new();

                for item_id in 0..ITEMS_PER_TASK {
                    let add_box = |guard: &mut TaskGuard| {
                        container
                            .add_blocking(
                                guard,
                                RigidBox {
                                    label: format!("rigid_box_{task_id}_{item_id}"),
                                    rigid_body: component::RigidBody(String::new()),
                                    appearance: component::Appearance(String::new()),
                                },
                            )
                            .expect("the container stores rigid boxes")
                    };
                    let add_sphere = |guard: &mut TaskGuard| {
                        container
                            .add_blocking(
                                guard,
                                RigidSphere {
                                    appearance: component::Appearance(String::new()),
                                    rigid_body: component::RigidBody(String::new()),
                                    label: format!("rigid_sphere_{task_id}_{item_id}"),
                                },
                            )
                            .expect("the container stores rigid spheres")
                    };

                    let added: [ObjectIndex; 2] = if rng.random_bool(0.5) {
                        [add_box(&mut guard).into(), add_sphere(&mut guard).into()]
                    } else {
                        [add_sphere(&mut guard).into(), add_box(&mut guard).into()]
                    };
                    indices.lock().expect("mutex poisoned").extend(added);
                }
            })
        })
        .collect();
    for add_task in add_tasks {
        add_task.await.expect("an add task panicked");
    }

    // One task marks every rigid body with a bulk update, while the other one marks every
    // appearance with an update per object.
    let mark_rigid_bodies = tokio::spawn({
        let container = container.clone();
        async move {
            let mut guard = TaskGuard::new();
            let descriptor = container.view_descriptor(component_types!(component::RigidBody));
            let marked = Arc::new(AtomicUsize::new(0));

            container.bulk_update_later(&guard, &descriptor, {
                let marked = Arc::clone(&marked);
                move |_index, components!(mut rigid_body)| {
                    rigid_body.0.push_str(MARKER_ONE);
                    marked.fetch_add(1, Ordering::Relaxed);
                }
            });
            container.apply_pending_blocking(&mut guard);

            marked.load(Ordering::Relaxed)
        }
    });
    let mark_appearances = tokio::spawn({
        let container = container.clone();
        async move {
            let mut guard = TaskGuard::new();
            let descriptor = container.view_descriptor(component_types!(component::Appearance));

            let mut marked = 0;
            container
                .enter_blocking(&mut guard, &descriptor)
                .views()
                .for_each(|_index, components!(appearance)| {
                    appearance.update_later(|appearance| appearance.0.push_str(MARKER_TWO));
                    marked += 1;
                });
            container.apply_pending_blocking(&mut guard);

            marked
        }
    });
    assert_eq!(
        mark_rigid_bodies.await.expect("a marking task panicked"),
        TOTAL_ITEMS
    );
    assert_eq!(
        mark_appearances.await.expect("a marking task panicked"),
        TOTAL_ITEMS
    );

    let descriptor = container.view_descriptor(component_types!(
        String,
        component::RigidBody,
        component::Appearance
    ));
    let mut guard = TaskGuard::new();
    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        let view = session.views();
        assert_eq!(view.len(), TOTAL_ITEMS);
        view.for_each(|_index, components!(label, rigid_body, appearance)| {
            assert!(label.starts_with("rigid_"));
            assert_eq!(rigid_body.0, MARKER_ONE);
            assert_eq!(appearance.0, MARKER_TWO);
        });
    }

    let remove_tasks: Vec<_> = (0..TASK_COUNT)
        .map(|_| {
            let container = container.clone();
            let indices = Arc::clone(&indices);

            tokio::spawn(async move {
                let guard = TaskGuard::new();
                loop {
                    let index = indices.lock().expect("mutex poisoned").pop();
                    let Some(index) = index else {
                        break;
                    };
                    container.remove_later(&guard, index);
                }
            })
        })
        .collect();
    for remove_task in remove_tasks {
        remove_task.await.expect("a remove task panicked");
    }
    container.apply_pending_blocking(&mut guard);

    assert!(
        container
            .enter_blocking(&mut guard, &descriptor)
            .views()
            .is_empty()
    );
}
