//! Objects with generic parameters: every instantiation is its own object
//! type, with its own object container.

use nalfecs::ComponentAccess;

#[derive(Debug, PartialEq)]
pub struct Pos<T>(pub T);

#[nalfecs::object(container_name = "BoxContainer")]
pub struct Bx<T> {
    pos: Pos<T>,
    tag: u8,
}

/// Several parameters, bounds, a where clause and a const parameter.
#[nalfecs::object(container_name = "PairContainer")]
pub struct Pair<A: Clone, B, const N: usize>
where
    B: Default,
{
    a: A,
    b: B,
    cells: [u8; N],
}

/// A default type parameter.
#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball<T = u32> {
    pos: Pos<T>,
}

fn container_with_two_box_types() -> nalfecs::Container {
    nalfecs::Container::new([
        Box::new(BoxContainer::<u32>::new()) as Box<dyn nalfecs::ObjectContainer>,
        Box::new(BoxContainer::<f32>::new()) as Box<dyn nalfecs::ObjectContainer>,
    ])
}

#[test]
fn each_instantiation_has_its_own_objects() {
    let container = container_with_two_box_types();
    let (integer, float) = container.deferred(|deferred| {
        let integer = deferred
            .add(Bx {
                pos: Pos(7u32),
                tag: 1,
            })
            .unwrap();
        let float = deferred
            .add(Bx {
                pos: Pos(0.5f32),
                tag: 2,
            })
            .unwrap();
        let _ = deferred
            .add(Bx {
                pos: Pos(8u32),
                tag: 3,
            })
            .unwrap();
        (integer, float)
    });

    assert_eq!(
        container.component_iter::<Pos<u32>, _>(|iter| iter.count()),
        2
    );
    assert_eq!(
        container.component_iter::<Pos<f32>, _>(|iter| iter.count()),
        1
    );
    // `u8` is a component of both.
    assert_eq!(container.component_iter::<u8, _>(|iter| iter.count()), 3);

    let view_desc = container.view_descriptor(&[
        ComponentAccess::immutable::<Pos<f32>>(),
        ComponentAccess::mutable::<u8>(),
    ]);
    {
        let mut view = container.lock_view(&view_desc);
        let floats: Vec<_> = nalfecs::container_iter!(<Pos<f32>, mut u8>, &mut view)
            .map(|(index, pos, tag)| {
                *tag += 10;
                (index, pos.0, *tag)
            })
            .collect();
        assert_eq!(floats, [(float, 0.5, 12)]);
    }

    // An object is removed through its own type.
    assert!(!container.deferred(|deferred| deferred.remove::<Bx<f32>>(integer)));
    assert!(container.deferred(|deferred| deferred.remove::<Bx<u32>>(integer)));
    assert_eq!(
        container.component_iter::<Pos<u32>, _>(|iter| iter.count()),
        1
    );
}

#[test]
fn bounds_where_clauses_and_const_parameters() {
    let container = nalfecs::Container::new([
        Box::new(PairContainer::<String, u64, 3>::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    let index = container.deferred(|deferred| {
        deferred
            .add(Pair {
                a: "a".to_owned(),
                b: 2u64,
                cells: [1, 2, 3],
            })
            .unwrap()
    });

    let view_desc = container.view_descriptor(&[
        ComponentAccess::immutable::<String>(),
        ComponentAccess::immutable::<[u8; 3]>(),
    ]);
    let mut view = container.lock_view_for_object(&view_desc, index);
    let found = nalfecs::container_get!(<String, [u8; 3]>, &mut view, index)
        .map(|(a, cells)| (a.clone(), *cells));
    assert_eq!(found, Some(("a".to_owned(), [1, 2, 3])));
}

#[test]
#[should_panic(expected = "has two components of the same type")]
fn instantiation_with_two_components_of_the_same_type_panics() {
    let _ = nalfecs::Container::new([
        Box::new(PairContainer::<u64, u64, 1>::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
}

#[test]
fn lifetime_parameters_are_rejected() {
    trybuild::TestCases::new().compile_fail("tests/ui/object_with_lifetime.rs");
}

#[test]
fn default_type_parameters_carry_over_to_the_container() {
    // `BallContainer` alone means `BallContainer<u32>`, like `Ball` means
    // `Ball<u32>`. (Rust applies defaults where a type is written, so
    // `<BallContainer>::new()`, not `BallContainer::new()`.)
    let container = nalfecs::Container::new([
        Box::new(<BallContainer>::new()) as Box<dyn nalfecs::ObjectContainer>
    ]);
    let ball: Ball = Ball { pos: Pos(3) };
    let _ = container.deferred(|deferred| deferred.add(ball).unwrap());
    assert_eq!(
        container.component_iter::<Pos<u32>, _>(|iter| iter.count()),
        1
    );
}
