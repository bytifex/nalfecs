//! `type_descriptors!` is a shorter way to write a view's `ComponentAccess`
//! list.

use nalfecs::ComponentAccess;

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

#[test]
fn expands_to_the_component_access_list() {
    let written_out: &[ComponentAccess] = &[
        ComponentAccess::immutable::<component::Transform>(),
        ComponentAccess::mutable::<component::RigidBody>(),
        ComponentAccess::mutable::<Pos<u32>>(),
    ];

    // Module paths, generic types, and a trailing comma.
    let with_macro = nalfecs::type_descriptors!(<
        component::Transform,
        mut component::RigidBody,
        mut Pos<u32>,
    >);
    assert_eq!(with_macro, written_out);

    assert_eq!(
        nalfecs::type_descriptors!(<Pos<u32>>),
        &[ComponentAccess::immutable::<Pos<u32>>()]
    );
}

#[test]
fn describes_views() {
    let container = nalfecs::Container::new([
        Box::new(BodyContainer::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    container.deferred(|deferred| {
        let _ = deferred
            .add(Body {
                transform: component::Transform(1.0),
                rigid_body: component::RigidBody(2.0),
                pos: Pos(3),
            })
            .unwrap();
    });

    let view_desc = container.view_descriptor(nalfecs::type_descriptors!(<
        component::Transform,
        mut component::RigidBody,
    >));
    let mut view = container.lock_view(&view_desc);
    // The other macros accept a trailing comma too.
    for (_index, transform, rigid_body) in
        nalfecs::container_iter!(<component::Transform, mut component::RigidBody,>, &mut view)
    {
        rigid_body.0 += transform.0;
    }
    drop(view);

    assert_eq!(
        container.component_iter::<component::RigidBody, _>(|bodies| {
            bodies.map(|body| body.0).collect::<Vec<_>>()
        }),
        [3.0]
    );
}
