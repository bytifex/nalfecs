//! `type_descriptors!` writes a view's component list, as a type.

use nalfecs::{ComponentList, Read, Write};

mod component {
    pub struct Transform(pub f32);
    pub struct RigidBody(pub f32);
}

pub struct Pos<T>(pub T);

#[nalfecs::object(container_name = "BodyContainer")]
pub struct Body {
    transform: component::Transform,
    rigid_body: component::RigidBody,
    pos: Pos<u32>,
}

/// The component list of a `<Transform, mut RigidBody, mut Pos<u32>>` view,
/// spelled out.
type BodyList = (
    Read<component::Transform>,
    (Write<component::RigidBody>, (Write<Pos<u32>>, ())),
);

#[test]
fn expands_to_the_component_list_type() {
    // Module paths, generic types, and a trailing comma.
    let _: ComponentList<BodyList> = nalfecs::type_descriptors!(<
            component::Transform,
            mut component::RigidBody,
            mut Pos<u32>,
        >);
    // `changed` reads, `track mut` writes, and `added` is not a component.
    type Tracking = (Read<Pos<u32>>, (Write<component::Transform>, ()));
    let _: ComponentList<Tracking> =
        nalfecs::type_descriptors!(<added, changed Pos<u32>, track mut component::Transform>);
}

#[test]
fn describes_views() {
    let container = nalfecs::Container::new([
        Box::new(BodyContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    let _ = container
        .add_later(Body {
            transform: component::Transform(1.0),
            rigid_body: component::RigidBody(2.0),
            pos: Pos(3),
        })
        .unwrap();

    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<
        component::Transform,
        mut component::RigidBody,
    >));
    container.write(&view_desc, |view| {
        // The other macros accept a trailing comma too.
        for (_index, transform, rigid_body) in
            nalfecs::container_iter!(<component::Transform, mut component::RigidBody,>, view)
        {
            rigid_body.0 += transform.0;
        }
    });

    assert_eq!(
        container.component_iter::<component::RigidBody, _>(|bodies| {
            bodies.map(|body| body.0).collect::<Vec<_>>()
        }),
        [3.0]
    );
}

/// `component_list!` names the same type.
#[test]
fn component_list_names_the_list_type() {
    type Named =
        nalfecs::component_list!(<component::Transform, mut component::RigidBody, mut Pos<u32>>);
    let _: ComponentList<Named> = ComponentList::<BodyList>::new();
}

/// Lists can be of any length: here a view of 20 components.
#[test]
fn views_of_many_components() {
    macro_rules! wide {
        ($($field:ident: $ty:ident = $value:expr),* $(,)?) => {
            $(pub struct $ty(pub u32);)*

            #[nalfecs::object(container_name = "WideContainer")]
            pub struct Wide {
                $($field: $ty,)*
            }

            let container = nalfecs::Container::new([
                Box::new(WideContainer::new()) as Box<dyn nalfecs::ObjectContainer>
            ]);
            let _ = container.add_later(Wide { $($field: $ty($value),)* }).unwrap();

            let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<$(mut $ty),*>));
            container.write(
                &view_desc,
                |view: &mut nalfecs::ComponentView<'_, nalfecs::component_list!(<$(mut $ty),*>)>| {
                    for (_index, $($field),*) in nalfecs::container_iter!(<$(mut $ty),*>, view) {
                        $($field.0 += 1;)*
                    }
                },
            );

            let reading = container.view_descriptor(nalfecs::type_descriptors!(<$($ty),*>));
            let mut view: nalfecs::ComponentView<'_, nalfecs::component_list!(<$($ty),*>)> =
                container.lock_view(&reading);
            for (_index, $($field),*) in nalfecs::container_iter!(<$($ty),*>, &mut view) {
                $($field.update_later(|$field| $field.0 += 1);)*
            }
            drop(view);

            let read = container.view_descriptor(nalfecs::type_descriptors!(<$($ty),*>));
            let sums: Vec<u32> = nalfecs::container_iter!(<$($ty),*>, read, container)
                .map(|(_index, $($field),*)| 0 $(+ $field.0)*)
                .collect();
            assert_eq!(sums, [(1..=20).sum::<u32>() + 40]);
        };
    }
    wide!(
        c1: C1 = 1, c2: C2 = 2, c3: C3 = 3, c4: C4 = 4, c5: C5 = 5,
        c6: C6 = 6, c7: C7 = 7, c8: C8 = 8, c9: C9 = 9, c10: C10 = 10,
        c11: C11 = 11, c12: C12 = 12, c13: C13 = 13, c14: C14 = 14, c15: C15 = 15,
        c16: C16 = 16, c17: C17 = 17, c18: C18 = 18, c19: C19 = 19, c20: C20 = 20,
    );
}

/// A view locked in the macro's argument lives as long as the statement
/// that uses it: no `let` needed for a single loop or lookup.
#[test]
fn macros_accept_a_temporary_view() {
    let container = nalfecs::Container::new([
        Box::new(BodyContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    let body = container
        .add_later(Body {
            transform: component::Transform(1.0),
            rigid_body: component::RigidBody(2.0),
            pos: Pos(3),
        })
        .unwrap();
    let moving = container.view_descriptor(nalfecs::type_descriptors!(<
        component::Transform,
        component::RigidBody,
    >));

    for (_, transform, rigid_body) in nalfecs::container_iter!(
        <component::Transform, component::RigidBody>,
        &mut container.lock_view(&moving)
    ) {
        let transform = transform.0;
        rigid_body.update_later(move |rigid_body| rigid_body.0 += transform);
    }
    nalfecs::container_iter!(
        <component::Transform, component::RigidBody>,
        &mut container.lock_view(&moving)
    )
    .for_each(|(_, _, rigid_body)| rigid_body.update_later(|rigid_body| rigid_body.0 *= 10.0));

    let found = nalfecs::container_get!(
        <component::Transform, component::RigidBody>,
        &mut container.lock_view_for_object(&moving, body),
        body
    )
    .map(|(_, rigid_body)| rigid_body.0);
    assert_eq!(found, Some(30.0));

    let mut view = container.lock_view(&moving);
    for part in view.object_container_views_mut() {
        nalfecs::object_container_iter!(<component::Transform, component::RigidBody>, part)
            .for_each(|(_, rigid_body)| rigid_body.set_later(component::RigidBody(0.0)));
    }
}

#[test]
fn container_iter_locks_the_view_from_a_descriptor() {
    let container = std::sync::Arc::new(nalfecs::Container::new([
        Box::new(BodyContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]));
    for value in 1..=3 {
        let _ = container.add_later(Body {
            transform: component::Transform(value as f32),
            rigid_body: component::RigidBody(0.0),
            pos: Pos(value),
        });
    }
    let moving = container.view_descriptor(nalfecs::type_descriptors!(<
        component::Transform,
        component::RigidBody,
    >));

    // The descriptor and the container by value or by reference, and the
    // container behind an `Arc`.
    for (_, transform, rigid_body) in nalfecs::container_iter!(
        <component::Transform, component::RigidBody>,
        moving,
        container
    ) {
        let transform = transform.0;
        rigid_body.update_later(move |rigid_body| rigid_body.0 += transform);
    }
    nalfecs::container_iter!(
        <component::Transform, component::RigidBody>,
        &moving,
        &*container,
    )
    .for_each(|(_, _, rigid_body)| rigid_body.update_later(|rigid_body| rigid_body.0 *= 10.0));

    // Each statement unlocked its view: this one can lock it again, and
    // applies their writes first.
    let mut sums: Vec<f32> = nalfecs::container_iter!(
        <component::Transform, component::RigidBody>,
        moving,
        &container
    )
    .map(|(_, _, rigid_body)| rigid_body.0)
    .collect();
    sums.sort_by(f32::total_cmp);
    assert_eq!(sums, [10.0, 20.0, 30.0]);
}

#[test]
#[should_panic(expected = "while this thread holds a component view")]
fn container_iter_from_a_descriptor_panics_while_holding_a_view() {
    let container = nalfecs::Container::new([
        Box::new(BodyContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    let moving = container.view_descriptor(nalfecs::type_descriptors!(<component::RigidBody>));
    let _view = container.lock_view(&moving);
    for _ in nalfecs::container_iter!(<component::RigidBody>, moving, container) {}
}
