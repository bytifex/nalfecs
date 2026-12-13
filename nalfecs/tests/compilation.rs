use std::sync::{Arc, Mutex};

use rand::{RngExt, SeedableRng};

enum ComponentToModify {
    RigidBody,
    Appearance,
}

mod component {
    #[derive(Debug)]
    pub struct Transform(#[allow(dead_code)] pub String);
    #[derive(Debug)]
    pub struct RigidBody(#[allow(dead_code)] pub String);
    #[derive(Debug)]
    pub struct Appearance(#[allow(dead_code)] pub String);
}

#[test]
fn compilation() {
    #[nalfecs::object(container_name = "RigidBoxContainer")]
    struct RigidBox {
        label: String,
        transform: component::Transform,
        rigid_body: component::RigidBody,
        appearance: component::Appearance,
    }

    let container = nalfecs::Container::new([
        Box::new(RigidBoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);

    const ITEM_COUNT: usize = 10;
    container.deferred(|deferred| {
        for i in 0..ITEM_COUNT {
            let _ = deferred
                .add(RigidBox {
                    label: format!("rigid_box_{i}"),
                    transform: component::Transform(format!("transform_{i}")),
                    rigid_body: component::RigidBody(format!("rigid_body_{i}")),
                    appearance: component::Appearance(format!("appearance_{i}")),
                })
                .unwrap();
        }
    });

    let view_desc = container.view_descriptor(&[
        nalfecs::ComponentAccess::immutable::<component::Transform>(),
        nalfecs::ComponentAccess::mutable::<component::RigidBody>(),
        nalfecs::ComponentAccess::mutable::<component::Appearance>(),
    ]);

    let mut view = container.lock_view(&view_desc);
    let iter = nalfecs::container_iter!(
        <component::Transform, mut component::RigidBody, mut component::Appearance>,
        &mut view,
    );

    let item_count = operate_on(iter);
    assert_eq!(item_count, ITEM_COUNT);
}

fn operate_on<'a>(
    rigid_bodies: impl Iterator<
        Item = (
            nalfecs::ObjectIndex,
            &'a component::Transform,
            &'a mut component::RigidBody,
            &'a mut component::Appearance,
        ),
    >,
) -> usize {
    let mut count = 0;
    for (_object_index, _transform, _rigid_body, _appearance) in rigid_bodies {
        count += 1;
    }
    count
}

#[test]
fn add_remove_through_container() {
    #[nalfecs::object(container_name = "RigidBoxContainer")]
    struct RigidBox {
        label: String,
        transform: component::Transform,
        rigid_body: component::RigidBody,
        appearance: component::Appearance,
    }

    let container = nalfecs::Container::new([
        Box::new(RigidBoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);

    let index = container.deferred(|deferred| {
        deferred
            .add(RigidBox {
                label: "rigid_box_0".to_string(),
                transform: component::Transform("transform_0".to_string()),
                rigid_body: component::RigidBody("rigid_body_0".to_string()),
                appearance: component::Appearance("appearance_0".to_string()),
            })
            .expect("expected matching archetype container")
    });

    let view_desc = container.view_descriptor(&[
        nalfecs::ComponentAccess::immutable::<String>(),
        nalfecs::ComponentAccess::immutable::<component::Transform>(),
        nalfecs::ComponentAccess::immutable::<component::RigidBody>(),
        nalfecs::ComponentAccess::immutable::<component::Appearance>(),
    ]);
    {
        let mut view = container.lock_view_for_object(&view_desc, index);
        let (label, transform, rigid_body, appearance) = nalfecs::container_get!(
            <String, component::Transform, component::RigidBody, component::Appearance>,
            &mut view,
            index,
        )
        .expect("expected the added object");
        assert_eq!(label, "rigid_box_0");
        assert_eq!(transform.0, "transform_0");
        assert_eq!(rigid_body.0, "rigid_body_0");
        assert_eq!(appearance.0, "appearance_0");
    }

    assert!(container.deferred(|deferred| deferred.remove::<RigidBox>(index)));

    let mut view = container.lock_view_for_object(&view_desc, index);
    assert!(
        nalfecs::container_get!(
            <String, component::Transform, component::RigidBody, component::Appearance>,
            &mut view,
            index,
        )
        .is_none()
    );
    drop(view);

    assert!(!container.deferred(|deferred| deferred.remove::<RigidBox>(index)));
}

#[test]
fn adding_an_object_without_its_container_returns_none() {
    #[nalfecs::object(container_name = "RigidBoxContainer")]
    struct RigidBox {
        transform: component::Transform,
    }

    #[nalfecs::object(container_name = "RigidSphereContainer")]
    struct RigidSphere {
        transform: component::Transform,
    }

    let container = nalfecs::Container::new([
        Box::new(RigidBoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);

    container.deferred(|deferred| {
        let transform = || component::Transform(String::new());
        assert!(
            deferred
                .add(RigidBox {
                    transform: transform()
                })
                .is_some()
        );
        assert!(
            deferred
                .add(RigidSphere {
                    transform: transform()
                })
                .is_none()
        );
    });
}

#[test]
fn object_container_iterates_components() {
    #[nalfecs::object(container_name = "RigidBoxContainer")]
    struct RigidBox {
        transform: component::Transform,
        rigid_body: component::RigidBody,
    }

    let container = nalfecs::Container::new([
        Box::new(RigidBoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    container.deferred(|deferred| {
        let _ = deferred
            .add(RigidBox {
                transform: component::Transform("transform".to_string()),
                rigid_body: component::RigidBody("rigid_body".to_string()),
            })
            .expect("expected matching object container");
        let _ = deferred
            .add(RigidBox {
                transform: component::Transform("second transform".to_string()),
                rigid_body: component::RigidBody("second rigid body".to_string()),
            })
            .expect("expected matching object container");
    });

    let view_desc = container.view_descriptor(&[
        nalfecs::ComponentAccess::immutable::<component::Transform>(),
        nalfecs::ComponentAccess::mutable::<component::RigidBody>(),
    ]);
    let mut view = container.lock_view(&view_desc);
    let object_container_view = view
        .object_container_views_mut()
        .next()
        .expect("expected matching object container view");
    let transforms = nalfecs::object_container_iter!(
        <component::Transform, mut component::RigidBody>,
        object_container_view,
    )
    .map(|(transform, rigid_body)| {
        rigid_body.0.push_str("|modified|");
        transform.0.clone()
    })
    .collect::<Vec<_>>();

    assert_eq!(transforms, ["transform", "second transform"]);
    drop(view);

    let all_modified = container.component_iter::<component::RigidBody, _>(|iter| {
        let mut all_modified = true;
        for rigid_body in iter {
            all_modified &= rigid_body.0.contains("|modified|");
        }
        all_modified
    });
    assert!(all_modified);
}

#[test]
fn container_get_by_object_index() {
    #[nalfecs::object(container_name = "RigidBoxContainer")]
    struct RigidBox {
        label: String,
        transform: component::Transform,
        rigid_body: component::RigidBody,
        appearance: component::Appearance,
    }

    let container = nalfecs::Container::new([
        Box::new(RigidBoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);

    let object_index = container.deferred(|deferred| {
        deferred
            .add(RigidBox {
                label: "rigid_box_0".to_string(),
                transform: component::Transform("transform_0".to_string()),
                rigid_body: component::RigidBody("rigid_body_0".to_string()),
                appearance: component::Appearance("appearance_0".to_string()),
            })
            .expect("expected matching archetype container")
    });

    let view_desc = container.view_descriptor(&[
        nalfecs::ComponentAccess::immutable::<component::Transform>(),
        nalfecs::ComponentAccess::mutable::<component::RigidBody>(),
        nalfecs::ComponentAccess::mutable::<component::Appearance>(),
    ]);

    let mut view = container.lock_view_for_object(&view_desc, object_index);
    let (transform, rigid_body, appearance) = nalfecs::container_get!(
        <component::Transform, mut component::RigidBody, mut component::Appearance>,
        &mut view,
        object_index,
    )
    .expect("expected component set for object index");

    assert_eq!(transform.0, "transform_0");
    rigid_body.0.push_str("|m1|");
    appearance.0.push_str("|m2|");
    drop(view);

    let mut view = container.lock_view_for_object(&view_desc, object_index);
    let (_transform, rigid_body, appearance) = nalfecs::container_get!(
        <component::Transform, mut component::RigidBody, mut component::Appearance>,
        &mut view,
        object_index,
    )
    .expect("expected component set for object index");
    assert!(rigid_body.0.contains("|m1|"));
    assert!(appearance.0.contains("|m2|"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_add_remove_through_container() {
    #[nalfecs::object(container_name = "RigidBoxContainer")]
    struct RigidBox {
        label: String,
        transform: component::Transform,
        rigid_body: component::RigidBody,
        appearance: component::Appearance,
    }

    #[nalfecs::object(container_name = "RigidSphereContainer")]
    struct RigidSphere {
        label: String,
        transform: component::Transform,
        rigid_body: component::RigidBody,
        appearance: component::Appearance,
    }

    const TASK_COUNT: usize = 8;
    const ITEMS_PER_TASK: usize = 100;
    const TOTAL_ITEMS_PER_TYPE: usize = TASK_COUNT * ITEMS_PER_TASK;
    const TOTAL_ITEMS: usize = TOTAL_ITEMS_PER_TYPE * 2;
    const MARKER_ONE: &str = "|m1|";
    const MARKER_TWO: &str = "|m2|";

    let container = Arc::new(nalfecs::Container::new([
        Box::new(RigidBoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
        Box::new(RigidSphereContainer::new()) as Box<dyn nalfecs::ObjectContainer>,
    ]));

    let rigid_box_indices = Arc::new(Mutex::new(Vec::with_capacity(TOTAL_ITEMS_PER_TYPE)));
    let rigid_sphere_indices = Arc::new(Mutex::new(Vec::with_capacity(TOTAL_ITEMS_PER_TYPE)));

    let add_tasks: Vec<_> = (0..TASK_COUNT)
        .map(|task_id| {
            let container = Arc::clone(&container);
            let rigid_box_indices = Arc::clone(&rigid_box_indices);
            let rigid_sphere_indices = Arc::clone(&rigid_sphere_indices);

            tokio::spawn(async move {
                // Seed deterministically per task to avoid relying on OS entropy APIs.
                let mut rng = rand::rngs::SmallRng::seed_from_u64(task_id as u64 + 1);

                container
                    .deferred_async(async |deferred| {
                        for item_id in 0..ITEMS_PER_TASK {
                            let add_box = || {
                                deferred
                                    .add(RigidBox {
                                        label: format!("rigid_box_{task_id}_{item_id}"),
                                        transform: component::Transform(format!(
                                            "transform_{task_id}_{item_id}"
                                        )),
                                        rigid_body: component::RigidBody(format!(
                                            "rigid_body_{task_id}_{item_id}"
                                        )),
                                        appearance: component::Appearance(format!(
                                            "appearance_{task_id}_{item_id}"
                                        )),
                                    })
                                    .expect("expected matching object container")
                            };
                            let add_sphere = || {
                                deferred
                                    .add(RigidSphere {
                                        label: format!("rigid_sphere_{task_id}_{item_id}"),
                                        transform: component::Transform(format!(
                                            "transform_{task_id}_{item_id}"
                                        )),
                                        rigid_body: component::RigidBody(format!(
                                            "rigid_body_{task_id}_{item_id}"
                                        )),
                                        appearance: component::Appearance(format!(
                                            "appearance_{task_id}_{item_id}"
                                        )),
                                    })
                                    .expect("expected matching object container")
                            };

                            let (rigid_box_index, rigid_sphere_index) = if rng.random_bool(0.5) {
                                let rigid_box_index = add_box();
                                let rigid_sphere_index = add_sphere();
                                (rigid_box_index, rigid_sphere_index)
                            } else {
                                let rigid_sphere_index = add_sphere();
                                let rigid_box_index = add_box();
                                (rigid_box_index, rigid_sphere_index)
                            };

                            rigid_box_indices
                                .lock()
                                .expect("mutex poisoned")
                                .push(rigid_box_index);
                            rigid_sphere_indices
                                .lock()
                                .expect("mutex poisoned")
                                .push(rigid_sphere_index);

                            tokio::task::yield_now().await;
                        }
                    })
                    .await;
            })
        })
        .collect();

    for join_handle in add_tasks {
        join_handle.await.expect("add task panicked");
    }

    let modifier_one = tokio::spawn(modify_some_components(
        Arc::clone(&container),
        ComponentToModify::RigidBody,
        MARKER_ONE,
    ));
    let modifier_two = tokio::spawn(modify_some_components(
        Arc::clone(&container),
        ComponentToModify::Appearance,
        MARKER_TWO,
    ));

    let modifier_one_count = modifier_one.await.expect("modifier one task panicked");
    let modifier_two_count = modifier_two.await.expect("modifier two task panicked");

    assert_eq!(modifier_one_count, TOTAL_ITEMS);
    assert_eq!(modifier_two_count, TOTAL_ITEMS);

    let view_desc = container.view_descriptor(&[
        nalfecs::ComponentAccess::immutable::<String>(),
        nalfecs::ComponentAccess::immutable::<component::RigidBody>(),
        nalfecs::ComponentAccess::immutable::<component::Appearance>(),
    ]);
    {
        let mut view = container.lock_view(&view_desc);
        let mut checked = 0;
        for (_index, label, rigid_body, appearance) in nalfecs::container_iter!(
            <String, component::RigidBody, component::Appearance>,
            &mut view,
        ) {
            assert!(label.starts_with("rigid_box_") || label.starts_with("rigid_sphere_"));
            assert!(rigid_body.0.contains(MARKER_ONE));
            assert!(appearance.0.contains(MARKER_TWO));
            checked += 1;
        }
        assert_eq!(checked, TOTAL_ITEMS);
    }

    let rigid_box_indices = std::mem::take(&mut *rigid_box_indices.lock().expect("mutex poisoned"));
    let rigid_sphere_indices =
        std::mem::take(&mut *rigid_sphere_indices.lock().expect("mutex poisoned"));

    let remove_tasks: Vec<_> = rigid_box_indices
        .chunks(ITEMS_PER_TASK)
        .zip(rigid_sphere_indices.chunks(ITEMS_PER_TASK))
        .map(|(rigid_boxes, rigid_spheres)| {
            let container = Arc::clone(&container);
            let (rigid_boxes, rigid_spheres) = (rigid_boxes.to_vec(), rigid_spheres.to_vec());

            tokio::spawn(async move {
                container
                    .deferred_async(async |deferred| {
                        for (rigid_box, rigid_sphere) in rigid_boxes.into_iter().zip(rigid_spheres)
                        {
                            assert!(deferred.remove::<RigidBox>(rigid_box));
                            assert!(deferred.remove::<RigidSphere>(rigid_sphere));
                            tokio::task::yield_now().await;
                        }
                    })
                    .await;
            })
        })
        .collect();

    for join_handle in remove_tasks {
        join_handle.await.expect("remove task panicked");
    }

    assert_eq!(
        container.component_iter::<String, _>(|iter| iter.count()),
        0
    );
}

async fn modify_some_components(
    container: Arc<nalfecs::Container>,
    component_to_modify: ComponentToModify,
    marker: &str,
) -> usize {
    match component_to_modify {
        ComponentToModify::RigidBody => {
            let view_desc = container.view_descriptor(&[
                nalfecs::ComponentAccess::immutable::<component::Transform>(),
                nalfecs::ComponentAccess::mutable::<component::RigidBody>(),
            ]);

            let mut view = container.lock_view(&view_desc);
            let iter = nalfecs::container_iter!(
                <component::Transform, mut component::RigidBody>,
                &mut view,
            );

            let mut modified_count = 0;
            for (_object_index, _transform, rigid_body) in iter {
                rigid_body.0.push_str(marker);
                modified_count += 1;
            }

            modified_count
        }
        ComponentToModify::Appearance => {
            let view_desc = container.view_descriptor(&[
                nalfecs::ComponentAccess::immutable::<component::Transform>(),
                nalfecs::ComponentAccess::mutable::<component::Appearance>(),
            ]);

            let mut view = container.lock_view(&view_desc);
            let iter = nalfecs::container_iter!(
                <component::Transform, mut component::Appearance>,
                &mut view,
            );

            let mut modified_count = 0;
            for (_object_index, _transform, appearance) in iter {
                appearance.0.push_str(marker);
                modified_count += 1;
            }

            modified_count
        }
    }
}

#[test]
fn duplicate_component_type_is_rejected() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/duplicate_component_type.rs");
    tests.compile_fail("tests/ui/duplicate_component_type_alias.rs");
}

#[test]
#[should_panic(expected = "already part of the view")]
fn view_with_duplicate_component_type_panics_instead_of_deadlocking() {
    #[nalfecs::object(container_name = "RigidBoxContainer")]
    struct RigidBox {
        transform: component::Transform,
    }

    let container = nalfecs::Container::new([
        Box::new(RigidBoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);

    let _ = container.view_descriptor(&[
        nalfecs::ComponentAccess::mutable::<component::Transform>(),
        nalfecs::ComponentAccess::immutable::<component::Transform>(),
    ]);
}

#[test]
fn component_references_cannot_outlive_or_alias_locks() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/soundness_container_get_aliasing.rs");
    tests.compile_fail("tests/ui/soundness_container_iter_outlives_view.rs");
    tests.compile_fail("tests/ui/soundness_object_container_iter_outlives_view.rs");
    tests.compile_fail("tests/ui/soundness_component_iter_escape.rs");
    tests.compile_fail("tests/ui/soundness_component_container_mut_aliasing.rs");
}

#[test]
fn adding_and_removing_is_only_possible_in_deferred_scopes() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/deferred_handle_cannot_escape.rs");
    tests.compile_fail("tests/ui/deferred_handle_cannot_escape_async.rs");
    tests.compile_fail("tests/ui/no_add_outside_deferred.rs");
    tests.compile_fail("tests/ui/no_flush_outside_deferred.rs");
    tests.compile_fail("tests/ui/no_token_outside_nalfecs.rs");
    tests.compile_fail("tests/ui/no_direct_lock_access.rs");
    tests.compile_fail("tests/ui/internals_are_not_public.rs");
}

#[test]
fn single_component_immutable_iteration() {
    #[nalfecs::object(container_name = "RigidBoxContainer")]
    struct RigidBox {
        label: String,
        transform: component::Transform,
        rigid_body: component::RigidBody,
        appearance: component::Appearance,
    }

    let container = nalfecs::Container::new([
        Box::new(RigidBoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);

    const ITEM_COUNT: usize = 5;
    container.deferred(|deferred| {
        for i in 0..ITEM_COUNT {
            let _ = deferred.add(RigidBox {
                label: format!("rigid_box_{i}"),
                transform: component::Transform(format!("transform_{i}")),
                rigid_body: component::RigidBody(format!("rigid_body_{i}")),
                appearance: component::Appearance(format!("appearance_{i}")),
            });
        }
    });

    // Use component_iter to iterate over just Transform components
    let count = container.component_iter::<component::Transform, _>(|iter| iter.count());
    assert_eq!(count, ITEM_COUNT);
}

#[test]
fn single_component_mutable_iteration() {
    #[nalfecs::object(container_name = "RigidBoxContainer")]
    struct RigidBox {
        label: String,
        transform: component::Transform,
        rigid_body: component::RigidBody,
        appearance: component::Appearance,
    }

    let container = nalfecs::Container::new([
        Box::new(RigidBoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);

    const ITEM_COUNT: usize = 5;
    container.deferred(|deferred| {
        for i in 0..ITEM_COUNT {
            let _ = deferred.add(RigidBox {
                label: format!("rigid_box_{i}"),
                transform: component::Transform(format!("transform_{i}")),
                rigid_body: component::RigidBody(format!("rigid_body_{i}")),
                appearance: component::Appearance(format!("appearance_{i}")),
            });
        }
    });

    // Use component_iter_mut to iterate over mutable RigidBody components
    let modified_count = container.component_iter_mut::<component::RigidBody, _>(|iter| {
        let mut modified_count = 0;
        for rigid_body in iter {
            rigid_body.0.push_str("|modified|");
            modified_count += 1;
        }
        modified_count
    });

    assert_eq!(modified_count, ITEM_COUNT);
}

#[test]
fn iterating_component_set_exposes_object_index() {
    #[nalfecs::object(container_name = "RigidBoxContainer")]
    struct RigidBox {
        label: String,
        transform: component::Transform,
        rigid_body: component::RigidBody,
        appearance: component::Appearance,
    }

    let container = nalfecs::Container::new([
        Box::new(RigidBoxContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);

    const ITEM_COUNT: usize = 4;
    container.deferred(|deferred| {
        for i in 0..ITEM_COUNT {
            let _ = deferred.add(RigidBox {
                label: format!("rigid_box_{i}"),
                transform: component::Transform(format!("transform_{i}")),
                rigid_body: component::RigidBody(format!("rigid_body_{i}")),
                appearance: component::Appearance(format!("appearance_{i}")),
            });
        }
    });

    let view_desc = container.view_descriptor(&[
        nalfecs::ComponentAccess::immutable::<component::Transform>(),
        nalfecs::ComponentAccess::mutable::<component::RigidBody>(),
    ]);

    let mut view = container.lock_view(&view_desc);
    let iter = nalfecs::container_iter!(
        <component::Transform, mut component::RigidBody>,
        &mut view,
    );

    let indices: Vec<nalfecs::ObjectIndex> = iter
        .map(|(object_index, _transform, rigid_body)| {
            rigid_body.0.push_str("|seen|");
            object_index
        })
        .collect();

    assert_eq!(indices.len(), ITEM_COUNT);
    drop(view);

    container.deferred(|deferred| {
        for &index in &indices {
            assert!(
                deferred.remove::<RigidBox>(index),
                "expected object reachable by iterated object index"
            );
        }
    });

    assert_eq!(
        container.component_iter::<String, _>(|iter| iter.count()),
        0
    );
}

// todo!()
// #[tokio::test(flavor = "multi_thread")]
// async fn non_send_non_sync() {
//     #[allow(dead_code)]
//     #[nalfecs::object(container_name = "ObjectContainer")]
//     struct Object {
//         component: std::rc::Rc<()>,
//     }
// }
